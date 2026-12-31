use crate::buffers::{BufferManager, DocumentBuffer};
use crate::commands::CommandRegistry;
use crate::events::EventBus;
use crate::index::VaultIndex;
use crate::search::{FileSearchResult, QuickSwitchItem, fuzzy_match_notes};
use crate::slots::SlotRegistry;
use doc_markdown::editor_ops::snap_char_boundary;
use doc_markdown::{
    BlockReplacement, FencedCodeBlock, PreparedDocument, prepare_document_with_embeds,
};
use doc_plugin_api::{NoteSnapshot, PluginEvent};
use doc_storage::config::{AppConfig, VaultSession};
use doc_storage::watcher::{DiskChangeAction, DiskEvent, SyncTracker, VaultWatcher};
use doc_storage::{
    LocalFsStore, Result, VaultNode, VaultStore, normalize_slash_path, note_title,
    word_and_char_count,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(test)]
use std::time::Duration;
use std::time::Instant;

/// Summary of actions performed while draining debounced filesystem events.
#[derive(Debug, Default)]
pub struct DiskSyncOutcome {
    pub tree_changed: bool,
    pub reloaded_paths: Vec<PathBuf>,
    pub conflict_paths: Vec<PathBuf>,
    pub removed_paths: Vec<PathBuf>,
    /// Content hashes of the indexed notes that were removed, one per note (duplicates kept),
    /// so a rename outside the app can be told apart from two notes with the same text.
    pub removed_hashes: Vec<[u8; 32]>,
    /// Notes that are not open in a buffer and whose content changed on disk (created or
    /// modified), so views showing them outside the buffers can refresh.
    pub changed_paths: Vec<PathBuf>,
    /// Notes that appeared on disk and were not known before (a new file, or the new name of
    /// a file renamed outside the app, which the watcher reports as a modification), with the
    /// hash of their content.
    pub created_paths: Vec<(PathBuf, [u8; 32])>,
    /// Vault files that aren't notes (pictures, tables…) whose content changed on disk.
    pub attachments_changed: Vec<PathBuf>,
    pub status_message: Option<String>,
}

/// Result of [`WorkspaceKernel::flush_due_autosaves`].
#[derive(Debug, Default)]
pub struct AutosaveOutcome {
    pub saved: Vec<usize>,
    pub failed: Vec<(PathBuf, String)>,
}

/// Headless backend engine for Doc Editor (Layer 3).
///
/// Owns the active [`VaultStore`], open document buffers, wikilink/backlink index,
/// dynamic command registry, plugin UI slots, and event bus—completely decoupled from Rune UI.
pub struct WorkspaceKernel {
    pub config: AppConfig,
    pub store: Option<Arc<dyn VaultStore>>,
    pub index: VaultIndex,
    pub sync_tracker: SyncTracker,
    pub watcher: Option<VaultWatcher>,
    pub buffers: BufferManager,
    pub commands: CommandRegistry,
    pub events: EventBus,
    pub slots: SlotRegistry,
    pub vault_files: Vec<PathBuf>,
    /// Every other file in the vault (images, PDFs, data…), refreshed with `vault_files`
    /// and counted in `vault_files_rev`.
    pub attachment_files: Vec<PathBuf>,
    /// Bumped whenever `vault_files` actually changes, so views can rebuild lazily.
    pub vault_files_rev: u64,
    /// The text of each note already written by [`Self::save_unsaved_as_copies`], so asking
    /// again (the quit hooks both do) makes no second copy of the same edits.
    unsaved_copies: std::collections::HashMap<PathBuf, [u8; 32]>,
    /// While many notes are written at once (links rewritten for a move): don't read the
    /// file list again after each write. The writer reads it once at the end.
    pub(crate) defer_file_list: bool,
    /// Size and modification time of notes as last taken into account (when the vault
    /// opened, and at each rescan or failed read): a rescan after lost watcher events
    /// re-reads only notes whose stats changed, and a note that can't be read (too big, not
    /// UTF-8) isn't read again on every tree change while it stays as it is.
    disk_stats: std::collections::HashMap<PathBuf, doc_storage::FileInfo>,
    /// Drawn property tables (`query.rs`), valid while the index's generations stay put.
    pub(crate) table_cache:
        std::sync::Mutex<std::collections::HashMap<crate::query::TableCacheKey, String>>,
    /// Drawn charts (`chart.rs`), valid while the index's generations and `data_generation`
    /// stay put.
    pub(crate) chart_cache:
        std::sync::Mutex<std::collections::HashMap<crate::chart::ChartCacheKey, String>>,
    /// Notes' texts read for embeds (`embed.rs`), by content hash.
    pub(crate) embed_texts: std::sync::Mutex<crate::embed::EmbedTextCache>,
    /// Bumped when a vault file that isn't a note changes, appears or goes (or another vault
    /// opens): charts that read a CSV file are drawn again.
    pub data_generation: u64,
    /// The open vault's agent activity log (`activity.rs`): kept in memory until the app
    /// gives it a folder with [`crate::ActivityLog::set_dir`].
    pub activity: crate::activity::ActivityLog,
    /// Plugins' themes (from the plugin host) and the drawn theme's values (for plugins).
    pub plugin_look: crate::themes::PluginLook,
    /// The vault's web notes (`provenance.rs`), valid while their key stays put.
    pub(crate) web_cache: crate::provenance::WebCache,
    /// Where approved agent config texts are kept (`agent_config.rs`): none until the app
    /// gives it a folder with [`Self::set_agent_config_copies`].
    pub agent_config_copies: doc_storage::agent_config::ApprovedCopies,
}

impl Default for WorkspaceKernel {
    fn default() -> Self {
        Self::new(AppConfig::default())
    }
}

impl WorkspaceKernel {
    pub fn new(config: AppConfig) -> Self {
        Self {
            config,
            store: None,
            index: VaultIndex::default(),
            sync_tracker: SyncTracker::default(),
            watcher: None,
            buffers: BufferManager::default(),
            table_cache: Default::default(),
            chart_cache: Default::default(),
            embed_texts: Default::default(),
            data_generation: 0,
            commands: CommandRegistry::with_core_commands(),
            events: EventBus::default(),
            slots: SlotRegistry::default(),
            vault_files: Vec::new(),
            attachment_files: Vec::new(),
            vault_files_rev: 0,
            unsaved_copies: Default::default(),
            defer_file_list: false,
            disk_stats: Default::default(),
            activity: Default::default(),
            plugin_look: Default::default(),
            web_cache: Default::default(),
            agent_config_copies: Default::default(),
        }
    }

    pub fn vault_name(&self) -> String {
        self.store
            .as_ref()
            .map(|s| s.root_name())
            .unwrap_or_else(|| "No Vault".to_string())
    }

    pub fn vault_root(&self) -> Option<&Path> {
        self.store.as_ref().and_then(|s| s.root_path())
    }

    /// Attach any [`VaultStore`] implementation (local disk, in-memory, etc.).
    pub fn open_store(
        &mut self,
        store: Arc<dyn VaultStore>,
        on_wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<VaultSession> {
        // Never discard edits that are not on disk (failed saves or unresolved conflicts).
        self.flush_all_dirty();
        self.data_generation += 1;
        if let Ok(mut texts) = self.embed_texts.lock() {
            texts.clear();
        }
        let unsaved = self.unsaved_paths();
        if !unsaved.is_empty() {
            return Err(doc_storage::StorageError::UnsavedChanges(unsaved));
        }
        let session = store
            .root_path()
            .map(|p| self.config.session_for(p))
            .unwrap_or_default();

        if let Some(root) = store.root_path() {
            self.config.record_recent_vault(root.to_path_buf());
        }

        // Stats first: a note changed while the index is built is then seen as changed.
        let files = store.list_markdown_files()?;
        let disk_stats = files
            .iter()
            .filter_map(|rel| Some((rel.clone(), store.file_info(rel)?)))
            .collect();
        let index = VaultIndex::build_from_store(store.as_ref())?;
        let watcher = store
            .root_path()
            .and_then(|root| VaultWatcher::start_with_wake(root.to_path_buf(), on_wake).ok());

        let vault_name = store.root_name();
        let note_count = files.len();

        self.store = Some(store);
        self.index = index;
        self.vault_files = files;
        self.attachment_files = self
            .store
            .as_ref()
            .and_then(|s| s.list_attachment_files().ok())
            .unwrap_or_default();
        self.vault_files_rev += 1;
        self.watcher = watcher;
        self.sync_tracker = SyncTracker::default();
        self.unsaved_copies.clear();
        self.disk_stats = disk_stats;
        self.buffers.clear();
        let root = self.vault_root().map(Path::to_path_buf);
        let seen = root.as_deref().and_then(|r| self.activity_seen_for(r));
        self.activity.set_vault(root.as_deref(), seen);

        self.events.emit(PluginEvent::VaultOpened {
            vault_name,
            note_count,
        });

        Ok(session)
    }

    pub fn open_local_vault(
        &mut self,
        root: impl AsRef<Path>,
        on_wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<VaultSession> {
        let store = Arc::new(LocalFsStore::open(root)?);
        self.open_store(store, on_wake)
    }

    /// Whether `root` names the vault that is open now (compared after resolving symlinks and
    /// `..`, so `~/notes` and `/Users/me/notes` match).
    pub fn is_open_vault(&self, root: &Path) -> bool {
        let Some(open) = self.vault_root() else {
            return false;
        };
        let wanted = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        wanted == open
    }

    /// Detach the open vault and return to the no-vault state.
    ///
    /// Like [`Self::open_store`], this saves dirty buffers first and refuses (with
    /// [`doc_storage::StorageError::UnsavedChanges`]) while any edit is not on disk. On success the
    /// file watcher stops, buffers and the index are cleared, and `last_vault` is forgotten so the
    /// next launch starts on the welcome screen. The vault stays in `recent_vaults`.
    pub fn close_store(&mut self) -> Result<()> {
        if self.store.is_none() {
            return Ok(());
        }
        self.flush_all_dirty();
        let unsaved = self.unsaved_paths();
        if !unsaved.is_empty() {
            return Err(doc_storage::StorageError::UnsavedChanges(unsaved));
        }

        self.store = None;
        self.index = VaultIndex::default();
        self.vault_files.clear();
        self.attachment_files.clear();
        self.vault_files_rev += 1;
        self.watcher = None;
        self.sync_tracker = SyncTracker::default();
        self.unsaved_copies.clear();
        self.disk_stats.clear();
        self.buffers.clear();
        self.activity.set_vault(None, None);
        self.config.clear_last_vault();
        Ok(())
    }

    pub fn scan_tree(&self) -> Result<Vec<VaultNode>> {
        match &self.store {
            Some(s) => s.scan_tree(),
            None => Ok(Vec::new()),
        }
    }

    pub fn refresh_file_list(&mut self) -> Result<()> {
        if let Some(store) = &self.store {
            let files = store.list_markdown_files()?;
            let attachments = store.list_attachment_files()?;
            if files != self.vault_files || attachments != self.attachment_files {
                self.vault_files = files;
                self.attachment_files = attachments;
                self.vault_files_rev += 1;
            }
        }
        Ok(())
    }

    /// Read what a vault file's preview needs (up to its kind's limit): its kind, bytes and
    /// whole size. Parse them with [`crate::files::preview`], off the UI thread for big ones.
    pub fn read_attachment(
        &self,
        rel_path: &Path,
    ) -> Result<(crate::files::FileKind, Vec<u8>, u64)> {
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| doc_storage::StorageError::NotFound(rel_path.to_path_buf()))?;
        Self::read_attachment_from(store.as_ref(), rel_path)
    }

    /// Have the watcher report new content of these files that aren't notes (the ones on
    /// screen), so their views can read them again.
    pub fn watch_file_contents(&self, rel_paths: &[PathBuf]) {
        if let Some(w) = &self.watcher {
            w.set_shown_files(rel_paths);
        }
    }

    /// [`Self::read_attachment`] from `store`, for a worker thread holding a clone of it.
    pub fn read_attachment_from(
        store: &dyn VaultStore,
        rel_path: &Path,
    ) -> Result<(crate::files::FileKind, Vec<u8>, u64)> {
        let kind = crate::files::classify(rel_path);
        let limit = kind.read_limit();
        if limit == 0 {
            let info = store
                .file_info(rel_path)
                .ok_or_else(|| doc_storage::StorageError::NotFound(rel_path.to_path_buf()))?;
            return Ok((kind, Vec::new(), info.size));
        }
        let (bytes, size) = store.read_file_bytes(rel_path, limit)?;
        Ok((kind, bytes, size))
    }

    /// Prepare a note's Markdown document using the active vault's wikilink index and optional
    /// plugin fenced code-block renderer.
    pub fn prepare_markdown_with<B>(
        &self,
        rel_path: &Path,
        content: &str,
        block_renderer: B,
    ) -> PreparedDocument
    where
        B: FnMut(&FencedCodeBlock) -> Option<BlockReplacement>,
    {
        self.prepare_transformed_with(rel_path, content, content, block_renderer)
    }

    /// The one preview pipeline: `transformed` (the note after markdown-transform plugins) is
    /// drawn, with `raw` as the source of tasks, headings and links; wikilinks resolve against
    /// the index; built-in blocks (property tables) run first, then `block_renderer`.
    pub fn prepare_transformed_with<B>(
        &self,
        rel_path: &Path,
        raw: &str,
        transformed: &str,
        mut block_renderer: B,
    ) -> PreparedDocument
    where
        B: FnMut(&FencedCodeBlock) -> Option<BlockReplacement>,
    {
        // Embeds start inside this note drawn whole: it can't embed itself whole.
        let body = doc_markdown::embed::note_part(raw, &doc_markdown::embed::Subpath::Whole)
            .unwrap_or(0..raw.len());
        let stack = [(rel_path.to_path_buf(), body)];
        let budget = crate::embed::EmbedBudget::default();
        prepare_document_with_embeds(
            raw,
            transformed,
            // `[[#Heading]]` is a heading of this note.
            |target| match target.trim() {
                "" => Some(rel_path.to_path_buf()),
                t => self.index.resolve_wikilink(t),
            },
            |raw| self.resolve_note_asset(rel_path, raw),
            |block| self.builtin_block(block).or_else(|| block_renderer(block)),
            |req| self.resolve_embed(rel_path, raw, req, &stack, &budget),
        )
    }

    /// The file a picture in note `note_rel` names (`![](raw)`, `![[raw]]`), as an absolute
    /// path: `raw` beside the note, else from the vault's top (as pasted pictures are linked).
    /// Only a file the vault shows (inside it, symlinks included, not in a hidden folder) is
    /// found, so a note can't make the preview read `/Users/…`, `../../secret.png` or a
    /// `//server/share` path (which on Windows would send the user's credentials there).
    pub fn resolve_note_asset(&self, note_rel: &Path, raw: &str) -> Option<PathBuf> {
        let note_dir = note_rel.parent().unwrap_or(Path::new(""));
        [note_dir, Path::new("")]
            .into_iter()
            .filter_map(|base| lexical_join(base, raw))
            .find_map(|rel| self.visible_file(&rel))
    }

    /// The absolute path of vault file `rel` when it is a file the vault shows (see
    /// [`Self::resolve_note_asset`]), `None` otherwise.
    pub fn visible_file(&self, rel: &Path) -> Option<PathBuf> {
        let store = self.store.as_ref()?;
        store.file_info(rel)?;
        store.resolve_safe(rel).ok()
    }

    pub fn prepare_markdown(&self, rel_path: &Path, content: &str) -> PreparedDocument {
        self.prepare_markdown_with(rel_path, content, |_| None)
    }

    /// The path a note goes by in the kernel (its buffer, index entry and sync hash):
    /// `./` and the like removed and, for a note the index knows only under another case
    /// (`a.md` for `A.md`: one file on macOS and Windows), the index's spelling. So the same
    /// note never gets two buffers that overwrite each other.
    pub fn canonical_note_path(&self, rel_path: &Path) -> PathBuf {
        let Ok(clean) = doc_storage::vault::normalize_safe_rel_path(rel_path) else {
            return rel_path.to_path_buf();
        };
        if self.index.contains_note(&clean) || self.buffers.position_by_path(&clean).is_some() {
            return clean;
        }
        let Some(found) = self.index.find_note_ignoring_case(&clean) else {
            return clean;
        };
        // A file of that exact name that is another file than the indexed one (a
        // case-sensitive disk, not indexed yet) is itself, never the other note.
        if let Some(store) = &self.store
            && store.file_info(&clean).is_some()
            && !store.same_file(&clean, &found)
        {
            return clean;
        }
        found
    }

    /// Make sure `rel_path` has an open buffer, for an editor window, without making it a tab
    /// or changing the active tab. Returns its buffer index.
    pub fn open_note_for_window_with<B>(
        &mut self,
        rel_path: &Path,
        block_renderer: B,
    ) -> Result<usize>
    where
        B: FnMut(&FencedCodeBlock) -> Option<BlockReplacement>,
    {
        let rel_path = &self.canonical_note_path(rel_path);
        if let Some(idx) = self.buffers.position_by_path(rel_path) {
            return Ok(idx);
        }
        let Some(store) = self.store.as_ref() else {
            return Err(doc_storage::StorageError::NotFound(rel_path.to_path_buf()));
        };
        let (content, hash) = store.read_note(rel_path)?;
        self.sync_tracker.record_saved(rel_path.to_path_buf(), hash);
        self.index.upsert_note(rel_path.to_path_buf(), &content);
        let prepared = self.prepare_markdown_with(rel_path, &content, block_renderer);
        let buf = DocumentBuffer::new(rel_path.to_path_buf(), content, prepared);
        let (title, slash) = (buf.title.clone(), buf.id.clone());
        let idx = self.buffers.push_window_only(buf);
        self.events.emit(PluginEvent::NoteOpened {
            rel_path: slash,
            title,
        });
        Ok(idx)
    }

    /// Open a note as a tab (or focus its tab), returning its buffer index. A note open only
    /// for an editor window becomes a tab too.
    pub fn open_note_with<B>(&mut self, rel_path: &Path, block_renderer: B) -> Result<usize>
    where
        B: FnMut(&FencedCodeBlock) -> Option<BlockReplacement>,
    {
        let rel_path = &self.canonical_note_path(rel_path);
        if let Some(idx) = self.buffers.position_by_path(rel_path) {
            let idx = self.buffers.attach(idx).unwrap_or(idx);
            self.events.emit(PluginEvent::ActiveNoteChanged {
                rel_path: Some(normalize_slash_path(rel_path)),
            });
            return Ok(idx);
        }

        let Some(store) = self.store.as_ref() else {
            return Err(doc_storage::StorageError::NotFound(rel_path.to_path_buf()));
        };

        let (content, hash) = store.read_note(rel_path)?;
        self.sync_tracker.record_saved(rel_path.to_path_buf(), hash);
        self.index.upsert_note(rel_path.to_path_buf(), &content);
        let prepared = self.prepare_markdown_with(rel_path, &content, block_renderer);
        let buf = DocumentBuffer::new(rel_path.to_path_buf(), content, prepared);
        let title = buf.title.clone();
        let slash = buf.id.clone();
        let idx = self.buffers.push_and_activate(buf);

        self.events.emit(PluginEvent::NoteOpened {
            rel_path: slash.clone(),
            title,
        });
        self.events.emit(PluginEvent::ActiveNoteChanged {
            rel_path: Some(slash),
        });
        Ok(idx)
    }

    pub fn open_note(&mut self, rel_path: &Path) -> Result<usize> {
        self.open_note_with(rel_path, |_| None)
    }

    pub fn update_active_content_with<B>(
        &mut self,
        new_content: String,
        cursor_byte: usize,
        selection_anchor: usize,
        block_renderer: B,
    ) -> bool
    where
        B: FnMut(&FencedCodeBlock) -> Option<BlockReplacement>,
    {
        let Some(idx) = self.buffers.active_index else {
            return false;
        };
        let Some(rel_path) = self.buffers.buffers.get(idx).map(|b| b.rel_path.clone()) else {
            return false;
        };

        let text_changed = self.buffers.buffers[idx].content != new_content;
        self.buffers.buffers[idx].cursor_byte = cursor_byte;
        self.buffers.buffers[idx].selection_anchor = selection_anchor;

        if !text_changed {
            return false;
        }

        self.index.upsert_note(rel_path.clone(), &new_content);
        let prepared = self.prepare_markdown_with(&rel_path, &new_content, block_renderer);
        let (words, chars) = word_and_char_count(&new_content);
        let slash = normalize_slash_path(&rel_path);

        let buf = &mut self.buffers.buffers[idx];
        buf.content = new_content;
        buf.prepared = prepared;
        buf.dirty = true;
        buf.last_edit_at = Some(Instant::now());

        self.events.emit(PluginEvent::NoteChanged {
            rel_path: slash,
            word_count: words,
            char_count: chars,
        });
        true
    }

    /// Save buffer `idx` if it has edits: an ordinary save (autosave, switching tabs,
    /// `Cmd/Ctrl+S`, quitting). It only replaces what the buffer last saw on disk: a buffer in
    /// conflict with the disk, or whose file changed or went since (the watcher reports
    /// changes a little later), is refused with [`doc_storage::StorageError::ChangedOnDisk`]
    /// and left in conflict for the user to choose. Only [`Self::keep_mine`] writes over it.
    pub fn save_buffer(&mut self, idx: usize) -> Result<bool> {
        let Some(store) = self.store.as_ref() else {
            return Ok(false);
        };
        let Some(buf) = self.buffers.buffers.get_mut(idx) else {
            return Ok(false);
        };
        if buf.conflict_on_disk {
            return Err(doc_storage::StorageError::ChangedOnDisk(
                buf.rel_path.clone(),
            ));
        }
        if !buf.dirty {
            return Ok(false);
        }
        let changed = match store.read_note(&buf.rel_path) {
            Ok((_, disk_hash)) => self.sync_tracker.last_saved(&buf.rel_path) != Some(disk_hash),
            Err(doc_storage::StorageError::NotFound(_))
            | Err(doc_storage::StorageError::InvalidUtf8(_)) => true,
            // Unknown: the write below reports the same problem, if it is one.
            Err(_) => false,
        };
        if changed {
            buf.conflict_on_disk = true;
            return Err(doc_storage::StorageError::ChangedOnDisk(
                buf.rel_path.clone(),
            ));
        }
        self.write_buffer(idx).map(|()| true)
    }

    /// "Keep mine": write buffer `idx` to disk whatever the disk holds now, ending its
    /// conflict. A note deleted on disk is created again. The one save that overwrites.
    pub fn keep_mine(&mut self, idx: usize) -> Result<()> {
        if idx >= self.buffers.buffers.len() {
            return Ok(());
        }
        self.write_buffer(idx)
    }

    fn write_buffer(&mut self, idx: usize) -> Result<()> {
        let Some(store) = self.store.as_ref() else {
            return Ok(());
        };
        let buf = &mut self.buffers.buffers[idx];
        let hash = store.write_note(&buf.rel_path, &buf.content)?;
        self.sync_tracker.record_saved(buf.rel_path.clone(), hash);
        buf.dirty = false;
        buf.last_edit_at = None;
        buf.conflict_on_disk = false;
        let slash = buf.id.clone();
        let rel = buf.rel_path.clone();
        // Kept over a deletion: the note is back in the vault. (The index, not the file
        // list: a symlinked note is indexed but never in the list.)
        if !self.index.contains_note(&rel) {
            let content = buf.content.clone();
            self.index.upsert_note(rel, &content);
            let _ = self.refresh_file_list();
        }
        self.events.emit(PluginEvent::NoteSaved { rel_path: slash });
        Ok(())
    }

    /// Save every dirty, non-conflicted buffer. Returns the buffers that failed to save.
    pub fn flush_all_dirty(&mut self) -> Vec<(PathBuf, String)> {
        let dirty_indices: Vec<usize> = self
            .buffers
            .buffers
            .iter()
            .enumerate()
            .filter_map(|(i, b)| (b.dirty && !b.conflict_on_disk).then_some(i))
            .collect();
        let mut failed = Vec::new();
        for idx in dirty_indices {
            if let Err(e) = self.save_buffer(idx) {
                failed.push((self.buffers.buffers[idx].rel_path.clone(), e.to_string()));
            }
        }
        failed
    }

    /// Paths of open buffers whose edits are not on disk (dirty, or in conflict with disk).
    pub fn unsaved_paths(&self) -> Vec<PathBuf> {
        self.buffers
            .buffers
            .iter()
            .filter(|b| b.dirty || b.conflict_on_disk)
            .map(|b| b.rel_path.clone())
            .collect()
    }

    /// Write every buffer whose edits aren't on disk (in conflict with the disk, or whose
    /// save failed) to a new note beside it, `Name (unsaved <stamp>).md`, for quitting anyway:
    /// never over a file (a taken name gets a number). The buffers are left as they are.
    /// Returns the copies made (note, copy) and the notes that couldn't be copied.
    pub fn save_unsaved_as_copies(
        &mut self,
        stamp: &str,
    ) -> (Vec<(PathBuf, PathBuf)>, Vec<(PathBuf, String)>) {
        let unsaved: Vec<(PathBuf, String)> = self
            .buffers
            .buffers
            .iter()
            .filter(|b| b.dirty || b.conflict_on_disk)
            .filter(|b| {
                self.unsaved_copies.get(&b.rel_path) != Some(&doc_storage::content_hash(&b.content))
            })
            .map(|b| (b.rel_path.clone(), b.content.clone()))
            .collect();
        let (mut copies, mut failed) = (Vec::new(), Vec::new());
        for (rel, content) in unsaved {
            match self.create_unsaved_copy(&rel, &content, stamp) {
                Ok(copy) => {
                    self.unsaved_copies
                        .insert(rel.clone(), doc_storage::content_hash(&content));
                    copies.push((rel, copy));
                }
                Err(e) => failed.push((rel, e.to_string())),
            }
        }
        (copies, failed)
    }

    fn create_unsaved_copy(&mut self, rel: &Path, content: &str, stamp: &str) -> Result<PathBuf> {
        let stem = rel
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Note".to_owned());
        let ext = rel
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_else(|| "md".to_owned());
        let dir = rel.parent().unwrap_or(Path::new(""));
        let mut last = None;
        for n in 1..=50 {
            let suffix = if n == 1 {
                String::new()
            } else {
                format!(" {n}")
            };
            let name = dir.join(format!("{stem} (unsaved {stamp}{suffix}).{ext}"));
            match self.create_note(&name, content) {
                Err(e @ doc_storage::StorageError::AlreadyExists(_)) => last = Some(e),
                other => return other,
            }
        }
        Err(last.unwrap_or_else(|| doc_storage::StorageError::AlreadyExists(rel.to_path_buf())))
    }

    /// Save buffers whose autosave debounce elapsed. Failed saves are reported and retried only
    /// after another debounce window, instead of on every poll.
    pub fn flush_due_autosaves(&mut self, now: Instant) -> AutosaveOutcome {
        let due = self.buffers.due_autosave_indices(now);
        let mut outcome = AutosaveOutcome::default();
        for idx in due {
            match self.save_buffer(idx) {
                Ok(true) => outcome.saved.push(idx),
                Ok(false) => {}
                Err(e) => {
                    let buf = &mut self.buffers.buffers[idx];
                    buf.last_edit_at = Some(now);
                    outcome.failed.push((buf.rel_path.clone(), e.to_string()));
                }
            }
        }
        outcome
    }

    /// Replace a note's text. An open buffer takes it as an edit (autosaved like typing);
    /// otherwise it is written to disk, and the watcher reports it in
    /// [`DiskSyncOutcome::changed_paths`] like any other change to a note with no buffer.
    pub fn write_note_text(&mut self, rel_path: &Path, content: &str) -> Result<()> {
        let rel_path = &self.canonical_note_path(rel_path);
        if let Some(idx) = self.buffers.position_by_path(rel_path) {
            self.replace_buffer_content(idx, content.to_owned());
            return Ok(());
        }
        // Only notes the vault knows: never create a file, or write over a non-note.
        if !self.index.contains_note(rel_path) {
            return Err(doc_storage::StorageError::NotFound(rel_path.to_path_buf()));
        }
        let Some(store) = self.store.clone() else {
            return Err(doc_storage::StorageError::NotFound(rel_path.to_path_buf()));
        };
        store.write_note(rel_path, content)?;
        self.index.upsert_note(rel_path.to_path_buf(), content);
        self.events.emit(PluginEvent::NoteSaved {
            rel_path: normalize_slash_path(rel_path),
        });
        Ok(())
    }

    pub fn create_note(&mut self, rel_path: &Path, initial_content: &str) -> Result<PathBuf> {
        let Some(store) = self.store.as_ref() else {
            return Err(doc_storage::StorageError::NotFound(rel_path.to_path_buf()));
        };
        let created = store.create_note(rel_path, initial_content)?;
        let hash = doc_storage::content_hash(initial_content);
        self.sync_tracker.record_saved(created.clone(), hash);
        self.index.upsert_note(created.clone(), initial_content);
        self.refresh_file_list()?;
        Ok(created)
    }

    pub fn create_folder(&mut self, rel_path: &Path) -> Result<PathBuf> {
        let Some(store) = self.store.as_ref() else {
            return Err(doc_storage::StorageError::NotFound(rel_path.to_path_buf()));
        };
        let created = store.create_folder(rel_path)?;
        self.refresh_file_list()?;
        Ok(created)
    }

    pub fn rename_entry(&mut self, old_rel: &Path, new_rel: &Path) -> Result<PathBuf> {
        let Some(store) = self.store.as_ref() else {
            return Err(doc_storage::StorageError::NotFound(old_rel.to_path_buf()));
        };
        let renamed = store.rename_entry(old_rel, new_rel)?;
        let old_clean = doc_storage::vault::normalize_safe_rel_path(old_rel)?;

        // Works for both notes and folders: every note at or below `old_clean` moves.
        let mut moved = self.index.rename_prefix(&old_clean, &renamed);
        for buf in &mut self.buffers.buffers {
            let new_path = if buf.rel_path == old_clean {
                renamed.clone()
            } else if let Ok(rest) = buf.rel_path.strip_prefix(&old_clean) {
                renamed.join(rest)
            } else {
                continue;
            };
            moved.push((buf.rel_path.clone(), new_path.clone()));
            buf.id = normalize_slash_path(&new_path);
            buf.title = note_title(&new_path);
            buf.rel_path = new_path;
        }
        for (old, new) in moved {
            self.sync_tracker.rename(&old, new);
        }
        self.refresh_file_list()?;
        Ok(renamed)
    }

    pub fn trash_entry(&mut self, rel_path: &Path) -> Result<()> {
        let Some(store) = self.store.as_ref() else {
            return Err(doc_storage::StorageError::NotFound(rel_path.to_path_buf()));
        };
        store.trash_entry(rel_path)?;
        let clean = doc_storage::vault::normalize_safe_rel_path(rel_path)?;

        // Works for both notes and folders: drop every note at or below `clean`.
        for removed in self.index.remove_prefix(&clean) {
            self.sync_tracker.forget(&removed);
        }
        self.sync_tracker.forget(&clean);

        let prefix = normalize_slash_path(&clean);
        let active_id = self.buffers.active().map(|b| b.id.clone());
        self.buffers.buffers.retain(|b| {
            let gone = b.rel_path.starts_with(&clean);
            if gone {
                self.sync_tracker.forget(&b.rel_path);
            }
            !gone
        });
        if let Some(aid) = active_id {
            self.buffers.active_index = self
                .buffers
                .position_by_id(&aid)
                .or_else(|| (self.buffers.tab_count() > 0).then_some(0));
        }
        self.refresh_file_list()?;
        self.events
            .emit(PluginEvent::NoteDeleted { rel_path: prefix });
        Ok(())
    }

    pub fn drain_disk_events_with<B>(&mut self, block_renderer: B) -> DiskSyncOutcome
    where
        B: FnMut(&FencedCodeBlock) -> Option<BlockReplacement>,
    {
        let events = match &self.watcher {
            Some(w) => w.drain_events(),
            None => return DiskSyncOutcome::default(),
        };
        self.apply_disk_events_with(events, block_renderer)
    }

    /// Apply already-debounced filesystem events (split out from the watcher for testability).
    pub fn apply_disk_events_with<B>(
        &mut self,
        mut events: Vec<DiskEvent>,
        mut block_renderer: B,
    ) -> DiskSyncOutcome
    where
        B: FnMut(&FencedCodeBlock) -> Option<BlockReplacement>,
    {
        let mut outcome = DiskSyncOutcome::default();
        if events.is_empty() {
            return outcome;
        }
        let Some(store) = self.store.clone() else {
            return outcome;
        };
        if events.contains(&DiskEvent::Rescan) {
            events.retain(|e| *e != DiskEvent::Rescan);
            events.extend(self.notes_changed_behind_the_watcher(store.as_ref()));
        }

        for ev in events {
            let is_created = matches!(ev, DiskEvent::Created(_));
            match ev {
                DiskEvent::TreeChanged | DiskEvent::Rescan => {
                    outcome.tree_changed = true;
                }
                DiskEvent::Removed(rel) => {
                    // The note itself, or every indexed note below a removed folder.
                    outcome
                        .removed_hashes
                        .extend(self.index.note_hashes_under(&rel));
                    for gone in self.index.remove_prefix(&rel) {
                        self.forget_sync_hash_unless_open(&gone);
                    }
                    self.forget_sync_hash_unless_open(&rel);
                    self.disk_stats.retain(|p, _| !p.starts_with(&rel));
                    outcome.removed_paths.push(rel.clone());
                    outcome.tree_changed = true;
                    self.events.emit(PluginEvent::NoteDeleted {
                        rel_path: normalize_slash_path(&rel),
                    });
                }
                // Atomic saves (write temp + rename), `git checkout`, and sync clients replace a
                // file instead of modifying it in place, so they surface as `Created`. Both kinds
                // must go through the same open-buffer conflict logic; recording the disk hash as
                // our own save here would make the follow-up `Modified` look like a self-write and
                // silently drop the external change.
                DiskEvent::Created(rel) | DiskEvent::Modified(rel)
                    if !doc_storage::is_markdown_path(&rel) =>
                {
                    outcome.attachments_changed.push(rel);
                }
                DiskEvent::Created(rel) | DiskEvent::Modified(rel) => {
                    // Atomic saves replace existing notes; only a previously unknown note
                    // changes the file tree. A rename's new name arrives as `Modified`
                    // (`rename(2)` is a name change to the watcher), so both kinds count.
                    let is_new = !self.index.contains_note(&rel);
                    if is_created && is_new {
                        outcome.tree_changed = true;
                    }
                    let Ok((disk_content, disk_hash)) = store.read_note(&rel) else {
                        continue;
                    };
                    if is_new {
                        outcome.tree_changed = true;
                        outcome.created_paths.push((rel.clone(), disk_hash));
                    }
                    if let Some(idx) = self.buffers.position_by_path(&rel) {
                        let has_unsaved = self.buffers.buffers[idx].dirty;
                        match self
                            .sync_tracker
                            .classify_disk_change(&rel, disk_hash, has_unsaved)
                        {
                            DiskChangeAction::IgnoreSelfWrite => {}
                            DiskChangeAction::AutoReload => {
                                self.sync_tracker.record_saved(rel.clone(), disk_hash);
                                self.index.upsert_note(rel.clone(), &disk_content);
                                let prepared = self.prepare_markdown_with(
                                    &rel,
                                    &disk_content,
                                    &mut block_renderer,
                                );
                                let buf = &mut self.buffers.buffers[idx];
                                buf.cursor_byte =
                                    snap_char_boundary(&disk_content, buf.cursor_byte);
                                buf.selection_anchor =
                                    snap_char_boundary(&disk_content, buf.selection_anchor);
                                buf.content = disk_content;
                                buf.prepared = prepared;
                                buf.dirty = false;
                                buf.last_edit_at = None;
                                buf.conflict_on_disk = false;
                                outcome.reloaded_paths.push(rel.clone());
                                outcome.status_message = Some(format!(
                                    "Reloaded {} from disk",
                                    normalize_slash_path(&rel)
                                ));
                            }
                            DiskChangeAction::ShowConflict => {
                                self.buffers.buffers[idx].conflict_on_disk = true;
                                outcome.conflict_paths.push(rel.clone());
                                outcome.status_message = Some(format!(
                                    "External change detected on {}",
                                    normalize_slash_path(&rel)
                                ));
                            }
                        }
                    } else {
                        self.index.upsert_note(rel.clone(), &disk_content);
                        outcome.changed_paths.push(rel);
                    }
                }
            }
        }

        if outcome.tree_changed && self.refresh_file_list().is_ok() {
            self.reconcile_index(store.as_ref(), &mut outcome);
        }
        if outcome.tree_changed
            || !outcome.attachments_changed.is_empty()
            || !outcome.removed_paths.is_empty()
        {
            self.data_generation += 1;
        }
        outcome
    }

    /// Forget what `rel` last held on disk, unless a buffer has it open: its next save
    /// compares with that (a note that came back unchanged is not a conflict).
    fn forget_sync_hash_unless_open(&mut self, rel: &Path) {
        if self.buffers.position_by_path(rel).is_none() {
            self.sync_tracker.forget(rel);
        }
    }

    /// Whether a note's stats are what was last taken into account. Unknown stats (a store
    /// that doesn't give a modification time) never count as unchanged.
    fn stats_unchanged(&self, rel: &Path, now: Option<&doc_storage::FileInfo>) -> bool {
        now.is_some_and(|now| now.modified.is_some() && self.disk_stats.get(rel) == Some(now))
    }

    /// The watcher lost events: what it would have reported, found by comparing the notes
    /// on disk with the index (and open notes with what their buffer last saw). Only notes
    /// whose size or modification time changed since last looked at are read. Notes that came
    /// or went are found by the tree change this also reports.
    fn notes_changed_behind_the_watcher(&mut self, store: &dyn VaultStore) -> Vec<DiskEvent> {
        let _ = self.refresh_file_list();
        let mut candidates: Vec<PathBuf> = self.vault_files.clone();
        // Open notes the file list doesn't have (symlinked ones) are checked too.
        for buf in &self.buffers.buffers {
            if !candidates.contains(&buf.rel_path) {
                candidates.push(buf.rel_path.clone());
            }
        }
        let mut events = Vec::new();
        let mut stats = std::collections::HashMap::with_capacity(candidates.len());
        for rel in candidates {
            let open = self.buffers.position_by_path(&rel).is_some();
            let indexed = self.index.note_hash(&rel);
            if indexed.is_none() && !open {
                // New to the index: the tree change's reconcile reads it.
                if let Some(known) = self.disk_stats.get(&rel) {
                    stats.insert(rel, *known);
                }
                continue;
            }
            let info = store.file_info(&rel);
            let unchanged = self.stats_unchanged(&rel, info.as_ref());
            if let Some(info) = info {
                stats.insert(rel.clone(), info);
            }
            if unchanged {
                continue;
            }
            let Ok((_, hash)) = store.read_note(&rel) else {
                continue;
            };
            if (indexed.is_some() && indexed != Some(hash))
                || (open && self.sync_tracker.last_saved(&rel) != Some(hash))
            {
                events.push(DiskEvent::Modified(rel.clone()));
            }
        }
        // Notes gone from disk leave the table too.
        self.disk_stats = stats;
        events.push(DiskEvent::TreeChanged);
        events
    }

    /// After the tree changed, bring the index in line with the notes on disk: a folder
    /// moved, renamed or removed outside the app reports only the folder, never the notes in
    /// it. Notes no longer on disk leave the index (reported as removed); notes that appeared
    /// are indexed (reported as created). A note the file list doesn't have but that is still
    /// there (a symlinked note, or one in a symlinked folder, opened from the tree) stays.
    fn reconcile_index(&mut self, store: &dyn VaultStore, outcome: &mut DiskSyncOutcome) {
        let on_disk: std::collections::HashSet<&PathBuf> = self.vault_files.iter().collect();
        let indexed = self.index.all_notes();
        let still_there = |p: &Path| match store.file_info(p) {
            Some(_) => true,
            None => store.read_note(p).is_ok(),
        };
        let gone: std::collections::HashSet<PathBuf> = indexed
            .iter()
            .filter(|p| !on_disk.contains(p) && !still_there(p))
            .cloned()
            .collect();
        for p in &gone {
            outcome.removed_hashes.extend(self.index.note_hash(p));
        }
        let ghosts = self.index.remove_where(|p| gone.contains(p));
        for gone in ghosts {
            self.forget_sync_hash_unless_open(&gone);
            self.disk_stats.remove(&gone);
            self.events.emit(PluginEvent::NoteDeleted {
                rel_path: normalize_slash_path(&gone),
            });
            outcome.removed_paths.push(gone);
        }
        let indexed: std::collections::HashSet<PathBuf> = indexed.into_iter().collect();
        let new: Vec<PathBuf> = self
            .vault_files
            .iter()
            .filter(|p| !indexed.contains(*p))
            .cloned()
            .collect();
        for rel in new {
            // One that couldn't be read (too big, not UTF-8) isn't read again until it changes.
            let info = store.file_info(&rel);
            if self.stats_unchanged(&rel, info.as_ref()) {
                continue;
            }
            let read = store.read_note(&rel);
            if let Some(info) = info {
                self.disk_stats.insert(rel.clone(), info);
            }
            let Ok((content, hash)) = read else {
                continue;
            };
            self.index.upsert_note(rel.clone(), &content);
            if !outcome.created_paths.iter().any(|(p, _)| *p == rel) {
                outcome.created_paths.push((rel.clone(), hash));
            }
            if self.buffers.position_by_path(&rel).is_none()
                && !outcome.changed_paths.contains(&rel)
            {
                outcome.changed_paths.push(rel);
            }
        }
    }

    pub fn active_note_snapshot(&self) -> Option<NoteSnapshot> {
        let buf = self.buffers.active()?;
        Some(NoteSnapshot {
            rel_path: buf.id.clone(),
            title: buf.title.clone(),
            content: buf.content.clone(),
            cursor_byte: buf.cursor_byte,
            dirty: buf.dirty,
            backlink_count: self.index.backlink_count(&buf.rel_path),
            outgoing_link_count: self.index.outgoing_for(&buf.rel_path).len(),
            tags: self.index.tags_for(&buf.rel_path),
            frontmatter: self.index.frontmatter_for(&buf.rel_path),
        })
    }

    pub fn quick_switch(&self, query: &str) -> Vec<QuickSwitchItem> {
        fuzzy_match_notes(&self.vault_files, query)
    }

    pub fn search_fulltext(
        &self,
        query: &str,
        case_sensitive: bool,
        max_matches: usize,
    ) -> Vec<FileSearchResult> {
        let Some(store) = self.store.as_ref() else {
            return Vec::new();
        };
        // What the user sees: unsaved edits count, not the copy on disk.
        let overrides: std::collections::HashMap<PathBuf, String> = self
            .buffers
            .buffers
            .iter()
            .filter(|b| b.dirty || b.conflict_on_disk)
            .map(|b| (b.rel_path.clone(), b.content.clone()))
            .collect();
        crate::search::search_vault_fulltext_with(
            store.as_ref(),
            &self.vault_files,
            query,
            case_sensitive,
            max_matches,
            &overrides,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::MemoryStore;

    #[test]
    fn autosave_never_overwrites_an_edit_made_on_disk_meanwhile() {
        let store = Arc::new(MemoryStore::with_notes("V", [("A.md", "v1")]).unwrap());
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store.clone(), None).unwrap();
        let idx = kernel.open_note(Path::new("A.md")).unwrap();
        kernel.update_active_content_with("mine".into(), 0, 0, |_| None);
        // Another program saves before the watcher has reported it.
        store.write_note(Path::new("A.md"), "theirs").unwrap();

        let outcome = kernel.flush_due_autosaves(Instant::now() + Duration::from_secs(5));
        assert!(outcome.saved.is_empty());
        assert_eq!(outcome.failed.len(), 1);
        assert_eq!(store.read_note(Path::new("A.md")).unwrap().0, "theirs");
        let buf = &kernel.buffers.buffers[idx];
        assert!(buf.conflict_on_disk && buf.dirty);
        assert_eq!(kernel.unsaved_paths(), vec![PathBuf::from("A.md")]);
        // An ordinary save still refuses; only "keep mine" writes.
        assert!(kernel.save_buffer(idx).is_err());
        assert_eq!(store.read_note(Path::new("A.md")).unwrap().0, "theirs");
        kernel.keep_mine(idx).unwrap();
        assert_eq!(store.read_note(Path::new("A.md")).unwrap().0, "mine");
    }

    #[test]
    fn a_note_deleted_on_disk_is_not_silently_recreated_by_autosave() {
        let store = Arc::new(MemoryStore::with_notes("V", [("A.md", "v1")]).unwrap());
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store.clone(), None).unwrap();
        let idx = kernel.open_note(Path::new("A.md")).unwrap();
        kernel.update_active_content_with("mine".into(), 0, 0, |_| None);
        store.trash_entry(Path::new("A.md")).unwrap();
        kernel.apply_disk_events_with(vec![DiskEvent::Removed("A.md".into())], |_| None);

        let outcome = kernel.flush_due_autosaves(Instant::now() + Duration::from_secs(5));
        assert!(outcome.saved.is_empty());
        assert!(
            store.read_note(Path::new("A.md")).is_err(),
            "not re-created"
        );
        assert!(kernel.buffers.buffers[idx].conflict_on_disk);

        // Keeping the edits brings the note back, in the file list and the index too.
        assert!(
            kernel.save_buffer(idx).is_err(),
            "only keep mine re-creates it"
        );
        kernel.keep_mine(idx).unwrap();
        assert_eq!(store.read_note(Path::new("A.md")).unwrap().0, "mine");
        assert!(kernel.vault_files.contains(&PathBuf::from("A.md")));
        assert!(kernel.index.contains_note(Path::new("A.md")));
    }

    #[test]
    fn unsaved_edits_are_copied_beside_their_note_never_over_a_file() {
        let store = Arc::new(
            MemoryStore::with_notes(
                "V",
                [
                    ("Dir/A.md", "theirs"),
                    ("Dir/A (unsaved 2026-12-26 1530).md", "taken"),
                ],
            )
            .unwrap(),
        );
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store.clone(), None).unwrap();
        let idx = kernel.open_note(Path::new("Dir/A.md")).unwrap();
        kernel.update_active_content_with("mine".into(), 0, 0, |_| None);
        kernel.buffers.buffers[idx].conflict_on_disk = true;

        let (copies, failed) = kernel.save_unsaved_as_copies("2026-12-26 1530");
        assert!(failed.is_empty(), "{failed:?}");
        let copy = PathBuf::from("Dir/A (unsaved 2026-12-26 1530 2).md");
        assert_eq!(copies, vec![(PathBuf::from("Dir/A.md"), copy.clone())]);
        assert_eq!(store.read_note(&copy).unwrap().0, "mine");
        assert_eq!(store.read_note(Path::new("Dir/A.md")).unwrap().0, "theirs");
        assert_eq!(
            store
                .read_note(Path::new("Dir/A (unsaved 2026-12-26 1530).md"))
                .unwrap()
                .0,
            "taken"
        );
        // Asked again (both quit hooks do): the same edits aren't copied twice.
        assert_eq!(
            kernel.save_unsaved_as_copies("2026-12-26 1530"),
            (vec![], vec![])
        );
    }

    #[cfg(unix)]
    #[test]
    fn notes_in_a_symlinked_folder_keep_saving_after_tree_changes() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::create_dir(dir.path().join("Real")).unwrap();
        std::fs::write(dir.path().join("Real/A.md"), "v1").unwrap();
        std::os::unix::fs::symlink(dir.path().join("Real"), dir.path().join("Linked")).unwrap();
        let mut kernel = WorkspaceKernel::default();
        kernel.open_local_vault(dir.path(), None).unwrap();
        let linked = Path::new("Linked/A.md");
        // Opened from the file tree, which follows links; the file list doesn't.
        let idx = kernel.open_note(linked).unwrap();
        assert!(!kernel.vault_files.contains(&linked.to_path_buf()));

        // Any change to the tree (another note made outside the app)...
        std::fs::write(dir.path().join("B.md"), "b").unwrap();
        let outcome = kernel.apply_disk_events_with(vec![DiskEvent::TreeChanged], |_| None);
        // ...leaves the open note alone.
        assert!(!outcome.removed_paths.contains(&linked.to_path_buf()));
        assert!(kernel.index.contains_note(linked));
        kernel.update_active_content_with("v2".into(), 0, 0, |_| None);
        let outcome = kernel.flush_due_autosaves(Instant::now() + Duration::from_secs(5));
        assert_eq!(outcome.saved, vec![idx], "{:?}", outcome.failed);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Real/A.md")).unwrap(),
            "v2"
        );
        assert!(!kernel.buffers.buffers[idx].conflict_on_disk);

        // Even a rescan after lost events keeps it.
        kernel.apply_disk_events_with(vec![DiskEvent::Rescan], |_| None);
        assert!(kernel.index.contains_note(linked));
        kernel.update_active_content_with("v3".into(), 0, 0, |_| None);
        let outcome = kernel.flush_due_autosaves(Instant::now() + Duration::from_secs(5));
        assert_eq!(outcome.saved, vec![idx], "{:?}", outcome.failed);

        // Really gone: then it leaves the index, but its buffer still knows what it saved.
        std::fs::remove_dir_all(dir.path().join("Real")).unwrap();
        std::fs::remove_file(dir.path().join("Linked")).unwrap();
        let outcome = kernel.apply_disk_events_with(vec![DiskEvent::TreeChanged], |_| None);
        assert!(outcome.removed_paths.contains(&linked.to_path_buf()));
        assert!(kernel.sync_tracker.last_saved(linked).is_some());
    }

    /// A store that counts the notes read, over a folder on disk (whose stats it gives).
    struct CountingStore {
        inner: doc_storage::LocalFsStore,
        reads: std::sync::Mutex<Vec<PathBuf>>,
    }

    impl VaultStore for CountingStore {
        fn root_name(&self) -> String {
            self.inner.root_name()
        }
        fn root_path(&self) -> Option<&Path> {
            None
        }
        fn resolve_safe(&self, p: &Path) -> Result<PathBuf> {
            VaultStore::resolve_safe(&self.inner, p)
        }
        fn relativize(&self, p: &Path) -> Option<PathBuf> {
            VaultStore::relativize(&self.inner, p)
        }
        fn scan_tree(&self) -> Result<Vec<doc_storage::VaultNode>> {
            VaultStore::scan_tree(&self.inner)
        }
        fn list_markdown_files(&self) -> Result<Vec<PathBuf>> {
            VaultStore::list_markdown_files(&self.inner)
        }
        fn read_note(&self, p: &Path) -> Result<(String, [u8; 32])> {
            self.reads.lock().unwrap().push(p.to_path_buf());
            VaultStore::read_note(&self.inner, p)
        }
        fn write_note(&self, p: &Path, c: &str) -> Result<[u8; 32]> {
            VaultStore::write_note(&self.inner, p, c)
        }
        fn create_note(&self, p: &Path, c: &str) -> Result<PathBuf> {
            VaultStore::create_note(&self.inner, p, c)
        }
        fn create_folder(&self, p: &Path) -> Result<PathBuf> {
            VaultStore::create_folder(&self.inner, p)
        }
        fn rename_entry(&self, a: &Path, b: &Path) -> Result<PathBuf> {
            VaultStore::rename_entry(&self.inner, a, b)
        }
        fn trash_entry(&self, p: &Path) -> Result<()> {
            VaultStore::trash_entry(&self.inner, p)
        }
        fn file_info(&self, p: &Path) -> Option<doc_storage::FileInfo> {
            VaultStore::file_info(&self.inner, p)
        }
    }

    #[test]
    fn a_rescan_reads_only_notes_whose_stats_changed() {
        let dir = tempfile::TempDir::new().unwrap();
        for (name, text) in [("A.md", "a"), ("B.md", "b"), ("C.md", "c")] {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        // Not UTF-8: never indexed.
        std::fs::write(dir.path().join("Bad.md"), [0xff, 0xfe]).unwrap();
        let store = Arc::new(CountingStore {
            inner: doc_storage::LocalFsStore::open(dir.path()).unwrap(),
            reads: Default::default(),
        });
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store.clone(), None).unwrap();
        let reads = |store: &CountingStore| std::mem::take(&mut *store.reads.lock().unwrap());
        reads(&store);

        // Tree changes don't read the unreadable note again and again.
        kernel.apply_disk_events_with(vec![DiskEvent::TreeChanged], |_| None);
        kernel.apply_disk_events_with(vec![DiskEvent::TreeChanged], |_| None);
        assert_eq!(reads(&store), Vec::<PathBuf>::new());

        // A change the watcher missed: only that note is read.
        std::fs::write(dir.path().join("B.md"), "b changed").unwrap();
        let outcome = kernel.apply_disk_events_with(vec![DiskEvent::Rescan], |_| None);
        assert_eq!(outcome.changed_paths, vec![PathBuf::from("B.md")]);
        let read = reads(&store);
        assert!(read.iter().all(|p| p == Path::new("B.md")), "{read:?}");
        assert_eq!(
            kernel.index.note_hash(Path::new("B.md")),
            Some(doc_storage::content_hash("b changed"))
        );

        // Fixed, it is indexed at the next tree change.
        std::fs::write(dir.path().join("Bad.md"), "now text").unwrap();
        kernel.apply_disk_events_with(vec![DiskEvent::TreeChanged], |_| None);
        assert!(kernel.index.contains_note(Path::new("Bad.md")));
    }

    #[test]
    fn another_file_in_another_case_is_never_taken_for_the_indexed_note() {
        let store = Arc::new(MemoryStore::with_notes("V", [("A.md", "upper")]).unwrap());
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store.clone(), None).unwrap();
        // `a.md` made on disk (a case-sensitive one), not indexed yet.
        store.write_note(Path::new("a.md"), "lower").unwrap();
        assert_eq!(
            kernel.canonical_note_path(Path::new("a.md")),
            PathBuf::from("a.md")
        );
        assert!(kernel.write_note_text(Path::new("a.md"), "x").is_err());
        assert_eq!(store.read_note(Path::new("A.md")).unwrap().0, "upper");
        // With no such file, another case still names the indexed note.
        assert_eq!(
            kernel.canonical_note_path(Path::new("a.MD")),
            PathBuf::from("A.md")
        );
    }

    #[test]
    fn a_folder_moved_on_disk_leaves_no_ghost_notes_in_the_index() {
        let store = Arc::new(
            MemoryStore::with_notes(
                "V",
                [
                    ("Folder/A.md", "# A"),
                    ("Folder/B.md", "# B"),
                    ("C.md", "[[A]]"),
                ],
            )
            .unwrap(),
        );
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store.clone(), None).unwrap();
        store
            .rename_entry(Path::new("Folder"), Path::new("Moved"))
            .unwrap();
        // A folder moved away reports only a tree change, never its notes.
        let outcome = kernel.apply_disk_events_with(vec![DiskEvent::TreeChanged], |_| None);
        assert!(!kernel.index.contains_note(Path::new("Folder/A.md")));
        assert!(!kernel.index.contains_note(Path::new("Folder/B.md")));
        assert!(kernel.index.contains_note(Path::new("Moved/A.md")));
        assert_eq!(
            kernel.index.resolve_wikilink("A"),
            Some(PathBuf::from("Moved/A.md"))
        );
        let mut removed = outcome.removed_paths.clone();
        removed.sort();
        assert_eq!(
            removed,
            vec![PathBuf::from("Folder/A.md"), PathBuf::from("Folder/B.md")]
        );
        assert_eq!(outcome.created_paths.len(), 2);

        // A folder removal reported by name drops every note below it.
        store.trash_entry(Path::new("Moved")).unwrap();
        kernel.apply_disk_events_with(vec![DiskEvent::Removed("Moved".into())], |_| None);
        assert!(!kernel.index.contains_note(Path::new("Moved/A.md")));
        assert!(!kernel.index.contains_note(Path::new("Moved/B.md")));
    }

    #[test]
    fn lost_watcher_events_are_recovered_by_a_rescan() {
        let store = Arc::new(
            MemoryStore::with_notes(
                "V",
                [("Dirty.md", "d1"), ("Clean.md", "c1"), ("Closed.md", "x1")],
            )
            .unwrap(),
        );
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store.clone(), None).unwrap();
        let dirty = kernel.open_note(Path::new("Dirty.md")).unwrap();
        kernel.update_active_content_with("mine".into(), 0, 0, |_| None);
        let clean = kernel.open_note(Path::new("Clean.md")).unwrap();
        // A `git checkout` the system could not report note by note.
        store.write_note(Path::new("Dirty.md"), "d2").unwrap();
        store.write_note(Path::new("Clean.md"), "c2").unwrap();
        store
            .write_note(Path::new("Closed.md"), "x2 [[Clean]]")
            .unwrap();
        store.write_note(Path::new("New.md"), "n").unwrap();

        let outcome = kernel.apply_disk_events_with(vec![DiskEvent::Rescan], |_| None);
        assert!(outcome.tree_changed);
        assert!(kernel.buffers.buffers[dirty].conflict_on_disk);
        assert_eq!(kernel.buffers.buffers[dirty].content, "mine");
        assert_eq!(kernel.buffers.buffers[clean].content, "c2");
        assert_eq!(kernel.index.backlink_count(Path::new("Clean.md")), 1);
        assert!(kernel.index.contains_note(Path::new("New.md")));
        assert!(outcome.changed_paths.contains(&PathBuf::from("Closed.md")));
    }

    #[test]
    fn full_text_search_sees_unsaved_edits() {
        let store = Arc::new(MemoryStore::with_notes("V", [("A.md", "old words")]).unwrap());
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store, None).unwrap();
        kernel.open_note(Path::new("A.md")).unwrap();
        kernel.update_active_content_with("fresh words".into(), 0, 0, |_| None);
        assert_eq!(kernel.search_fulltext("fresh", false, 10).len(), 1);
        assert!(kernel.search_fulltext("old", false, 10).is_empty());
    }

    #[test]
    fn the_same_note_never_gets_two_buffers() {
        let store = Arc::new(MemoryStore::with_notes("V", [("Dir/A.md", "# A")]).unwrap());
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store.clone(), None).unwrap();
        let a = kernel.open_note(Path::new("Dir/A.md")).unwrap();
        assert_eq!(kernel.open_note(Path::new("./Dir/A.md")).unwrap(), a);
        assert_eq!(kernel.open_note(Path::new("Dir/./A.md")).unwrap(), a);
        assert_eq!(
            kernel
                .open_note_for_window_with(Path::new("./Dir/A.md"), |_| None)
                .unwrap(),
            a
        );
        // Another case names the same note on macOS and Windows.
        assert_eq!(kernel.open_note(Path::new("dir/a.md")).unwrap(), a);
        assert_eq!(kernel.buffers.buffers.len(), 1);

        kernel
            .write_note_text(Path::new("./Dir/A.md"), "# A edited")
            .unwrap();
        assert_eq!(kernel.buffers.buffers[a].content, "# A edited");
        assert_eq!(kernel.buffers.buffers.len(), 1);
    }

    #[test]
    fn write_note_text_edits_open_buffers_and_writes_others_to_disk() {
        let store = Arc::new(
            MemoryStore::with_notes("V", [("Open.md", "# Open"), ("Closed.md", "# Closed")])
                .unwrap(),
        );
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store.clone(), None).unwrap();
        kernel.open_note(Path::new("Open.md")).unwrap();

        kernel
            .write_note_text(Path::new("Open.md"), "# Open\n- [x] done")
            .unwrap();
        let buf = kernel.buffers.active().unwrap();
        assert_eq!(buf.content, "# Open\n- [x] done");
        assert!(buf.dirty, "an open note takes the change as an edit");

        kernel
            .write_note_text(Path::new("Closed.md"), "# Closed\n[[Open]]")
            .unwrap();
        assert_eq!(
            store.read_note(Path::new("Closed.md")).unwrap().0,
            "# Closed\n[[Open]]"
        );
        assert_eq!(kernel.buffers.buffers.len(), 1, "no tab is opened");
        assert_eq!(kernel.index.backlinks_for(Path::new("Open.md")).len(), 1);

        // Never a file the vault does not know as a note.
        assert!(kernel.write_note_text(Path::new("New.md"), "x").is_err());
        assert!(store.read_note(Path::new("New.md")).is_err());
    }

    #[test]
    fn note_pictures_resolve_only_to_files_the_vault_shows() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("vault");
        for (rel, bytes) in [
            ("vault/Design/Note.md", "# Note"),
            ("vault/Design/a.png", "png"),
            ("vault/img/b.png", "png"),
            ("vault/.git/c.png", "png"),
            ("secret.png", "png"),
        ] {
            let p = outer.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        }
        let mut kernel = WorkspaceKernel::default();
        kernel.open_local_vault(&root, None).unwrap();
        let root = kernel.vault_root().unwrap().to_path_buf();
        let note = Path::new("Design/Note.md");
        let found = |raw: &str| kernel.resolve_note_asset(note, raw);
        // Beside the note, from the vault's top, and through `..` that stays inside.
        assert_eq!(found("a.png"), Some(root.join("Design/a.png")));
        assert_eq!(found("./a.png"), Some(root.join("Design/a.png")));
        assert_eq!(found("img/b.png"), Some(root.join("img/b.png")));
        assert_eq!(found("../img/b.png"), Some(root.join("img/b.png")));
        // Outside the vault, absolute, UNC, hidden or missing: nothing.
        let secret = outer.path().join("secret.png");
        for raw in [
            "../../secret.png",
            "../../../secret.png",
            secret.to_str().unwrap(),
            "//server/share/x.png",
            "\\\\server\\share\\x.png",
            ".git/c.png",
            "../.git/c.png",
            "missing.png",
            "",
        ] {
            assert_eq!(found(raw), None, "{raw:?}");
        }
        // The preview's check of what it loads.
        let store = kernel.store.as_deref().unwrap();
        assert!(is_visible_vault_file(store, &root.join("img/b.png")));
        assert!(!is_visible_vault_file(
            store,
            &root.join("Design/../../secret.png")
        ));
        assert!(!is_visible_vault_file(store, &secret));
        assert!(!is_visible_vault_file(store, &root.join(".git/c.png")));
        assert!(!is_visible_vault_file(store, Path::new("img/b.png")));
        // Addresses the preview could be handed as paths are never vault files (so never
        // loaded): web, protocol-relative, file and UNC ones.
        for url in [
            "http://127.0.0.1:9/x.png",
            "https://evil.example/x.png?q=secret",
            "//evil.example/x.png",
            "file:///etc/passwd",
            "\\\\server\\share\\x.png",
            "//server/share/x.png",
        ] {
            assert!(!is_visible_vault_file(store, Path::new(url)), "{url}");
        }
        // A symlink out of the vault is not followed.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&secret, root.join("img/link.png")).unwrap();
            assert_eq!(found("img/link.png"), None);
            assert!(!is_visible_vault_file(store, &root.join("img/link.png")));
        }
    }

    #[test]
    fn windows_verbatim_roots_match_preview_urls() {
        let rel = |root, abs| relative_to_root_spelling(root, abs);
        // The canonical root against the preview's URL form of a file in it.
        assert_eq!(
            rel(r"\\?\C:\v", "C:/v/img/b.png").as_deref(),
            Some("img/b.png")
        );
        assert_eq!(
            rel(r"\\?\C:\v\", r"\\?\C:\v\a.png").as_deref(),
            Some("a.png")
        );
        assert_eq!(rel("C:/v", r"C:\v\a.png").as_deref(), Some("a.png"));
        assert_eq!(
            rel(r"\\?\UNC\srv\share\v", "//srv/share/v/a.png").as_deref(),
            Some("a.png")
        );
        // Not inside: a sibling sharing the prefix, the root itself, elsewhere.
        assert_eq!(rel(r"\\?\C:\v", "C:/vault2/a.png"), None);
        assert_eq!(rel(r"\\?\C:\v", "C:/v"), None);
        assert_eq!(rel(r"\\?\C:\v", "C:/v/"), None);
        assert_eq!(rel(r"\\?\C:\v", "D:/v/a.png"), None);
        assert_eq!(rel(r"\\?\C:\v", "//srv/share/v/a.png"), None);
        assert_eq!(plain_windows_spelling(r"\\?\C:\v"), "C:/v");
        assert_eq!(plain_windows_spelling("/home/v"), "/home/v");
    }

    #[test]
    fn preview_image_urls_pass_the_visible_file_check() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("img")).unwrap();
        std::fs::write(dir.path().join("Note.md"), "# Note").unwrap();
        std::fs::write(dir.path().join("img/b.png"), "png").unwrap();
        let mut kernel = WorkspaceKernel::default();
        kernel.open_local_vault(dir.path(), None).unwrap();
        let note = Path::new("Note.md");
        let prepared = doc_markdown::prepare_for_preview(
            "![b](img/b.png) ![[img/b.png]]",
            |_| None,
            |raw| kernel.resolve_note_asset(note, raw),
        );
        // Each URL the preview hands its image callback is one the check accepts.
        let urls: Vec<&str> = prepared
            .rendered_markdown
            .split("](")
            .skip(1)
            .map(|rest| rest.split(')').next().unwrap())
            .collect();
        assert_eq!(urls.len(), 2, "{}", prepared.rendered_markdown);
        let store = kernel.store.as_deref().unwrap();
        for url in urls {
            assert!(is_visible_vault_file(store, Path::new(url)), "{url}");
        }
    }

    #[test]
    fn disk_changes_report_notes_outside_the_buffers() {
        let store = Arc::new(
            MemoryStore::with_notes("V", [("Open.md", "# Open"), ("Closed.md", "# Closed")])
                .unwrap(),
        );
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store.clone(), None).unwrap();
        kernel.open_note(Path::new("Open.md")).unwrap();
        store
            .write_note(Path::new("Closed.md"), "# Closed v2")
            .unwrap();
        store.write_note(Path::new("New.md"), "# New").unwrap();

        let outcome = kernel.apply_disk_events_with(
            vec![
                DiskEvent::Modified(PathBuf::from("Closed.md")),
                DiskEvent::Created(PathBuf::from("New.md")),
            ],
            |_| None,
        );
        assert_eq!(
            outcome.changed_paths,
            vec![PathBuf::from("Closed.md"), PathBuf::from("New.md")]
        );
        assert_eq!(
            outcome.created_paths,
            vec![(PathBuf::from("New.md"), doc_storage::content_hash("# New"))]
        );
    }

    #[test]
    fn a_rename_outside_the_app_reports_the_new_name_as_created() {
        let store = Arc::new(MemoryStore::with_notes("V", [("Plan.md", "# Plan")]).unwrap());
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store.clone(), None).unwrap();
        store
            .write_note(Path::new("Archive/Plan.md"), "# Plan")
            .unwrap();
        store.trash_entry(Path::new("Plan.md")).unwrap();
        // What the watcher sends for `rename(Plan.md, Archive/Plan.md)`.
        let outcome = kernel.apply_disk_events_with(
            vec![
                DiskEvent::Removed(PathBuf::from("Plan.md")),
                DiskEvent::Modified(PathBuf::from("Archive/Plan.md")),
            ],
            |_| None,
        );
        assert_eq!(outcome.removed_paths, vec![PathBuf::from("Plan.md")]);
        assert_eq!(
            outcome.created_paths,
            vec![(
                PathBuf::from("Archive/Plan.md"),
                doc_storage::content_hash("# Plan")
            )]
        );
        assert!(outcome.tree_changed);
    }

    #[test]
    fn folder_rename_and_trash_remap_buffers_and_index() {
        let store = Arc::new(
            MemoryStore::with_notes(
                "V",
                [
                    ("Projects/A.md", "# A\nSee [[B]]"),
                    ("Projects/sub/B.md", "# B #tagged"),
                    ("Index.md", "[[A]] [[B]]"),
                ],
            )
            .unwrap(),
        );
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store.clone(), None).unwrap();
        kernel.open_note(Path::new("Projects/sub/B.md")).unwrap();
        kernel.update_active_content_with("# B edited #tagged".into(), 0, 0, |_| None);

        kernel
            .rename_entry(Path::new("Projects"), Path::new("Archive"))
            .unwrap();

        let buf = kernel.buffers.active().unwrap();
        assert_eq!(buf.rel_path, PathBuf::from("Archive/sub/B.md"));
        assert_eq!(buf.id, "Archive/sub/B.md");
        assert_eq!(
            kernel.index.resolve_wikilink("B"),
            Some(PathBuf::from("Archive/sub/B.md"))
        );
        assert_eq!(
            kernel
                .index
                .backlinks_for(Path::new("Archive/sub/B.md"))
                .len(),
            2
        );
        assert!(
            kernel
                .index
                .backlinks_for(Path::new("Projects/sub/B.md"))
                .is_empty()
        );

        // Autosave writes to the new location and never resurrects the old folder
        kernel.flush_all_dirty();
        assert_eq!(
            store.read_note(Path::new("Archive/sub/B.md")).unwrap().0,
            "# B edited #tagged"
        );
        assert!(store.read_note(Path::new("Projects/sub/B.md")).is_err());

        kernel.trash_entry(Path::new("Archive")).unwrap();
        assert!(kernel.buffers.buffers.is_empty());
        assert_eq!(kernel.index.note_count(), 1);
        assert!(kernel.index.notes_with_tag("tagged").is_empty());
        assert_eq!(kernel.index.resolve_wikilink("A"), None);
    }

    #[test]
    fn replaced_files_reload_clean_buffers_and_conflict_dirty_ones() {
        let store = Arc::new(
            MemoryStore::with_notes("V", [("A.md", "original a"), ("B.md", "original b")]).unwrap(),
        );
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store.clone(), None).unwrap();
        kernel.open_note(Path::new("A.md")).unwrap();
        kernel.open_note(Path::new("B.md")).unwrap();
        // B has unsaved edits
        kernel.update_active_content_with("my edit b".into(), 0, 0, |_| None);

        // External atomic-rename save / git checkout: watcher reports Created then Modified
        store
            .write_note(Path::new("A.md"), "pulled a ünïcode")
            .unwrap();
        store.write_note(Path::new("B.md"), "pulled b").unwrap();
        let outcome = kernel.apply_disk_events_with(
            vec![
                DiskEvent::Created(PathBuf::from("A.md")),
                DiskEvent::Created(PathBuf::from("B.md")),
                DiskEvent::Modified(PathBuf::from("A.md")),
                DiskEvent::Modified(PathBuf::from("B.md")),
            ],
            |_| None,
        );

        let a =
            &kernel.buffers.buffers[kernel.buffers.position_by_path(Path::new("A.md")).unwrap()];
        assert_eq!(a.content, "pulled a ünïcode", "clean buffer must reload");
        assert!(outcome.reloaded_paths.contains(&PathBuf::from("A.md")));

        let b_idx = kernel.buffers.position_by_path(Path::new("B.md")).unwrap();
        let b = &kernel.buffers.buffers[b_idx];
        assert_eq!(b.content, "my edit b");
        assert!(
            b.conflict_on_disk,
            "dirty buffer must be flagged, not overwritten"
        );
        // Autosave must not clobber the external version while in conflict
        assert!(
            kernel
                .flush_due_autosaves(Instant::now() + Duration::from_secs(5))
                .saved
                .is_empty()
        );
        assert_eq!(store.read_note(Path::new("B.md")).unwrap().0, "pulled b");

        // Switching vaults must refuse rather than silently discard the conflicted edit
        let other = Arc::new(MemoryStore::with_notes("Other", [("X.md", "x")]).unwrap());
        assert!(matches!(
            kernel.open_store(other, None),
            Err(doc_storage::StorageError::UnsavedChanges(ref p)) if p == &[PathBuf::from("B.md")]
        ));
        assert_eq!(kernel.vault_name(), "V");
        assert_eq!(kernel.buffers.buffers[b_idx].content, "my edit b");

        // Closing the vault must refuse for the same reason
        assert!(matches!(
            kernel.close_store(),
            Err(doc_storage::StorageError::UnsavedChanges(ref p)) if p == &[PathBuf::from("B.md")]
        ));
        assert!(kernel.store.is_some());
        assert_eq!(kernel.buffers.buffers[b_idx].content, "my edit b");
    }

    #[test]
    fn close_store_saves_edits_and_returns_to_no_vault() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("Note.md"), "original").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();

        let mut kernel = WorkspaceKernel::default();
        kernel.open_local_vault(dir.path(), None).unwrap();
        let root = kernel.vault_root().unwrap().to_path_buf();
        assert!(kernel.is_open_vault(dir.path()));
        assert!(kernel.is_open_vault(&dir.path().join("sub/..")));
        assert!(!kernel.is_open_vault(&dir.path().join("elsewhere")));
        assert_eq!(kernel.config.last_vault.as_deref(), Some(root.as_path()));

        kernel.open_note(Path::new("Note.md")).unwrap();
        kernel.update_active_content_with("edited".into(), 0, 0, |_| None);
        let rev = kernel.vault_files_rev;

        kernel.close_store().unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Note.md")).unwrap(),
            "edited",
            "dirty buffers are saved before the vault closes"
        );
        assert!(kernel.store.is_none());
        assert!(kernel.watcher.is_none());
        assert!(kernel.buffers.buffers.is_empty());
        assert!(kernel.vault_files.is_empty());
        assert_eq!(kernel.index.note_count(), 0);
        assert!(kernel.vault_files_rev > rev);
        assert_eq!(kernel.config.last_vault, None);
        assert_eq!(kernel.config.recent_vaults, vec![root]);
        assert!(!kernel.is_open_vault(dir.path()));

        // Closing with no vault is a no-op
        kernel.close_store().unwrap();
    }
}

/// Whether absolute path `abs` is a file `store` shows (inside the vault, symlinks included,
/// not in a hidden folder): the only local files the preview loads.
///
/// Decided from the path's spelling before anything is looked up, so a path elsewhere
/// (`\\server\share\x.png` on Windows) is never touched.
///
/// On Windows the vault root is spelled `\\?\C:\v` (canonical) while the preview hands back
/// `C:/v/...` (its Markdown URL form), so there the two are also compared with the verbatim
/// prefix and slash direction taken away.
pub fn is_visible_vault_file(store: &dyn VaultStore, abs: &Path) -> bool {
    let Some(root) = store.root_path() else {
        return false;
    };
    if let Ok(rel) = abs.strip_prefix(root) {
        return store.file_info(rel).is_some();
    }
    // Elsewhere `\` is an ordinary file-name character, so the spellings are only
    // loosened on Windows.
    if cfg!(windows)
        && let (Some(root), Some(abs)) = (root.to_str(), abs.to_str())
        && let Some(rel) = relative_to_root_spelling(root, abs)
    {
        return store.file_info(Path::new(&rel)).is_some();
    }
    false
}

/// A Windows path spelled plainly: the verbatim prefix taken away
/// ([`crate::agent_fs::simplify_verbatim`]: `\\?\C:\v` → `C:\v`), then `/` for `\`.
fn plain_windows_spelling(path: &str) -> String {
    crate::agent_fs::simplify_verbatim(Path::new(path))
        .to_string_lossy()
        .replace('\\', "/")
}

/// `abs` relative to `root` (`/`-separated) once both are spelled plainly; `None` when it
/// is not strictly inside. Pure string work: nothing is looked up.
fn relative_to_root_spelling(root: &str, abs: &str) -> Option<String> {
    let root = plain_windows_spelling(root);
    let abs = plain_windows_spelling(abs);
    let root = root.trim_end_matches('/');
    let rest = abs.strip_prefix(root)?.strip_prefix('/')?;
    let rest = rest.trim_start_matches('/');
    (!rest.is_empty()).then(|| rest.to_owned())
}

/// `raw` (a relative path from a note) joined to vault folder `base`, `..` taken away as it
/// goes; `None` when it is absolute (`/x`, `C:\x`, `\\server\share`) or climbs out of the
/// vault. Pure path arithmetic: nothing is looked up.
fn lexical_join(base: &Path, raw: &str) -> Option<PathBuf> {
    use std::path::Component;
    // A `\` path is absolute on Windows; refuse it everywhere, as notes travel.
    if raw.is_empty() || raw.starts_with(['/', '\\']) {
        return None;
    }
    let mut out = PathBuf::new();
    for comp in base.components().chain(Path::new(raw).components()) {
        match comp {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}
