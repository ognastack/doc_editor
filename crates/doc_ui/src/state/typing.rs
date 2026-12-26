//! Typing in the editor: the cheap part of an edit runs on every keystroke, the whole-note part
//! (index, preview, plugins) once typing pauses.
//!
//! Re-indexing the note, preparing its preview and telling plugins cost a few milliseconds on
//! a long note, and on every keystroke they added up to a visible lag. While keys come in,
//! the buffer keeps its text, cursor and dirty state (so autosave and find stay exact) and the
//! editor's link colours are moved along with the text; the rest waits until
//! [`NOTE_UPDATE_DELAY`] has passed without a keystroke.

use std::time::{Duration, Instant};

use rune::Tx;

use super::AppState;
use super::note_windows::EditFrom;

/// How long typing must pause before the note is re-indexed and its preview prepared.
pub const NOTE_UPDATE_DELAY: Duration = Duration::from_millis(150);

impl AppState {
    /// The tab's editor text changed from typing: as [`Self::on_active_buffer_changed`], with
    /// the whole-note work waiting for a pause (see the module docs).
    pub fn on_active_buffer_typed(&mut self, tx: &mut Tx) {
        if let Some(key) = self.windows.editing.clone() {
            self.on_window_editor_typed(&key, tx);
            return;
        }
        let Some(idx) = self.kernel.buffers.active_index else {
            return;
        };
        let id = self.kernel.buffers.buffers[idx].id.clone();
        let Some((text, focus, anchor)) = self
            .tab_views
            .get(&id)
            .map(|v| (v.edit.text.clone(), v.edit.focus, v.edit.anchor))
        else {
            return;
        };
        self.note_text_typed(idx, text, (focus, anchor), EditFrom::Tab);
        tx.wake_after(NOTE_UPDATE_DELAY + Duration::from_millis(5));
    }

    /// Typing changed buffer `idx`'s text in `from`. What must be exact now happens now: the
    /// buffer's text, cursor and dirty state (so autosave and find see every key), the other
    /// places showing the note, and the link colours, moved along with the text. The index,
    /// preview and plugins wait for [`Self::poll_note_updates`].
    pub(crate) fn note_text_typed(
        &mut self,
        idx: usize,
        text: String,
        (focus, anchor): (usize, usize),
        from: EditFrom<'_>,
    ) {
        let now = Instant::now();
        let id = {
            let buf = &mut self.kernel.buffers.buffers[idx];
            shift_wikilinks(&mut buf.prepared.wikilinks, &buf.content, &text);
            buf.content = text;
            if from == EditFrom::Tab {
                buf.cursor_byte = focus;
                buf.selection_anchor = anchor;
            }
            buf.dirty = true;
            buf.last_edit_at = Some(now);
            buf.id.clone()
        };
        self.sync_note_views(idx, from);
        if from != EditFrom::Tab {
            self.follow_tab_cursor(idx);
        }
        self.schedule_wake(
            super::WakeKind::Note,
            now + doc_kernel::AUTOSAVE_DEBOUNCE + Duration::from_millis(25),
        );
        if self.find.open {
            self.recompute_find_matches();
        }
        let due = now + NOTE_UPDATE_DELAY;
        match self.pending_note_updates.iter_mut().find(|(p, _)| *p == id) {
            Some(entry) => entry.1 = due,
            None => self.pending_note_updates.push((id, due)),
        }
    }

    /// Run the deferred whole-note work for notes whose typing has paused (all of them with
    /// `force`). True when something ran.
    pub fn poll_note_updates(&mut self, force: bool) -> bool {
        if self.pending_note_updates.is_empty() {
            return false;
        }
        let now = Instant::now();
        let (due, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending_note_updates)
            .into_iter()
            .partition(|(_, at)| force || *at <= now);
        self.pending_note_updates = waiting;
        for (id, _) in &due {
            self.update_note_after_edit(id);
        }
        !due.is_empty()
    }

    /// Everything outside the editor that follows a note's text: the index, the preview, the
    /// plugins' word counts and blocks.
    pub(super) fn update_note_after_edit(&mut self, id: &str) {
        let Some(idx) = self.kernel.buffers.buffers.iter().position(|b| b.id == id) else {
            return;
        };
        let rel_path = self.kernel.buffers.buffers[idx].rel_path.clone();
        let text = self.kernel.buffers.buffers[idx].content.clone();
        self.kernel.index.upsert_note(rel_path, &text);
        let (words, chars) = doc_storage::word_and_char_count(&text);
        self.prepare_buffer_at(idx);
        self.kernel
            .events
            .emit(doc_plugin_api::PluginEvent::NoteChanged {
                rel_path: id.to_owned(),
                word_count: words,
                char_count: chars,
            });
        self.schedule_plugins_after_edit();
    }

    /// Run `id`'s pending update now, if it has one: the note is about to close.
    pub(super) fn flush_note_update(&mut self, id: &str) {
        if self.pending_note_updates.iter().any(|(p, _)| p == id) {
            self.forget_pending_note_update(id);
            self.update_note_after_edit(id);
        }
    }

    /// A preview checkbox of `id` was clicked. The click names a task of the preview as last
    /// prepared; while typing waits for its pause the text has moved on, and the same task
    /// number may be another line. Then the preview is brought up to date and the click is
    /// refused (the user clicks again, on what they now see). Returns whether it was stale.
    pub(super) fn preview_click_is_stale(&mut self, id: &str) -> bool {
        if !self.pending_note_updates.iter().any(|(p, _)| p == id) {
            return false;
        }
        self.flush_note_update(id);
        self.set_status("The preview was catching up with your typing: click the checkbox again");
        true
    }

    /// Drop a pending update for `id`: it is about to be done in full.
    pub(super) fn forget_pending_note_update(&mut self, id: &str) {
        self.pending_note_updates.retain(|(p, _)| p != id);
    }
}

/// Keep link positions right while the full parse waits: links before the changed bytes stay,
/// links after them move by the change in length, and a link the change touches is dropped
/// (it is found again once typing pauses).
fn shift_wikilinks(links: &mut Vec<doc_markdown::ParsedWikilink>, old: &str, new: &str) {
    if links.is_empty() || old == new {
        return;
    }
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let max_suffix = a.len().min(b.len()) - prefix;
    let suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(max_suffix)
        .take_while(|(x, y)| x == y)
        .count();
    let old_end = a.len() - suffix;
    let new_end = b.len() - suffix;
    links.retain_mut(|link| {
        let r = &mut link.byte_range;
        if r.end <= prefix {
            true
        } else if r.start >= old_end {
            r.start = r.start - old_end + new_end;
            r.end = r.end - old_end + new_end;
            new.is_char_boundary(r.start) && new.is_char_boundary(r.end) && r.end <= new.len()
        } else {
            false
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links(text: &str) -> Vec<doc_markdown::ParsedWikilink> {
        doc_markdown::parse_wikilinks(text)
    }

    fn shifted(old: &str, new: &str) -> Vec<String> {
        let mut l = links(old);
        shift_wikilinks(&mut l, old, new);
        l.iter()
            .map(|w| new[w.byte_range.clone()].to_owned())
            .collect()
    }

    #[test]
    fn links_follow_the_text_while_typing() {
        let old = "See [[A]] then [[B]] and [[C]].";
        // Typing before a link moves it; links before the edit stay.
        assert_eq!(
            shifted(old, "See [[A]] then xx [[B]] and [[C]]."),
            ["[[A]]", "[[B]]", "[[C]]"]
        );
        // Deleting moves the later links back.
        assert_eq!(
            shifted(old, "See [[A]] [[B]] and [[C]]."),
            ["[[A]]", "[[B]]", "[[C]]"]
        );
        // An edit inside a link drops just that link until the full parse.
        assert_eq!(
            shifted(old, "See [[A]] then [[Bx]] and [[C]]."),
            ["[[A]]", "[[C]]"]
        );
        // Multi-byte text before the links moves them all.
        assert_eq!(
            shifted(old, "Séé [[A]] then [[B]] and [[C]]."),
            ["[[A]]", "[[B]]", "[[C]]"]
        );
        assert_eq!(shifted(old, old), ["[[A]]", "[[B]]", "[[C]]"]);
    }

    #[test]
    fn repeated_characters_do_not_confuse_the_shift() {
        let old = "aaaa [[X]]";
        assert_eq!(shifted(old, "aaaaa [[X]]"), ["[[X]]"]);
        assert_eq!(shifted(old, "aaa [[X]]"), ["[[X]]"]);
        assert_eq!(shifted(old, ""), Vec::<String>::new());
    }

    #[test]
    fn a_checkbox_clicked_before_the_preview_caught_up_toggles_nothing() {
        use std::path::Path;

        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("Note.md"), "- [ ] Old\n").unwrap();
        let mut s = AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s.open_note(Path::new("Note.md"), None);
        let chunk = |s: &AppState| match &s.active_buffer().unwrap().prepared.segments[0] {
            doc_markdown::PreviewSegment::MarkdownChunk { markdown, task_map } => {
                (markdown.clone(), task_map.clone())
            }
            other => panic!("{other:?}"),
        };
        // The preview shows Old as its first task; a task is typed above it.
        let (md, map) = chunk(&s);
        let old_box = md.find("[ ]").unwrap();
        let typed = "- [ ] New\n- [ ] Old\n".to_owned();
        s.active_edit_mut().unwrap().replace_text(&typed);
        let idx = s.kernel.buffers.active_index.unwrap();
        s.note_text_typed(idx, typed.clone(), (10, 10), EditFrom::Tab);

        // Old's checkbox, clicked in the preview still on screen.
        s.toggle_preview_checkbox(&md, &map, old_box);
        assert_eq!(
            s.active_buffer().unwrap().content,
            typed,
            "New is not ticked"
        );
        assert!(s.pending_note_updates.is_empty(), "the preview caught up");

        // Clicked again on the fresh preview: Old.
        let (md, map) = chunk(&s);
        let old_box = md.rfind("[ ]").unwrap();
        s.toggle_preview_checkbox(&md, &map, old_box);
        assert_eq!(s.active_buffer().unwrap().content, "- [ ] New\n- [x] Old\n");
    }

    #[test]
    fn renaming_right_after_typing_keeps_what_was_typed_in_the_index() {
        use std::path::Path;

        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("Note.md"), "Start ").unwrap();
        std::fs::write(dir.path().join("Other.md"), "# Other\n").unwrap();
        let mut s = AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s.open_note(Path::new("Note.md"), None);
        let idx = s.kernel.buffers.active_index.unwrap();
        let typed = "Start [[Other]]".to_owned();
        s.active_edit_mut().unwrap().replace_text(&typed);
        s.note_text_typed(idx, typed, (15, 15), EditFrom::Tab);
        s.commit_tree_rename("Note.md", "Renamed.md");
        assert!(s.pending_note_updates.is_empty());
        assert_eq!(
            s.kernel.index.outgoing_for(Path::new("Renamed.md")).len(),
            1,
            "the typed link is indexed under the new name"
        );
    }

    #[test]
    fn typing_updates_the_text_now_and_the_index_after_a_pause() {
        use rune::{Env, Key, KeyEvent, Mods, Runtime};
        use std::path::Path;

        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("Note.md"), "Start ").unwrap();
        std::fs::write(dir.path().join("Other.md"), "# Other\n").unwrap();
        let mut s = AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s.open_note(Path::new("Note.md"), None);
        let edit = s.active_edit_mut().unwrap();
        edit.anchor = 6;
        edit.focus = 6;
        edit.focused = true;
        let mut rt = Runtime::new(
            s,
            crate::views::shell::app_view,
            (900.0, 600.0),
            Env::default(),
        );
        rt.frame(0.0);
        for ch in "[[Other]]".chars() {
            rt.key(KeyEvent {
                key: Key::Text(ch.to_string()),
                mods: Mods::default(),
            });
            rt.frame(0.016);
        }
        let outgoing = |s: &AppState| s.kernel.index.outgoing_for(Path::new("Note.md")).len();
        let s = &mut rt.state;
        // The buffer has every key at once, so autosave and find see the real text.
        assert_eq!(s.active_buffer().unwrap().content, "Start [[Other]]");
        assert!(s.active_buffer().unwrap().dirty);
        // The whole-note work waits for the pause.
        assert_eq!(outgoing(s), 0);
        assert_eq!(s.pending_note_updates.len(), 1);
        assert!(!s.poll_note_updates(false), "not due yet");
        assert!(s.poll_note_updates(true));
        assert_eq!(outgoing(s), 1);
        assert_eq!(s.active_buffer().unwrap().prepared.wikilinks.len(), 1);
        assert!(s.pending_note_updates.is_empty());
    }
}
