//! Note viewer windows: what they show, and acting on the note they show.
//!
//! A viewer shows its note's open tab when there is one, so it follows edits as you type.
//! Otherwise it shows a copy read from disk, kept in [`AppState::viewer_docs`] and refreshed
//! when the note changes on disk or previews are rebuilt. Links and checkboxes in a viewer act
//! on the viewer's own note, never on the main window's active tab.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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
    /// Open a viewer window for `note` (vault-relative), or focus the one showing it.
    pub fn open_note_window(&mut self, note: &Path) -> Option<String> {
        if !self.kernel.index.contains_note(note) {
            self.set_status(format!("Not a note in this vault: {}", note.display()));
            return None;
        }
        let key = self.open_window(WindowContent::NoteViewer {
            note: note.to_path_buf(),
        });
        self.sync_viewer_docs();
        Some(key)
    }

    /// Open the main window's active note in a viewer window.
    pub fn open_active_note_window(&mut self) {
        match self.active_buffer().map(|b| b.rel_path.clone()) {
            Some(note) => {
                self.open_note_window(&note);
            }
            None => self.set_status("Open a note first"),
        }
    }

    /// A tab was dragged off the tab strip: show its note in a viewer window.
    pub fn tear_out_tab(&mut self, id: &str) {
        let note = self
            .kernel
            .buffers
            .buffers
            .iter()
            .find(|b| b.id == id)
            .map(|b| b.rel_path.clone());
        if let Some(note) = note {
            self.open_note_window(&note);
        }
    }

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
        let Some(action) = parse_vault_url(url) else {
            self.open_external_link(url, tx);
            return;
        };
        let target = match action {
            VaultLinkAction::OpenNote { rel_path, .. } => rel_path,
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
                        created
                    }
                    Err(e) => {
                        self.set_status(format!("Could not create note: {e}"));
                        return;
                    }
                }
            }
        };
        if tx.mods().primary() {
            self.open_note_window(&target);
        } else {
            self.show_note_in_window(key, &target, tx);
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
            .entries()
            .iter()
            .find(|e| e.key != key && e.content.shows_same_as(&content))
        {
            tx.focus_window(other.key.clone());
            return;
        }
        if let Some(entry) = self.windows.get_mut(key) {
            entry.content = content;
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
        let Some(raw) = self.shown_note_text(note) else {
            return;
        };
        let Some((updated, _)) =
            toggle_checkbox_in_segment(&raw, segment_markdown, task_map, open_bracket_offset)
        else {
            return;
        };
        match self.kernel.buffers.position_by_path(note) {
            Some(idx) if self.kernel.buffers.active_index == Some(idx) => {
                let id = self.kernel.buffers.buffers[idx].id.clone();
                if let Some(view) = self.tab_views.get_mut(&id) {
                    view.edit.replace_text_recorded(&updated);
                }
                self.on_active_buffer_changed();
            }
            Some(idx) => {
                let id = self.kernel.buffers.buffers[idx].id.clone();
                let _ = self.kernel.write_note_text(note, &updated);
                if let Some(view) = self.tab_views.get_mut(&id) {
                    view.edit.replace_text_recorded(&updated);
                }
                self.prepare_buffer_at(idx);
                if let Some(tx) = &self.autosave_wake_tx {
                    let _ = tx.send(
                        Instant::now() + doc_kernel::AUTOSAVE_DEBOUNCE + Duration::from_millis(25),
                    );
                }
                self.schedule_plugins_after_edit();
            }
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
        match &s.windows.get(key).unwrap().content {
            WindowContent::NoteViewer { note } => note.clone(),
            other => panic!("not a viewer: {other:?}"),
        }
    }

    #[test]
    fn a_viewer_reads_a_note_without_opening_a_tab() {
        let dir = vault(&[("Welcome.md", "# Welcome"), ("Other.md", "# Other\n\nBody")]);
        let mut s = state_in(&dir);
        let tabs = s.kernel.buffers.buffers.len();
        let key = s.open_note_window(Path::new("Other.md")).unwrap();
        assert_eq!(s.kernel.buffers.buffers.len(), tabs, "no tab is opened");
        let src = s.viewer_source(Path::new("Other.md")).unwrap();
        assert_eq!(src.id, "Other.md");
        assert!(s.viewer_docs.contains_key("Other.md"));

        // Opening the note in a tab makes the viewer follow the tab; the disk copy goes.
        s.open_note(Path::new("Other.md"), None);
        assert!(s.sync_viewer_docs());
        assert!(s.viewer_docs.is_empty());
        assert!(s.viewer_source(Path::new("Other.md")).is_some());

        // Closing the tab brings the disk copy back; closing the window drops it.
        s.close_tab("Other.md");
        s.sync_viewer_docs();
        assert!(s.viewer_docs.contains_key("Other.md"));
        s.close_window(&key);
        s.sync_viewer_docs();
        assert!(s.viewer_docs.is_empty());
    }

    #[test]
    fn a_viewer_in_the_next_vault_shows_that_vaults_note() {
        let a = vault(&[("Welcome.md", "# Welcome"), ("Other.md", "# From A")]);
        let b = vault(&[("Welcome.md", "# Welcome"), ("Other.md", "# From B")]);
        let mut s = state_in(&a);
        s.open_note_window(Path::new("Other.md")).unwrap();
        assert_eq!(s.viewer_docs["Other.md"].content, "# From A");

        s.open_vault_path(b.path().to_path_buf());
        assert!(s.viewer_docs.is_empty());
        s.open_note_window(Path::new("Other.md")).unwrap();
        assert_eq!(s.viewer_docs["Other.md"].content, "# From B");
    }

    #[test]
    fn reverting_an_agent_change_updates_or_closes_viewers() {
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
        s.open_note_window(Path::new("Edited.md")).unwrap();
        let created = s.open_note_window(Path::new("Created.md")).unwrap();

        s.agent_revert_change(Path::new("Edited.md"));
        assert_eq!(s.viewer_docs["Edited.md"].content, "# Before");

        s.agent_revert_change(Path::new("Created.md"));
        assert!(s.windows.get(&created).is_none());
        assert!(!s.viewer_docs.contains_key("Created.md"));
    }

    #[test]
    fn notes_outside_the_vault_do_not_open_a_viewer() {
        let dir = vault(&[("Welcome.md", "# Welcome")]);
        let mut s = state_in(&dir);
        assert!(s.open_note_window(Path::new("Missing.md")).is_none());
        assert!(s.windows.is_empty());
    }

    #[test]
    fn the_command_opens_the_active_note() {
        let dir = vault(&[("Welcome.md", "# Welcome")]);
        let mut s = state_in(&dir);
        in_window(&mut s, crate::windows::MAIN_WINDOW, |s, tx| {
            s.execute_command(doc_kernel::core_commands::OPEN_NOTE_WINDOW, tx)
        });
        let key = s.windows.entries()[0].key.clone();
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
    fn checkboxes_in_a_viewer_change_the_viewers_note() {
        let dir = vault(&[
            ("Welcome.md", "# Welcome\n- [ ] main task"),
            ("Tasks.md", "# Tasks\n- [ ] one"),
        ]);
        let mut s = state_in(&dir);
        s.open_note_window(Path::new("Tasks.md"));
        toggle_first_task(&mut s, "Tasks.md");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Tasks.md")).unwrap(),
            "# Tasks\n- [x] one",
            "with no tab the change goes to disk"
        );
        assert!(
            s.active_buffer()
                .unwrap()
                .content
                .contains("- [ ] main task"),
            "the active tab is untouched"
        );
        let shown = &s.viewer_docs["Tasks.md"].content;
        assert!(shown.contains("- [x] one"));

        // With the note open in a background tab, the tab takes the edit.
        s.open_note(Path::new("Tasks.md"), None);
        s.open_note(Path::new("Welcome.md"), None);
        toggle_first_task(&mut s, "Tasks.md");
        let idx = s.kernel.buffers.position_by_id("Tasks.md").unwrap();
        let buf = &s.kernel.buffers.buffers[idx];
        assert_eq!(buf.content, "# Tasks\n- [ ] one");
        assert!(buf.dirty);
        assert_eq!(s.tab_views["Tasks.md"].edit.text, buf.content);
        assert_eq!(s.active_buffer().unwrap().id, "Welcome.md");

        // A tab in conflict with the disk is not edited from a viewer.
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
        assert!(s.windows.get(&key).is_none());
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
            s.windows.get(&key).is_none(),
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
        assert!(s.windows.get(&key).is_none());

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
        assert!(s.windows.get(&key).is_none());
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
    fn a_checkbox_never_overwrites_an_outside_edit() {
        let dir = vault(&[
            ("Welcome.md", "# Welcome"),
            ("Tasks.md", "# Tasks\n- [ ] one"),
        ]);
        let mut s = state_in(&dir);
        s.open_note_window(Path::new("Tasks.md"));
        // Edited outside the app; the watcher has not reported it yet.
        let outside = "# Tasks\n- [ ] one\n- [ ] added outside";
        std::fs::write(dir.path().join("Tasks.md"), outside).unwrap();
        toggle_first_task(&mut s, "Tasks.md");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Tasks.md")).unwrap(),
            outside
        );
        assert_eq!(
            s.viewer_docs["Tasks.md"].content, outside,
            "the viewer reloads"
        );
        // Toggling again, on the fresh copy, works.
        toggle_first_task(&mut s, "Tasks.md");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Tasks.md")).unwrap(),
            "# Tasks\n- [x] one\n- [ ] added outside"
        );
    }

    #[test]
    fn disk_changes_refresh_a_viewer() {
        let dir = vault(&[("Welcome.md", "# Welcome"), ("Plan.md", "# Plan")]);
        let mut s = state_in(&dir);
        s.open_note_window(Path::new("Plan.md"));
        std::fs::write(dir.path().join("Plan.md"), "# Plan v2").unwrap();
        s.reload_viewer_docs(&[PathBuf::from("Plan.md")], true);
        assert_eq!(s.viewer_docs["Plan.md"].content, "# Plan v2");
    }
}
