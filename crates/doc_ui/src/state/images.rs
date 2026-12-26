//! Bounded retention for decoded preview images.
//!
//! The preview keeps `rune::Image` handles alive across frames so images do not flicker or
//! reload on every repaint. Without a bound, every distinct image ever shown — including one
//! plugin SVG per keystroke inside a chart block, keyed by content hash — stays decoded for the
//! life of the process.

use std::collections::HashMap;

use rune::Image;

/// Where a retained image came from; file images are invalidated when the vault changes on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageSource {
    /// Loaded from a path inside or near the vault.
    File,
    /// Generated in memory (plugin SVG output).
    Generated,
}

/// Image handle that may still be loading.
pub trait Retainable: Clone {
    /// `true` once loading finished (successfully or not).
    fn is_settled(&self) -> bool;
}

impl Retainable for Image {
    fn is_settled(&self) -> bool {
        self.is_ready() || self.error().is_some()
    }
}

struct Entry<I> {
    image: I,
    ready: bool,
    source: ImageSource,
    last_used: u64,
}

/// LRU-style image retention with per-source caps.
///
/// Entries touched since the previous [`RetainedImages::begin_frame`] are never evicted, so a
/// note that genuinely shows more images than the cap does not thrash; only images that have
/// scrolled away or been superseded are dropped once a cap is exceeded.
pub struct RetainedImages<I: Retainable = Image> {
    entries: HashMap<String, Entry<I>>,
    frame: u64,
    max_files: usize,
    max_generated: usize,
}

impl<I: Retainable> Default for RetainedImages<I> {
    fn default() -> Self {
        Self::with_caps(96, 24)
    }
}

impl<I: Retainable> RetainedImages<I> {
    pub fn with_caps(max_files: usize, max_generated: usize) -> Self {
        Self {
            entries: HashMap::new(),
            frame: 1,
            max_files,
            max_generated,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Look up a retained image and mark it as used in the current frame.
    pub fn get(&mut self, key: &str) -> Option<I> {
        let frame = self.frame;
        self.entries.get_mut(key).map(|e| {
            e.last_used = frame;
            e.image.clone()
        })
    }

    pub fn insert(&mut self, key: String, image: I, source: ImageSource) {
        let ready = image.is_settled();
        self.entries.insert(
            key,
            Entry {
                image,
                ready,
                source,
                last_used: self.frame,
            },
        );
        self.evict(source);
    }

    /// Start a new frame; returns `true` if any image finished loading (or failed) since the
    /// last call, meaning the preview should repaint.
    pub fn begin_frame(&mut self) -> bool {
        self.frame += 1;
        let mut changed = false;
        for e in self.entries.values_mut() {
            if !e.ready && e.image.is_settled() {
                e.ready = true;
                changed = true;
            }
        }
        changed
    }

    /// Drop every file-backed image (the files may have changed on disk).
    pub fn clear_files(&mut self) {
        self.entries.retain(|_, e| e.source != ImageSource::File);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// The keys held (the paths the preview resolved).
    pub fn keys(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }

    /// Drop the images whose key `matches` (a file that changed); returns their handles.
    pub fn remove_matching(&mut self, matches: impl Fn(&str) -> bool) -> Vec<I> {
        let keys: Vec<String> = self
            .entries
            .keys()
            .filter(|k| matches(k))
            .cloned()
            .collect();
        keys.into_iter()
            .filter_map(|k| self.entries.remove(&k).map(|e| e.image))
            .collect()
    }

    fn evict(&mut self, source: ImageSource) {
        let cap = match source {
            ImageSource::File => self.max_files,
            ImageSource::Generated => self.max_generated,
        };
        let count = self.entries.values().filter(|e| e.source == source).count();
        if count <= cap {
            return;
        }
        // Only entries not used in the current or previous frame are candidates.
        let protect_from = self.frame.saturating_sub(1);
        let mut candidates: Vec<(u64, String)> = self
            .entries
            .iter()
            .filter(|(_, e)| e.source == source && e.last_used < protect_from)
            .map(|(k, e)| (e.last_used, k.clone()))
            .collect();
        candidates.sort();
        for (_, key) in candidates.into_iter().take(count - cap) {
            self.entries.remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[derive(Clone)]
    struct FakeImage(Rc<Cell<bool>>);

    impl Retainable for FakeImage {
        fn is_settled(&self) -> bool {
            self.0.get()
        }
    }

    fn img(ready: bool) -> FakeImage {
        FakeImage(Rc::new(Cell::new(ready)))
    }

    #[test]
    fn generated_images_are_bounded_while_visible_ones_survive() {
        let mut r: RetainedImages<FakeImage> = RetainedImages::with_caps(4, 3);
        r.insert("file:a.png".into(), img(true), ImageSource::File);

        // Typing in a chart block: a new SVG every frame
        for i in 0..50 {
            r.begin_frame();
            r.get("file:a.png");
            r.insert(format!("svg:{i}"), img(true), ImageSource::Generated);
        }
        let generated = r
            .entries
            .values()
            .filter(|e| e.source == ImageSource::Generated)
            .count();
        assert!(generated <= 3, "kept {generated} generated images");
        assert!(r.get("file:a.png").is_some(), "in-use file image kept");
        assert!(r.get("svg:49").is_some(), "latest render kept");

        // Images used in the current frame are never evicted, even above the cap
        r.begin_frame();
        for i in 0..10 {
            r.insert(format!("file:{i}"), img(true), ImageSource::File);
        }
        assert_eq!(
            r.entries
                .values()
                .filter(|e| e.source == ImageSource::File)
                .count(),
            11
        );

        r.clear_files();
        assert!(r.get("file:a.png").is_none());
        assert!(r.get("svg:49").is_some());
    }

    #[test]
    fn begin_frame_reports_newly_loaded_images() {
        let mut r: RetainedImages<FakeImage> = RetainedImages::default();
        let pending = img(false);
        r.insert("x".into(), pending.clone(), ImageSource::File);
        assert!(!r.begin_frame());
        pending.0.set(true);
        assert!(r.begin_frame());
        assert!(!r.begin_frame());
    }
}
