use std::path::Path;
use std::time::Instant;

use doc_markdown::editor_ops::line_to_byte_offset;
use doc_markdown::{
    find_heading_line, scroll_fraction_to_source_line, source_line_to_scroll_fraction,
};
use rune::Tx;
use rune_kit::code_editor::SourceAnchor;

use super::{AppState, NoteJump, SCROLL_SYNC_LOCKOUT, ScrollDriver};

/// The line a link's `#…` jumps to: a heading (as the preview finds it), a block (`^id`) or
/// a heading inside another (`A#B`); the top when there is none.
pub(crate) fn heading_jump_line(
    content: &str,
    headings: &[doc_markdown::HeadingAnchor],
    h: &str,
) -> usize {
    let plain = !h.starts_with('^') && !h.contains('#');
    plain
        .then(|| find_heading_line(headings, h))
        .flatten()
        .or_else(|| doc_markdown::embed::subpath_line(content, h))
        .unwrap_or(1)
}

impl AppState {
    pub(super) fn apply_note_jump(&mut self, tab_id: &str, jump: Option<NoteJump>) {
        let Some(jump) = jump else { return };
        let Some(buf_idx) = self.kernel.buffers.position_by_id(tab_id) else {
            return;
        };
        let line_1 = match jump {
            NoteJump::Line(l) => l.max(1),
            NoteJump::Heading(h) => {
                let buf = &self.kernel.buffers.buffers[buf_idx];
                heading_jump_line(&buf.content, &buf.prepared.headings, &h)
            }
        };
        let byte = line_to_byte_offset(&self.kernel.buffers.buffers[buf_idx].content, line_1);
        self.kernel.buffers.buffers[buf_idx].cursor_byte = byte;
        self.kernel.buffers.buffers[buf_idx].selection_anchor = byte;
        if let Some(view) = self.tab_views.get_mut(tab_id) {
            view.edit.anchor = byte;
            view.edit.focus = byte;
        }
    }

    pub fn open_note_and_scroll(&mut self, rel_path: &Path, jump: Option<NoteJump>, tx: &mut Tx) {
        self.open_note(rel_path, jump.clone());
        if let Some(j) = jump {
            let line_1 = match j {
                NoteJump::Line(l) => l.max(1),
                NoteJump::Heading(h) => self.active_buffer().map_or(1, |b| {
                    heading_jump_line(&b.content, &b.prepared.headings, &h)
                }),
            };
            self.scroll_active_to_line(line_1, tx);
        }
    }

    pub fn scroll_active_to_line(&mut self, line_1_based: usize, tx: &mut Tx) {
        let Some(buf) = self.active_buffer() else {
            return;
        };
        let id = buf.id.clone();
        let total = buf.line_count();
        let Some(view) = self.tab_views.get_mut(&id) else {
            return;
        };
        let line_0 = line_1_based.saturating_sub(1);
        view.layout_handle.scroll_to_anchor(
            tx,
            crate::views::editor_pane::EDITOR_SCROLL_KEY,
            SourceAnchor::at_line(line_0),
        );

        let frac = source_line_to_scroll_fraction(line_1_based, total);
        let max_preview = view.preview_scroll_max.max(0.0);
        if max_preview > 0.0 {
            view.last_scroll_driver = Some((ScrollDriver::Editor, Instant::now()));
            tx.scroll_to_y("doc-preview-scroll", frac * max_preview);
        }
    }

    /// The editor's scroll viewport moved: note where, and bring the preview along.
    pub fn editor_scrolled(&mut self, offset: [f32; 2], tx: &mut Tx) {
        let Some(id) = self.active_buffer().map(|b| b.id.clone()) else {
            return;
        };
        let Some(view) = self.tab_views.get_mut(&id) else {
            return;
        };
        let old = view.layout_handle.scroll_offset();
        view.layout_handle.set_scroll_offset(offset);
        if (old[1] - offset[1]).abs() > 0.5 {
            self.sync_preview_from_editor(tx);
        }
    }

    pub fn sync_preview_from_editor(&mut self, tx: &mut Tx) {
        let Some(buf) = self.active_buffer() else {
            return;
        };
        let id = buf.id.clone();
        let total = buf.line_count();
        let Some(view) = self.tab_views.get_mut(&id) else {
            return;
        };
        if let Some((ScrollDriver::Preview, ts)) = view.last_scroll_driver
            && ts.elapsed() < SCROLL_SYNC_LOCKOUT
        {
            return;
        }
        let Some(anchor) = view.layout_handle.read_anchor() else {
            return;
        };
        let max_preview = view.preview_scroll_max.max(0.0);
        if max_preview <= 0.0 {
            return;
        }
        let frac = source_line_to_scroll_fraction(anchor.line + 1, total);
        let target_y = (frac * max_preview).clamp(0.0, max_preview);
        if (target_y - view.preview_scroll_y).abs() > 4.0 {
            view.last_scroll_driver = Some((ScrollDriver::Editor, Instant::now()));
            tx.scroll_to_instant("doc-preview-scroll", 0.0, target_y);
        }
    }

    pub fn sync_editor_from_preview(&mut self, scroll_y: f32, max_y: f32, tx: &mut Tx) {
        let Some(buf) = self.active_buffer() else {
            return;
        };
        let id = buf.id.clone();
        let total = buf.line_count();
        let Some(view) = self.tab_views.get_mut(&id) else {
            return;
        };
        view.preview_scroll_y = scroll_y;
        view.preview_scroll_max = max_y.max(0.0);
        if let Some((ScrollDriver::Editor, ts)) = view.last_scroll_driver
            && ts.elapsed() < SCROLL_SYNC_LOCKOUT
        {
            return;
        }
        if max_y <= 0.0 {
            return;
        }
        let frac = (scroll_y / max_y).clamp(0.0, 1.0);
        let line_1 = scroll_fraction_to_source_line(frac, total);
        view.last_scroll_driver = Some((ScrollDriver::Preview, Instant::now()));
        view.layout_handle.scroll_to_anchor(
            tx,
            crate::views::editor_pane::EDITOR_SCROLL_KEY,
            SourceAnchor::at_line(line_1.saturating_sub(1)),
        );
    }
}
