//! Editor windows: a note edited in a window of its own.
//!
//! Every note window has an open buffer, which is the note's one copy of the text. It is a tab
//! as well, or open only for its windows (`in_tab` false). Each place that edits a note (its
//! tab and each of its windows) has its own [`TabViewState`]: its own cursor, selection,
//! scroll and undo history. An edit in one place goes to the buffer at once, and every other
//! place takes it in with `amend_text`, which keeps its cursor where it was in the text.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use doc_kernel::{AUTOSAVE_DEBOUNCE, DocumentBuffer};
use doc_plugin_api::PluginEvent;
use doc_storage::config::ViewMode;
use rune::{TextEdit, Tx};

use super::{AppState, TabViewState};
use crate::windows::WindowContent;

/// One editor window's own view of its note.
pub struct WindowEditor {
    /// The note it edits (kept in step with the window, which follows renames).
    pub note: PathBuf,
    pub view: TabViewState,
    pub mode: ViewMode,
    /// The editor's share of the width in Split.
    pub split_ratio: f32,
}

pub type WindowEditors = crate::window_kinds::WindowStates<WindowEditor>;

/// Where a change to a note's text was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditFrom<'a> {
    /// Typed in the note's tab.
    Tab,
    /// Typed in the editor window with this key.
    Window(&'a str),
    /// Made by the app (a checkbox in a preview, a plugin, an agent): every place takes it in.
    Elsewhere,
}

impl AppState {
    /// The note windows, by key, with the note each shows.
    pub(crate) fn note_windows(&self) -> Vec<(String, PathBuf)> {
        self.windows
            .registry
            .entries()
            .iter()
            .filter_map(|e| match &e.content {
                WindowContent::NoteViewer { note } => Some((e.key.clone(), note.clone())),
                _ => None,
            })
            .collect()
    }

    /// Whether a window edits `note`.
    pub fn note_has_window(&self, note: &Path) -> bool {
        self.note_windows().iter().any(|(_, n)| n == note)
    }

    /// Open `note` in an editor window, or focus the one showing it. Its tab, if it has one,
    /// stays.
    pub fn open_note_window(&mut self, note: &Path) -> Option<String> {
        if !self.kernel.index.contains_note(note) {
            self.set_status(format!("Not a note in this vault: {}", note.display()));
            return None;
        }
        let key = self.open_window(WindowContent::NoteViewer {
            note: note.to_path_buf(),
        });
        self.sync_window_editors();
        // A window opened from the tab starts where the tab's cursor is.
        let id = doc_storage::normalize_slash_path(note);
        if let (Some(tab), Some(win)) = (
            self.tab_views
                .get(&id)
                .map(|v| (v.edit.focus, v.edit.anchor)),
            self.windows.editors.get_mut(&key),
        ) && win.view.edit.focus == 0
            && win.view.edit.anchor == 0
        {
            win.view.edit.focus = tab.0;
            win.view.edit.anchor = tab.1;
        }
        Some(key)
    }

    /// Open the main window's active note in an editor window, keeping its tab.
    pub fn open_active_note_window(&mut self) {
        match self.active_buffer().map(|b| b.rel_path.clone()) {
            Some(note) => {
                self.open_note_window(&note);
            }
            None => self.set_status("Open a note first"),
        }
    }

    /// A tab was dragged off the tab strip: its note moves into a window, and the tab goes.
    pub fn tear_out_tab(&mut self, id: &str) {
        let Some(idx) = self.kernel.buffers.position_by_id(id) else {
            return;
        };
        let note = self.kernel.buffers.buffers[idx].rel_path.clone();
        if self.open_note_window(&note).is_none() {
            return;
        }
        self.detach_tab(id);
    }

    /// Take the tab `id` out of the tab strip, keeping its note open for its windows.
    fn detach_tab(&mut self, id: &str) {
        let Some(idx) = self.kernel.buffers.position_by_id(id) else {
            return;
        };
        if self.kernel.buffers.detach(idx).is_none() {
            return;
        }
        self.tab_views.remove(id);
        self.after_tabs_changed();
    }

    /// Put a window's note back in a tab of the main window (activating it), and close the
    /// window.
    pub fn open_window_note_in_main(&mut self, key: &str, tx: &mut Tx) {
        let Some(note) = self.windows.editors.get(key).map(|w| w.note.clone()) else {
            return;
        };
        // Hand the window's cursor to the tab.
        let cursor = self
            .windows
            .editors
            .get(key)
            .map(|w| (w.view.edit.focus, w.view.edit.anchor));
        self.open_note(&note, None);
        let id = doc_storage::normalize_slash_path(&note);
        if let (Some((focus, anchor)), Some(view)) = (cursor, self.tab_views.get_mut(&id)) {
            view.edit.focus = focus.min(view.edit.text.len());
            view.edit.anchor = anchor.min(view.edit.text.len());
        }
        self.close_window(key);
        self.sync_window_editors();
        tx.focus_window(crate::windows::MAIN_WINDOW);
    }

    /// Bring the editor windows' state in step with the windows and the buffers: every note
    /// window has a buffer and a view showing the buffer's text, and a buffer open only for
    /// windows that are gone is saved and closed. Cheap when nothing changed, so `poll` calls
    /// it every frame. Returns whether anything changed.
    pub fn sync_window_editors(&mut self) -> bool {
        let windows = self.note_windows();
        let mut changed = false;

        changed |= !self
            .windows
            .editors
            .take_closed(windows.iter().map(|(k, _)| k.as_str()))
            .is_empty();

        for (key, note) in &windows {
            let Some(idx) = self.ensure_window_buffer(note) else {
                continue;
            };
            let text = &self.kernel.buffers.buffers[idx].content;
            match self.windows.editors.get_mut(key) {
                Some(w) => {
                    // The window followed a rename.
                    if &w.note != note {
                        w.note = note.clone();
                        changed = true;
                    }
                    if &w.view.edit.text != text {
                        w.view.edit.amend_text(text.clone());
                        changed = true;
                    }
                }
                None => {
                    self.windows.editors.insert(
                        key.clone(),
                        WindowEditor {
                            note: note.clone(),
                            view: TabViewState::new(text),
                            mode: ViewMode::Split,
                            split_ratio: 0.5,
                        },
                    );
                    changed = true;
                }
            }
        }

        changed |= self.close_unwindowed_buffers(&windows);
        changed
    }

    /// The buffer of a note shown in a window, opened (not as a tab) if it isn't open.
    pub(super) fn ensure_window_buffer(&mut self, note: &Path) -> Option<usize> {
        if let Some(idx) = self.kernel.buffers.position_by_path(note) {
            return Some(idx);
        }
        // A note that is gone (or never was one) is not read again on every poll.
        if !self.kernel.index.contains_note(note) {
            return None;
        }
        let store = self.kernel.store.clone()?;
        let (content, hash) = store.read_note(note).ok()?;
        self.kernel
            .sync_tracker
            .record_saved(note.to_path_buf(), hash);
        self.kernel.index.upsert_note(note.to_path_buf(), &content);
        let prepared = self.prepare_document_for(note, &content);
        let buf = DocumentBuffer::new(note.to_path_buf(), content, prepared);
        let (id, title) = (buf.id.clone(), buf.title.clone());
        let idx = self.kernel.buffers.push_window_only(buf);
        self.kernel.events.emit(PluginEvent::NoteOpened {
            rel_path: id,
            title,
        });
        Some(idx)
    }

    /// Save and close buffers open only for windows that are gone. One that can't be saved
    /// (or is in conflict with disk) stays open, so its edits aren't lost: it becomes a tab.
    fn close_unwindowed_buffers(&mut self, windows: &[(String, PathBuf)]) -> bool {
        // Diagram windows edit their notes' buffers too.
        let diagram_notes = self.diagram_notes();
        let orphans: Vec<String> = self
            .kernel
            .buffers
            .buffers
            .iter()
            .filter(|b| {
                !b.in_tab
                    && !windows.iter().any(|(_, n)| n == &b.rel_path)
                    && !diagram_notes.contains(&b.rel_path)
            })
            .map(|b| b.id.clone())
            .collect();
        if orphans.is_empty() {
            return false;
        }
        for id in orphans {
            // The index and plugins catch up with what was typed before the note closes.
            self.flush_note_update(&id);
            let Some(idx) = self.kernel.buffers.position_by_id(&id) else {
                continue;
            };
            let conflict = self.kernel.buffers.buffers[idx].conflict_on_disk;
            let saved = !conflict && self.kernel.save_buffer(idx).is_ok();
            if saved {
                self.kernel.buffers.close_index(idx);
            } else {
                // Keep the edits where they can be seen and resolved.
                let content = self.kernel.buffers.buffers[idx].content.clone();
                let active = self.kernel.buffers.active().map(|b| b.id.clone());
                if let Some(at) = self.kernel.buffers.attach(idx) {
                    self.tab_views
                        .entry(id.clone())
                        .or_insert_with(|| TabViewState::new(&content));
                    if let Some(active) = active {
                        self.kernel.buffers.select_by_id(&active);
                    }
                    let _ = at;
                }
                self.set_status(format!(
                    "{id} has unsaved edits that couldn't be saved: kept open in a tab"
                ));
            }
        }
        self.after_tabs_changed();
        true
    }

    /// After tabs were added, closed or moved out of the tab strip.
    fn after_tabs_changed(&mut self) {
        self.sync_viewer_docs();
        self.recompute_find_matches();
        self.kernel.events.emit(PluginEvent::ActiveNoteChanged {
            rel_path: self.active_buffer().map(|b| b.id.clone()),
        });
        self.sync_plugins_after_change();
        self.save_current_session();
    }

    /// The text edit of window `key`'s editor, for its `CodeEditor`.
    pub fn window_edit_mut(&mut self, key: &str) -> Option<&mut TextEdit> {
        self.windows.editors.get_mut(key).map(|w| &mut w.view.edit)
    }

    /// Run `f` as if window `key`'s editor were the one being edited: editing helpers
    /// (`active_edit_mut`, formatting, smart Enter, indenting) act on it.
    pub fn in_window_editor<R>(&mut self, key: &str, f: impl FnOnce(&mut Self) -> R) -> R {
        let previous = self.windows.editing.replace(key.to_owned());
        let out = f(self);
        self.windows.editing = previous;
        out
    }

    /// Window `key`'s editor changed its text: it goes to the note's buffer, and to every
    /// other place showing the note.
    pub fn on_window_editor_changed(&mut self, key: &str) {
        self.window_editor_changed(key, false);
    }

    /// Typing in window `key`'s editor: as [`Self::on_window_editor_changed`], with the
    /// whole-note work waiting for a pause (see `state::typing`).
    pub fn on_window_editor_typed(&mut self, key: &str, tx: &mut Tx) {
        if self.window_editor_changed(key, true) {
            tx.wake_after(super::typing::NOTE_UPDATE_DELAY + Duration::from_millis(5));
        }
    }

    /// True when the text went to a note's buffer.
    fn window_editor_changed(&mut self, key: &str, typed: bool) -> bool {
        // The window's own note: it follows a rename at once, before the next sync updates
        // `w.note`, so a keystroke right after a rename still reaches the buffer.
        let Some(note) = self
            .windows
            .registry
            .get(key)
            .and_then(|e| match &e.content {
                WindowContent::NoteViewer { note } => Some(note.clone()),
                _ => None,
            })
        else {
            return false;
        };
        let Some(w) = self.windows.editors.get_mut(key) else {
            return false;
        };
        w.note = note.clone();
        let Some(idx) = self.kernel.buffers.position_by_path(&note) else {
            return false;
        };
        let w = &self.windows.editors[key];
        let (text, focus, anchor) = (
            w.view.edit.text.clone(),
            w.view.edit.focus,
            w.view.edit.anchor,
        );
        if typed {
            self.note_text_typed(idx, text, (focus, anchor), EditFrom::Window(key));
        } else {
            self.note_text_edited(idx, text, (focus, anchor), EditFrom::Window(key));
        }
        true
    }

    /// Set a note's text from app code (not typed in one of its places): every place that
    /// shows it takes the change in as an undo step of its own.
    pub fn set_note_text(&mut self, idx: usize, text: String) {
        let cursor = {
            let b = &self.kernel.buffers.buffers[idx];
            (b.cursor_byte, b.selection_anchor)
        };
        self.note_text_edited(idx, text, cursor, EditFrom::Elsewhere);
    }

    /// Record a change to buffer `idx`'s text, made in `from`, and pass it to every other
    /// place showing the note. `cursor` is the tab's (focus, anchor) when the tab made it.
    pub(crate) fn note_text_edited(
        &mut self,
        idx: usize,
        text: String,
        (focus, anchor): (usize, usize),
        from: EditFrom<'_>,
    ) {
        let id = self.kernel.buffers.buffers[idx].id.clone();
        self.forget_pending_note_update(&id);
        let rel_path = self.kernel.buffers.buffers[idx].rel_path.clone();
        self.kernel.index.upsert_note(rel_path.clone(), &text);
        let (words, chars) = doc_storage::word_and_char_count(&text);
        let now = Instant::now();
        {
            let buf = &mut self.kernel.buffers.buffers[idx];
            buf.content = text;
            // The buffer's cursor is the tab's (it is what the session and status bar show).
            if from == EditFrom::Tab {
                buf.cursor_byte = focus;
                buf.selection_anchor = anchor;
            }
            buf.dirty = true;
            buf.last_edit_at = Some(now);
        }
        self.prepare_buffer_at(idx);
        self.sync_note_views(idx, from);
        if from != EditFrom::Tab {
            self.follow_tab_cursor(idx);
        }

        self.kernel.events.emit(PluginEvent::NoteChanged {
            rel_path: id,
            word_count: words,
            char_count: chars,
        });
        self.schedule_wake(
            super::WakeKind::Note,
            now + AUTOSAVE_DEBOUNCE + Duration::from_millis(25),
        );
        if self.find.open {
            self.recompute_find_matches();
        }
        self.schedule_plugins_after_edit();
    }

    /// Give every place showing buffer `idx`'s note, but the one the change came `from`, the
    /// buffer's text.
    /// After a change made elsewhere than the tab, the buffer's cursor (the tab's) moves
    /// with the tab's view, or, with no view, onto a character boundary of the new text: a
    /// stale offset would land past the end or inside a character.
    pub(crate) fn follow_tab_cursor(&mut self, idx: usize) {
        let buf = &self.kernel.buffers.buffers[idx];
        let (focus, anchor) = match self.tab_views.get(&buf.id) {
            Some(view) if view.edit.text == buf.content => (view.edit.focus, view.edit.anchor),
            _ => (buf.cursor_byte, buf.selection_anchor),
        };
        let buf = &mut self.kernel.buffers.buffers[idx];
        buf.cursor_byte = doc_markdown::editor_ops::snap_char_boundary(&buf.content, focus);
        buf.selection_anchor = doc_markdown::editor_ops::snap_char_boundary(&buf.content, anchor);
    }

    pub(crate) fn sync_note_views(&mut self, idx: usize, from: EditFrom<'_>) {
        let buf = &self.kernel.buffers.buffers[idx];
        let (id, note, text) = (buf.id.clone(), buf.rel_path.clone(), buf.content.clone());
        let except = match from {
            EditFrom::Window(key) => Some(key),
            _ => None,
        };
        if from != EditFrom::Tab
            && let Some(view) = self.tab_views.get_mut(&id)
            && view.edit.text != text
        {
            view.edit.amend_text(text.clone());
        }
        for (key, w) in self.windows.editors.iter_mut() {
            if Some(key.as_str()) != except && w.note == note && w.view.edit.text != text {
                w.view.edit.amend_text(text.clone());
            }
        }
    }

    /// A command run in editor window `key`. Returns whether the window handled it; the rest
    /// run as app commands.
    pub(crate) fn note_window_command(&mut self, key: &str, command_id: &str) -> bool {
        use doc_kernel::core_commands::*;
        match command_id {
            id if super::formatting::is_format_command(id) => {
                self.in_window_editor(key, |s| s.run_format_command(id));
            }
            VIEW_EDITOR => self.set_window_mode(key, ViewMode::Editor),
            VIEW_SPLIT => self.set_window_mode(key, ViewMode::Split),
            VIEW_PREVIEW => self.set_window_mode(key, ViewMode::Preview),
            CYCLE_VIEW_MODE => {
                let next = self.window_mode(key).cycle();
                self.set_window_mode(key, next);
            }
            SAVE_ACTIVE_NOTE => self.save_window_note(key),
            // The window's note, not the main window's active tab.
            RELOAD_ACTIVE_FROM_DISK | OVERWRITE_ACTIVE_TO_DISK => {
                let idx = self
                    .windows
                    .editors
                    .get(key)
                    .and_then(|w| self.kernel.buffers.position_by_path(&w.note));
                if let Some(idx) = idx {
                    if command_id == RELOAD_ACTIVE_FROM_DISK {
                        self.reload_note_from_disk(idx);
                    } else {
                        self.overwrite_note_to_disk(idx);
                    }
                }
            }
            // Find works on the main window's tab; from a window it would take the keyboard
            // away to another window. Not yet in editor windows.
            OPEN_FIND | OPEN_FIND_REPLACE => {}
            _ => return false,
        }
        true
    }

    /// Save window `key`'s note now.
    pub fn save_window_note(&mut self, key: &str) {
        let Some(note) = self.windows.editors.get(key).map(|w| w.note.clone()) else {
            return;
        };
        let Some(idx) = self.kernel.buffers.position_by_path(&note) else {
            return;
        };
        if self.kernel.buffers.buffers[idx].conflict_on_disk {
            self.set_status(
                "This note changed on disk: Reload from Disk or Keep Mine to resolve it",
            );
            return;
        }
        if let Err(e) = self.kernel.save_buffer(idx) {
            self.set_status(format!("Save failed: {e}"));
        }
    }

    /// Window `key`'s editor scrolled: its layout handle needs to know which line is at the top.
    pub fn window_editor_scrolled(&mut self, key: &str, offset: [f32; 2]) {
        if let Some(w) = self.windows.editors.get_mut(key) {
            w.view.layout_handle.set_scroll_offset(offset);
        }
    }

    /// Set the editor's share of window `key`'s width in Split.
    pub fn set_window_split(&mut self, key: &str, ratio: f32) {
        if let Some(w) = self.windows.editors.get_mut(key) {
            w.split_ratio = ratio.clamp(0.1, 0.9);
        }
    }

    /// Set window `key`'s Editor / Split / Preview.
    pub fn set_window_mode(&mut self, key: &str, mode: ViewMode) {
        if let Some(w) = self.windows.editors.get_mut(key) {
            w.mode = mode;
        }
    }

    /// The mode of window `key`'s editor.
    pub fn window_mode(&self, key: &str) -> ViewMode {
        self.windows
            .editors
            .get(key)
            .map(|w| w.mode)
            .unwrap_or(ViewMode::Preview)
    }
}

#[cfg(test)]
mod tests {
    use doc_kernel::core_commands;
    use doc_storage::config::AppConfig;
    use rune::{Env, Runtime, el};
    use tempfile::TempDir;

    use super::*;

    fn vault(notes: &[(&str, &str)]) -> TempDir {
        let dir = TempDir::new().unwrap();
        for (name, text) in notes {
            std::fs::write(dir.path().join(name), text).unwrap();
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

    /// Type `text` at the end of window `key`'s editor, as its `CodeEditor` would.
    fn type_in_window(s: &mut AppState, key: &str, text: &str) {
        let edit = s.window_edit_mut(key).unwrap();
        let end = edit.text.len();
        edit.text.push_str(text);
        edit.focus = end + text.len();
        edit.anchor = edit.focus;
        s.on_window_editor_changed(key);
    }

    fn type_in_tab(s: &mut AppState, at: usize, text: &str) {
        let edit = s.active_edit_mut().unwrap();
        edit.text.insert_str(at, text);
        edit.focus = at + text.len();
        edit.anchor = edit.focus;
        s.on_active_buffer_changed();
    }

    fn buffer_text(s: &AppState, id: &str) -> String {
        let idx = s.kernel.buffers.position_by_id(id).unwrap();
        s.kernel.buffers.buffers[idx].content.clone()
    }

    #[test]
    fn a_tab_and_a_window_share_the_note_live() {
        let dir = vault(&[("Welcome.md", "# Welcome\n\nhello")]);
        let mut s = state_in(&dir);
        let key = s.open_note_window(Path::new("Welcome.md")).unwrap();

        // Typed in the window: the buffer and the tab have it at once.
        type_in_window(&mut s, &key, " world");
        assert_eq!(buffer_text(&s, "Welcome.md"), "# Welcome\n\nhello world");
        assert_eq!(
            s.tab_views["Welcome.md"].edit.text,
            "# Welcome\n\nhello world"
        );
        assert!(s.active_buffer().unwrap().dirty);

        // Typed in the tab, before the window's cursor: the window's cursor stays on the
        // same text.
        let window_cursor = s.windows.editors[&key].view.edit.focus;
        type_in_tab(&mut s, 0, "> ");
        assert_eq!(
            s.windows.editors[&key].view.edit.text,
            "> # Welcome\n\nhello world"
        );
        assert_eq!(s.windows.editors[&key].view.edit.focus, window_cursor + 2);

        // One save writes it.
        s.kernel.flush_all_dirty();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Welcome.md")).unwrap(),
            "> # Welcome\n\nhello world"
        );
    }

    #[test]
    fn typing_in_a_window_shares_the_text_now_and_indexes_after_a_pause() {
        let dir = vault(&[("Welcome.md", "# Welcome\n"), ("Other.md", "# Other\n")]);
        let mut s = state_in(&dir);
        let key = s.open_note_window(Path::new("Welcome.md")).unwrap();
        let typed = |s: &mut AppState, text: &str| {
            let edit = s.window_edit_mut(&key).unwrap();
            edit.text.push_str(text);
            edit.focus = edit.text.len();
            edit.anchor = edit.focus;
            in_window(s, &key, |s, tx| s.on_window_editor_typed(&key, tx));
        };
        typed(&mut s, "[[Other]]");
        let outgoing = |s: &AppState| s.kernel.index.outgoing_for(Path::new("Welcome.md")).len();
        // The buffer and the tab have every key at once.
        assert_eq!(buffer_text(&s, "Welcome.md"), "# Welcome\n[[Other]]");
        assert_eq!(s.tab_views["Welcome.md"].edit.text, "# Welcome\n[[Other]]");
        // The index waits for the pause.
        assert_eq!(outgoing(&s), 0);
        assert!(s.poll_note_updates(true));
        assert_eq!(outgoing(&s), 1);

        // Closing a window-only note runs a pending update first.
        let key2 = s.open_note_window(Path::new("Other.md")).unwrap();
        let edit = s.window_edit_mut(&key2).unwrap();
        edit.text.push_str("[[Welcome]]");
        in_window(&mut s, &key2, |s, tx| s.on_window_editor_typed(&key2, tx));
        assert!(
            s.kernel
                .index
                .outgoing_for(Path::new("Other.md"))
                .is_empty()
        );
        in_window(&mut s, &key2, |s, tx| {
            s.execute_command(core_commands::CLOSE_ACTIVE_TAB, tx)
        });
        s.sync_window_editors();
        assert!(s.kernel.buffers.position_by_id("Other.md").is_none());
        assert_eq!(s.kernel.index.outgoing_for(Path::new("Other.md")).len(), 1);
        assert!(s.pending_note_updates.is_empty());
    }

    #[test]
    fn undo_in_a_place_undoes_the_last_change_it_shows() {
        let dir = vault(&[("Welcome.md", "a")]);
        let mut s = state_in(&dir);
        let key = s.open_note_window(Path::new("Welcome.md")).unwrap();
        type_in_window(&mut s, &key, "b");
        assert_eq!(s.tab_views["Welcome.md"].edit.text, "ab");
        s.active_edit_mut().unwrap().undo();
        s.on_active_buffer_changed();
        assert_eq!(buffer_text(&s, "Welcome.md"), "a");
        assert_eq!(s.windows.editors[&key].view.edit.text, "a");
    }

    #[test]
    fn tearing_a_tab_out_moves_its_note_into_a_window() {
        let dir = vault(&[("Welcome.md", "# Welcome"), ("Plan.md", "# Plan")]);
        let mut s = state_in(&dir);
        s.open_note(Path::new("Plan.md"), None);
        let tabs = s.kernel.buffers.tab_count();
        type_in_tab(&mut s, 6, " draft");

        s.tear_out_tab("Plan.md");
        assert_eq!(s.kernel.buffers.tab_count(), tabs - 1, "the tab went");
        assert_eq!(s.active_buffer().unwrap().id, "Welcome.md");
        let (key, _) = s.note_windows().into_iter().next().unwrap();
        let w = &s.windows.editors[&key];
        assert_eq!(w.view.edit.text, "# Plan draft", "unsaved edits come along");
        assert_eq!(w.view.edit.focus, 12, "and so does the cursor");
        let session = s.kernel.config.sessions.values().next().unwrap();
        assert!(
            !session.open_tabs.contains(&PathBuf::from("Plan.md")),
            "a window's note isn't saved as a tab"
        );

        // Back in the main window: a tab again, and the window closes.
        in_window(&mut s, &key, |s, tx| s.open_window_note_in_main(&key, tx));
        assert_eq!(s.kernel.buffers.tab_count(), tabs);
        assert_eq!(s.active_buffer().unwrap().id, "Plan.md");
        assert_eq!(s.tab_views["Plan.md"].edit.text, "# Plan draft");
        assert!(s.windows.registry.get(&key).is_none());
        assert!(s.windows.editors.is_empty());
    }

    #[test]
    fn closing_a_window_saves_its_note_and_closes_it_if_it_has_no_tab() {
        let dir = vault(&[("Welcome.md", "# Welcome"), ("Plan.md", "# Plan")]);
        let mut s = state_in(&dir);
        let key = s.open_note_window(Path::new("Plan.md")).unwrap();
        type_in_window(&mut s, &key, "\nmore");
        in_window(&mut s, &key, |s, tx| {
            s.execute_command(core_commands::CLOSE_ACTIVE_TAB, tx)
        });
        s.sync_window_editors();
        assert!(s.kernel.buffers.position_by_id("Plan.md").is_none());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Plan.md")).unwrap(),
            "# Plan\nmore"
        );
    }

    #[test]
    fn a_window_that_cant_save_hands_its_edits_to_a_tab() {
        let dir = vault(&[("Welcome.md", "# Welcome"), ("Plan.md", "# Plan")]);
        let mut s = state_in(&dir);
        let key = s.open_note_window(Path::new("Plan.md")).unwrap();
        type_in_window(&mut s, &key, " mine");
        let idx = s.kernel.buffers.position_by_id("Plan.md").unwrap();
        s.kernel.buffers.buffers[idx].conflict_on_disk = true;
        s.close_window(&key);
        s.sync_window_editors();
        let idx = s.kernel.buffers.position_by_id("Plan.md").unwrap();
        assert!(s.kernel.buffers.buffers[idx].in_tab);
        assert_eq!(s.tab_views["Plan.md"].edit.text, "# Plan mine");
        assert_eq!(
            s.active_buffer().unwrap().id,
            "Welcome.md",
            "not taken over"
        );
    }

    #[test]
    fn toolbar_commands_format_the_window_or_tab_they_run_in() {
        let dir = vault(&[
            ("Welcome.md", "Welcome\nbody"),
            ("Plan.md", "first\nsecond"),
        ]);
        let mut s = state_in(&dir);
        s.open_note(Path::new("Welcome.md"), None);
        let key = s.open_note_window(Path::new("Plan.md")).unwrap();
        {
            let edit = s.window_edit_mut(&key).unwrap();
            edit.anchor = 0;
            edit.focus = 12;
        }
        in_window(&mut s, &key, |s, tx| {
            s.execute_command(core_commands::FORMAT_NUMBERED_LIST, tx)
        });
        assert_eq!(buffer_text(&s, "Plan.md"), "1. first\n2. second");
        in_window(&mut s, &key, |s, tx| {
            s.execute_command(core_commands::FORMAT_QUOTE, tx)
        });
        assert_eq!(buffer_text(&s, "Plan.md"), "> 1. first\n> 2. second");
        assert_eq!(buffer_text(&s, "Welcome.md"), "Welcome\nbody");

        // The main window's tab: a heading, toggled off again, then a divider below it.
        let id = s.active_buffer().unwrap().id.clone();
        assert_eq!(id, "Welcome.md");
        {
            let edit = &mut s.tab_views.get_mut(&id).unwrap().edit;
            edit.anchor = 3;
            edit.focus = 3;
        }
        in_window(&mut s, crate::windows::MAIN_WINDOW, |s, tx| {
            s.execute_command(core_commands::FORMAT_HEADING_2, tx)
        });
        assert_eq!(buffer_text(&s, "Welcome.md"), "## Welcome\nbody");
        in_window(&mut s, crate::windows::MAIN_WINDOW, |s, tx| {
            s.execute_command(core_commands::INSERT_DIVIDER, tx)
        });
        assert_eq!(buffer_text(&s, "Welcome.md"), "## Welcome\n\n---\n\nbody");
        // One undo step per command.
        s.tab_views.get_mut(&id).unwrap().edit.undo();
        assert_eq!(
            s.tab_views[&id].edit.text, "## Welcome\nbody",
            "undo takes back the divider only"
        );
        assert_eq!(buffer_text(&s, "Plan.md"), "> 1. first\n> 2. second");
    }

    #[test]
    fn formatting_is_refused_in_preview_and_kept_in_range() {
        let dir = vault(&[("Welcome.md", "Welcome"), ("Plan.md", "```\nx\n```")]);
        let mut s = state_in(&dir);
        s.open_note(Path::new("Welcome.md"), None);
        s.kernel.config.view_mode = ViewMode::Preview;
        in_window(&mut s, crate::windows::MAIN_WINDOW, |s, tx| {
            s.execute_command(core_commands::FORMAT_HEADING_1, tx)
        });
        assert_eq!(
            buffer_text(&s, "Welcome.md"),
            "Welcome",
            "not changed out of sight"
        );
        assert!(s.status_message.is_some());

        // A whole line selected inside a code block: the selection stays inside the text.
        let key = s.open_note_window(Path::new("Plan.md")).unwrap();
        {
            let edit = s.window_edit_mut(&key).unwrap();
            edit.anchor = 4;
            edit.focus = 6;
        }
        in_window(&mut s, &key, |s, tx| {
            s.execute_command(core_commands::FORMAT_CODE_BLOCK, tx)
        });
        assert_eq!(buffer_text(&s, "Plan.md"), "x");
        let edit = s.window_edit_mut(&key).unwrap();
        assert!(edit.anchor <= 1 && edit.focus <= 1);

        // In Preview, the window refuses it too.
        s.set_window_mode(&key, ViewMode::Preview);
        in_window(&mut s, &key, |s, tx| {
            s.execute_command(core_commands::FORMAT_BULLET_LIST, tx)
        });
        assert_eq!(buffer_text(&s, "Plan.md"), "x");
    }

    #[test]
    fn editing_commands_in_a_window_act_on_its_note() {
        let dir = vault(&[("Welcome.md", "# Welcome"), ("Plan.md", "word")]);
        let mut s = state_in(&dir);
        let key = s.open_note_window(Path::new("Plan.md")).unwrap();
        {
            let edit = s.window_edit_mut(&key).unwrap();
            edit.anchor = 0;
            edit.focus = 4;
        }
        in_window(&mut s, &key, |s, tx| {
            s.execute_command(core_commands::FORMAT_BOLD, tx)
        });
        assert_eq!(buffer_text(&s, "Plan.md"), "**word**");
        assert_eq!(
            buffer_text(&s, "Welcome.md"),
            "# Welcome",
            "the tab is untouched"
        );

        in_window(&mut s, &key, |s, tx| {
            s.execute_command(core_commands::VIEW_PREVIEW, tx)
        });
        assert_eq!(s.window_mode(&key), ViewMode::Preview);
        assert_eq!(
            s.view_mode(),
            ViewMode::Split,
            "the main window's mode stays"
        );

        in_window(&mut s, &key, |s, tx| {
            s.execute_command(core_commands::SAVE_ACTIVE_NOTE, tx)
        });
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Plan.md")).unwrap(),
            "**word**"
        );
    }

    /// `name`'s tab typed in, then changed on disk by another app.
    fn conflicted_tab(s: &mut AppState, dir: &TempDir, name: &str) {
        s.open_note(Path::new(name), None);
        type_in_tab(s, 0, "mine ");
        std::fs::write(dir.path().join(name), "theirs").unwrap();
        let idx = s.kernel.buffers.position_by_id(name).unwrap();
        s.kernel.buffers.buffers[idx].conflict_on_disk = true;
    }

    fn on_disk(dir: &TempDir, name: &str) -> String {
        std::fs::read_to_string(dir.path().join(name)).unwrap()
    }

    #[test]
    fn switching_tabs_or_saving_never_writes_over_a_disk_conflict() {
        let dir = vault(&[("Welcome.md", "# Welcome"), ("Plan.md", "# Plan")]);
        let mut s = state_in(&dir);
        conflicted_tab(&mut s, &dir, "Plan.md");

        // Switching away leaves both versions and the conflict.
        s.select_tab("Welcome.md");
        assert_eq!(on_disk(&dir, "Plan.md"), "theirs");
        let idx = s.kernel.buffers.position_by_id("Plan.md").unwrap();
        assert!(s.kernel.buffers.buffers[idx].conflict_on_disk);

        // Cmd/Ctrl+S refuses; Keep Mine overwrites.
        s.select_tab("Plan.md");
        in_window(&mut s, crate::windows::MAIN_WINDOW, |s, tx| {
            s.execute_command(core_commands::SAVE_ACTIVE_NOTE, tx)
        });
        assert_eq!(on_disk(&dir, "Plan.md"), "theirs");
        assert!(s.kernel.buffers.buffers[idx].conflict_on_disk);
        in_window(&mut s, crate::windows::MAIN_WINDOW, |s, tx| {
            s.execute_command(core_commands::OVERWRITE_ACTIVE_TO_DISK, tx)
        });
        assert_eq!(on_disk(&dir, "Plan.md"), "mine # Plan");
        assert!(!s.kernel.buffers.buffers[idx].conflict_on_disk);

        // A note with no conflict still saves on Cmd/Ctrl+S.
        type_in_tab(&mut s, 0, "more ");
        in_window(&mut s, crate::windows::MAIN_WINDOW, |s, tx| {
            s.execute_command(core_commands::SAVE_ACTIVE_NOTE, tx)
        });
        assert_eq!(on_disk(&dir, "Plan.md"), "more mine # Plan");
    }

    #[test]
    fn reload_and_keep_mine_act_on_the_note_of_the_window_they_run_in() {
        let dir = vault(&[("Welcome.md", "# Welcome"), ("Plan.md", "# Plan")]);
        let mut s = state_in(&dir);
        conflicted_tab(&mut s, &dir, "Welcome.md");
        let key = s.open_note_window(Path::new("Plan.md")).unwrap();
        type_in_window(&mut s, &key, " draft");
        std::fs::write(dir.path().join("Plan.md"), "# Plan from disk").unwrap();
        let plan = s.kernel.buffers.position_by_id("Plan.md").unwrap();
        s.kernel.buffers.buffers[plan].conflict_on_disk = true;

        // Reload in Plan's window reloads Plan, not the main window's tab.
        in_window(&mut s, &key, |s, tx| {
            s.execute_command(core_commands::RELOAD_ACTIVE_FROM_DISK, tx)
        });
        assert_eq!(buffer_text(&s, "Plan.md"), "# Plan from disk");
        assert_eq!(
            s.windows.editors[&key].view.edit.text, "# Plan from disk",
            "the window has the disk's text at once"
        );
        assert_eq!(buffer_text(&s, "Welcome.md"), "mine # Welcome");
        let welcome = s.kernel.buffers.position_by_id("Welcome.md").unwrap();
        assert!(s.kernel.buffers.buffers[welcome].conflict_on_disk);

        // Keep Mine in the window writes Plan only.
        type_in_window(&mut s, &key, "!");
        let plan = s.kernel.buffers.position_by_id("Plan.md").unwrap();
        s.kernel.buffers.buffers[plan].conflict_on_disk = true;
        in_window(&mut s, &key, |s, tx| {
            s.execute_command(core_commands::OVERWRITE_ACTIVE_TO_DISK, tx)
        });
        assert_eq!(on_disk(&dir, "Plan.md"), "# Plan from disk!");
        assert_eq!(on_disk(&dir, "Welcome.md"), "theirs");

        // From a window that edits no note they wait for the main window, where the note
        // they act on is seen.
        let capture = s.open_window(crate::windows::WindowContent::QuickCapture);
        in_window(&mut s, &capture, |s, tx| {
            s.execute_command(core_commands::OVERWRITE_ACTIVE_TO_DISK, tx)
        });
        assert_eq!(on_disk(&dir, "Welcome.md"), "theirs");
        assert!(s.windows.pending_main_command.is_some());
    }

    #[test]
    fn a_window_follows_its_note_through_a_rename() {
        let dir = vault(&[("Welcome.md", "# Welcome"), ("Plan.md", "# Plan")]);
        let mut s = state_in(&dir);
        let key = s.open_note_window(Path::new("Plan.md")).unwrap();
        type_in_window(&mut s, &key, " edit");
        s.kernel.flush_all_dirty();
        s.commit_tree_rename("Plan.md", "Roadmap");
        // Typed before the next sync: still reaches the renamed note.
        type_in_window(&mut s, &key, "?");
        assert_eq!(buffer_text(&s, "Roadmap.md"), "# Plan edit?");
        s.sync_window_editors();
        assert_eq!(s.windows.editors[&key].note, PathBuf::from("Roadmap.md"));
        type_in_window(&mut s, &key, "!");
        assert_eq!(buffer_text(&s, "Roadmap.md"), "# Plan edit?!");
    }

    #[test]
    fn switching_vaults_saves_a_windows_edits() {
        let a = vault(&[("Welcome.md", "# Welcome"), ("Plan.md", "# Plan")]);
        let b = vault(&[("Welcome.md", "# Welcome B")]);
        let mut s = state_in(&a);
        let key = s.open_note_window(Path::new("Plan.md")).unwrap();
        type_in_window(&mut s, &key, " kept");
        s.open_vault_path(b.path().to_path_buf());
        assert_eq!(
            std::fs::read_to_string(a.path().join("Plan.md")).unwrap(),
            "# Plan kept"
        );
        s.sync_window_editors();
        assert!(s.windows.editors.is_empty());
        assert!(s.kernel.buffers.position_by_id("Plan.md").is_none());
    }
}
