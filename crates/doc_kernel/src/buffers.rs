use doc_markdown::PreparedDocument;
use doc_markdown::editor_ops::byte_offset_to_line_col;
use doc_storage::{normalize_slash_path, note_title, word_and_char_count};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const AUTOSAVE_DEBOUNCE: Duration = Duration::from_millis(500);

/// Pure backend state for an open Markdown document tab (zero Rune UI types).
#[derive(Debug, Clone)]
pub struct DocumentBuffer {
    pub rel_path: PathBuf,
    pub id: String,
    pub title: String,
    pub content: String,
    pub cursor_byte: usize,
    pub selection_anchor: usize,
    pub prepared: PreparedDocument,
    pub dirty: bool,
    pub last_edit_at: Option<Instant>,
    pub conflict_on_disk: bool,
    /// Shown in the tab strip. A buffer that isn't is open only for an editor window: it is
    /// saved and guarded like any other, but it is not a tab.
    pub in_tab: bool,
}

impl DocumentBuffer {
    pub fn new(rel_path: PathBuf, content: String, prepared: PreparedDocument) -> Self {
        let id = normalize_slash_path(&rel_path);
        let title = note_title(&rel_path);
        Self {
            rel_path,
            id,
            title,
            content,
            cursor_byte: 0,
            selection_anchor: 0,
            prepared,
            dirty: false,
            last_edit_at: None,
            conflict_on_disk: false,
            in_tab: true,
        }
    }

    pub fn line_count(&self) -> usize {
        self.content.bytes().filter(|&b| b == b'\n').count() + 1
    }

    pub fn cursor_line_col(&self) -> (usize, usize) {
        byte_offset_to_line_col(&self.content, self.cursor_byte)
    }

    pub fn word_and_char_counts(&self) -> (usize, usize) {
        word_and_char_count(&self.content)
    }
}

/// Manages open document buffers, active tab selection, reordering, and autosave eligibility.
///
/// Tabs come first: `buffers[..tab_count()]` are the tab strip, in order, and the buffers after
/// them are open only for editor windows (`in_tab` false). `active_index` only ever names a tab,
/// so tab indices and buffer indices are the same for every tab.
#[derive(Debug, Default)]
pub struct BufferManager {
    pub buffers: Vec<DocumentBuffer>,
    pub active_index: Option<usize>,
}

impl BufferManager {
    pub fn clear(&mut self) {
        self.buffers.clear();
        self.active_index = None;
    }

    pub fn active(&self) -> Option<&DocumentBuffer> {
        self.active_index.and_then(|i| self.buffers.get(i))
    }

    pub fn active_mut(&mut self) -> Option<&mut DocumentBuffer> {
        self.active_index.and_then(|i| self.buffers.get_mut(i))
    }

    pub fn position_by_path(&self, rel_path: &Path) -> Option<usize> {
        self.buffers.iter().position(|b| b.rel_path == rel_path)
    }

    pub fn position_by_id(&self, id: &str) -> Option<usize> {
        self.buffers.iter().position(|b| b.id == id)
    }

    /// How many buffers are tabs: they are `buffers[..tab_count()]`.
    pub fn tab_count(&self) -> usize {
        self.buffers.iter().take_while(|b| b.in_tab).count()
    }

    /// The tab strip, in order.
    pub fn tabs(&self) -> &[DocumentBuffer] {
        &self.buffers[..self.tab_count()]
    }

    /// Add `buf` as the last tab and make it active.
    pub fn push_and_activate(&mut self, mut buf: DocumentBuffer) -> usize {
        buf.in_tab = true;
        let idx = self.tab_count();
        self.buffers.insert(idx, buf);
        self.active_index = Some(idx);
        idx
    }

    /// Add `buf` open only for an editor window, not as a tab.
    pub fn push_window_only(&mut self, mut buf: DocumentBuffer) -> usize {
        buf.in_tab = false;
        self.buffers.push(buf);
        self.buffers.len() - 1
    }

    /// Make the tab `id` active. A buffer that isn't a tab can't be: see [`Self::attach`].
    pub fn select_by_id(&mut self, id: &str) -> bool {
        match self.position_by_id(id) {
            Some(idx) if self.buffers[idx].in_tab => {
                self.active_index = Some(idx);
                true
            }
            _ => false,
        }
    }

    /// Remove buffer `idx`, a tab or not. Closing the active tab activates the one that took
    /// its place, else the one before it.
    pub fn close_index(&mut self, idx: usize) -> Option<DocumentBuffer> {
        if idx >= self.buffers.len() {
            return None;
        }
        let was_tab = self.buffers[idx].in_tab;
        let removed = self.buffers.remove(idx);
        if was_tab {
            self.after_tab_removed(idx);
        }
        Some(removed)
    }

    /// Keep the tab's buffer open but take it out of the tab strip, for an editor window. The
    /// tab strip changes as if the tab were closed. Returns the buffer's new index.
    pub fn detach(&mut self, idx: usize) -> Option<usize> {
        if idx >= self.tab_count() {
            return None;
        }
        let mut buf = self.buffers.remove(idx);
        self.after_tab_removed(idx);
        buf.in_tab = false;
        self.buffers.push(buf);
        Some(self.buffers.len() - 1)
    }

    /// Make a window-only buffer the last tab, and activate it. A tab is just activated.
    pub fn attach(&mut self, idx: usize) -> Option<usize> {
        let buf = self.buffers.get(idx)?;
        if buf.in_tab {
            self.active_index = Some(idx);
            return Some(idx);
        }
        let buf = self.buffers.remove(idx);
        Some(self.push_and_activate(buf))
    }

    fn after_tab_removed(&mut self, idx: usize) {
        let tabs = self.tab_count();
        if tabs == 0 {
            self.active_index = None;
        } else if let Some(active) = self.active_index {
            if active == idx {
                self.active_index = Some(idx.min(tabs - 1));
            } else if active > idx {
                self.active_index = Some(active - 1);
            }
        }
    }

    pub fn reorder(&mut self, from: usize, to: usize) -> bool {
        let tabs = self.tab_count();
        if from >= tabs || to >= tabs || from == to {
            return false;
        }
        let active_id = self.active().map(|b| b.id.clone());
        let item = self.buffers.remove(from);
        self.buffers.insert(to, item);
        if let Some(aid) = active_id {
            self.active_index = self.position_by_id(&aid);
        }
        true
    }

    pub fn due_autosave_indices(&self, now: Instant) -> Vec<usize> {
        self.buffers
            .iter()
            .enumerate()
            .filter_map(|(i, b)| {
                if b.dirty && !b.conflict_on_disk {
                    if let Some(ts) = b.last_edit_at {
                        if now.saturating_duration_since(ts) >= AUTOSAVE_DEBOUNCE {
                            return Some(i);
                        }
                    }
                }
                None
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf(name: &str) -> DocumentBuffer {
        DocumentBuffer::new(
            PathBuf::from(format!("{name}.md")),
            String::new(),
            doc_markdown::prepare_document("", Path::new(""), Path::new(""), |_| None, |_| None),
        )
    }

    fn ids(m: &BufferManager) -> Vec<(String, bool)> {
        m.buffers.iter().map(|b| (b.id.clone(), b.in_tab)).collect()
    }

    fn active_id(m: &BufferManager) -> Option<String> {
        m.active().map(|b| b.id.clone())
    }

    #[test]
    fn window_only_buffers_stay_after_the_tabs() {
        let mut m = BufferManager::default();
        m.push_and_activate(buf("a"));
        m.push_window_only(buf("w"));
        m.push_and_activate(buf("b"));
        assert_eq!(
            ids(&m),
            vec![
                ("a.md".into(), true),
                ("b.md".into(), true),
                ("w.md".into(), false)
            ]
        );
        assert_eq!(m.tab_count(), 2);
        assert_eq!(active_id(&m).as_deref(), Some("b.md"));
        assert!(!m.select_by_id("w.md"), "a window-only buffer isn't a tab");
        assert!(!m.reorder(0, 2), "reordering stays in the tab strip");
        assert!(m.reorder(1, 0));
        assert_eq!(m.tabs()[0].id, "b.md");
    }

    #[test]
    fn detaching_and_attaching_move_a_buffer_out_of_and_into_the_tabs() {
        let mut m = BufferManager::default();
        for n in ["a", "b", "c"] {
            m.push_and_activate(buf(n));
        }
        m.select_by_id("b.md");
        let w = m.detach(1).unwrap();
        assert_eq!(w, 2);
        assert_eq!(m.tab_count(), 2);
        assert_eq!(active_id(&m).as_deref(), Some("c.md"), "as if b closed");
        assert!(m.detach(2).is_none(), "already window-only");

        let back = m.attach(2).unwrap();
        assert_eq!(back, 2);
        assert_eq!(m.tab_count(), 3);
        assert_eq!(active_id(&m).as_deref(), Some("b.md"));

        m.detach(0);
        m.detach(0);
        m.detach(0);
        assert_eq!(m.tab_count(), 0);
        assert_eq!(m.active_index, None);
        assert_eq!(m.buffers.len(), 3, "still open for their windows");
    }

    #[test]
    fn closing_a_window_only_buffer_leaves_the_active_tab_alone() {
        let mut m = BufferManager::default();
        m.push_and_activate(buf("a"));
        m.push_and_activate(buf("b"));
        m.push_window_only(buf("w"));
        m.select_by_id("a.md");
        m.close_index(2);
        assert_eq!(active_id(&m).as_deref(), Some("a.md"));
        m.close_index(0);
        assert_eq!(active_id(&m).as_deref(), Some("b.md"));
    }
}
