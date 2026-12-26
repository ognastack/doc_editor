use doc_markdown::editor_ops::{
    Selection, byte_offset_to_line_col, find_all_matches, indent_lines, insert_markdown_link,
    replace_all_matches, replace_match, smart_enter_list, toggle_inline_wrap,
};
use rune::Tx;

use super::AppState;
use rune::TextEdit;
use std::ops::Range;
use std::path::PathBuf;

/// What a search is over: the query, its options and the note. Replace's "no more matches"
/// holds only while these stay the same.
pub type FindScope = (String, bool, bool, Option<PathBuf>);

impl AppState {
    pub fn insert_text_in_active(&mut self, snippet: &str) {
        let Some(edit) = self.active_edit_mut() else {
            return;
        };
        let sel = Selection {
            start: edit.anchor,
            end: edit.focus,
        }
        .normalized(&edit.text);
        let mut updated = String::with_capacity(edit.text.len() + snippet.len());
        updated.push_str(&edit.text[..sel.start]);
        updated.push_str(snippet);
        updated.push_str(&edit.text[sel.end..]);
        let new_pos = sel.start + snippet.len();
        edit.replace_text_recorded(&updated);
        edit.anchor = new_pos;
        edit.focus = new_pos;
        self.on_active_buffer_changed();
    }

    pub fn apply_format_wrap(&mut self, marker: &str) {
        let Some(edit) = self.active_edit_mut() else {
            return;
        };
        let sel = Selection {
            start: edit.anchor,
            end: edit.focus,
        };
        let res = toggle_inline_wrap(&edit.text, sel, marker);
        edit.replace_text_recorded(&res.text);
        edit.anchor = res.selection.start;
        edit.focus = res.selection.end;
        self.on_active_buffer_changed();
    }

    pub fn apply_insert_link(&mut self) {
        let Some(edit) = self.active_edit_mut() else {
            return;
        };
        let sel = Selection {
            start: edit.anchor,
            end: edit.focus,
        };
        let res = insert_markdown_link(&edit.text, sel);
        edit.replace_text_recorded(&res.text);
        edit.anchor = res.selection.start;
        edit.focus = res.selection.end;
        self.on_active_buffer_changed();
    }

    pub fn try_smart_enter(&mut self) -> bool {
        let Some(edit) = self.active_edit_mut() else {
            return false;
        };
        if edit.anchor != edit.focus {
            return false;
        }
        let Some(res) = smart_enter_list(&edit.text, edit.focus) else {
            return false;
        };
        edit.replace_text_recorded(&res.text);
        edit.anchor = res.selection.start;
        edit.focus = res.selection.end;
        self.on_active_buffer_changed();
        true
    }

    pub fn apply_indent(&mut self, outdent: bool) {
        let Some(edit) = self.active_edit_mut() else {
            return;
        };
        let sel = Selection {
            start: edit.anchor,
            end: edit.focus,
        };
        let res = indent_lines(&edit.text, sel, outdent);
        edit.replace_text_recorded(&res.text);
        edit.anchor = res.selection.start;
        edit.focus = res.selection.end;
        self.on_active_buffer_changed();
    }

    fn find_scope(&self) -> FindScope {
        (
            self.find.query.text.clone(),
            self.find.case_sensitive,
            self.find.whole_word,
            self.active_buffer().map(|b| b.rel_path.clone()),
        )
    }

    pub fn recompute_find_matches(&mut self) {
        if self
            .find
            .past_last
            .as_ref()
            .is_some_and(|scope| *scope != self.find_scope())
        {
            self.find.past_last = None;
        }
        let query = self.find.query.text.clone();
        let Some(buf) = self.active_buffer() else {
            self.find.matches.clear();
            self.find.current = 0;
            return;
        };
        self.find.matches = find_all_matches(
            &buf.content,
            &query,
            self.find.case_sensitive,
            self.find.whole_word,
        );
        if self.find.matches.is_empty() || self.find.current >= self.find.matches.len() {
            self.find.current = 0;
        }
    }

    pub fn step_find_match(&mut self, forward: bool, tx: &mut Tx) {
        // The note may have changed without the matches following (a reload, a plugin, the
        // tab closing): ranges from another text would land anywhere.
        self.recompute_find_matches();
        if self.find.matches.is_empty() {
            return;
        }
        let len = self.find.matches.len();
        self.find.current = if self.find.past_last.take().is_some() {
            // Past the last match (Replace ran out): start over from the top or bottom.
            if forward { 0 } else { len - 1 }
        } else if forward {
            (self.find.current + 1) % len
        } else {
            (self.find.current + len - 1) % len
        };
        self.jump_to_current_find_match(tx);
    }

    pub fn jump_to_current_find_match(&mut self, tx: &mut Tx) {
        if self.find.past_last.is_some() {
            return;
        }
        let Some(range) = self.find.matches.get(self.find.current).cloned() else {
            return;
        };
        let line_1 = if let Some(edit) = self.active_edit_mut() {
            edit.anchor = range.start;
            edit.focus = range.end;
            byte_offset_to_line_col(&edit.text, range.start).0
        } else {
            return;
        };
        self.scroll_active_to_line(line_1, tx);
    }

    pub fn replace_current_match(&mut self, tx: &mut Tx) {
        self.recompute_find_matches();
        if self.find.past_last.is_some() {
            self.set_status(NO_MORE_MATCHES);
            return;
        }
        let Some(range) = self.find.matches.get(self.find.current).cloned() else {
            return;
        };
        let replacement = self.find.replacement.text.clone();
        let Some(edit) = self.active_edit_mut() else {
            return;
        };
        if edit.text.get(range.clone()).is_none() {
            return;
        }
        let res = replace_match(&edit.text, range.clone(), &replacement);
        edit.replace_text_recorded(&res.text);
        edit.anchor = res.selection.start;
        edit.focus = res.selection.end;
        self.on_active_buffer_changed();
        // On to the next match after the replacement, not one inside it (`foo` → `foobar`
        // would otherwise be replaced again and again). None after it: nothing is current,
        // rather than wrapping to the top, where a match may lie inside a replacement.
        self.recompute_find_matches();
        let after = range.start + replacement.len();
        match self.find.matches.iter().position(|m| m.start >= after) {
            Some(next) => {
                self.find.current = next;
                self.jump_to_current_find_match(tx);
            }
            None => {
                self.find.current = 0;
                self.find.past_last = Some(self.find_scope());
                self.set_status(NO_MORE_MATCHES);
            }
        }
    }

    pub fn replace_all_in_active(&mut self) {
        let query = self.find.query.text.clone();
        let replacement = self.find.replacement.text.clone();
        if query.is_empty() {
            return;
        }
        let case_sensitive = self.find.case_sensitive;
        let whole_word = self.find.whole_word;
        let count = if let Some(edit) = self.active_edit_mut() {
            let (updated, count) =
                replace_all_matches(&edit.text, &query, &replacement, case_sensitive, whole_word);
            if count > 0 {
                edit.replace_text_recorded(&updated);
            }
            count
        } else {
            0
        };
        if count > 0 {
            self.on_active_buffer_changed();
            self.set_status(format!("Replaced {count} occurrences"));
        }
    }
}

/// Find and replace in the active note.
const NO_MORE_MATCHES: &str = "No more matches: Find Next starts again from the top";

pub struct FindState {
    pub open: bool,
    pub replace_open: bool,
    pub query: TextEdit,
    pub replacement: TextEdit,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub matches: Vec<Range<usize>>,
    pub current: usize,
    /// Set when Replace ran past the last match: no match is current until Find Next or
    /// Previous, or the search changes (its scope then differs).
    pub past_last: Option<FindScope>,
}

impl Default for FindState {
    fn default() -> Self {
        Self {
            open: false,
            replace_open: false,
            query: TextEdit::new(""),
            replacement: TextEdit::new(""),
            case_sensitive: false,
            whole_word: false,
            matches: Vec::new(),
            past_last: None,
            current: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::config::AppConfig;
    use rune::{Env, Runtime, el};
    use std::path::Path;

    fn state_with(text: &str) -> (tempfile::TempDir, AppState) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("A.md"), text).unwrap();
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        assert!(s.open_note(Path::new("A.md"), None));
        (dir, s)
    }

    fn with_tx(s: &mut AppState, f: impl FnOnce(&mut AppState, &mut Tx)) {
        let taken = std::mem::replace(
            s,
            AppState::with_config(
                AppConfig::default(),
                Box::new(doc_kernel::NoopPluginRuntime),
            ),
        );
        let mut rt = Runtime::new(taken, |_, _| el(), (200.0, 100.0), Env::default());
        rt.update(f);
        *s = rt.state;
    }

    fn open_find(s: &mut AppState, query: &str, replacement: &str) {
        s.find.open = true;
        s.find.replace_open = true;
        s.find.query = TextEdit::new(query);
        s.find.replacement = TextEdit::new(replacement);
        s.recompute_find_matches();
    }

    #[test]
    fn replacing_moves_past_a_replacement_that_contains_the_query() {
        let (_dir, mut s) = state_with("foo foo");
        open_find(&mut s, "foo", "foobar");
        for _ in 0..3 {
            with_tx(&mut s, |s, tx| s.replace_current_match(tx));
        }
        // The third click finds nothing after the last replacement and doesn't wrap into
        // the first one.
        assert_eq!(s.active_buffer().unwrap().content, "foobar foobar");
        assert!(s.find.past_last.is_some());
        let status = s.status_message.clone().map(|(m, _)| m);
        assert!(
            status
                .as_deref()
                .is_some_and(|m| m.starts_with("No more matches")),
            "{status:?}"
        );
        // Find Next starts over at the top; Replace then works again.
        with_tx(&mut s, |s, tx| s.step_find_match(true, tx));
        assert!(s.find.past_last.is_none());
        assert_eq!(s.find.current, 0);
        with_tx(&mut s, |s, tx| s.replace_current_match(tx));
        assert_eq!(s.active_buffer().unwrap().content, "foobarbar foobar");
        assert!(s.find.past_last.is_none(), "the second foobar is next");
        with_tx(&mut s, |s, tx| s.replace_current_match(tx));
        assert_eq!(s.active_buffer().unwrap().content, "foobarbar foobarbar");
        assert!(s.find.past_last.is_some());
        // A new query is a new search.
        s.find.query = TextEdit::new("bar");
        s.recompute_find_matches();
        assert!(s.find.past_last.is_none());
    }

    #[test]
    fn stale_matches_are_not_used_after_the_note_changes_under_them() {
        let (_dir, mut s) = state_with("abc foo");
        open_find(&mut s, "foo", "X");
        assert_eq!(s.find.matches, vec![4..7]);
        // The note changes without the matches following, as a reload from disk, a
        // plugin's edit or trashing the tab can leave them.
        let idx = s.kernel.buffers.active_index.unwrap();
        s.set_note_text(idx, "ééé".to_owned());
        s.find.matches = vec![4..7];
        s.find.current = 0;
        with_tx(&mut s, |s, tx| s.step_find_match(true, tx));
        with_tx(&mut s, |s, tx| s.replace_current_match(tx));
        assert_eq!(s.active_buffer().unwrap().content, "ééé");
    }
}
