//! The formatting toolbar's commands: each edits the note being edited (the main window's
//! tab, or a note window's editor while `windows.editing` names it) through the pure
//! transforms in `doc_markdown`, as one undoable change.

use doc_kernel::core_commands;
use doc_markdown::block_format::{
    InsertBlock, LineStyle, insert_block, insert_image, line_style_at, set_line_style,
    toggle_code_block, toggle_quote,
};
use doc_markdown::editor_ops::{EditResult, Selection};
use doc_markdown::table_edit::{self, Align};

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
    core_commands::INSERT_CALLOUT,
    core_commands::INSERT_FOOTNOTE,
    core_commands::INSERT_IMAGE,
    core_commands::INSERT_PROPERTY_TABLE,
    core_commands::INSERT_CHART,
    core_commands::EDIT_DIAGRAM,
    core_commands::EDIT_DRAWING,
    core_commands::TABLE_ROW_ABOVE,
    core_commands::TABLE_ROW_BELOW,
    core_commands::TABLE_DELETE_ROW,
    core_commands::TABLE_COLUMN_LEFT,
    core_commands::TABLE_COLUMN_RIGHT,
    core_commands::TABLE_DELETE_COLUMN,
    core_commands::TABLE_ALIGN_LEFT,
    core_commands::TABLE_ALIGN_CENTER,
    core_commands::TABLE_ALIGN_RIGHT,
    core_commands::TABLE_SORT_ASCENDING,
    core_commands::TABLE_SORT_DESCENDING,
    core_commands::TABLE_FORMAT,
];

pub fn is_format_command(id: &str) -> bool {
    FORMAT_COMMANDS.contains(&id)
}

impl AppState {
    /// Run formatting command `id` on the note being edited. False if it isn't one.
    pub fn run_format_command(&mut self, id: &str) -> bool {
        if !is_format_command(id) {
            return false;
        }
        // In Preview the editor is hidden: formatting would change text out of sight.
        if id == core_commands::EDIT_DIAGRAM {
            // Opening a diagram doesn't need the editor's text in view.
            self.edit_or_insert_diagram();
            return true;
        }
        if id == core_commands::EDIT_DRAWING {
            self.edit_or_insert_drawing();
            return true;
        }
        let mode = match self.windows.editing.clone() {
            Some(key) => self.window_mode(&key),
            None => self.view_mode(),
        };
        if mode == doc_storage::config::ViewMode::Preview {
            self.set_status("Switch to Editor or Split to format text");
            return true;
        }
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
            core_commands::INSERT_CALLOUT => {
                self.apply_block_edit(doc_markdown::callout::insert_callout)
            }
            core_commands::INSERT_FOOTNOTE => {
                self.apply_block_edit(|t, s| doc_markdown::callout::insert_footnote(t, s, None))
            }
            core_commands::INSERT_PROPERTY_TABLE => self.insert_property_table(),
            core_commands::INSERT_CHART => self.insert_chart(),
            core_commands::TABLE_ROW_ABOVE => {
                self.apply_table_edit(|t, s| table_edit::insert_row(t, s, false))
            }
            core_commands::TABLE_ROW_BELOW => {
                self.apply_table_edit(|t, s| table_edit::insert_row(t, s, true))
            }
            core_commands::TABLE_DELETE_ROW => {
                if self.table_cell().is_some_and(|c| c.row == 0) {
                    self.set_status("The header row stays: delete the table's text to remove it");
                } else {
                    self.apply_table_edit(table_edit::delete_row);
                }
            }
            core_commands::TABLE_COLUMN_LEFT => {
                self.apply_table_edit(|t, s| table_edit::insert_column(t, s, false))
            }
            core_commands::TABLE_COLUMN_RIGHT => {
                self.apply_table_edit(|t, s| table_edit::insert_column(t, s, true))
            }
            core_commands::TABLE_DELETE_COLUMN => {
                if self.table_cell().is_some() && self.table_columns() == Some(1) {
                    self.set_status("A table keeps at least one column");
                } else {
                    self.apply_table_edit(table_edit::delete_column);
                }
            }
            core_commands::TABLE_ALIGN_LEFT => {
                self.apply_table_edit(|t, s| table_edit::set_column_align(t, s, Align::Left))
            }
            core_commands::TABLE_ALIGN_CENTER => {
                self.apply_table_edit(|t, s| table_edit::set_column_align(t, s, Align::Center))
            }
            core_commands::TABLE_ALIGN_RIGHT => {
                self.apply_table_edit(|t, s| table_edit::set_column_align(t, s, Align::Right))
            }
            core_commands::TABLE_SORT_ASCENDING => {
                self.apply_table_edit(|t, s| table_edit::sort_by_column(t, s, false))
            }
            core_commands::TABLE_SORT_DESCENDING => {
                self.apply_table_edit(|t, s| table_edit::sort_by_column(t, s, true))
            }
            core_commands::TABLE_FORMAT => self.apply_table_edit(table_edit::format_table),
            _ => return false,
        }
        true
    }

    /// The table cell the editor's cursor is in, if any.
    pub fn table_cell(&self) -> Option<table_edit::Cell> {
        let edit = self.active_edit()?;
        table_edit::table_cursor(&edit.text, edit.focus).map(|(_, c)| c)
    }

    fn table_columns(&self) -> Option<usize> {
        let edit = self.active_edit()?;
        table_edit::table_at(&edit.text, edit.focus).map(|t| t.cols())
    }

    /// A table command: says so when the cursor isn't in a table.
    fn apply_table_edit(&mut self, f: impl FnOnce(&str, Selection) -> Option<EditResult>) {
        let Some(edit) = self.active_edit_mut() else {
            return;
        };
        let sel = Selection {
            start: edit.anchor,
            end: edit.focus,
        };
        match f(&edit.text, sel) {
            Some(res) => self.apply_block_edit(|_, _| res),
            None => self.set_status("Put the cursor in a table first"),
        }
    }

    /// Tab (Shift+Tab with `back`) in a table: the next (previous) cell, the columns lined
    /// up. False when the selection isn't inside one table, so Tab indents as usual.
    pub fn try_table_tab(&mut self, back: bool) -> bool {
        let Some(edit) = self.active_edit_mut() else {
            return false;
        };
        let (a, f) = (edit.anchor, edit.focus);
        let Some(t) = table_edit::table_at(&edit.text, f) else {
            return false;
        };
        if a < t.start || a > t.end {
            return false;
        }
        let sel = Selection { start: a, end: f };
        match table_edit::next_cell(&edit.text, sel, back) {
            Some(res) => {
                self.apply_block_edit(|_, _| res);
                true
            }
            None => false,
        }
    }

    fn apply_line_style(&mut self, style: LineStyle) {
        self.apply_block_edit(|t, s| set_line_style(t, s, style));
    }

    /// Apply a text transform to the note being edited, as one undoable change.
    /// Open a folded callout in the preview, or fold an open one (its
    /// [`crate::views::preview_pane::callout_fold_key`]).
    pub fn toggle_callout_fold(&mut self, key: &str) {
        if !self.preview.callout_folds.remove(key) {
            self.preview.callout_folds.insert(key.to_owned());
        }
    }

    pub(crate) fn apply_block_edit(&mut self, f: impl FnOnce(&str, Selection) -> EditResult) {
        let removal = self.slash.pending_removal.take();
        let Some(edit) = self.active_edit_mut() else {
            return;
        };
        let (base, sel) = match removal {
            // A slash pick: the block goes where the `/query` was, in the same step.
            Some(r) if r.end <= edit.text.len() && edit.text.is_char_boundary(r.start) => {
                let mut t = edit.text.clone();
                t.replace_range(r.clone(), "");
                (t, Selection::cursor(r.start))
            }
            _ => (
                edit.text.clone(),
                Selection {
                    start: edit.anchor,
                    end: edit.focus,
                },
            ),
        };
        let res = f(&base, sel);
        // Keep the selection inside the new text, on character boundaries.
        let clamp = |p: usize| doc_markdown::editor_ops::snap_char_boundary(&res.text, p);
        let (anchor, focus) = (clamp(res.selection.start), clamp(res.selection.end));
        if res.text == edit.text {
            edit.anchor = anchor;
            edit.focus = focus;
            self.on_active_selection_changed();
            return;
        }
        edit.replace_text_recorded(&res.text);
        edit.anchor = anchor;
        edit.focus = focus;
        self.on_active_buffer_changed();
    }
}

/// The line style and quote state at an editor's cursor: which toolbar buttons show as on.
pub fn toolbar_state(text: &str, cursor: usize) -> (LineStyle, bool) {
    line_style_at(text, cursor)
}
