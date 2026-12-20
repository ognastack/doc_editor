use doc_markdown::editor_ops::{
    Selection, byte_offset_to_line_col, find_all_matches, indent_lines, insert_markdown_link,
    replace_all_matches, replace_match, smart_enter_list, toggle_inline_wrap,
};
use rune::Tx;

use super::AppState;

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

    pub fn recompute_find_matches(&mut self) {
        let query = self.find_query.text.clone();
        let Some(buf) = self.active_buffer() else {
            self.find_matches.clear();
            self.find_current = 0;
            return;
        };
        self.find_matches = find_all_matches(
            &buf.content,
            &query,
            self.find_case_sensitive,
            self.find_whole_word,
        );
        if self.find_matches.is_empty() || self.find_current >= self.find_matches.len() {
            self.find_current = 0;
        }
    }

    pub fn step_find_match(&mut self, forward: bool, tx: &mut Tx) {
        if self.find_matches.is_empty() {
            return;
        }
        let len = self.find_matches.len();
        self.find_current = if forward {
            (self.find_current + 1) % len
        } else {
            (self.find_current + len - 1) % len
        };
        self.jump_to_current_find_match(tx);
    }

    pub fn jump_to_current_find_match(&mut self, tx: &mut Tx) {
        let Some(range) = self.find_matches.get(self.find_current).cloned() else {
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
        let Some(range) = self.find_matches.get(self.find_current).cloned() else {
            return;
        };
        let replacement = self.replace_query.text.clone();
        if let Some(edit) = self.active_edit_mut() {
            let res = replace_match(&edit.text, range, &replacement);
            edit.replace_text_recorded(&res.text);
            edit.anchor = res.selection.start;
            edit.focus = res.selection.end;
        }
        self.on_active_buffer_changed();
        self.jump_to_current_find_match(tx);
    }

    pub fn replace_all_in_active(&mut self) {
        let query = self.find_query.text.clone();
        let replacement = self.replace_query.text.clone();
        if query.is_empty() {
            return;
        }
        let case_sensitive = self.find_case_sensitive;
        let whole_word = self.find_whole_word;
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
