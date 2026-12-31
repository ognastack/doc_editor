//! Note viewer windows: what they show, and acting on the note they show.
//!
//! A viewer shows its note's open tab when there is one, so it follows edits as you type.
//! Otherwise it shows a copy read from disk, kept in [`AppState::viewer_docs`] and refreshed
//! when the note changes on disk or previews are rebuilt. Links and checkboxes in a viewer act
//! on the viewer's own note, never on the main window's active tab.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use doc_markdown::{
    PreparedDocument, VaultLinkAction, parse_vault_url, toggle_checkbox_in_segment,
};
use doc_storage::{normalize_slash_path, note_title};
use rune::Tx;

use super::AppState;
use crate::windows::{WindowContent, WindowEvent};

/// A note shown in a viewer window that is not open in a tab.
pub struct ViewerDoc {
    pub content: String,
    pub prepared: PreparedDocument,
}

/// What a viewer draws for its note.
pub struct ViewerSource<'a> {
    /// The note's buffer id (`normalize_slash_path`), for element keys.
    pub id: String,
    pub prepared: &'a PreparedDocument,
    /// The open tab has edits that conflict with a change on disk.
    pub conflict_on_disk: bool,
}

pub type ViewerDocs = HashMap<String, ViewerDoc>;

impl AppState {
    /// What a viewer for `note` shows: its open tab, else the copy read from disk.
    pub fn viewer_source(&self, note: &Path) -> Option<ViewerSource<'_>> {
        if let Some(idx) = self.kernel.buffers.position_by_path(note) {
            let buf = &self.kernel.buffers.buffers[idx];
            return Some(ViewerSource {
                id: buf.id.clone(),
                prepared: &buf.prepared,
                conflict_on_disk: buf.conflict_on_disk,
            });
        }
        let id = normalize_slash_path(note);
        let doc = self.viewer_docs.get(&id)?;
        Some(ViewerSource {
            id,
            prepared: &doc.prepared,
            conflict_on_disk: false,
        })
    }

    /// The notes viewer windows show.
    fn viewed_notes(&self) -> Vec<PathBuf> {
        self.windows
            .registry
            .entries()
            .iter()
            .filter_map(|e| match &e.content {
                WindowContent::NoteViewer { note } => Some(note.clone()),
                _ => None,
            })
            .collect()
    }

    /// Keep a disk copy for every viewed note that has no open tab, and drop copies no
    /// viewer needs. Cheap when nothing changed (no disk access), so `poll` calls it every
    /// frame. Returns whether anything changed.
    pub(crate) fn sync_viewer_docs(&mut self) -> bool {
        let wanted: Vec<PathBuf> = self
            .viewed_notes()
            .into_iter()
            .filter(|n| self.kernel.buffers.position_by_path(n).is_none())
            // A note that is gone (or never was one) is not read again on every poll.
            .filter(|n| self.kernel.index.contains_note(n))
            .collect();
        let wanted_ids: Vec<String> = wanted.iter().map(|n| normalize_slash_path(n)).collect();
        let before = self.viewer_docs.len();
        self.viewer_docs.retain(|id, _| wanted_ids.contains(id));
        let mut changed = before != self.viewer_docs.len();
        for (note, id) in wanted.iter().zip(&wanted_ids) {
            if !self.viewer_docs.contains_key(id) && self.load_viewer_doc(note) {
                changed = true;
            }
        }
        changed
    }

    /// Read `note` from disk into the viewer cache. Returns whether it was read.
    fn load_viewer_doc(&mut self, note: &Path) -> bool {
        let Some(store) = self.kernel.store.clone() else {
            return false;
        };
        let Ok((content, _)) = store.read_note(note) else {
            return false;
        };
        let prepared = self.prepare_document_for(note, &content);
        self.viewer_docs
            .insert(normalize_slash_path(note), ViewerDoc { content, prepared });
        true
    }

    /// Re-read cached viewer notes that changed on disk. With `prepare` false only the text
    /// is refreshed: the caller re-prepares every preview next (`refresh_all_previews`).
    pub(crate) fn reload_viewer_docs(&mut self, changed: &[PathBuf], prepare: bool) {
        for note in changed {
            let id = normalize_slash_path(note);
            if !self.viewer_docs.contains_key(&id) {
                continue;
            }
            if prepare {
                self.load_viewer_doc(note);
            } else if let Some(store) = self.kernel.store.clone()
                && let Ok((content, _)) = store.read_note(note)
                && let Some(doc) = self.viewer_docs.get_mut(&id)
            {
                doc.content = content;
            }
        }
    }

    /// Re-run the preview pipeline for cached viewer notes (links resolve differently after
    /// a rename, plugins were reloaded, …).
    /// Prepare again the viewed notes whose text `pick` lets through. Returns whether any.
    pub(crate) fn reprepare_viewer_docs_where(&mut self, pick: impl Fn(&str) -> bool) -> bool {
        let docs: Vec<(String, String)> = self
            .viewer_docs
            .iter()
            .filter(|(_, d)| pick(&d.content))
            .map(|(id, d)| (id.clone(), d.content.clone()))
            .collect();
        for (id, content) in &docs {
            let prepared = self.prepare_document_for(Path::new(id), content);
            if let Some(doc) = self.viewer_docs.get_mut(id) {
                doc.prepared = prepared;
            }
        }
        !docs.is_empty()
    }

    pub(crate) fn reprepare_viewer_docs(&mut self) {
        let docs: Vec<(String, String)> = self
            .viewer_docs
            .iter()
            .map(|(id, d)| (id.clone(), d.content.clone()))
            .collect();
        for (id, content) in docs {
            let prepared = self.prepare_document_for(Path::new(&id), &content);
            if let Some(doc) = self.viewer_docs.get_mut(&id) {
                doc.prepared = prepared;
            }
        }
    }

    /// The note's current text: its open tab, else the viewer's disk copy.
    fn shown_note_text(&self, note: &Path) -> Option<String> {
        if let Some(idx) = self.kernel.buffers.position_by_path(note) {
            return Some(self.kernel.buffers.buffers[idx].content.clone());
        }
        self.viewer_docs
            .get(&normalize_slash_path(note))
            .map(|d| d.content.clone())
    }

    /// Notes removed on disk in one batch of watcher events, with the notes that appeared in
    /// it and their content hashes. A viewed note that "vanished" while a new note with
    /// exactly its text appeared was renamed or moved outside the app (by the agent, `mv`,
    /// `git mv`): its windows follow it; other removals then close them as usual.
    ///
    /// Only unambiguous matches count: the text must not be blank, no other vanished viewed
    /// note may have the same text, exactly one new note may match, and no window may
    /// already show it. So two notes made from the same template never swap places.
    pub(crate) fn follow_outside_renames(
        &mut self,
        removed: &[PathBuf],
        removed_hashes: &[[u8; 32]],
        created: &[(PathBuf, [u8; 32])],
    ) {
        if removed.is_empty() || created.is_empty() {
            return;
        }
        let mut viewed: Vec<PathBuf> = self
            .windows
            .registry
            .entries()
            .iter()
            .filter_map(|e| e.content.note().map(Path::to_path_buf))
            .filter(|n| removed.iter().any(|r| n.starts_with(r)))
            .collect();
        viewed.sort();
        viewed.dedup();
        let vanished: Vec<(PathBuf, [u8; 32])> = viewed
            .into_iter()
            .filter_map(|n| {
                let text = self.shown_note_text(&n)?;
                (!text.trim().is_empty()).then(|| (n, doc_storage::content_hash(&text)))
            })
            .collect();
        for (note, hash) in &vanished {
            // Another removed note with the same text (shown in a window or not) could be
            // the one that was renamed: following either would be a guess.
            let same_text_removed = removed_hashes.iter().filter(|h| *h == hash).count();
            let same_text_viewed = vanished.iter().filter(|(_, h)| h == hash).count();
            if same_text_removed.max(same_text_viewed) > 1 {
                continue;
            }
            let mut matches = created.iter().filter(|(_, h)| h == hash);
            let (Some((to, _)), None) = (matches.next(), matches.next()) else {
                continue;
            };
            if self
                .windows
                .registry
                .entries()
                .iter()
                .any(|e| e.content.note() == Some(to))
            {
                continue;
            }
            self.notify_windows(WindowEvent::Renamed {
                from: note.clone(),
                to: to.clone(),
            });
        }
    }

    /// A link was clicked in viewer window `key`. Notes open in the viewer itself (in another
    /// viewer with Cmd/Ctrl, or the one already showing it); web links open in the browser.
    pub fn handle_viewer_link(&mut self, key: &str, url: &str, tx: &mut Tx) {
        if crate::views::preview_pane::follow_footnote_link(url, tx) {
            return;
        }
        let Some(action) = parse_vault_url(url) else {
            // A relative link counts from the note this window shows.
            let note = match self.windows.registry.get(key).map(|e| &e.content) {
                Some(WindowContent::NoteViewer { note }) => Some(note.clone()),
                _ => None,
            };
            self.open_link_from(url, note.as_deref(), tx);
            return;
        };
        let (target, heading) = match action {
            VaultLinkAction::OpenNote { rel_path, heading } => (rel_path, heading),
            VaultLinkAction::CreateNote { target, .. } => {
                let name = target.trim();
                if name.is_empty() {
                    return;
                }
                let initial = format!("# {}\n\n", note_title(Path::new(name)));
                match self.kernel.create_note(Path::new(name), &initial) {
                    Ok(created) => {
                        self.rebuild_file_tree();
                        self.refresh_all_previews();
                        self.set_status(format!("Created {}", created.display()));
                        (created, None)
                    }
                    Err(e) => {
                        self.set_status(format!("Could not create note: {e}"));
                        return;
                    }
                }
            }
        };
        if tx.mods().primary() {
            let opened = self.open_note_window(&target);
            if let (Some(key), Some(h)) = (opened, heading) {
                self.jump_window_editor(&key, &h, tx);
            }
        } else {
            self.show_note_in_window(key, &target, tx);
            // `[[Note#Heading]]`, `[[Note#^id]]`: to that part, as in the main window.
            let shown = self.windows.registry.get(key).is_some_and(
                |e| matches!(&e.content, WindowContent::NoteViewer { note } if *note == target),
            );
            if let (true, Some(h)) = (shown, heading) {
                self.jump_window_editor(key, &h, tx);
            }
        }
    }

    /// Put window `key`'s cursor on the line a link's `#…` names in its note, and scroll its
    /// editor there.
    pub(crate) fn jump_window_editor(&mut self, key: &str, heading: &str, tx: &mut Tx) {
        self.sync_window_editors();
        let Some((note, content)) = self
            .windows
            .editors
            .get(key)
            .map(|w| (w.note.clone(), w.view.edit.text.clone()))
        else {
            return;
        };
        let headings = self
            .viewer_source(&note)
            .map(|src| src.prepared.headings.clone())
            .unwrap_or_default();
        let line = super::scroll::heading_jump_line(&content, &headings, heading);
        let byte = doc_markdown::editor_ops::line_to_byte_offset(&content, line);
        if let Some(w) = self.windows.editors.get_mut(key) {
            w.view.edit.anchor = byte.min(w.view.edit.text.len());
            w.view.edit.focus = w.view.edit.anchor;
            w.view.layout_handle.scroll_to_anchor(
                tx,
                &format!("window-editor-scroll-{key}"),
                rune_kit::code_editor::SourceAnchor::at_line(line.saturating_sub(1)),
            );
        }
    }

    /// Point viewer `key` at `note`, or focus the window that already shows it.
    fn show_note_in_window(&mut self, key: &str, note: &Path, tx: &mut Tx) {
        // Link URLs can name any path; a viewer only ever shows notes of this vault.
        if !self.kernel.index.contains_note(note) {
            self.set_status(format!("Not a note in this vault: {}", note.display()));
            return;
        }
        let content = WindowContent::NoteViewer {
            note: note.to_path_buf(),
        };
        if let Some(other) = self
            .windows
            .registry
            .entries()
            .iter()
            .find(|e| e.key != key && e.content.shows_same_as(&content))
        {
            tx.focus_window(other.key.clone());
            return;
        }
        let Some(entry) = self.windows.registry.get_mut(key) else {
            return;
        };
        // A link to the window's own note (`[[A#Section]]` in A) keeps its editor.
        if entry.content == content {
            return;
        }
        entry.content = content;
        // Another note, not a rename: the window's editor (its text, cursor and undo
        // history) was the old note's. Kept, the next sync would take the new note's text in
        // as an undo step (Undo would then write the old note's text into the new one), and
        // a keystroke before that sync would send the old text to the new note's buffer.
        // Only the window's mode and split carry over.
        if let Some(old) = self.windows.editors.remove(key) {
            self.sync_window_editors();
            if let Some(w) = self.windows.editors.get_mut(key) {
                w.mode = old.mode;
                w.split_ratio = old.split_ratio;
            }
        }
        self.sync_viewer_docs();
        self.save_current_session();
    }

    /// A checkbox was toggled in a viewer of `note`. The change goes to the note's open tab
    /// (as an edit, autosaved) or, with no tab, straight to disk.
    pub fn toggle_viewer_checkbox(
        &mut self,
        note: &Path,
        segment_markdown: &str,
        task_map: &[Option<usize>],
        open_bracket_offset: usize,
    ) {
        // A tab whose file changed on disk waits for reload or overwrite; a toggle from a
        // viewer must not edit it behind the conflict banner.
        if let Some(idx) = self.kernel.buffers.position_by_path(note)
            && self.kernel.buffers.buffers[idx].conflict_on_disk
        {
            self.set_status(format!(
                "{} changed on disk: reload or overwrite it before changing checkboxes",
                note.display()
            ));
            return;
        }
        if self.preview_click_is_stale(&doc_storage::normalize_slash_path(note)) {
            return;
        }
        let Some(raw) = self.shown_note_text(note) else {
            return;
        };
        let Some((updated, _)) =
            toggle_checkbox_in_segment(&raw, segment_markdown, task_map, open_bracket_offset)
        else {
            return;
        };
        match self.kernel.buffers.position_by_path(note) {
            // The note is open (a tab, or its windows): change it there, and every place
            // showing it follows.
            Some(idx) => self.set_note_text(idx, updated),
            None => {
                // The copy may be older than the file (the watcher reports changes after a
                // short delay): never write a toggle over an edit made outside the app.
                let on_disk = self
                    .kernel
                    .store
                    .as_ref()
                    .and_then(|st| st.read_note(note).ok())
                    .map(|(text, _)| text);
                if on_disk.as_deref() != Some(raw.as_str()) {
                    self.load_viewer_doc(note);
                    self.set_status(format!(
                        "{} changed on disk; the checkbox was not changed. Try again.",
                        note.display()
                    ));
                    return;
                }
                self.write_viewer_toggle(note, &updated);
            }
        }
    }

    fn write_viewer_toggle(&mut self, note: &Path, updated: &str) {
        match self.kernel.write_note_text(note, updated) {
            Ok(()) => {
                self.load_viewer_doc(note);
                self.sync_plugins_after_change();
            }
            Err(e) => self.set_status(format!("Could not save {}: {e}", note.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use doc_storage::config::AppConfig;
    use rune::{Env, Runtime, el};
    use tempfile::TempDir;

    use super::*;

    fn vault(notes: &[(&str, &str)]) -> TempDir {
        let dir = TempDir::new().unwrap();
        for (name, text) in notes {
            let path = dir.path().join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(path, text).unwrap();
        }
        dir
    }

    fn state_in(dir: &TempDir) -> AppState {
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s
    }

    fn in_window(s: &mut AppState, key: &str, f: impl FnOnce(&mut AppState, &mut Tx)) {
        let taken = std::mem::replace(
            s,
            AppState::with_config(
                AppConfig::default(),
                Box::new(doc_kernel::NoopPluginRuntime),
            ),
        );
        let mut rt = Runtime::new(taken, |_, _| el(), (200.0, 100.0), Env::default());
        rt.set_window_key(Some(key));
        rt.update(f);
        *s = rt.state;
    }

    fn viewer_note(s: &AppState, key: &str) -> PathBuf {
        match &s.windows.registry.get(key).unwrap().content {
            WindowContent::NoteViewer { note } => note.clone(),
            other => panic!("not a viewer: {other:?}"),
        }
    }

    #[test]
    fn a_window_edits_its_note_without_opening_a_tab() {
        let dir = vault(&[("Welcome.md", "# Welcome"), ("Other.md", "# Other\n\nBody")]);
        let mut s = state_in(&dir);
        let tabs = s.kernel.buffers.tab_count();
        let key = s.open_note_window(Path::new("Other.md")).unwrap();
        assert_eq!(s.kernel.buffers.tab_count(), tabs, "no tab is opened");
        let idx = s.kernel.buffers.position_by_id("Other.md").unwrap();
        assert!(!s.kernel.buffers.buffers[idx].in_tab);
        assert_eq!(s.windows.editors[&key].view.edit.text, "# Other\n\nBody");
        assert!(s.viewer_docs.is_empty(), "the buffer is the window's copy");

        // Opening the note in the main window makes it a tab as well: still one buffer.
        s.open_note(Path::new("Other.md"), None);
        assert_eq!(s.kernel.buffers.tab_count(), tabs + 1);
        assert_eq!(s.active_buffer().unwrap().id, "Other.md");
        let open: Vec<_> = s
            .kernel
            .buffers
            .buffers
            .iter()
            .filter(|b| b.id == "Other.md")
            .collect();
        assert_eq!(open.len(), 1);

        // Closing the tab keeps the note open for its window; closing the window closes it.
        s.close_tab("Other.md");
        assert_eq!(s.kernel.buffers.tab_count(), tabs);
        assert!(s.kernel.buffers.position_by_id("Other.md").is_some());
        s.close_window(&key);
        s.sync_window_editors();
        assert!(s.kernel.buffers.position_by_id("Other.md").is_none());
        assert!(s.windows.editors.is_empty());
    }

    #[test]
    fn a_window_in_the_next_vault_shows_that_vaults_note() {
        let a = vault(&[("Welcome.md", "# Welcome"), ("Other.md", "# From A")]);
        let b = vault(&[("Welcome.md", "# Welcome"), ("Other.md", "# From B")]);
        let mut s = state_in(&a);
        let key = s.open_note_window(Path::new("Other.md")).unwrap();
        assert_eq!(s.windows.editors[&key].view.edit.text, "# From A");

        s.open_vault_path(b.path().to_path_buf());
        s.sync_window_editors();
        assert!(s.windows.editors.is_empty());
        let key = s.open_note_window(Path::new("Other.md")).unwrap();
        assert_eq!(s.windows.editors[&key].view.edit.text, "# From B");
    }

    #[test]
    fn reverting_an_agent_change_updates_or_closes_windows() {
        let dir = vault(&[
            ("Welcome.md", "# Welcome"),
            ("Edited.md", "# After"),
            ("Created.md", "# New"),
        ]);
        let mut s = state_in(&dir);
        s.agent.changes.record(
            Path::new("Edited.md"),
            Some("# Before".into()),
            "# After".into(),
        );
        s.agent
            .changes
            .record(Path::new("Created.md"), None, "# New".into());
        let edited = s.open_note_window(Path::new("Edited.md")).unwrap();
        let created = s.open_note_window(Path::new("Created.md")).unwrap();

        s.agent_revert_change(Path::new("Edited.md"));
        s.sync_window_editors();
        assert_eq!(s.windows.editors[&edited].view.edit.text, "# Before");

        s.agent_revert_change(Path::new("Created.md"));
        s.sync_window_editors();
        assert!(s.windows.registry.get(&created).is_none());
        assert!(!s.windows.editors.contains_key(&created));
        assert!(s.kernel.buffers.position_by_id("Created.md").is_none());
    }

    #[test]
    fn notes_outside_the_vault_do_not_open_a_viewer() {
        let dir = vault(&[("Welcome.md", "# Welcome")]);
        let mut s = state_in(&dir);
        assert!(s.open_note_window(Path::new("Missing.md")).is_none());
        assert!(s.windows.registry.is_empty());
    }

    #[test]
    fn the_command_opens_the_active_note() {
        let dir = vault(&[("Welcome.md", "# Welcome")]);
        let mut s = state_in(&dir);
        in_window(&mut s, crate::windows::MAIN_WINDOW, |s, tx| {
            s.execute_command(doc_kernel::core_commands::OPEN_NOTE_WINDOW, tx)
        });
        let key = s.windows.registry.entries()[0].key.clone();
        assert_eq!(viewer_note(&s, &key), PathBuf::from("Welcome.md"));
    }

    #[test]
    fn links_in_a_viewer_navigate_the_viewer_or_focus_the_one_showing_the_note() {
        let dir = vault(&[
            ("Welcome.md", "# Welcome"),
            ("A.md", "# A\n[[B]]"),
            ("B.md", "# B"),
            ("C.md", "# C"),
        ]);
        let mut s = state_in(&dir);
        let a = s.open_note_window(Path::new("A.md")).unwrap();
        let tabs = s.kernel.buffers.buffers.len();
        let url = vault_url_for(&s, "A.md", "B");
        in_window(&mut s, &a, |s, tx| s.handle_viewer_link(&a, &url, tx));
        assert_eq!(viewer_note(&s, &a), PathBuf::from("B.md"));
        assert_eq!(
            s.kernel.buffers.buffers.len(),
            tabs,
            "the main window is untouched"
        );

        // A link to a note another viewer shows focuses that viewer instead.
        let c = s.open_note_window(Path::new("C.md")).unwrap();
        let url = vault_url_for(&s, "A.md", "C");
        in_window(&mut s, &a, |s, tx| s.handle_viewer_link(&a, &url, tx));
        assert_eq!(viewer_note(&s, &a), PathBuf::from("B.md"));
        assert_eq!(viewer_note(&s, &c), PathBuf::from("C.md"));
    }

    #[test]
    fn following_a_link_gives_the_window_a_fresh_editor_for_the_new_note() {
        let dir = vault(&[
            ("Welcome.md", "# Welcome"),
            ("A.md", "# A\n[[B]]"),
            ("B.md", "# B"),
        ]);
        let mut s = state_in(&dir);
        // B is open in a tab, so its buffer is there for a keystroke right after the click.
        s.open_note(Path::new("B.md"), None);
        let a = s.open_note_window(Path::new("A.md")).unwrap();
        s.set_window_mode(&a, doc_storage::config::ViewMode::Preview);
        let url = vault_url_for(&s, "A.md", "B");
        in_window(&mut s, &a, |s, tx| s.handle_viewer_link(&a, &url, tx));
        assert_eq!(viewer_note(&s, &a), PathBuf::from("B.md"));

        // Typed at once (before any poll): the keystroke goes into B's text, not A's.
        {
            let edit = s.window_edit_mut(&a).unwrap();
            let typed = format!("{}!", edit.text);
            edit.replace_text_recorded(typed);
        }
        s.on_window_editor_changed(&a);
        s.poll();
        let b = s.kernel.buffers.position_by_id("B.md").unwrap();
        assert_eq!(s.kernel.buffers.buffers[b].content, "# B!");
        assert_eq!(
            s.window_mode(&a),
            doc_storage::config::ViewMode::Preview,
            "the window's mode is kept"
        );

        // Undo takes back only the keystroke: A's text never becomes an undo step of B's.
        s.window_edit_mut(&a).unwrap().undo();
        s.on_window_editor_changed(&a);
        let b = s.kernel.buffers.position_by_id("B.md").unwrap();
        assert_eq!(s.kernel.buffers.buffers[b].content, "# B");
        s.window_edit_mut(&a).unwrap().undo();
        s.on_window_editor_changed(&a);
        let b = s.kernel.buffers.position_by_id("B.md").unwrap();
        assert_eq!(s.kernel.buffers.buffers[b].content, "# B");
        s.kernel.flush_all_dirty();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("B.md")).unwrap(),
            "# B"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("A.md")).unwrap(),
            "# A\n[[B]]"
        );
    }

    #[test]
    fn a_link_to_the_windows_own_note_keeps_its_editor_and_undo() {
        let dir = vault(&[("Welcome.md", "# Welcome"), ("A.md", "# A\n[[A#A]]")]);
        let mut s = state_in(&dir);
        let a = s.open_note_window(Path::new("A.md")).unwrap();
        {
            let edit = s.window_edit_mut(&a).unwrap();
            let typed = format!("{}!", edit.text);
            edit.replace_text_recorded(typed);
        }
        s.on_window_editor_changed(&a);
        let url = vault_url_for(&s, "A.md", "A#A");
        in_window(&mut s, &a, |s, tx| s.handle_viewer_link(&a, &url, tx));
        assert_eq!(viewer_note(&s, &a), PathBuf::from("A.md"));
        // The keystroke is still there to undo.
        s.window_edit_mut(&a).unwrap().undo();
        s.on_window_editor_changed(&a);
        let idx = s.kernel.buffers.position_by_id("A.md").unwrap();
        assert_eq!(s.kernel.buffers.buffers[idx].content, "# A\n[[A#A]]");
    }

    /// The URL the preview gives a wikilink to `target` in `from`.
    fn vault_url_for(s: &AppState, from: &str, target: &str) -> String {
        let doc = s
            .kernel
            .prepare_markdown(Path::new(from), &format!("[[{target}]]"));
        let md = doc
            .segments
            .iter()
            .find_map(|seg| match seg {
                doc_markdown::PreviewSegment::MarkdownChunk { markdown, .. } => {
                    Some(markdown.clone())
                }
                _ => None,
            })
            .unwrap();
        let start = md.find("](").unwrap() + 2;
        let end = md[start..].find(')').unwrap() + start;
        md[start..end].trim_matches(['<', '>']).to_owned()
    }

    #[test]
    fn checkboxes_in_a_window_change_the_windows_note() {
        let dir = vault(&[
            ("Welcome.md", "# Welcome\n- [ ] main task"),
            ("Tasks.md", "# Tasks\n- [ ] one"),
        ]);
        let mut s = state_in(&dir);
        let key = s.open_note_window(Path::new("Tasks.md")).unwrap();
        toggle_first_task(&mut s, "Tasks.md");
        let idx = s.kernel.buffers.position_by_id("Tasks.md").unwrap();
        let buf = &s.kernel.buffers.buffers[idx];
        assert_eq!(buf.content, "# Tasks\n- [x] one");
        assert!(buf.dirty, "saved by autosave, like any edit");
        assert_eq!(s.windows.editors[&key].view.edit.text, buf.content);
        assert!(
            s.active_buffer()
                .unwrap()
                .content
                .contains("- [ ] main task"),
            "the active tab is untouched"
        );

        // With the note open in a background tab too, both places take the edit.
        s.open_note(Path::new("Tasks.md"), None);
        s.open_note(Path::new("Welcome.md"), None);
        toggle_first_task(&mut s, "Tasks.md");
        let idx = s.kernel.buffers.position_by_id("Tasks.md").unwrap();
        let buf = &s.kernel.buffers.buffers[idx];
        assert_eq!(buf.content, "# Tasks\n- [ ] one");
        assert_eq!(s.tab_views["Tasks.md"].edit.text, buf.content);
        assert_eq!(s.windows.editors[&key].view.edit.text, buf.content);
        assert_eq!(s.active_buffer().unwrap().id, "Welcome.md");

        // A note in conflict with the disk is not edited from a preview.
        s.kernel.buffers.buffers[idx].conflict_on_disk = true;
        toggle_first_task(&mut s, "Tasks.md");
        let buf = &s.kernel.buffers.buffers[idx];
        assert_eq!(buf.content, "# Tasks\n- [ ] one");
    }

    fn toggle_first_task(s: &mut AppState, note: &str) {
        let src = s.viewer_source(Path::new(note)).unwrap();
        let (md, map) = src
            .prepared
            .segments
            .iter()
            .find_map(|seg| match seg {
                doc_markdown::PreviewSegment::MarkdownChunk { markdown, task_map } => {
                    Some((markdown.clone(), task_map.clone()))
                }
                _ => None,
            })
            .unwrap();
        let offset = md.find("[ ]").or_else(|| md.find("[x]")).unwrap();
        s.toggle_viewer_checkbox(Path::new(note), &md, &map, offset);
    }

    /// Feed the app the events the disk watcher sends, as `poll` would.
    fn disk_events(s: &mut AppState, events: Vec<doc_storage::watcher::DiskEvent>) {
        let outcome = s.kernel.apply_disk_events_with(events, |_| None);
        s.apply_disk_outcome(outcome);
        s.sync_window_editors();
        s.sync_viewer_docs();
    }

    #[test]
    fn viewers_follow_notes_renamed_outside_the_app() {
        use doc_storage::watcher::DiskEvent;
        let dir = vault(&[("Welcome.md", "# Welcome"), ("Plan.md", "# Plan\nbody")]);
        let mut s = state_in(&dir);
        let key = s.open_note_window(Path::new("Plan.md")).unwrap();
        std::fs::create_dir(dir.path().join("Archive")).unwrap();
        std::fs::rename(
            dir.path().join("Plan.md"),
            dir.path().join("Archive/Plan.md"),
        )
        .unwrap();
        // `rename(2)` reaches the app as a removal plus a modification of the new name.
        disk_events(
            &mut s,
            vec![
                DiskEvent::Removed(PathBuf::from("Plan.md")),
                DiskEvent::Modified(PathBuf::from("Archive/Plan.md")),
                DiskEvent::TreeChanged,
            ],
        );
        assert_eq!(viewer_note(&s, &key), PathBuf::from("Archive/Plan.md"));
        assert!(s.viewer_source(Path::new("Archive/Plan.md")).is_some());

        // A removal with no new note of the same text closes the window.
        std::fs::remove_file(dir.path().join("Archive/Plan.md")).unwrap();
        std::fs::write(dir.path().join("Other.md"), "# Something else").unwrap();
        disk_events(
            &mut s,
            vec![
                DiskEvent::Removed(PathBuf::from("Archive/Plan.md")),
                DiskEvent::Created(PathBuf::from("Other.md")),
            ],
        );
        assert!(s.windows.registry.get(&key).is_none());
    }

    #[test]
    fn notes_with_the_same_text_are_not_taken_for_a_rename() {
        use doc_storage::watcher::DiskEvent;
        let template = "# Daily\n- [ ] ";
        let dir = vault(&[("Welcome.md", "# Welcome"), ("Mon.md", template)]);
        let mut s = state_in(&dir);
        let key = s.open_note_window(Path::new("Mon.md")).unwrap();
        // Mon.md goes; two notes with its text appear (a branch switch, say).
        std::fs::remove_file(dir.path().join("Mon.md")).unwrap();
        std::fs::write(dir.path().join("Tue.md"), template).unwrap();
        std::fs::write(dir.path().join("Wed.md"), template).unwrap();
        disk_events(
            &mut s,
            vec![
                DiskEvent::Removed(PathBuf::from("Mon.md")),
                DiskEvent::Created(PathBuf::from("Tue.md")),
                DiskEvent::Created(PathBuf::from("Wed.md")),
            ],
        );
        assert!(
            s.windows.registry.get(&key).is_none(),
            "an ambiguous match closes the window"
        );

        // Two notes with the same text go, only one of them shown, and one reappears:
        // the shown one may be the note that was deleted, so it is not followed.
        std::fs::write(dir.path().join("Thu.md"), "# Same").unwrap();
        std::fs::write(dir.path().join("Fri.md"), "# Same").unwrap();
        disk_events(
            &mut s,
            vec![
                DiskEvent::Created(PathBuf::from("Thu.md")),
                DiskEvent::Created(PathBuf::from("Fri.md")),
            ],
        );
        let key = s.open_note_window(Path::new("Thu.md")).unwrap();
        std::fs::remove_file(dir.path().join("Thu.md")).unwrap();
        std::fs::rename(dir.path().join("Fri.md"), dir.path().join("Sat.md")).unwrap();
        disk_events(
            &mut s,
            vec![
                DiskEvent::Removed(PathBuf::from("Thu.md")),
                DiskEvent::Removed(PathBuf::from("Fri.md")),
                DiskEvent::Modified(PathBuf::from("Sat.md")),
            ],
        );
        assert!(s.windows.registry.get(&key).is_none());

        // A blank note is never matched either.
        std::fs::write(dir.path().join("Empty.md"), "").unwrap();
        disk_events(&mut s, vec![DiskEvent::Created(PathBuf::from("Empty.md"))]);
        let key = s.open_note_window(Path::new("Empty.md")).unwrap();
        std::fs::rename(dir.path().join("Empty.md"), dir.path().join("Blank.md")).unwrap();
        disk_events(
            &mut s,
            vec![
                DiskEvent::Removed(PathBuf::from("Empty.md")),
                DiskEvent::Modified(PathBuf::from("Blank.md")),
            ],
        );
        assert!(s.windows.registry.get(&key).is_none());
    }

    #[test]
    fn viewer_links_only_open_notes_of_the_vault() {
        let dir = vault(&[
            ("Welcome.md", "# Welcome"),
            ("A.md", "# A"),
            ("data.txt", "- [ ] x"),
        ]);
        let mut s = state_in(&dir);
        let a = s.open_note_window(Path::new("A.md")).unwrap();
        for url in ["vault://note/data.txt", "vault://note/Missing.md"] {
            in_window(&mut s, &a, |s, tx| s.handle_viewer_link(&a, url, tx));
            assert_eq!(viewer_note(&s, &a), PathBuf::from("A.md"), "{url}");
        }
        assert!(!s.viewer_docs.contains_key("data.txt"));
    }

    #[test]
    fn an_outside_edit_to_a_windows_unsaved_note_is_a_conflict() {
        use doc_storage::watcher::DiskEvent;
        let dir = vault(&[
            ("Welcome.md", "# Welcome"),
            ("Tasks.md", "# Tasks\n- [ ] one"),
        ]);
        let mut s = state_in(&dir);
        s.open_note_window(Path::new("Tasks.md"));
        toggle_first_task(&mut s, "Tasks.md");
        // Edited outside the app before the toggle was saved.
        let outside = "# Tasks\n- [ ] one\n- [ ] added outside";
        std::fs::write(dir.path().join("Tasks.md"), outside).unwrap();
        disk_events(&mut s, vec![DiskEvent::Modified(PathBuf::from("Tasks.md"))]);
        let idx = s.kernel.buffers.position_by_id("Tasks.md").unwrap();
        assert!(s.kernel.buffers.buffers[idx].conflict_on_disk);
        // Autosave leaves a conflicted note alone.
        s.kernel.flush_all_dirty();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Tasks.md")).unwrap(),
            outside
        );
    }

    #[test]
    fn disk_changes_refresh_a_window() {
        use doc_storage::watcher::DiskEvent;
        let dir = vault(&[("Welcome.md", "# Welcome"), ("Plan.md", "# Plan")]);
        let mut s = state_in(&dir);
        let key = s.open_note_window(Path::new("Plan.md")).unwrap();
        std::fs::write(dir.path().join("Plan.md"), "# Plan v2").unwrap();
        disk_events(&mut s, vec![DiskEvent::Modified(PathBuf::from("Plan.md"))]);
        assert_eq!(s.windows.editors[&key].view.edit.text, "# Plan v2");
    }

    /// A link to a heading or block in a note window lands there, as in the main window.
    #[test]
    fn links_in_a_window_go_to_their_heading_or_block() {
        let dir = vault(&[
            ("Doc.md", "# Doc\n\nSee [[#Later]].\n\n## Later\n\nText\n"),
            ("Pricing.md", "# Pricing\n\n## C# tips\n\nRose. ^q3\n"),
        ]);
        let mut s = state_in(&dir);
        let key = s.open_note_window(Path::new("Doc.md")).unwrap();
        let cursor_line = |s: &AppState, key: &str| {
            let edit = &s.windows.editors.get(key).unwrap().view.edit;
            edit.text[..edit.focus].matches('\n').count() + 1
        };
        in_window(&mut s, &key, |s, tx| {
            s.handle_viewer_link(&key, "vault://note/Doc.md#Later", tx)
        });
        assert_eq!(cursor_line(&s, &key), 5);
        in_window(&mut s, &key, |s, tx| {
            s.handle_viewer_link(&key, "vault://note/Pricing.md#%5Eq3", tx)
        });
        assert_eq!(viewer_note(&s, &key), PathBuf::from("Pricing.md"));
        assert_eq!(cursor_line(&s, &key), 5);
        in_window(&mut s, &key, |s, tx| {
            s.handle_viewer_link(&key, "vault://note/Pricing.md#C%23%20tips", tx)
        });
        assert_eq!(cursor_line(&s, &key), 3, "a heading with # in it");
    }
}
