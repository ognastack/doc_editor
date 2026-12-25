//! The formatting toolbar's commands: each edits the note being edited (the main window's
//! tab, or a note window's editor while `editing_window` names it) through the pure
//! transforms in `doc_markdown`, as one undoable change.

use doc_kernel::core_commands;
use doc_markdown::block_format::{
    InsertBlock, LineStyle, insert_block, insert_image, line_style_at, set_line_style,
    toggle_code_block, toggle_quote,
};
use doc_markdown::editor_ops::{EditResult, Selection};

use super::AppState;

/// The formatting commands [`AppState::run_format_command`] handles.
pub const FORMAT_COMMANDS: &[&str] = &[
    core_commands::FORMAT_BOLD,
    core_commands::FORMAT_ITALIC,
    core_commands::FORMAT_STRIKETHROUGH,
    core_commands::FORMAT_INLINE_CODE,
    core_commands::FORMAT_LINK,
    core_commands::FORMAT_HEADING_1,
    core_commands::FORMAT_HEADING_2,
    core_commands::FORMAT_HEADING_3,
    core_commands::FORMAT_BULLET_LIST,
    core_commands::FORMAT_NUMBERED_LIST,
    core_commands::FORMAT_TASK_LIST,
    core_commands::FORMAT_QUOTE,
    core_commands::FORMAT_CODE_BLOCK,
    core_commands::INSERT_MARKDOWN_TABLE,
    core_commands::INSERT_DIVIDER,
    core_commands::INSERT_IMAGE,
    core_commands::INSERT_PROPERTY_TABLE,
];

pub fn is_format_command(id: &str) -> bool {
    FORMAT_COMMANDS.contains(&id)
}

impl AppState {
    /// Run formatting command `id` on the note being edited. False if it isn't one.
    pub fn run_format_command(&mut self, id: &str) -> bool {
        match id {
            core_commands::FORMAT_BOLD => self.apply_format_wrap("**"),
            core_commands::FORMAT_ITALIC => self.apply_format_wrap("*"),
            core_commands::FORMAT_STRIKETHROUGH => self.apply_format_wrap("~~"),
            core_commands::FORMAT_INLINE_CODE => self.apply_format_wrap("`"),
            core_commands::FORMAT_LINK => self.apply_insert_link(),
            core_commands::FORMAT_HEADING_1 => self.apply_line_style(LineStyle::Heading(1)),
            core_commands::FORMAT_HEADING_2 => self.apply_line_style(LineStyle::Heading(2)),
            core_commands::FORMAT_HEADING_3 => self.apply_line_style(LineStyle::Heading(3)),
            core_commands::FORMAT_BULLET_LIST => self.apply_line_style(LineStyle::Bullet),
            core_commands::FORMAT_NUMBERED_LIST => self.apply_line_style(LineStyle::Numbered),
            core_commands::FORMAT_TASK_LIST => self.apply_line_style(LineStyle::Task),
            core_commands::FORMAT_QUOTE => self.apply_block_edit(toggle_quote),
            core_commands::FORMAT_CODE_BLOCK => self.apply_block_edit(toggle_code_block),
            core_commands::INSERT_MARKDOWN_TABLE => {
                self.apply_block_edit(|t, s| insert_block(t, s, InsertBlock::Table))
            }
            core_commands::INSERT_DIVIDER => {
                self.apply_block_edit(|t, s| insert_block(t, s, InsertBlock::Divider))
            }
            core_commands::INSERT_IMAGE => self.apply_block_edit(insert_image),
            core_commands::INSERT_PROPERTY_TABLE => self.insert_property_table(),
            _ => return false,
        }
        true
    }

    fn apply_line_style(&mut self, style: LineStyle) {
        self.apply_block_edit(|t, s| set_line_style(t, s, style));
    }

    /// Apply a text transform to the note being edited, as one undoable change.
    fn apply_block_edit(&mut self, f: impl FnOnce(&str, Selection) -> EditResult) {
        let Some(edit) = self.active_edit_mut() else {
            return;
        };
        let sel = Selection {
            start: edit.anchor,
            end: edit.focus,
        };
        let res = f(&edit.text, sel);
        if res.text == edit.text {
            edit.anchor = res.selection.start;
            edit.focus = res.selection.end;
            return;
        }
        edit.replace_text_recorded(&res.text);
        edit.anchor = res.selection.start;
        edit.focus = res.selection.end;
        self.on_active_buffer_changed();
    }
}

/// The line style and quote state at an editor's cursor: which toolbar buttons show as on.
pub fn toolbar_state(text: &str, cursor: usize) -> (LineStyle, bool) {
    line_style_at(text, cursor)
}
