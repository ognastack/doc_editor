use crate::buffers::{BufferManager, DocumentBuffer};
use crate::commands::CommandRegistry;
use crate::events::EventBus;
use crate::index::VaultIndex;
use crate::search::{FileSearchResult, QuickSwitchItem, fuzzy_match_notes, search_vault_fulltext};
use crate::slots::SlotRegistry;
use doc_markdown::editor_ops::snap_char_boundary;
use doc_markdown::{
    BlockReplacement, FencedCodeBlock, PreparedDocument, prepare_document_transformed,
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
    /// Drawn property tables (`query.rs`), valid while the index's generations stay put.
    pub(crate) table_cache:
        std::sync::Mutex<std::collections::HashMap<crate::query::TableCacheKey, String>>,
    /// Drawn charts (`chart.rs`), valid while the index's generations and `data_generation`
    /// stay put.
    pub(crate) chart_cache:
        std::sync::Mutex<std::collections::HashMap<crate::chart::ChartCacheKey, String>>,
    /// Bumped when a vault file that isn't a note changes, appears or goes (or another vault
    /// opens): charts that read a CSV file are drawn again.
    pub data_generation: u64,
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
            data_generation: 0,
            commands: CommandRegistry::with_core_commands(),
            events: EventBus::default(),
            slots: SlotRegistry::default(),
            vault_files: Vec::new(),
            attachment_files: Vec::new(),
            vault_files_rev: 0,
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

        let index = VaultIndex::build_from_store(store.as_ref())?;
        let files = store.list_markdown_files()?;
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
        self.buffers.clear();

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
        self.buffers.clear();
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
        prepare_document_transformed(
            raw,
            transformed,
            |target| self.index.resolve_wikilink(target),
            |raw| self.resolve_note_asset(rel_path, raw),
            |block| self.builtin_block(block).or_else(|| block_renderer(block)),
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

    pub fn save_buffer(&mut self, idx: usize) -> Result<bool> {
        let Some(store) = self.store.as_ref() else {
            return Ok(false);
        };
        let Some(buf) = self.buffers.buffers.get_mut(idx) else {
            return Ok(false);
        };
        if !buf.dirty && !buf.conflict_on_disk {
            return Ok(false);
        }
        let hash = store.write_note(&buf.rel_path, &buf.content)?;
        self.sync_tracker.record_saved(buf.rel_path.clone(), hash);
        buf.dirty = false;
        buf.last_edit_at = None;
        buf.conflict_on_disk = false;
        let slash = buf.id.clone();
        self.events.emit(PluginEvent::NoteSaved { rel_path: slash });
        Ok(true)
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
        events: Vec<DiskEvent>,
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

        for ev in events {
            let is_created = matches!(ev, DiskEvent::Created(_));
            match ev {
                DiskEvent::TreeChanged => {
                    outcome.tree_changed = true;
                }
                DiskEvent::Removed(rel) => {
                    // The note itself, or every indexed note below a removed folder.
                    outcome
                        .removed_hashes
                        .extend(self.index.note_hashes_under(&rel));
                    self.index.remove_note(&rel);
                    self.sync_tracker.forget(&rel);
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

        if outcome.tree_changed {
            let _ = self.refresh_file_list();
        }
        if outcome.tree_changed
            || !outcome.attachments_changed.is_empty()
            || !outcome.removed_paths.is_empty()
        {
            self.data_generation += 1;
        }
        outcome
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
        search_vault_fulltext(
            store.as_ref(),
            &self.vault_files,
            query,
            case_sensitive,
            max_matches,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::MemoryStore;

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
