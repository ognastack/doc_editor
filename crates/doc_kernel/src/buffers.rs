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

    pub fn push_and_activate(&mut self, buf: DocumentBuffer) -> usize {
        self.buffers.push(buf);
        let idx = self.buffers.len() - 1;
        self.active_index = Some(idx);
        idx
    }

    pub fn select_by_id(&mut self, id: &str) -> bool {
        if let Some(idx) = self.position_by_id(id) {
            self.active_index = Some(idx);
            true
        } else {
            false
        }
    }

    pub fn close_index(&mut self, idx: usize) -> Option<DocumentBuffer> {
        if idx >= self.buffers.len() {
            return None;
        }
        let removed = self.buffers.remove(idx);
        if self.buffers.is_empty() {
            self.active_index = None;
        } else if let Some(active) = self.active_index {
            if active == idx {
                self.active_index = Some(idx.min(self.buffers.len() - 1));
            } else if active > idx {
                self.active_index = Some(active - 1);
            }
        }
        Some(removed)
    }

    pub fn reorder(&mut self, from: usize, to: usize) -> bool {
        if from >= self.buffers.len() || to >= self.buffers.len() || from == to {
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
