use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;

use doc_kernel::{
    ActivityAction, ActivityEntry, ActivitySource, DocumentBuffer, search_vault_fulltext_with,
};
use doc_markdown::{
    VaultLinkAction, is_safe_external_url, parse_vault_url, toggle_checkbox_in_segment,
};
use doc_plugin_api::PluginEvent;
use doc_storage::{LocalFsStore, VaultNode, VaultStore, normalize_slash_path, note_title};
use rune::{TextEdit, Tx};
use rune_kit::{FileTree, TreeModel};

use crate::windows::WindowEvent;

use super::{
    AgentStatus, AppState, InspectorTab, NewItemKind, NewItemPrompt, NoteJump, SidebarMode,
    TabViewState, VaultChange,
};
use doc_kernel::FileSearchResult;
use rune::PointerPress;
use rune_kit::FileNode;

impl AppState {
    /// Open `root` from a user action (switcher, menu, folder dialog). Asks first while an agent
    /// is running, because switching vaults stops it.
    pub fn request_open_vault(&mut self, root: PathBuf) {
        self.request_open_vault_with_note(root, None);
    }

    /// Like [`Self::request_open_vault`], then open `note` (an absolute path inside `root`).
    fn request_open_vault_with_note(&mut self, root: PathBuf, note: Option<PathBuf>) {
        self.vault_menu_open = false;
        if self.kernel.is_open_vault(&root) {
            match note {
                Some(note) => self.open_note_at(&note),
                None => self.set_status(format!("{} is already open", self.kernel.vault_name())),
            }
            return;
        }
        if self.agent_is_running() {
            self.dialogs.vault_change = Some(VaultChange::Open { root, note });
            return;
        }
        self.open_vault_then_note(root, note);
    }

    fn open_vault_then_note(&mut self, root: PathBuf, note: Option<PathBuf>) {
        self.open_vault_path(root.clone());
        if let Some(note) = note
            && self.kernel.is_open_vault(&root)
        {
            self.open_note_at(&note);
        }
    }

    /// Open an absolute file path if it lies in the open vault: a note in the editor, any
    /// other file in its viewer (as a note it would be edited and autosaved as Markdown).
    fn open_note_at(&mut self, note: &Path) {
        if let Some(rel) = self
            .kernel
            .store
            .as_ref()
            .and_then(|st| st.relativize(note))
        {
            self.open_file(&rel);
        }
    }

    /// Close the open vault from a user action, asking first while an agent is running.
    pub fn request_close_vault(&mut self) {
        self.vault_menu_open = false;
        if !self.has_vault() {
            return;
        }
        if self.agent_is_running() {
            self.dialogs.vault_change = Some(VaultChange::Close);
            return;
        }
        self.close_vault();
    }

    /// Whether leaving the vault would stop a live agent process or a terminal's program.
    fn agent_is_running(&self) -> bool {
        self.terminal.running() || self.agent_process_running()
    }

    /// Whether the agent panel's process is live.
    pub fn agent_process_running(&self) -> bool {
        self.agent.handle.is_some()
            && !matches!(
                self.agent.status,
                AgentStatus::Off | AgentStatus::Failed(_) | AgentStatus::Exited(_)
            )
    }

    /// Carry out the vault change the user confirmed in the "stop agent" prompt.
    pub fn confirm_vault_change(&mut self) {
        match self.dialogs.vault_change.take() {
            Some(VaultChange::Open { root, note }) => self.open_vault_then_note(root, note),
            Some(VaultChange::Close) => self.close_vault(),
            None => {}
        }
    }

    /// Save everything, then detach the vault and show the welcome screen. Refuses while a
    /// note has edits that are not on disk, like switching vaults does.
    pub fn close_vault(&mut self) {
        if !self.has_vault() {
            return;
        }
        let name = self.kernel.vault_name();
        self.flush_all_dirty();
        self.save_current_session();
        self.withdraw_proposals_before_leaving();
        match self.kernel.close_store() {
            Ok(()) => {}
            Err(doc_storage::StorageError::UnsavedChanges(paths)) => {
                let first = paths
                    .first()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                self.set_status(format!(
                    "Vault not closed: {first} has unsaved changes (save failed or changed on disk). Save, reload, or overwrite it first."
                ));
                return;
            }
            Err(e) => {
                self.set_status(format!("Could not close vault: {e}"));
                return;
            }
        }
        self.reset_vault_ui();
        self.theme_vault_changed();
        // Drop the closed vault's local plugins; global ones stay.
        self.plugins.reload_plugins(&mut self.kernel);
        self.rebuild_file_tree();
        self.sync_plugins_after_change();
        self.refresh_recent_vaults();
        self.persist_config();
        self.set_status(format!("Closed {name}"));
    }

    /// The vault is about to close (or another to open): its changes waiting for the user
    /// are withdrawn, each caller told so and each logged in this vault's log, while it is
    /// still the one open. Not when the switch will be refused (a note's edits aren't on
    /// disk): the vault stays, and so do they.
    fn withdraw_proposals_before_leaving(&mut self) {
        if self.has_vault() && self.kernel.unsaved_paths().is_empty() {
            self.withdraw_all_proposals(super::proposals::Withdrawal::VaultClosed);
        }
    }

    /// Clear presentation state that belongs to the vault being left.
    fn reset_vault_ui(&mut self) {
        // Windows showing the old vault close; they were saved with its session.
        self.close_vault_windows();
        // The agent session belongs to the previous vault, and so do its access settings
        // as shown (the settings themselves are read per vault on every call).
        self.agent_reset();
        self.agent.settings_open = false;
        self.agent.folder_error = None;
        self.agent.folder_input.replace_text("");
        self.agent.vault_folders.clear();
        self.tab_views.clear();
        // The activity window's list, filters and a pending "Clear log" were the old vault's:
        // a restored window must start afresh, never clear the next vault's log.
        self.activity = Default::default();
        // Drafts were written before the vault closed; their paths could name the next
        // vault's notes.
        self.windows.diagram_drafts.clear();
        // Drawing pads name files by vault path: a late toolbar click or stroke in a closing
        // window must not save into the next vault's file of the same name.
        self.windows.drawing_pads.clear();
        // Viewer documents are keyed by note path, which the next vault can reuse.
        self.viewer_docs.clear();
        // Work handed to the main window, and a pending window save, were for the old
        // vault; its session was saved before the switch.
        self.windows.pending_main_command = None;
        self.windows.save_due = None;
        self.preview.retained_images.borrow_mut().clear();
        // A search still running in the old vault must not deliver into the new one.
        if let Some(cancel) = self.vault_search.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.vault_search.generation = self.vault_search.generation.wrapping_add(1);
        self.vault_search.rx = None;
        self.vault_search.in_flight = false;
        // A clip downloading for the old vault must not land in the new one.
        self.dialogs.clip = None;
        self.files.main = None;
        self.files.views.clear();
        self.graph_panel = super::graph::GraphPanel::default();
        self.vault_graph = super::graph::GraphPanel::for_vault();
        self.pending_note_updates.clear();
        self.dialogs.sources.replace(None);
        // "Clipped to …" and the like name notes of the previous vault.
        self.status_message = None;
        self.vault_search.results.clear();
        self.vault_search.query = TextEdit::new("");
        self.tree.filter = TextEdit::new("");
        self.find.open = false;
        self.find.replace_open = false;
        self.tree.menu = None;
        self.tree.background_menu = None;
        self.tree.new_item = None;
        self.dialogs.delete = None;
        self.vault_menu_open = false;
        self.dialogs.vault_change = None;
        // Terminals run in the vault they were opened in; what their tools read was this
        // vault's.
        self.terminal.clear();
        self.web_exposure
            .clear(super::web_exposure::ExposureKey::Terminal);
        self.web_exposure
            .clear(super::web_exposure::ExposureKey::Panel);
        // Changes waiting for the user were asked for in the vault that is closing (they
        // were withdrawn, and logged there, before it closed; this is in case one was not).
        self.withdraw_all_proposals(super::proposals::Withdrawal::VaultClosed);
        self.review = Default::default();
        // Their shells (and anything they left running) hold the API's token: stop that
        // server, so they can't reach the next vault. The next terminal starts a new one.
        self.api = None;
        // A call taken from it and put off is its too: it may not run in the next vault.
        if let Some(call) = self.api_deferred.take() {
            call.reply(Err(doc_api::RpcError::new(
                doc_api::codes::UNAVAILABLE,
                "The vault was closed",
            )));
        }
        self.palette.mode = None;
        self.find.matches.clear();
        self.find.past_last = None;
        self.layout.sidebar_mode = SidebarMode::Files;
        self.tags_panel = Default::default();
        self.layout.inspector_tab = InspectorTab::Backlinks;
    }

    pub fn open_vault_path(&mut self, root: PathBuf) {
        // Re-opening the current vault would only drop scroll positions and undo history.
        if self.kernel.is_open_vault(&root) {
            return;
        }
        let Ok(store) = LocalFsStore::open(&root) else {
            self.set_status(format!("Could not open folder: {}", root.display()));
            return;
        };
        // Another app process may have changed what agents may do here.
        self.reload_agent_access();
        self.open_vault_store(Arc::new(store));
    }

    /// Open folders and files handed over by the OS (Finder/Explorer, "Open With", CLI args).
    ///
    /// A folder opens as a vault. A file opens in the current vault when it lives there;
    /// otherwise its vault is chosen by [`doc_storage::implicit_vault_root_for_file`], which
    /// refuses the home folder, filesystem roots and very large unmarked folders.
    ///
    /// Leaving the open vault goes through [`Self::request_open_vault`], so a running agent asks
    /// first, as it does for the in-app switcher.
    pub fn open_paths(&mut self, paths: &[PathBuf]) {
        for path in paths {
            if path.is_dir() {
                self.request_open_vault(path.clone());
                return;
            }
            if !path.is_file() {
                continue;
            }
            if let Some(rel) = self
                .kernel
                .store
                .as_ref()
                .and_then(|st| st.relativize(path))
            {
                // A file of the vault that isn't a note shows in its viewer: as a note it
                // would be edited and autosaved as Markdown, and indexed as one.
                self.open_file(&rel);
                continue;
            }
            let home = doc_storage::user_home_dir();
            match doc_storage::implicit_vault_root_for_file(path, home.as_deref()) {
                Ok(root) => {
                    self.request_open_vault_with_note(root, Some(path.clone()));
                    // While the agent prompt waits, later files must not replace its target.
                    if self.dialogs.vault_change.is_some() {
                        return;
                    }
                }
                Err(e) => self.set_status(format!("Could not open {}: {e}", path.display())),
            }
        }
    }

    pub fn open_vault_store(&mut self, store: Arc<dyn VaultStore>) {
        self.flush_all_dirty();
        self.save_current_session();
        self.withdraw_proposals_before_leaving();

        let wake = self.waker.clone();
        let session = match self.kernel.open_store(store, wake) {
            Ok(session) => session,
            Err(doc_storage::StorageError::UnsavedChanges(paths)) => {
                let first = paths
                    .first()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                self.set_status(format!(
                    "Vault not switched: {first} has unsaved changes (save failed or changed on disk). Save, reload, or overwrite it first."
                ));
                return;
            }
            Err(e) => {
                self.set_status(format!("Could not open vault store: {e}"));
                return;
            }
        };

        self.reset_vault_ui();
        self.theme_vault_changed();
        // Opened callouts were another vault's notes.
        self.preview.callout_folds.clear();

        self.layout.sidebar_open = session.sidebar_open;
        self.layout.sidebar_ratio = session.sidebar_ratio.clamp(0.14, 0.42);
        self.layout.split_ratio = session.split_ratio.clamp(0.20, 0.80);
        self.layout.backlinks_open = session.backlinks_open;
        self.layout.backlinks_ratio = session.backlinks_ratio.clamp(0.55, 0.86);
        self.terminal.ratio = session.terminal_ratio.clamp(0.25, 0.85);
        let saved_windows = session.windows;

        // Reload plugins for this vault (global + <vault>/.doc-editor/plugins)
        self.plugins.reload_plugins(&mut self.kernel);
        self.rebuild_file_tree();

        for tab_path in session.open_tabs {
            self.open_note(&tab_path, None);
        }
        if let Some(active) = session.active_tab {
            let id = normalize_slash_path(&active);
            self.kernel.buffers.select_by_id(&id);
        }
        if self.kernel.buffers.tab_count() == 0 {
            let notes = self.kernel.index.all_notes();
            if let Some(welcome) = notes
                .iter()
                .find(|p| note_title(p).eq_ignore_ascii_case("welcome"))
                .or_else(|| notes.first())
                .cloned()
            {
                self.open_note(&welcome, None);
            }
        }

        if let Some(active) = self.active_buffer() {
            let id = active.id.clone();
            if self.tree.model.contains(&id) {
                self.tree.model.select(&id);
            }
        }

        // Opening the tabs above saved a session without windows; restore them and save again.
        self.restore_vault_windows(&saved_windows);

        self.sync_plugins_after_change();
        self.refresh_recent_vaults();
        self.save_current_session();
        // The Agent panel says whether this vault's agent settings are trusted.
        self.agent_config_refresh_status();
    }

    pub fn rebuild_file_tree(&mut self) {
        if self.kernel.store.is_none() {
            self.tree.model = TreeModel::new().key("vault-tree");
            return;
        }

        let prev_expanded: HashSet<String> = self
            .tree
            .model
            .children(None)
            .collect::<Vec<_>>()
            .into_iter()
            .filter(|id| self.tree.model.is_expanded(id))
            .map(str::to_owned)
            .collect();
        let prev_cursor = self.tree.model.cursor().map(str::to_owned);

        let _ = self.kernel.refresh_file_list();
        self.tree.rev = self.kernel.vault_files_rev;
        let mut files = self.kernel.vault_files.clone();
        files.extend(self.kernel.attachment_files.iter().cloned());
        let mut dirs = Vec::new();
        if let Ok(nodes) = self.kernel.scan_tree() {
            collect_dir_paths(&nodes, &mut dirs);
        }

        // The access settings' folder suggestions, current whenever the tree is.
        let mut sorted = dirs.clone();
        sorted.sort_by_key(|d| d.to_lowercase());
        self.agent.vault_folders = sorted;

        let mut builder = FileTree::new()
            .key("vault-tree")
            .compact_folders(false)
            .dirs_first(true);
        for d in &dirs {
            builder = builder.dir(d);
        }

        let mut model = builder.build(files.iter().map(|p| (normalize_slash_path(p), ())));
        model.expand_all();

        if !prev_expanded.is_empty() {
            for d in &dirs {
                if !d.contains('/') && !prev_expanded.contains(d) {
                    model.set_expanded(d, false);
                }
            }
        }
        if let Some(cursor) = prev_cursor {
            if model.contains(&cursor) {
                model.select(&cursor);
            }
        } else if let Some(active) = self.active_buffer()
            && model.contains(&active.id)
        {
            model.select(&active.id);
        }

        let q = self.tree.filter.text.trim().to_lowercase();
        if !q.is_empty() {
            model.filter(move |n| n.name.to_lowercase().contains(&q));
        }

        self.tree.model = model;
    }

    /// Open `rel_path` in a tab (or switch to its tab) and make it active. Returns whether
    /// it is now the active note.
    pub fn open_note(&mut self, rel_path: &Path, heading_or_line: Option<NoteJump>) -> bool {
        let Some(store) = self.kernel.store.clone() else {
            return false;
        };
        let Ok(clean) = store
            .resolve_safe(rel_path)
            .and_then(|_| doc_storage::vault::normalize_safe_rel_path(rel_path))
        else {
            return false;
        };

        // A note goes back to the editor from a shown file.
        self.files.main = None;
        if let Some(pos) = self.kernel.buffers.position_by_path(&clean) {
            // A note open only for an editor window becomes a tab too.
            let pos = self.kernel.buffers.attach(pos).unwrap_or(pos);
            let id = self.kernel.buffers.buffers[pos].id.clone();
            if !self.tab_views.contains_key(&id) {
                let view = TabViewState::new(&self.kernel.buffers.buffers[pos].content);
                self.tab_views.insert(id.clone(), view);
            }
            if self.tree.model.contains(&id) {
                self.tree.model.select(&id);
            }
            self.apply_note_jump(&id, heading_or_line);
            self.recompute_find_matches();
            self.kernel
                .events
                .emit(PluginEvent::ActiveNoteChanged { rel_path: Some(id) });
            self.sync_plugins_after_change();
            self.save_current_session();
            return true;
        }

        let Ok((content, hash)) = store.read_note(&clean) else {
            self.set_status(format!("Could not read {}", clean.display()));
            return false;
        };
        self.kernel.sync_tracker.record_saved(clean.clone(), hash);
        self.kernel.index.upsert_note(clean.clone(), &content);

        let prepared = self.prepare_document_for(&clean, &content);
        let tab_view = TabViewState::new(&content);
        let buf = DocumentBuffer::new(clean, content, prepared);
        let id = buf.id.clone();
        let title = buf.title.clone();

        self.tab_views.insert(id.clone(), tab_view);
        self.kernel.buffers.push_and_activate(buf);

        if self.tree.model.contains(&id) {
            self.tree.model.select(&id);
        }
        self.apply_note_jump(&id, heading_or_line);
        self.recompute_find_matches();
        self.kernel.events.emit(PluginEvent::NoteOpened {
            rel_path: id.clone(),
            title,
        });
        self.kernel
            .events
            .emit(PluginEvent::ActiveNoteChanged { rel_path: Some(id) });
        self.sync_plugins_after_change();
        self.save_current_session();
        true
    }

    pub fn close_tab(&mut self, id: &str) {
        let Some(idx) = self.kernel.buffers.position_by_id(id) else {
            return;
        };
        // The index and plugins catch up with what was typed before the tab goes.
        self.flush_note_update(id);
        let buf = &self.kernel.buffers.buffers[idx];
        if buf.conflict_on_disk {
            let name = buf.id.clone();
            self.set_status(format!(
                "{name} changed on disk: reload or overwrite before closing"
            ));
            return;
        }
        // A note still edited in a window stays open for it: only its tab goes.
        let windowed = self.note_has_window(&self.kernel.buffers.buffers[idx].rel_path.clone());
        if !windowed && let Err(e) = self.kernel.save_buffer(idx) {
            let name = self.kernel.buffers.buffers[idx].id.clone();
            self.set_status(format!("Tab kept open, could not save {name}: {e}"));
            return;
        }
        if windowed {
            if self.kernel.buffers.detach(idx).is_some() {
                self.tab_views.remove(id);
            }
        } else if let Some(removed) = self.kernel.buffers.close_index(idx) {
            self.tab_views.remove(&removed.id);
        }
        // A viewer that followed the tab now needs the disk copy.
        self.sync_viewer_docs();
        self.recompute_find_matches();
        self.kernel.events.emit(PluginEvent::ActiveNoteChanged {
            rel_path: self.active_buffer().map(|b| b.id.clone()),
        });
        self.sync_plugins_after_change();
        self.save_current_session();
    }

    pub fn select_tab(&mut self, id: &str) {
        self.flush_active_if_dirty();
        if self.kernel.buffers.select_by_id(id) {
            self.files.main = None;
            if self.tree.model.contains(id) {
                self.tree.model.select(id);
            }
            self.recompute_find_matches();
            self.kernel.events.emit(PluginEvent::ActiveNoteChanged {
                rel_path: Some(id.to_string()),
            });
            self.sync_plugins_after_change();
            self.save_current_session();
        }
    }

    pub fn reorder_tab(&mut self, from: usize, to: usize) {
        if self.kernel.buffers.reorder(from, to) {
            self.save_current_session();
        }
    }

    pub fn reload_active_from_disk(&mut self) {
        if let Some(idx) = self.kernel.buffers.active_index {
            self.reload_note_from_disk(idx);
        }
    }

    /// Replace buffer `idx`'s text with the disk's, dropping its unsaved edits (Reload).
    pub fn reload_note_from_disk(&mut self, idx: usize) {
        let Some(store) = self.kernel.store.clone() else {
            return;
        };
        if idx >= self.kernel.buffers.buffers.len() {
            return;
        }
        let rel = self.kernel.buffers.buffers[idx].rel_path.clone();
        let id = self.kernel.buffers.buffers[idx].id.clone();
        match store.read_note(&rel) {
            Ok((content, hash)) => {
                self.kernel.sync_tracker.record_saved(rel.clone(), hash);
                self.kernel.index.upsert_note(rel.clone(), &content);
                let prepared = self.prepare_document_for(&rel, &content);
                if let Some(view) = self.tab_views.get_mut(&id) {
                    view.edit.replace_text(&content);
                }
                let buf = &mut self.kernel.buffers.buffers[idx];
                buf.content = content;
                buf.prepared = prepared;
                buf.dirty = false;
                buf.last_edit_at = None;
                buf.conflict_on_disk = false;
                self.follow_tab_cursor(idx);
                // Its windows take the disk's text now: a keystroke there before the next
                // sync would otherwise put the dropped edits back.
                self.sync_note_views(idx, super::note_windows::EditFrom::Tab);
                self.recompute_find_matches();
                self.sync_plugins_after_change();
                self.set_status("Reloaded from disk");
            }
            Err(e) => self.set_status(format!("Reload failed: {e}")),
        }
    }

    pub fn handle_preview_link(&mut self, url: &str, tx: &mut Tx) {
        if crate::views::preview_pane::follow_footnote_link(url, tx) {
            return;
        }
        if let Some(action) = parse_vault_url(url) {
            match action {
                // Cmd/Ctrl+click opens the note in a viewer window.
                VaultLinkAction::OpenNote { rel_path, .. } if tx.mods().primary() => {
                    self.open_note_window(&rel_path);
                }
                VaultLinkAction::OpenNote { rel_path, heading } => {
                    let jump = heading.map(NoteJump::Heading);
                    self.open_note_and_scroll(&rel_path, jump, tx);
                }
                VaultLinkAction::CreateNote { target, heading } => {
                    self.create_note_from_link(&target, heading, tx);
                }
            }
            return;
        }
        self.open_external_link(url, tx);
    }

    /// Create the note a `[[link]]` names and open it (clicking a link to a missing note).
    pub fn create_note_from_link(&mut self, target: &str, heading: Option<String>, tx: &mut Tx) {
        let clean_name = target.trim();
        if clean_name.is_empty() {
            return;
        }
        let initial = format!("# {}\n\n", note_title(Path::new(clean_name)));
        match self.kernel.create_note(Path::new(clean_name), &initial) {
            Ok(created) => {
                self.rebuild_file_tree();
                self.refresh_all_previews();
                self.open_note_and_scroll(&created, heading.map(NoteJump::Heading), tx);
                self.set_status(format!("Created {}", created.display()));
            }
            Err(e) => self.set_status(format!("Could not create note: {e}")),
        }
    }

    /// Open a web or mail link from a note in the system browser; refuse other schemes. A
    /// relative link to a file in the vault opens it here, counted from the open note.
    pub fn open_external_link(&mut self, url: &str, tx: &mut Tx) {
        let from = self.active_buffer().map(|b| b.rel_path.clone());
        self.open_link_from(url, from.as_deref(), tx);
    }

    /// [`Self::open_external_link`] for a link in the note at `from` (`None`: from the
    /// vault's top). Cmd/Ctrl+click opens a note in a window of its own, as for `[[links]]`.
    pub fn open_link_from(&mut self, url: &str, from: Option<&Path>, tx: &mut Tx) {
        let new_window = tx.mods().primary();
        self.follow_link_from(url, from, new_window, tx);
    }

    /// [`Self::open_link_from`], a note opened in a window of its own when `new_window`.
    pub fn follow_link_from(
        &mut self,
        url: &str,
        from: Option<&Path>,
        new_window: bool,
        tx: &mut Tx,
    ) {
        if let Some(rel) = self.vault_file_for_link(url, from.unwrap_or(Path::new(""))) {
            // A link to a file in the vault (`[report](<data/report.pdf>)`): show it here.
            // A note's `#heading` (or `#^block`) is scrolled to.
            let heading = url
                .split_once('#')
                .map(|(_, h)| doc_markdown::note_links::percent_decode(h))
                .filter(|h| !h.trim().is_empty());
            if new_window && doc_storage::is_markdown_path(&rel) {
                let opened = self.open_note_window(&rel);
                if let (Some(key), Some(h)) = (opened, heading) {
                    self.jump_window_editor(&key, &h, tx);
                }
                return;
            }
            match heading {
                Some(h) if doc_storage::is_markdown_path(&rel) => {
                    self.open_note_and_scroll(&rel, Some(NoteJump::Heading(h)), tx);
                }
                _ => self.open_file(&rel),
            }
            return;
        }
        // A link to a note that isn't there (yet): say where it would be.
        if let Some((path, _)) = doc_markdown::note_links::note_destination(url) {
            let from = from.unwrap_or(Path::new(""));
            let shown = doc_markdown::note_link_candidates(from, &path)
                .first()
                .map_or(path.clone(), |(p, _)| normalize_slash_path(p));
            let shown: String = shown.chars().take(120).collect();
            self.set_status(format!("No note at {shown}"));
            return;
        }
        if is_safe_external_url(url) {
            let _ = tx.open_url(url);
        } else {
            let shown: String = url.chars().take(80).collect();
            self.set_status(format!(
                "Link not opened: only http, https and mailto links open from notes ({shown})"
            ));
        }
    }

    /// The vault file a relative link in the note at `from` names, by the rule the link index
    /// uses ([`doc_markdown::note_link_candidates`]): beside the note first, then from the
    /// vault's top (only from the top for `/…`). A note's name may differ in case. `None` for
    /// web addresses and anything not in the vault.
    fn vault_file_for_link(&self, url: &str, from: &Path) -> Option<PathBuf> {
        if url.contains("://") || url.starts_with("mailto:") || url.starts_with('#') {
            return None;
        }
        let url = url.split(['#', '?']).next().unwrap_or(url);
        let decoded = doc_markdown::note_links::percent_decode(url);
        let known = |p: &Path| {
            let p = doc_storage::vault::normalize_safe_rel_path(p).ok()?;
            if self.kernel.attachment_files.contains(&p) || self.kernel.vault_files.contains(&p) {
                return Some(p);
            }
            self.kernel.index.find_note_ignoring_case(&p)
        };
        doc_markdown::note_link_candidates(from, &decoded)
            .into_iter()
            .find_map(|(p, _)| known(&p))
    }

    pub fn toggle_preview_checkbox(
        &mut self,
        segment_markdown: &str,
        task_map: &[Option<usize>],
        open_bracket_offset: usize,
    ) {
        let Some(buf) = self.active_buffer() else {
            return;
        };
        let id = buf.id.clone();
        if self.preview_click_is_stale(&id) {
            return;
        }
        let Some(buf) = self.active_buffer() else {
            return;
        };
        let raw = buf.content.clone();
        if let Some((updated, _checked)) =
            toggle_checkbox_in_segment(&raw, segment_markdown, task_map, open_bracket_offset)
        {
            if let Some(view) = self.tab_views.get_mut(&id) {
                view.edit.replace_text_recorded(&updated);
            }
            self.on_active_buffer_changed();
        }
    }

    // -------------------------------------------------------------------------
    // Sidebar CRUD
    // -------------------------------------------------------------------------

    pub fn open_new_item_dialog(&mut self, kind: NewItemKind, parent_dir: Option<PathBuf>) {
        let mut input = TextEdit::new("");
        input.focused = true;
        self.tree.new_item = Some(NewItemPrompt {
            kind,
            parent_dir,
            input,
            error: None,
            template: None,
            template_folder: None,
        });
    }

    pub fn submit_new_item_dialog(&mut self) {
        let Some(prompt) = self.tree.new_item.as_mut() else {
            return;
        };
        let raw_name = prompt.input.text.trim().to_string();
        if raw_name.is_empty() {
            prompt.error = Some("Please enter a name.".into());
            return;
        }
        if let Some(template) = prompt.template.clone() {
            self.submit_note_from_template(&template, &raw_name);
            return;
        }
        let kind = prompt.kind;
        let parent = prompt.parent_dir.clone();
        let rel = match parent {
            Some(dir) if !dir.as_os_str().is_empty() => dir.join(&raw_name),
            _ => PathBuf::from(&raw_name),
        };

        match kind {
            NewItemKind::Note => {
                let initial = format!("# {}\n\n", note_title(Path::new(&raw_name)));
                match self.kernel.create_note(&rel, &initial) {
                    Ok(created) => {
                        self.tree.new_item = None;
                        self.rebuild_file_tree();
                        self.refresh_all_previews();
                        self.open_note(&created, None);
                        self.set_status(format!("Created {}", created.display()));
                    }
                    Err(e) => {
                        if let Some(p) = self.tree.new_item.as_mut() {
                            p.error = Some(e.to_string());
                        }
                    }
                }
            }
            NewItemKind::Folder => match self.kernel.create_folder(&rel) {
                Ok(created) => {
                    self.tree.new_item = None;
                    self.rebuild_file_tree();
                    self.set_status(format!("Created folder {}", created.display()));
                }
                Err(e) => {
                    if let Some(p) = self.tree.new_item.as_mut() {
                        p.error = Some(e.to_string());
                    }
                }
            },
        }
    }

    pub fn commit_tree_rename(&mut self, old_id: &str, new_name: &str) {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return;
        }
        let old_rel = PathBuf::from(old_id);
        let new_rel = match old_rel.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.join(trimmed),
            _ => PathBuf::from(trimmed),
        };
        // A pending update for what was just typed names the note by its old path: run it
        // now, so the index the rename works from has the note's latest text and links.
        self.poll_note_updates(true);
        // Links to it (and a moved note's own relative links) are rewritten to keep going
        // where they did.
        match self.kernel.rename_entry_with_links(&old_rel, &new_rel) {
            Ok(done) => {
                let final_rel = done.to;
                self.after_rename_in_ui(&old_rel, &final_rel);
                for idx in done.updated.iter().filter_map(|(_, idx)| *idx) {
                    self.sync_buffer_view(idx);
                }
                if !done.updated.is_empty() {
                    self.refresh_all_previews();
                }
                let links = match done.updated.len() {
                    0 => String::new(),
                    1 => " (links updated in 1 note)".to_owned(),
                    n => format!(" (links updated in {n} notes)"),
                };
                // Every note left as it was goes in the activity log, where it stays.
                self.log_links_not_updated(
                    ActivitySource::User,
                    &old_rel,
                    &final_rel,
                    &done.failed,
                );
                let failed = match done.failed.as_slice() {
                    [] => String::new(),
                    [(p, why)] => format!("; links in {} not updated: {why}", p.display()),
                    more => format!(
                        "; links in {} notes not updated (listed in the activity log)",
                        more.len()
                    ),
                };
                self.set_status(format!("Renamed to {}{links}{failed}", final_rel.display()));
            }
            Err(e) => self.set_status(format!("Rename failed: {e}")),
        }
    }

    /// One activity entry for each note whose links a rename from `from` to `to` couldn't
    /// rewrite (`failed`, with why), so none is missed.
    pub(super) fn log_links_not_updated(
        &mut self,
        source: ActivitySource,
        from: &Path,
        to: &Path,
        failed: &[(PathBuf, String)],
    ) {
        for (note, why) in failed {
            let mut entry = ActivityEntry::change(
                self.activity_now(),
                source.clone(),
                ActivityAction::LinksNotUpdated,
                note,
                None,
                None,
            );
            entry.from = Some(normalize_slash_path(from));
            entry.to = Some(normalize_slash_path(to));
            entry.attempted = Some(why.clone());
            self.log_activity(entry);
        }
    }

    /// After the kernel renamed `old_rel` (a note or folder) to `final_rel`: move what the UI
    /// keeps by path along with it.
    pub(super) fn after_rename_in_ui(&mut self, old_rel: &Path, final_rel: &Path) {
        let old_id = normalize_slash_path(old_rel);
        let old_id = old_id.as_str();
        {
            {
                // Agent change records follow the file, so Revert acts on its new location.
                self.agent.changes.rename_prefix(old_rel, final_rel);
                // So do their diffs and review marks (a part undone stays undone).
                self.review.rename_prefix(old_rel, final_rel);
                // So do the folders agents may write in, when a folder moves.
                self.agent_folders_follow_rename(old_rel, final_rel);
                // Re-key view state for the renamed note or every open note inside a renamed folder.
                let new_id = normalize_slash_path(&final_rel);
                let child_prefix = format!("{old_id}/");
                let moved_keys: Vec<String> = self
                    .tab_views
                    .keys()
                    .filter(|k| k.as_str() == old_id || k.starts_with(&child_prefix))
                    .cloned()
                    .collect();
                for key in moved_keys {
                    if let Some(view) = self.tab_views.remove(&key) {
                        let rekeyed = if key == old_id {
                            new_id.clone()
                        } else {
                            format!("{new_id}/{}", &key[child_prefix.len()..])
                        };
                        self.tab_views.insert(rekeyed, view);
                    }
                }
                self.notify_windows(WindowEvent::Renamed {
                    from: old_rel.to_path_buf(),
                    to: final_rel.to_path_buf(),
                });
                self.sync_viewer_docs();
                self.rebuild_file_tree();
                self.refresh_all_previews();
                self.save_current_session();
            }
        }
    }

    pub fn confirm_trash_entry(&mut self) {
        let Some(rel) = self.dialogs.delete.take() else {
            return;
        };
        match self.kernel.trash_entry(&rel) {
            Ok(()) => {
                self.agent_folders_follow_removal(&rel);
                self.notify_windows(WindowEvent::Removed { path: rel.clone() });
                self.sync_viewer_docs();
                let prefix = normalize_slash_path(&rel);
                self.tab_views
                    .retain(|id, _| id != &prefix && !id.starts_with(&format!("{prefix}/")));
                self.rebuild_file_tree();
                self.refresh_all_previews();
                self.sync_plugins_after_change();
                self.save_current_session();
                self.set_status(format!("Moved {} to Trash", rel.display()));
            }
            Err(e) => self.set_status(format!("Could not move to Trash: {e}")),
        }
    }

    // -------------------------------------------------------------------------
    // Global Vault Search (background worker)
    // -------------------------------------------------------------------------

    pub fn trigger_vault_search(&mut self) {
        let query = self.vault_search.query.text.trim().to_string();
        self.vault_search.generation = self.vault_search.generation.wrapping_add(1);
        let gen_id = self.vault_search.generation;

        // Each keystroke supersedes the previous search: stop it instead of letting every
        // keystroke's full-vault scan run to completion in parallel.
        if let Some(prev) = self.vault_search.cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }

        if query.is_empty() {
            self.vault_search.results.clear();
            self.vault_search.in_flight = false;
            return;
        }

        let Some(store) = self.kernel.store.clone() else {
            return;
        };
        let files = self.kernel.index.all_notes();
        let case_sensitive = self.vault_search.case_sensitive;
        let wake = self.waker.clone();
        // Search what the user sees: unsaved buffer text wins over the copy on disk.
        let overrides: HashMap<PathBuf, String> = self
            .kernel
            .buffers
            .buffers
            .iter()
            .filter(|b| b.dirty || b.conflict_on_disk)
            .map(|b| (b.rel_path.clone(), b.content.clone()))
            .collect();
        let cancel = Arc::new(AtomicBool::new(false));

        if wake.is_none() {
            self.vault_search.results = search_vault_fulltext_with(
                store.as_ref(),
                &files,
                &query,
                case_sensitive,
                250,
                &overrides,
                &cancel,
            )
            .unwrap_or_default();
            self.vault_search.in_flight = false;
            return;
        }

        let (tx, rx) = mpsc::channel();
        self.vault_search.rx = Some(rx);
        self.vault_search.in_flight = true;
        self.vault_search.cancel = Some(Arc::clone(&cancel));

        let _ = thread::Builder::new()
            .name("vault-search".into())
            .spawn(move || {
                let Some(results) = search_vault_fulltext_with(
                    store.as_ref(),
                    &files,
                    &query,
                    case_sensitive,
                    250,
                    &overrides,
                    &cancel,
                ) else {
                    return;
                };
                let _ = tx.send((gen_id, results));
                if let Some(w) = wake {
                    w();
                }
            });
    }
}

impl AppState {
    /// Every folder the vault shows, as `/`-separated vault paths, sorted ignoring case.
    pub fn vault_folder_paths(&self) -> Vec<String> {
        let mut dirs = Vec::new();
        if let Ok(nodes) = self.kernel.scan_tree() {
            collect_dir_paths(&nodes, &mut dirs);
        }
        dirs.sort_by_key(|d| d.to_lowercase());
        dirs
    }
}

fn collect_dir_paths(nodes: &[VaultNode], out: &mut Vec<String>) {
    for node in nodes {
        if let VaultNode::Dir {
            rel_path, children, ..
        } = node
        {
            out.push(normalize_slash_path(rel_path));
            collect_dir_paths(children, out);
        }
    }
}

/// Full-text search across the vault, run in the background.
pub struct VaultSearch {
    pub query: TextEdit,
    pub case_sensitive: bool,
    pub results: Vec<FileSearchResult>,
    pub in_flight: bool,
    pub generation: u64,
    pub rx: Option<mpsc::Receiver<(u64, Vec<FileSearchResult>)>>,
    /// Cancellation flag of the in-flight background search (set when superseded).
    pub cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
}

impl Default for VaultSearch {
    fn default() -> Self {
        Self {
            query: TextEdit::new(""),
            case_sensitive: false,
            results: Vec::new(),
            in_flight: false,
            generation: 0,
            rx: None,
            cancel: None,
        }
    }
}

/// The sidebar's file tree: its nodes, filter, menus and the New Note or Folder prompt.
pub struct FileTreeState {
    pub model: TreeModel<FileNode<()>>,
    /// `kernel.vault_files_rev` the file tree was last built from.
    pub rev: u64,
    pub filter: TextEdit,
    pub menu: Option<(String, PointerPress)>,
    pub background_menu: Option<PointerPress>,
    pub new_item: Option<NewItemPrompt>,
}

impl Default for FileTreeState {
    fn default() -> Self {
        Self {
            model: TreeModel::new().key("vault-tree"),
            rev: 0,
            filter: TextEdit::new(""),
            menu: None,
            background_menu: None,
            new_item: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::config::AppConfig;
    use tempfile::TempDir;

    fn vault(notes: &[&str]) -> TempDir {
        let dir = TempDir::new().unwrap();
        for note in notes {
            std::fs::write(dir.path().join(note), format!("# {note}")).unwrap();
        }
        dir
    }

    /// A state that never reads or writes the user's real config.
    fn state() -> AppState {
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s
    }

    /// Renaming in the file tree rewrites the links to the note, in an open tab too, and a
    /// note moved with its folder keeps its links.
    #[test]
    fn renaming_in_the_tree_keeps_links_working() {
        let dir = TempDir::new().unwrap();
        for (name, text) in [
            ("Home.md", "[plan](Projects/Plan.md#Goals) and [[Plan]]\n"),
            ("Projects/Plan.md", "# Plan\n[home](../Home.md)\n"),
            ("Projects/Spec.md", "[the plan](<Plan.md>)\n"),
        ] {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let mut s = state();
        s.open_vault_path(dir.path().to_path_buf());
        s.open_note(Path::new("Projects/Spec.md"), None);
        s.commit_tree_rename("Projects/Plan.md", "Road map");
        // The path is shown the platform's way, as every rename message is.
        let renamed = Path::new("Projects").join("Road map.md");
        assert_eq!(
            s.status_message.as_ref().map(|(m, _)| m.as_str()),
            Some(
                format!(
                    "Renamed to {} (links updated in 2 notes)",
                    renamed.display()
                )
                .as_str()
            )
        );
        // Notes open in tabs take it as an edit: saved here.
        s.kernel.flush_all_dirty();
        let read = |n: &str| std::fs::read_to_string(dir.path().join(n)).unwrap();
        assert_eq!(
            read("Home.md"),
            "[plan](Projects/Road%20map.md#Goals) and [[Road map]]\n"
        );
        // The open note takes the change in its tab (saved later, as an edit).
        let tab = s.tab_views.get("Projects/Spec.md").unwrap();
        assert_eq!(tab.edit.text, "[the plan](<Road map.md>)\n");
        s.commit_tree_rename("Projects", "Work");
        s.kernel.flush_all_dirty();
        assert_eq!(
            read("Home.md"),
            "[plan](Work/Road%20map.md#Goals) and [[Road map]]\n"
        );
        assert_eq!(read("Work/Road map.md"), "# Plan\n[home](../Home.md)\n");
        assert_eq!(
            s.kernel
                .index
                .backlinks_for(Path::new("Work/Road map.md"))
                .len(),
            3
        );
    }

    #[test]
    fn a_tree_rename_refuses_names_links_cant_hold_and_logs_every_note_left_alone() {
        let dir = TempDir::new().unwrap();
        for (name, text) in [
            ("A.md", ""),
            ("One.md", "[[A]]\n"),
            ("Two.md", "[a](A.md)\n"),
            ("Three.md", "[[A]]\n"),
        ] {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let mut s = state();
        s.open_vault_path(dir.path().to_path_buf());
        s.commit_tree_rename("A.md", "A #2");
        let status = s.status_message.as_ref().map(|(m, _)| m.clone()).unwrap();
        assert!(
            status.starts_with("Rename failed:") && status.contains("“#”"),
            "{status}"
        );
        assert!(dir.path().join("A.md").exists());

        // Two notes can't take the edit (open and in conflict with their files).
        for n in ["One.md", "Two.md"] {
            s.open_note(Path::new(n), None);
            let idx = s.kernel.buffers.position_by_path(Path::new(n)).unwrap();
            s.kernel.buffers.buffers[idx].conflict_on_disk = true;
        }
        s.commit_tree_rename("A.md", "B");
        assert_eq!(
            s.status_message.as_ref().map(|(m, _)| m.as_str()),
            Some(
                "Renamed to B.md (links updated in 1 note); links in 2 notes not updated \
                 (listed in the activity log)"
            )
        );
        let logged = s.kernel.activity.load_current().entries;
        let left: Vec<&str> = logged
            .iter()
            .filter(|e| e.action == ActivityAction::LinksNotUpdated)
            .map(|e| e.note.as_str())
            .collect();
        assert_eq!(left, ["One.md", "Two.md"]);
        assert!(logged.iter().all(|e| e.source == ActivitySource::User));
        assert_eq!(
            crate::state::activity::summary(&logged[0]),
            "renamed, but links weren't updated in"
        );
    }

    #[test]
    fn reopening_the_open_vault_keeps_tabs() {
        let a = vault(&["Welcome.md", "Other.md"]);
        let mut s = state();
        s.open_vault_path(a.path().to_path_buf());
        s.open_note(Path::new("Other.md"), None);
        let tabs = s.kernel.buffers.buffers.len();
        assert_eq!(tabs, 2);

        s.vault_menu_open = true;
        s.request_open_vault(a.path().to_path_buf());
        assert_eq!(s.kernel.buffers.buffers.len(), tabs);
        assert_eq!(s.tab_views.len(), tabs);
        assert!(!s.vault_menu_open);
        assert!(
            s.status_message
                .as_ref()
                .is_some_and(|(m, _)| m.contains("already open"))
        );
    }

    #[test]
    fn switching_without_an_agent_needs_no_confirmation() {
        let a = vault(&["A.md"]);
        let b = vault(&["B.md"]);
        let mut s = state();
        s.open_vault_path(a.path().to_path_buf());
        s.request_open_vault(b.path().to_path_buf());
        assert_eq!(s.dialogs.vault_change, None);
        assert!(s.kernel.is_open_vault(b.path()));
        assert_eq!(s.kernel.config.existing_recent_vaults().len(), 2);
    }

    #[test]
    fn confirmed_changes_open_or_close() {
        let a = vault(&["A.md"]);
        let b = vault(&["B.md"]);
        let mut s = state();
        s.open_vault_path(a.path().to_path_buf());

        s.dialogs.vault_change = Some(VaultChange::Open {
            root: b.path().to_path_buf(),
            note: Some(b.path().join("B.md")),
        });
        s.confirm_vault_change();
        assert!(s.kernel.is_open_vault(b.path()));
        assert_eq!(s.dialogs.vault_change, None);
        assert_eq!(
            s.active_buffer().map(|b| b.rel_path.clone()),
            Some(PathBuf::from("B.md"))
        );

        s.dialogs.vault_change = Some(VaultChange::Close);
        s.confirm_vault_change();
        assert!(!s.has_vault());
    }

    #[test]
    fn close_vault_returns_to_welcome_and_keeps_it_recent() {
        let a = vault(&["A.md"]);
        let mut s = state();
        s.open_vault_path(a.path().to_path_buf());
        let root = s.kernel.vault_root().unwrap().to_path_buf();
        s.vault_menu_open = true;

        s.request_close_vault();
        assert!(!s.has_vault());
        assert!(s.kernel.buffers.buffers.is_empty());
        assert!(s.tab_views.is_empty());
        assert!(!s.vault_menu_open);
        assert_eq!(s.kernel.config.last_vault, None);
        assert_eq!(s.kernel.config.existing_recent_vaults(), vec![root]);

        // Nothing to close any more
        s.request_close_vault();
        assert!(!s.has_vault());
    }

    #[test]
    fn close_vault_refuses_while_a_note_conflicts_with_disk() {
        let a = vault(&["A.md"]);
        let mut s = state();
        s.open_vault_path(a.path().to_path_buf());
        s.kernel.buffers.buffers[0].conflict_on_disk = true;

        s.close_vault();
        assert!(s.has_vault());
        assert_eq!(s.kernel.buffers.buffers.len(), 1);
        assert!(
            s.status_message
                .as_ref()
                .is_some_and(|(m, _)| m.starts_with("Vault not closed"))
        );
    }

    #[test]
    fn a_search_running_in_the_old_vault_cannot_deliver_into_the_new_one() {
        let a = vault(&["A.md"]);
        let b = vault(&["B.md"]);
        let mut s = state();
        s.open_vault_path(a.path().to_path_buf());
        // Stand-in for a search started in A whose results arrive after the switch.
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        s.vault_search.rx = Some(rx);
        s.vault_search.cancel = Some(Arc::clone(&cancel));
        s.vault_search.in_flight = true;
        s.vault_search.query = TextEdit::new("needle");
        let old_gen = s.vault_search.generation;

        s.request_open_vault(b.path().to_path_buf());
        assert!(
            cancel.load(Ordering::Relaxed),
            "the old search is cancelled"
        );
        assert!(s.vault_search.rx.is_none());
        assert!(!s.vault_search.in_flight);
        assert!(s.vault_search.query.text.is_empty());
        assert_ne!(s.vault_search.generation, old_gen);
        let _ = tx.send((old_gen, Vec::new()));
        s.poll();
        assert!(s.vault_search.results.is_empty());
    }

    #[test]
    fn the_recent_vault_cache_follows_opens_and_closes() {
        let a = vault(&["A.md"]);
        let b = vault(&["B.md"]);
        let mut s = state();
        assert!(s.recent_vaults.is_empty());
        s.open_vault_path(a.path().to_path_buf());
        s.open_vault_path(b.path().to_path_buf());
        let b_root = s.kernel.vault_root().unwrap().to_path_buf();
        assert_eq!(s.recent_vaults.len(), 2);
        assert_eq!(s.recent_vaults[0], b_root);
        assert!(s.is_current_vault(&b_root));
        assert!(!s.is_current_vault(&s.recent_vaults[1].clone()));

        // A deleted folder drops out at the next refresh, not mid-frame.
        drop(a);
        s.close_vault();
        assert_eq!(s.recent_vaults, vec![b_root]);
    }

    #[test]
    fn os_handed_folders_and_files_respect_the_open_vault() {
        let a = vault(&["A.md", "Second.md"]);
        let mut s = state();
        s.open_paths(&[a.path().to_path_buf()]);
        assert!(s.kernel.is_open_vault(a.path()));
        let tabs = s.kernel.buffers.buffers.len();

        // The same folder again keeps the open tabs; a file in it opens as a tab.
        s.open_paths(&[a.path().to_path_buf()]);
        assert_eq!(s.kernel.buffers.buffers.len(), tabs);
        s.open_paths(&[a.path().join("Second.md")]);
        assert_eq!(
            s.active_buffer().map(|b| b.rel_path.clone()),
            Some(PathBuf::from("Second.md"))
        );

        // A file of the vault that isn't a note shows in its viewer, not as a note's tab.
        std::fs::write(a.path().join("data.csv"), "a,b\n1,2\n").unwrap();
        s.kernel.refresh_file_list().unwrap();
        let open = s.kernel.buffers.buffers.len();
        s.open_paths(&[a.path().join("data.csv")]);
        assert_eq!(s.kernel.buffers.buffers.len(), open);
        assert_eq!(s.files.main, Some(PathBuf::from("data.csv")));
        assert!(!s.kernel.index.contains_note(Path::new("data.csv")));

        // The same for a file of another folder, opened as its vault.
        let b = vault(&["B.md"]);
        std::fs::create_dir(b.path().join(".obsidian")).unwrap();
        std::fs::write(b.path().join("table.csv"), "x,y\n").unwrap();
        s.open_paths(&[b.path().join("table.csv")]);
        assert!(s.kernel.is_open_vault(b.path()));
        assert_eq!(s.files.main, Some(PathBuf::from("table.csv")));
        assert!(s.kernel.buffers.position_by_id("table.csv").is_none());
        assert!(!s.kernel.index.contains_note(Path::new("table.csv")));
    }
}
