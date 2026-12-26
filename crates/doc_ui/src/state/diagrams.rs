//! Diagram windows: a live editor for one Mermaid block of a note (see
//! [`WindowContent::Diagram`]). The window edits a draft of the block's source and writes it
//! back into the note's buffer a moment after typing stops, on Save and when it closes; each
//! write is one undoable change in the note's tab. The block is found again by its position
//! and, when blocks above it come and go, by the source last seen in it. When the note's block
//! and the draft both changed, writing stops until the user picks one.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use doc_markdown::diagram::{
    DIAGRAM_TEMPLATES, close_open_fence, diagram_items, diagram_kind, insert_diagram_item,
    insert_mermaid_block, mermaid_block_at, mermaid_blocks, replace_mermaid_body,
};
use doc_markdown::editor_ops::{EditResult, Selection};
use rune::TextEdit;
use rune_kit::code_editor::CodeLayoutHandle;

use super::AppState;
use crate::windows::WindowContent;

/// How long after the last keystroke the draft is written into the note.
pub const DIAGRAM_WRITE_DELAY: Duration = Duration::from_millis(350);

/// A diagram window's draft and how it stands against the note.
pub struct DiagramDraft {
    pub note: PathBuf,
    /// Which Mermaid block of the note (0-based) the window edits.
    pub index: usize,
    pub edit: TextEdit,
    pub layout_handle: CodeLayoutHandle,
    /// The block's source as last read from or written to the note.
    pub synced: String,
    /// The note's text when the block was last found in it, and the block's range there: the
    /// next change to the note is compared with it to tell where the block went.
    seen_text: String,
    seen_block: Range<usize>,
    /// How many Mermaid blocks the note had then.
    seen_count: usize,
    /// When the draft was last typed in, while it has edits not yet in the note.
    pub pending_since: Option<Instant>,
    /// The note's version of the block, when it changed while the draft had unwritten edits.
    pub conflict: Option<String>,
    /// The note has no block for this window (it was deleted, or its fences are being edited).
    pub missing: bool,
    /// The source's share of the window's width.
    pub split_ratio: f32,
}

impl DiagramDraft {
    fn new(note: PathBuf, index: usize, text: &str) -> Self {
        let blocks = mermaid_blocks(text);
        let (source, range, missing) = match blocks.get(index) {
            Some(b) => (b.source(text), b.block.clone(), false),
            None => (String::new(), 0..0, true),
        };
        Self {
            note,
            index,
            edit: TextEdit::new(&source).with_return_inserts_newline(true),
            layout_handle: CodeLayoutHandle::new(),
            synced: source,
            seen_text: text.to_owned(),
            seen_block: range,
            seen_count: blocks.len(),
            pending_since: None,
            conflict: None,
            missing,
            split_ratio: 0.4,
        }
    }

    /// The draft has edits that aren't in the note.
    pub fn has_unwritten(&self) -> bool {
        normalized(&self.edit.text) != self.synced
    }

    /// Remember that the note is `text`, with this window's block at `index`.
    fn saw(&mut self, text: &str, index: usize) {
        let blocks = mermaid_blocks(text);
        if let Some(b) = blocks.get(index) {
            self.index = index;
            self.seen_block = b.block.clone();
            self.missing = false;
        }
        self.seen_count = blocks.len();
        self.seen_text = text.to_owned();
    }
}

pub type DiagramDrafts = crate::window_kinds::WindowStates<DiagramDraft>;

/// A block's source as the note holds it: `\n` line endings.
fn normalized(source: &str) -> String {
    source.replace("\r\n", "\n")
}

/// Where the block a window last saw is in the note's new text: the index of the block, or
/// `None` if it is gone. The two texts are compared: the block is before or after the part that
/// changed (and moved with it), or the change touched it. A touched block is the same block if
/// its opening fence is untouched and the note has as many blocks as before; otherwise it was
/// deleted, or split, or merged, and the window doesn't guess.
fn locate(draft: &DiagramDraft, text: &str) -> Option<usize> {
    let old = draft.seen_text.as_bytes();
    let new = text.as_bytes();
    let blocks = mermaid_blocks(text);
    let at_start = |start: usize| blocks.iter().position(|b| b.block.start == start);
    if !draft.missing {
        let (start, end) = (draft.seen_block.start, draft.seen_block.end);
        let common = |a: &mut dyn Iterator<Item = (&u8, &u8)>, max: usize| {
            a.take(max).take_while(|(x, y)| x == y).count()
        };
        let min = old.len().min(new.len());
        // The change, aligned at its start and at its end: an insertion that begins like the
        // block (another diagram above it) reads either way, and the block is untouched in one.
        let prefix_first = {
            let p = common(&mut old.iter().zip(new), min);
            (
                p,
                common(&mut old.iter().rev().zip(new.iter().rev()), min - p),
            )
        };
        let suffix_first = {
            let sfx = common(&mut old.iter().rev().zip(new.iter().rev()), min);
            (common(&mut old.iter().zip(new), min - sfx), sfx)
        };
        // A block that ends the note (no newline after its closing fence) is untouched by
        // text added after it on a new line.
        let ends_note_untouched = |prefix: usize| {
            end == prefix && end == old.len() && matches!(new.get(end), Some(b'\n' | b'\r'))
        };
        for (prefix, suffix) in [prefix_first, suffix_first] {
            if old == new || end < prefix || ends_note_untouched(prefix) {
                if let Some(i) = at_start(start) {
                    return Some(i);
                }
            } else if start >= old.len() - suffix {
                // After the change: moved by it.
                if let Some(i) = at_start(start + new.len() - old.len()) {
                    return Some(i);
                }
            }
        }
        // Edited inside, its opening fence untouched.
        if start < prefix_first.0
            && blocks.len() == draft.seen_count
            && let Some(i) = at_start(start)
        {
            return Some(i);
        }
    }
    // Gone, or not found where it should be: the block it last held, if that is in the note
    // once (the user undid a deletion, say).
    let matches: Vec<usize> = (0..blocks.len())
        .filter(|&i| blocks[i].source(text) == draft.synced)
        .collect();
    (matches.len() == 1).then(|| matches[0])
}

impl AppState {
    pub(crate) fn diagram_windows(&self) -> Vec<(String, PathBuf, usize)> {
        self.windows
            .registry
            .entries()
            .iter()
            .filter_map(|e| match &e.content {
                WindowContent::Diagram { note, index } => {
                    Some((e.key.clone(), note.clone(), *index))
                }
                _ => None,
            })
            .collect()
    }

    /// Notes whose buffers diagram windows (or their last unwritten drafts) need open.
    pub(crate) fn diagram_notes(&self) -> Vec<PathBuf> {
        let mut notes: Vec<PathBuf> = self
            .diagram_windows()
            .into_iter()
            .map(|(_, note, _)| note)
            .chain(self.windows.diagram_drafts.values().map(|d| d.note.clone()))
            .collect();
        notes.sort();
        notes.dedup();
        notes
    }

    /// Open block `index` of `note` in a diagram window, or focus the window already editing
    /// it.
    pub fn open_diagram_window(&mut self, note: &Path, index: usize) -> Option<String> {
        if !self.kernel.index.contains_note(note) {
            self.set_status(format!("Not a note in this vault: {}", note.display()));
            return None;
        }
        let key = self.open_window(WindowContent::Diagram {
            note: note.to_path_buf(),
            index,
        });
        self.sync_diagram_windows();
        Some(key)
    }

    /// The command: open the diagram the cursor is in, or insert a new one below the cursor's
    /// line and open that. Runs on the main window's tab or, within `in_window_editor`, on an
    /// editor window's note.
    pub fn edit_or_insert_diagram(&mut self) {
        let note = match self.windows.editing.clone() {
            Some(key) => self.windows.editors.get(&key).map(|w| w.note.clone()),
            None => self.active_buffer().map(|b| b.rel_path.clone()),
        };
        let Some(note) = note else {
            self.set_status("Open a note to add a diagram");
            return;
        };
        let preview = match self.windows.editing.clone() {
            Some(key) => self.window_mode(&key),
            None => self.view_mode(),
        } == doc_storage::config::ViewMode::Preview;
        let Some(edit) = self.active_edit_mut() else {
            return;
        };
        if let Some(index) = mermaid_block_at(&edit.text, edit.focus.min(edit.text.len())) {
            self.open_diagram_window(&note, index);
            return;
        }
        if preview {
            // The cursor isn't in view: where the diagram would go can't be seen.
            self.set_status("Switch to Editor or Split to insert a diagram at the cursor");
            return;
        }
        let sel = Selection {
            start: edit.anchor,
            end: edit.focus,
        };
        let Some((res, index)) = insert_mermaid_block(&edit.text, sel, DIAGRAM_TEMPLATES[0].source)
        else {
            self.set_status("A diagram can't go inside a code block: move the cursor out of it");
            return;
        };
        let EditResult { text, selection } = res;
        edit.replace_text_recorded(&text);
        edit.anchor = selection.start;
        edit.focus = selection.start;
        self.on_active_buffer_changed();
        // Editor windows read their note's buffer on the next sync; make it now so the
        // diagram window sees the new block.
        self.sync_window_editors();
        self.open_diagram_window(&note, index);
    }

    /// Keep diagram windows and their drafts in step with their notes: open drafts for new
    /// windows, follow blocks that moved, take in the note's changes, write drafts whose typing
    /// has paused, and flush and drop the drafts of closed windows. Returns whether anything
    /// shown changed.
    pub fn sync_diagram_windows(&mut self) -> bool {
        let windows = self.diagram_windows();
        let mut changed = false;

        // Closed windows (normally flushed as they closed): their last edits go in now.
        let closed: Vec<String> = self
            .windows
            .diagram_drafts
            .keys()
            .filter(|k| !windows.iter().any(|(w, ..)| w == *k))
            .cloned()
            .collect();
        for key in closed {
            self.flush_diagram(&key);
            self.windows.diagram_drafts.remove(&key);
            changed = true;
        }

        for (key, note, index) in windows {
            if !self.windows.diagram_drafts.contains_key(&key) {
                let Some(idx) = self.ensure_window_buffer(&note) else {
                    continue;
                };
                let text = self.kernel.buffers.buffers[idx].content.clone();
                self.windows
                    .diagram_drafts
                    .insert(key.clone(), DiagramDraft::new(note, index, &text));
                changed = true;
                continue;
            }
            changed |= self.refresh_diagram(&key);
            let due = self.windows.diagram_drafts[&key]
                .pending_since
                .is_some_and(|t| t.elapsed() >= DIAGRAM_WRITE_DELAY);
            if due && self.write_diagram(&key) {
                changed = true;
            }
        }
        changed
    }

    /// Bring window `key`'s draft up to date with its note: which note (after a rename), where
    /// its block is, and whether the note changed it. Returns whether anything shown changed.
    fn refresh_diagram(&mut self, key: &str) -> bool {
        let window_note = match self.windows.registry.get(key).map(|e| &e.content) {
            Some(WindowContent::Diagram { note, .. }) => Some(note.clone()),
            _ => None,
        };
        let Some(draft) = self.windows.diagram_drafts.get(key) else {
            return false;
        };
        let note = window_note.unwrap_or_else(|| draft.note.clone());
        let Some(idx) = self.ensure_window_buffer(&note) else {
            return false;
        };
        let text = self.kernel.buffers.buffers[idx].content.clone();
        let draft = self
            .windows
            .diagram_drafts
            .get_mut(key)
            .expect("checked above");
        let mut changed = false;
        if draft.note != note {
            draft.note = note;
            changed = true;
        }
        if draft.seen_text == text && !draft.missing {
            return changed;
        }
        match locate(draft, &text) {
            None => {
                if !draft.missing {
                    draft.missing = true;
                    changed = true;
                }
                draft.seen_text = text;
            }
            Some(i) => {
                changed |= draft.missing || i != draft.index;
                draft.saw(&text, i);
                let source = mermaid_blocks(&text)[i].source(&text);
                if source != draft.synced {
                    // Changed in the note.
                    if draft.has_unwritten() {
                        draft.conflict = Some(source);
                    } else {
                        draft.edit.amend_text(source.clone());
                        draft.synced = source;
                        draft.conflict = None;
                    }
                    changed = true;
                } else if draft.conflict.take().is_some() {
                    // The note went back to what the draft was based on.
                    changed = true;
                }
            }
        }
        let index = draft.index;
        if index != draft_index_of(&self.windows.registry, key) {
            self.set_diagram_window_index(key, index);
        }
        changed
    }

    /// The window's content follows its block's new position (so reopening finds it, and the
    /// session saves it).
    fn set_diagram_window_index(&mut self, key: &str, index: usize) {
        if let Some(entry) = self.windows.registry.get_mut(key)
            && let WindowContent::Diagram { note, .. } = &entry.content
        {
            entry.content = WindowContent::Diagram {
                note: note.clone(),
                index,
            };
        }
    }

    /// The diagram window's source was typed in.
    pub fn on_diagram_typed(&mut self, key: &str) {
        if let Some(d) = self.windows.diagram_drafts.get_mut(key) {
            d.pending_since = Some(Instant::now());
        }
        self.schedule_wake(
            super::WakeKind::Diagram,
            Instant::now() + DIAGRAM_WRITE_DELAY + Duration::from_millis(20),
        );
    }

    /// Write window `key`'s draft into its note's block, after finding the block again.
    /// Nothing is written while the note and the draft are in conflict or the block is missing.
    /// Returns whether the note changed.
    fn write_diagram(&mut self, key: &str) -> bool {
        self.refresh_diagram(key);
        let Some(draft) = self.windows.diagram_drafts.get_mut(key) else {
            return false;
        };
        draft.pending_since = None;
        if !draft.has_unwritten() || draft.conflict.is_some() || draft.missing {
            return false;
        }
        let (note, index, source) = (
            draft.note.clone(),
            draft.index,
            normalized(&draft.edit.text),
        );
        let Some(idx) = self.kernel.buffers.position_by_path(&note) else {
            return false;
        };
        let text = self.kernel.buffers.buffers[idx].content.clone();
        let Some(new) = replace_mermaid_body(&text, index, &source) else {
            return false;
        };
        self.apply_diagram_text(key, idx, new, index, source)
    }

    /// Put `new` in buffer `idx` as one undoable change, with window `key`'s block (holding
    /// `source`) at `index`.
    fn apply_diagram_text(
        &mut self,
        key: &str,
        idx: usize,
        new: String,
        index: usize,
        source: String,
    ) -> bool {
        if let Some(d) = self.windows.diagram_drafts.get_mut(key) {
            d.saw(&new, index);
            d.synced = mermaid_blocks(&new)
                .get(index)
                .map(|b| b.source(&new))
                .unwrap_or(source);
            d.conflict = None;
            d.pending_since = None;
        }
        self.set_diagram_window_index(key, index);
        if !self.kernel.replace_buffer_content(idx, new) {
            return false;
        }
        self.sync_buffer_view(idx);
        self.sync_window_editors();
        self.sync_viewer_docs();
        true
    }

    /// The window is closing, or everything is being saved: write its edits. Where they can't
    /// go into the block (it changed in the note too, or is gone), they are added as a new block
    /// at the note's end, so nothing typed is lost.
    pub(crate) fn flush_diagram(&mut self, key: &str) {
        if self.write_diagram(key) {
            return;
        }
        let Some(d) = self.windows.diagram_drafts.get(key) else {
            return;
        };
        if !d.has_unwritten() {
            return;
        }
        let title = doc_storage::note_title(&d.note);
        if self.append_diagram_block(key) {
            self.set_status(format!(
                "The diagram's block in {title} had changed: your version was added at the end of the note"
            ));
        } else {
            self.set_status(format!(
                "The diagram's edits couldn't be written into {title}"
            ));
        }
    }

    /// Add the draft as a new block at the end of its note, and point the window at it.
    fn append_diagram_block(&mut self, key: &str) -> bool {
        let Some(d) = self.windows.diagram_drafts.get(key) else {
            return false;
        };
        let (note, source) = (d.note.clone(), normalized(&d.edit.text));
        let Some(idx) = self.kernel.buffers.position_by_path(&note) else {
            return false;
        };
        let text = self.kernel.buffers.buffers[idx].content.clone();
        // At the very end, after closing any code block left open.
        let base = close_open_fence(&text);
        let Some((res, index)) =
            insert_mermaid_block(&base, Selection::cursor(base.len()), &source)
        else {
            return false;
        };
        self.apply_diagram_text(key, idx, res.text, index, source)
    }

    /// Save: write the draft now and save the note.
    pub fn save_diagram_window(&mut self, key: &str) {
        self.write_diagram(key);
        let Some(note) = self.windows.diagram_drafts.get(key).map(|d| d.note.clone()) else {
            return;
        };
        let Some(idx) = self.kernel.buffers.position_by_path(&note) else {
            return;
        };
        if self.kernel.buffers.buffers[idx].conflict_on_disk {
            return;
        }
        if let Err(e) = self.kernel.save_buffer(idx) {
            self.set_status(format!("Save failed: {e}"));
        }
    }

    /// The index of the template called `name`, for [`AppState::apply_diagram_template`].
    pub fn diagram_template_named(name: &str) -> Option<usize> {
        DIAGRAM_TEMPLATES.iter().position(|t| t.name == name)
    }

    /// Replace the draft with a template (one undo step in the window's editor).
    pub fn apply_diagram_template(&mut self, key: &str, template: usize) {
        let Some(t) = DIAGRAM_TEMPLATES.get(template) else {
            return;
        };
        if let Some(d) = self.windows.diagram_drafts.get_mut(key) {
            d.edit.replace_text_recorded(t.source);
            d.edit.anchor = 0;
            d.edit.focus = 0;
        }
        self.on_diagram_typed(key);
    }

    /// Add item `item` of the draft's kind of diagram at its cursor, with its text selected
    /// (one undo step in the window's editor).
    pub fn add_diagram_item(&mut self, key: &str, item: usize) {
        let Some(d) = self.windows.diagram_drafts.get_mut(key) else {
            return;
        };
        let Some(kind) = diagram_kind(&d.edit.text) else {
            return;
        };
        let Some(item) = diagram_items(kind).get(item) else {
            return;
        };
        let (text, sel) = insert_diagram_item(&d.edit.text, d.edit.focus, kind, item);
        d.edit.replace_text_recorded(&text);
        d.edit.anchor = sel.start;
        d.edit.focus = sel.end;
        self.on_diagram_typed(key);
    }

    /// Resolve a conflict with the note's version of the block.
    pub fn diagram_use_note(&mut self, key: &str) {
        if let Some(d) = self.windows.diagram_drafts.get_mut(key)
            && let Some(theirs) = d.conflict.take()
        {
            d.edit.replace_text_recorded(&theirs);
            d.synced = theirs;
            d.pending_since = None;
        }
    }

    /// Resolve a conflict by writing the draft over the note's version.
    pub fn diagram_keep_mine(&mut self, key: &str) {
        if let Some(d) = self.windows.diagram_drafts.get_mut(key)
            && let Some(theirs) = d.conflict.take()
        {
            d.synced = theirs;
        }
        self.write_diagram(key);
    }

    /// The block is gone from the note: put the draft back as a new block at the note's end.
    pub fn diagram_insert_again(&mut self, key: &str) {
        if !self.append_diagram_block(key) {
            self.set_status("The diagram couldn't be added to the note");
        }
    }

    /// Write every draft that can go into its block now, for a save while the windows stay
    /// open. A draft in conflict with its note, or whose block is gone, waits for the user's
    /// choice in its window (only closing the window adds it to the note's end).
    pub(crate) fn write_diagram_windows(&mut self) {
        let keys: Vec<String> = self.windows.diagram_drafts.keys().cloned().collect();
        for key in keys {
            self.write_diagram(&key);
        }
    }

    /// Write every draft with unwritten edits now (before the vault closes or the app quits):
    /// one that can't go into its block is added at its note's end.
    pub fn flush_diagram_windows(&mut self) {
        let keys: Vec<String> = self.windows.diagram_drafts.keys().cloned().collect();
        for key in keys {
            self.flush_diagram(&key);
        }
    }

    /// Set the source's share of window `key`'s width.
    pub fn set_diagram_split(&mut self, key: &str, ratio: f32) {
        if let Some(d) = self.windows.diagram_drafts.get_mut(key) {
            d.split_ratio = ratio.clamp(0.15, 0.85);
        }
    }

    pub fn diagram_edit_mut(&mut self, key: &str) -> Option<&mut TextEdit> {
        self.windows
            .diagram_drafts
            .get_mut(key)
            .map(|d| &mut d.edit)
    }

    /// Commands issued in a diagram window. Returns whether it handled `command_id`.
    pub(crate) fn diagram_window_command(&mut self, key: &str, command_id: &str) -> bool {
        use doc_kernel::core_commands::*;
        match command_id {
            SAVE_ACTIVE_NOTE => self.save_diagram_window(key),
            // Formatting tools and finding are for notes, not diagram source.
            id if super::formatting::is_format_command(id) => {}
            OPEN_FIND | OPEN_FIND_REPLACE => {}
            _ => return false,
        }
        true
    }
}

fn draft_index_of(windows: &crate::windows::WindowRegistry, key: &str) -> usize {
    match windows.get(key).map(|e| &e.content) {
        Some(WindowContent::Diagram { index, .. }) => *index,
        _ => usize::MAX,
    }
}

#[cfg(test)]
mod tests {
    use doc_kernel::core_commands;
    use doc_storage::config::AppConfig;
    use tempfile::TempDir;

    use super::*;

    const NOTE: &str = "# Plan\n\n```mermaid\ngraph TD\nA-->B\n```\n\nafter\n";

    fn state_with(text: &str) -> (TempDir, AppState) {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("Plan.md"), text).unwrap();
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s.open_note(Path::new("Plan.md"), None);
        (dir, s)
    }

    fn buffer(s: &AppState) -> String {
        let idx = s.kernel.buffers.position_by_id("Plan.md").unwrap();
        s.kernel.buffers.buffers[idx].content.clone()
    }

    fn set_tab_cursor(s: &mut AppState, at: usize) {
        let edit = s.active_edit_mut().unwrap();
        edit.focus = at;
        edit.anchor = at;
    }

    fn only_window(s: &AppState) -> String {
        let windows = s.diagram_windows();
        assert_eq!(windows.len(), 1);
        windows[0].0.clone()
    }

    /// Replace the draft's text, as typing would, and let the write delay pass.
    fn type_draft(s: &mut AppState, key: &str, text: &str) {
        s.diagram_edit_mut(key).unwrap().text = text.to_owned();
        s.on_diagram_typed(key);
        s.windows.diagram_drafts.get_mut(key).unwrap().pending_since =
            Some(Instant::now() - DIAGRAM_WRITE_DELAY * 2);
        s.sync_diagram_windows();
    }

    fn edit_tab(s: &mut AppState, text: &str) {
        s.active_edit_mut().unwrap().replace_text_recorded(text);
        s.on_active_buffer_changed();
        s.sync_diagram_windows();
    }

    #[test]
    fn the_command_inserts_a_diagram_below_the_cursor_and_opens_it() {
        let (_dir, mut s) = state_with("# Plan\n\nintro\n");
        set_tab_cursor(&mut s, 3);
        let mut rt = rune::Runtime::new(s, |_, _| rune::el(), (200.0, 100.0), rune::Env::default());
        rt.update(|s, tx| s.execute_command(core_commands::EDIT_DIAGRAM, tx));
        let s = rt.state;
        let text = buffer(&s);
        assert!(
            text.starts_with("# Plan\n\n```mermaid\nflowchart TD\n"),
            "{text}"
        );
        assert!(text.ends_with("```\n\nintro\n"), "{text}");
        let key = only_window(&s);
        let d = &s.windows.diagram_drafts[&key];
        assert_eq!(d.index, 0);
        assert_eq!(d.edit.text, DIAGRAM_TEMPLATES[0].source);
        assert!(!d.has_unwritten());
        assert_eq!(s.tab_views["Plan.md"].edit.text, text, "the tab shows it");
    }

    #[test]
    fn the_command_opens_the_diagram_at_the_cursor() {
        let text = format!("{NOTE}\n```mermaid\npie\n\"a\" : 1\n```\n");
        let (_dir, mut s) = state_with(&text);
        set_tab_cursor(&mut s, text.find("pie").unwrap());
        s.run_format_command(core_commands::EDIT_DIAGRAM);
        let key = only_window(&s);
        assert_eq!(s.windows.diagram_drafts[&key].index, 1);
        assert_eq!(s.windows.diagram_drafts[&key].edit.text, "pie\n\"a\" : 1");
        assert_eq!(buffer(&s), text, "nothing inserted");
        // Again: the same window, not a second one.
        s.run_format_command(core_commands::EDIT_DIAGRAM);
        assert_eq!(only_window(&s), key);
    }

    #[test]
    fn typing_writes_into_the_note_as_one_undoable_change() {
        let (_dir, mut s) = state_with(NOTE);
        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        s.diagram_edit_mut(&key).unwrap().text = "graph LR\nA-->C".into();
        s.on_diagram_typed(&key);
        s.sync_diagram_windows();
        assert_eq!(buffer(&s), NOTE, "not before typing pauses");

        type_draft(&mut s, &key, "graph LR\nA-->C");
        let want = NOTE.replace("graph TD\nA-->B", "graph LR\nA-->C");
        assert_eq!(buffer(&s), want);
        assert_eq!(s.tab_views["Plan.md"].edit.text, want);
        assert!(!s.windows.diagram_drafts[&key].has_unwritten());

        // Undo in the tab: the note goes back, and the window follows it.
        s.active_edit_mut().unwrap().undo();
        s.on_active_buffer_changed();
        s.sync_diagram_windows();
        assert_eq!(buffer(&s), NOTE);
        assert_eq!(s.windows.diagram_drafts[&key].edit.text, "graph TD\nA-->B");
    }

    #[test]
    fn the_window_follows_its_block_when_blocks_come_and_go_above_it() {
        let (_dir, mut s) = state_with(NOTE);
        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        edit_tab(&mut s, &format!("```mermaid\npie\n\"x\" : 1\n```\n{NOTE}"));
        assert_eq!(s.windows.diagram_drafts[&key].index, 1);
        assert!(matches!(
            s.windows.registry.get(&key).unwrap().content,
            WindowContent::Diagram { index: 1, .. }
        ));
        type_draft(&mut s, &key, "graph TD\nA-->Z");
        assert!(
            buffer(&s).contains("pie\n\"x\" : 1"),
            "the other block is kept"
        );
        assert!(buffer(&s).contains("graph TD\nA-->Z"));
    }

    #[test]
    fn note_changes_flow_in_or_wait_for_a_choice() {
        let (_dir, mut s) = state_with(NOTE);
        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();

        // No edits of its own: the window takes the note's change.
        edit_tab(&mut s, &NOTE.replace("A-->B", "A-->Q"));
        assert_eq!(s.windows.diagram_drafts[&key].edit.text, "graph TD\nA-->Q");

        // Both changed: nothing is written until the user picks.
        s.diagram_edit_mut(&key).unwrap().text = "graph TD\nMINE".into();
        s.on_diagram_typed(&key);
        edit_tab(&mut s, &NOTE.replace("A-->B", "THEIRS"));
        let d = &s.windows.diagram_drafts[&key];
        assert_eq!(d.conflict.as_deref(), Some("graph TD\nTHEIRS"));
        type_draft(&mut s, &key, "graph TD\nMINE");
        assert!(buffer(&s).contains("THEIRS"), "not overwritten");

        s.diagram_keep_mine(&key);
        assert!(buffer(&s).contains("graph TD\nMINE"));
        assert!(s.windows.diagram_drafts[&key].conflict.is_none());

        // And the other way.
        s.diagram_edit_mut(&key).unwrap().text = "graph TD\nMINE 2".into();
        s.on_diagram_typed(&key);
        edit_tab(&mut s, &NOTE.replace("A-->B", "THEIRS 2"));
        s.diagram_use_note(&key);
        assert_eq!(
            s.windows.diagram_drafts[&key].edit.text,
            "graph TD\nTHEIRS 2"
        );
        assert!(!s.windows.diagram_drafts[&key].has_unwritten());
    }

    #[test]
    fn a_deleted_block_can_be_put_back() {
        let (_dir, mut s) = state_with(NOTE);
        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        edit_tab(&mut s, "# Plan\n\nafter\n");
        assert!(s.windows.diagram_drafts[&key].missing);
        type_draft(&mut s, &key, "graph TD\nX");
        assert_eq!(buffer(&s), "# Plan\n\nafter\n", "nowhere to write");
        s.diagram_insert_again(&key);
        let text = buffer(&s);
        assert!(text.ends_with("```mermaid\ngraph TD\nX\n```\n"), "{text}");
        assert!(!s.windows.diagram_drafts[&key].missing);
    }

    #[test]
    fn closing_the_window_writes_its_last_edits_and_save_saves() {
        let (dir, mut s) = state_with(NOTE);
        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        s.diagram_edit_mut(&key).unwrap().text = "graph TD\nLAST".into();
        s.on_diagram_typed(&key);
        s.close_window(&key);
        s.sync_diagram_windows();
        assert!(buffer(&s).contains("graph TD\nLAST"));
        assert!(s.windows.diagram_drafts.is_empty());

        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        s.diagram_edit_mut(&key).unwrap().text = "graph TD\nSAVED".into();
        s.on_diagram_typed(&key);
        let mut rt = rune::Runtime::new(s, |_, _| rune::el(), (200.0, 100.0), rune::Env::default());
        rt.set_window_key(Some(&key));
        rt.update(|s, tx| s.execute_command(core_commands::SAVE_ACTIVE_NOTE, tx));
        let on_disk = std::fs::read_to_string(dir.path().join("Plan.md")).unwrap();
        assert!(on_disk.contains("graph TD\nSAVED"), "{on_disk}");
    }

    #[test]
    fn a_window_without_a_tab_keeps_its_note_open_until_it_closes() {
        let (dir, mut s) = state_with(NOTE);
        s.close_tab("Plan.md");
        assert!(s.kernel.buffers.position_by_id("Plan.md").is_none());
        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        type_draft(&mut s, &key, "graph TD\nNO TAB");
        // Editor-window syncing must not close the diagram's buffer.
        s.sync_window_editors();
        assert!(buffer(&s).contains("NO TAB"));
        s.close_window(&key);
        s.poll();
        assert!(
            s.kernel.buffers.position_by_id("Plan.md").is_none(),
            "closed with the window"
        );
        let on_disk = std::fs::read_to_string(dir.path().join("Plan.md")).unwrap();
        assert!(
            on_disk.contains("graph TD\nNO TAB"),
            "saved as it closed: {on_disk}"
        );
    }

    const TWO: &str = "```mermaid\nAAA\n```\n\n```mermaid\nBBB\n```\n";

    #[test]
    fn deleting_the_block_does_not_move_the_window_onto_the_next() {
        let (_dir, mut s) = state_with(TWO);
        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        s.diagram_edit_mut(&key).unwrap().text = "AAA mine".into();
        s.on_diagram_typed(&key);
        edit_tab(&mut s, "```mermaid\nBBB\n```\n");
        let d = &s.windows.diagram_drafts[&key];
        assert!(d.missing, "the block is gone, not BBB");
        assert!(d.conflict.is_none());
        type_draft(&mut s, &key, "AAA mine");
        assert_eq!(buffer(&s), "```mermaid\nBBB\n```\n", "BBB untouched");
        // Undoing the deletion finds it again.
        s.active_edit_mut().unwrap().undo();
        s.on_active_buffer_changed();
        s.sync_diagram_windows();
        assert!(!s.windows.diagram_drafts[&key].missing);
        assert_eq!(s.windows.diagram_drafts[&key].index, 0);
    }

    #[test]
    fn saving_for_the_agent_leaves_a_conflicted_draft_waiting_for_its_choice() {
        let (_dir, mut s) = state_with(NOTE);
        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        s.diagram_edit_mut(&key).unwrap().text = "graph TD\nMINE".into();
        s.on_diagram_typed(&key);
        edit_tab(&mut s, &NOTE.replace("A-->B", "THEIRS"));
        assert!(s.windows.diagram_drafts[&key].conflict.is_some());

        // The window stays open: nothing is added, and the choice is still the user's.
        s.flush_all_dirty_keeping_windows();
        assert_eq!(buffer(&s), NOTE.replace("A-->B", "THEIRS"));
        assert!(s.windows.diagram_drafts[&key].conflict.is_some());
        assert_eq!(s.windows.diagram_drafts[&key].index, 0);

        // A quit is held for it once; quitting anyway keeps the draft at the note's end.
        assert!(!s.quit_requested(false));
        assert_eq!(buffer(&s), NOTE.replace("A-->B", "THEIRS"));
        assert!(s.quit_requested(false));
        assert!(buffer(&s).contains("THEIRS"));
        assert!(buffer(&s).contains("graph TD\nMINE"));
    }

    #[test]
    fn a_block_at_the_very_end_keeps_its_window_when_a_copy_is_added_below() {
        let text = "# Plan\n\n```mermaid\nA-->B\n```";
        let (_dir, mut s) = state_with(text);
        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        for added in ["\n\n```mermaid\nA-->B\n```", "\n\n```mermaid\nA-->B\n```\n"] {
            edit_tab(&mut s, &format!("{text}{added}"));
            s.sync_diagram_windows();
            let d = &s.windows.diagram_drafts[&key];
            assert!(!d.missing, "{added:?}");
            assert_eq!(d.index, 0, "still the first block: {added:?}");
            edit_tab(&mut s, text);
            s.sync_diagram_windows();
            assert_eq!(s.windows.diagram_drafts[&key].index, 0);
        }
    }

    #[test]
    fn a_flush_finds_the_block_first() {
        let (_dir, mut s) = state_with(NOTE);
        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        s.diagram_edit_mut(&key).unwrap().text = "graph TD\nMINE".into();
        s.on_diagram_typed(&key);
        // A block added above, and no poll before everything is saved.
        let above = format!("```mermaid\npie\n\"x\" : 1\n```\n{NOTE}");
        s.active_edit_mut().unwrap().replace_text_recorded(&above);
        s.on_active_buffer_changed();
        s.flush_all_dirty();
        let text = buffer(&s);
        assert!(
            text.starts_with("```mermaid\npie\n\"x\" : 1\n```\n"),
            "{text}"
        );
        assert!(text.contains("graph TD\nMINE"), "{text}");
    }

    #[test]
    fn identical_diagrams_keep_their_own_windows() {
        let t = "```mermaid\nX\n```\n\n```mermaid\nX\n```\n";
        let (_dir, mut s) = state_with(t);
        let first = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        let second = s.open_diagram_window(Path::new("Plan.md"), 1).unwrap();
        assert_ne!(first, second);
        edit_tab(&mut s, &format!("```mermaid\nY\n```\n\n{t}"));
        assert_eq!(s.windows.diagram_drafts[&first].index, 1);
        assert_eq!(s.windows.diagram_drafts[&second].index, 2);
        type_draft(&mut s, &second, "X second");
        assert_eq!(
            buffer(&s),
            "```mermaid\nY\n```\n\n```mermaid\nX\n```\n\n```mermaid\nX second\n```\n"
        );
    }

    #[test]
    fn edits_that_cannot_go_in_are_added_not_lost() {
        let (_dir, mut s) = state_with(NOTE);
        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        s.diagram_edit_mut(&key).unwrap().text = "graph TD\nMINE".into();
        s.on_diagram_typed(&key);
        edit_tab(&mut s, &NOTE.replace("A-->B", "THEIRS"));
        assert!(s.windows.diagram_drafts[&key].conflict.is_some());
        s.close_window(&key);
        let text = buffer(&s);
        assert!(text.contains("graph TD\nTHEIRS"), "theirs kept: {text}");
        assert!(
            text.ends_with("```mermaid\ngraph TD\nMINE\n```\n"),
            "mine added: {text}"
        );
    }

    #[test]
    fn an_untouched_window_changes_nothing() {
        let t = "```mermaid\nA-->B\n\n```\ntext\n";
        let (_dir, mut s) = state_with(t);
        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        assert!(!s.windows.diagram_drafts[&key].has_unwritten());
        edit_tab(&mut s, &t.replace("text", "more text"));
        assert!(s.windows.diagram_drafts[&key].conflict.is_none());
        s.close_window(&key);
        assert_eq!(buffer(&s), t.replace("text", "more text"));
        // Trailing newlines typed in the window are written as typed.
        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        type_draft(&mut s, &key, "A-->C\n\n");
        assert!(!s.windows.diagram_drafts[&key].has_unwritten());
    }

    #[test]
    fn inserting_is_refused_in_preview_and_inside_code() {
        let (_dir, mut s) = state_with("```rust\nfn");
        set_tab_cursor(&mut s, 9);
        s.run_format_command(core_commands::EDIT_DIAGRAM);
        assert!(s.diagram_windows().is_empty());
        assert_eq!(buffer(&s), "```rust\nfn");
    }

    #[test]
    fn an_item_goes_in_at_the_cursor_and_into_the_note() {
        let (_dir, mut s) = state_with(NOTE);
        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        let edit = s.diagram_edit_mut(&key).unwrap();
        edit.focus = edit.text.len();
        edit.anchor = edit.focus;
        // Item 5 of a flowchart: Next Step.
        s.add_diagram_item(&key, 5);
        let d = &s.windows.diagram_drafts[&key];
        assert_eq!(d.edit.text, "graph TD\nA-->B\nB --> N1[Next step]");
        assert_eq!(&d.edit.text[d.edit.anchor..d.edit.focus], "Next step");
        assert!(d.pending_since.is_some());
        type_draft(&mut s, &key, "graph TD\nA-->B\nB --> N1[Next step]");
        assert!(buffer(&s).contains("A-->B\nB --> N1[Next step]\n```"));
        // Undo in the window takes it out again.
        s.diagram_edit_mut(&key).unwrap().undo();
        assert_eq!(s.windows.diagram_drafts[&key].edit.text, "graph TD\nA-->B");
    }
}
