//! Diagram windows: a live editor for one Mermaid block of a note (see
//! [`WindowContent::Diagram`]). The window edits a draft of the block's source and writes it
//! back into the note's buffer a moment after typing stops, on Save and when it closes; each
//! write is one undoable change in the note's tab. The block is found again by its position
//! and, when blocks above it come and go, by the source last seen in it. When the note's block
//! and the draft both changed, writing stops until the user picks one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use doc_markdown::diagram::{
    DIAGRAM_TEMPLATES, insert_mermaid_block, mermaid_block_at, mermaid_blocks, replace_mermaid_body,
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
    fn new(note: PathBuf, index: usize, source: String) -> Self {
        Self {
            note,
            index,
            edit: TextEdit::new(&source).with_return_inserts_newline(true),
            layout_handle: CodeLayoutHandle::new(),
            synced: source,
            pending_since: None,
            conflict: None,
            missing: false,
            split_ratio: 0.4,
        }
    }

    /// The draft has edits that aren't in the note.
    pub fn has_unwritten(&self) -> bool {
        normalized(&self.edit.text) != self.synced
    }
}

pub type DiagramDrafts = HashMap<String, DiagramDraft>;

/// A block's source as the note will hold it: `\n` line endings and no final newline.
fn normalized(source: &str) -> String {
    let s = source.replace("\r\n", "\n");
    s.strip_suffix('\n').unwrap_or(&s).to_owned()
}

/// What became of a window's block when the note was read.
enum Found {
    /// Block `index`, with its source.
    At(usize, String),
    Missing,
}

/// Find the block a window last saw as `synced` at `index` in `text`: the same block if it
/// still holds that source, else the nearest block that does (blocks above it came or went),
/// else whatever block is at `index` now (it was edited in the note).
fn locate(text: &str, index: usize, synced: &str) -> Found {
    let blocks = mermaid_blocks(text);
    let sources: Vec<String> = blocks.iter().map(|b| b.source(text)).collect();
    if sources.get(index).is_some_and(|s| s == synced) {
        return Found::At(index, sources[index].clone());
    }
    if let Some(i) = (0..sources.len())
        .filter(|&i| sources[i] == synced)
        .min_by_key(|&i| i.abs_diff(index))
    {
        return Found::At(i, sources[i].clone());
    }
    match sources.get(index) {
        Some(s) => Found::At(index, s.clone()),
        None => Found::Missing,
    }
}

impl AppState {
    pub(crate) fn diagram_windows(&self) -> Vec<(String, PathBuf, usize)> {
        self.windows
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
            .chain(self.diagram_drafts.values().map(|d| d.note.clone()))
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
        let note = match self.editing_window.clone() {
            Some(key) => self.window_editors.get(&key).map(|w| w.note.clone()),
            None => self.active_buffer().map(|b| b.rel_path.clone()),
        };
        let Some(note) = note else {
            self.set_status("Open a note to add a diagram");
            return;
        };
        let Some(edit) = self.active_edit_mut() else {
            return;
        };
        if let Some(index) = mermaid_block_at(&edit.text, edit.focus.min(edit.text.len())) {
            self.open_diagram_window(&note, index);
            return;
        }
        let sel = Selection {
            start: edit.anchor,
            end: edit.focus,
        };
        let (res, index) = insert_mermaid_block(&edit.text, sel, DIAGRAM_TEMPLATES[0].source);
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

        // Closed windows: their last edits go into the note first.
        let closed: Vec<String> = self
            .diagram_drafts
            .keys()
            .filter(|k| !windows.iter().any(|(w, ..)| w == *k))
            .cloned()
            .collect();
        for key in closed {
            self.write_diagram(&key, true);
            self.diagram_drafts.remove(&key);
            changed = true;
        }

        for (key, note, index) in windows {
            let Some(idx) = self.ensure_window_buffer(&note) else {
                continue;
            };
            let text = self.kernel.buffers.buffers[idx].content.clone();
            if !self.diagram_drafts.contains_key(&key) {
                let source = match mermaid_blocks(&text).get(index) {
                    Some(b) => b.source(&text),
                    None => String::new(),
                };
                let mut draft = DiagramDraft::new(note.clone(), index, source);
                draft.missing = mermaid_blocks(&text).len() <= index;
                self.diagram_drafts.insert(key.clone(), draft);
                changed = true;
                continue;
            }
            let draft = self.diagram_drafts.get_mut(&key).expect("checked above");
            if draft.note != note {
                // The window followed a rename.
                draft.note = note.clone();
                changed = true;
            }
            match locate(&text, draft.index, &draft.synced) {
                Found::Missing => {
                    if !draft.missing {
                        draft.missing = true;
                        changed = true;
                    }
                }
                Found::At(i, source) => {
                    if draft.missing {
                        draft.missing = false;
                        changed = true;
                    }
                    if i != draft.index {
                        draft.index = i;
                        changed = true;
                    }
                    if source != draft.synced {
                        // Changed in the note.
                        if draft.has_unwritten() {
                            if draft.conflict.as_deref() != Some(source.as_str()) {
                                draft.conflict = Some(source);
                                changed = true;
                            }
                        } else {
                            draft.edit.amend_text(source.clone());
                            draft.synced = source;
                            draft.conflict = None;
                            changed = true;
                        }
                    } else if draft.conflict.is_some() {
                        // The note went back to what the draft was based on.
                        draft.conflict = None;
                        changed = true;
                    }
                }
            }
            let index = draft.index;
            let due = draft
                .pending_since
                .is_some_and(|t| t.elapsed() >= DIAGRAM_WRITE_DELAY);
            if index != draft_index_of(&self.windows, &key) {
                self.set_diagram_window_index(&key, index);
            }
            if due && self.write_diagram(&key, false) {
                changed = true;
            }
        }
        changed
    }

    /// The window's content follows its block's new position (so reopening finds it, and the
    /// session saves it).
    fn set_diagram_window_index(&mut self, key: &str, index: usize) {
        if let Some(entry) = self.windows.get_mut(key)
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
        if let Some(d) = self.diagram_drafts.get_mut(key) {
            d.pending_since = Some(Instant::now());
        }
        if let Some(tx) = &self.autosave_wake_tx {
            let _ = tx.send(Instant::now() + DIAGRAM_WRITE_DELAY + Duration::from_millis(20));
        }
    }

    /// Write window `key`'s draft into its note's block. Nothing is written while the note and
    /// the draft are in conflict, while the block is missing, or into a buffer in conflict with
    /// disk. `closing` says the window is going away (a status line says what was kept).
    /// Returns whether the note changed.
    fn write_diagram(&mut self, key: &str, closing: bool) -> bool {
        let Some(draft) = self.diagram_drafts.get_mut(key) else {
            return false;
        };
        draft.pending_since = None;
        if !draft.has_unwritten() {
            return false;
        }
        if draft.conflict.is_some() || draft.missing {
            if closing {
                self.set_status(
                    "The diagram's edits weren't written: its block changed or is gone",
                );
            }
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
        if self.kernel.buffers.buffers[idx].conflict_on_disk {
            self.set_status("This note changed on disk: reload or overwrite it from its tab");
            return false;
        }
        let text = self.kernel.buffers.buffers[idx].content.clone();
        let Some(new) = replace_mermaid_body(&text, index, &source) else {
            return false;
        };
        // What the note now holds for the block (the writer may normalize the source).
        let synced = mermaid_blocks(&new)
            .get(index)
            .map(|b| b.source(&new))
            .unwrap_or(source);
        if let Some(d) = self.diagram_drafts.get_mut(key) {
            d.synced = synced;
        }
        if !self.kernel.replace_buffer_content(idx, new) {
            return false;
        }
        self.sync_buffer_view(idx);
        self.sync_window_editors();
        self.sync_viewer_docs();
        true
    }

    /// Save: write the draft now and save the note.
    pub fn save_diagram_window(&mut self, key: &str) {
        self.write_diagram(key, false);
        let Some(note) = self.diagram_drafts.get(key).map(|d| d.note.clone()) else {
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

    /// Replace the draft with a template (one undo step in the window's editor).
    pub fn apply_diagram_template(&mut self, key: &str, template: usize) {
        let Some(t) = DIAGRAM_TEMPLATES.get(template) else {
            return;
        };
        if let Some(d) = self.diagram_drafts.get_mut(key) {
            d.edit.replace_text_recorded(t.source);
            d.edit.anchor = 0;
            d.edit.focus = 0;
        }
        self.on_diagram_typed(key);
    }

    /// Resolve a conflict with the note's version of the block.
    pub fn diagram_use_note(&mut self, key: &str) {
        if let Some(d) = self.diagram_drafts.get_mut(key)
            && let Some(theirs) = d.conflict.take()
        {
            d.edit.replace_text_recorded(&theirs);
            d.synced = theirs;
            d.pending_since = None;
        }
    }

    /// Resolve a conflict by writing the draft over the note's version.
    pub fn diagram_keep_mine(&mut self, key: &str) {
        if let Some(d) = self.diagram_drafts.get_mut(key)
            && let Some(theirs) = d.conflict.take()
        {
            d.synced = theirs;
        }
        self.write_diagram(key, false);
    }

    /// The block is gone from the note: put the draft back as a new block at the note's end.
    pub fn diagram_insert_again(&mut self, key: &str) {
        let Some(d) = self.diagram_drafts.get(key) else {
            return;
        };
        let (note, source) = (d.note.clone(), normalized(&d.edit.text));
        let Some(idx) = self.kernel.buffers.position_by_path(&note) else {
            return;
        };
        let text = self.kernel.buffers.buffers[idx].content.clone();
        let (res, index) = insert_mermaid_block(&text, Selection::cursor(text.len()), &source);
        if !self.kernel.replace_buffer_content(idx, res.text) {
            return;
        }
        if let Some(d) = self.diagram_drafts.get_mut(key) {
            d.index = index;
            d.synced = source;
            d.missing = false;
            d.conflict = None;
            d.pending_since = None;
        }
        self.set_diagram_window_index(key, index);
        self.sync_buffer_view(idx);
        self.sync_window_editors();
        self.sync_viewer_docs();
    }

    /// Write every draft with unwritten edits now (before the vault closes or the app quits).
    pub fn flush_diagram_windows(&mut self) {
        let keys: Vec<String> = self.diagram_drafts.keys().cloned().collect();
        for key in keys {
            self.write_diagram(&key, false);
        }
    }

    /// Set the source's share of window `key`'s width.
    pub fn set_diagram_split(&mut self, key: &str, ratio: f32) {
        if let Some(d) = self.diagram_drafts.get_mut(key) {
            d.split_ratio = ratio.clamp(0.15, 0.85);
        }
    }

    pub fn diagram_edit_mut(&mut self, key: &str) -> Option<&mut TextEdit> {
        self.diagram_drafts.get_mut(key).map(|d| &mut d.edit)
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
        s.diagram_drafts.get_mut(key).unwrap().pending_since =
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
        let d = &s.diagram_drafts[&key];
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
        assert_eq!(s.diagram_drafts[&key].index, 1);
        assert_eq!(s.diagram_drafts[&key].edit.text, "pie\n\"a\" : 1");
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
        assert!(!s.diagram_drafts[&key].has_unwritten());

        // Undo in the tab: the note goes back, and the window follows it.
        s.active_edit_mut().unwrap().undo();
        s.on_active_buffer_changed();
        s.sync_diagram_windows();
        assert_eq!(buffer(&s), NOTE);
        assert_eq!(s.diagram_drafts[&key].edit.text, "graph TD\nA-->B");
    }

    #[test]
    fn the_window_follows_its_block_when_blocks_come_and_go_above_it() {
        let (_dir, mut s) = state_with(NOTE);
        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        edit_tab(&mut s, &format!("```mermaid\npie\n\"x\" : 1\n```\n{NOTE}"));
        assert_eq!(s.diagram_drafts[&key].index, 1);
        assert!(matches!(
            s.windows.get(&key).unwrap().content,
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
        assert_eq!(s.diagram_drafts[&key].edit.text, "graph TD\nA-->Q");

        // Both changed: nothing is written until the user picks.
        s.diagram_edit_mut(&key).unwrap().text = "graph TD\nMINE".into();
        s.on_diagram_typed(&key);
        edit_tab(&mut s, &NOTE.replace("A-->B", "THEIRS"));
        let d = &s.diagram_drafts[&key];
        assert_eq!(d.conflict.as_deref(), Some("graph TD\nTHEIRS"));
        type_draft(&mut s, &key, "graph TD\nMINE");
        assert!(buffer(&s).contains("THEIRS"), "not overwritten");

        s.diagram_keep_mine(&key);
        assert!(buffer(&s).contains("graph TD\nMINE"));
        assert!(s.diagram_drafts[&key].conflict.is_none());

        // And the other way.
        s.diagram_edit_mut(&key).unwrap().text = "graph TD\nMINE 2".into();
        s.on_diagram_typed(&key);
        edit_tab(&mut s, &NOTE.replace("A-->B", "THEIRS 2"));
        s.diagram_use_note(&key);
        assert_eq!(s.diagram_drafts[&key].edit.text, "graph TD\nTHEIRS 2");
        assert!(!s.diagram_drafts[&key].has_unwritten());
    }

    #[test]
    fn a_deleted_block_can_be_put_back() {
        let (_dir, mut s) = state_with(NOTE);
        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        edit_tab(&mut s, "# Plan\n\nafter\n");
        assert!(s.diagram_drafts[&key].missing);
        type_draft(&mut s, &key, "graph TD\nX");
        assert_eq!(buffer(&s), "# Plan\n\nafter\n", "nowhere to write");
        s.diagram_insert_again(&key);
        let text = buffer(&s);
        assert!(text.ends_with("```mermaid\ngraph TD\nX\n```\n"), "{text}");
        assert!(!s.diagram_drafts[&key].missing);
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
        assert!(s.diagram_drafts.is_empty());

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
}
