use crate::Result;
use crate::vault::{is_markdown_path, should_ignore_entry};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiskEvent {
    Created(PathBuf),
    Modified(PathBuf),
    Removed(PathBuf),
    TreeChanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskChangeAction {
    IgnoreSelfWrite,
    AutoReload,
    ShowConflict,
}

/// Tracks last-saved BLAKE3 hashes per note to distinguish our own auto-saves
/// from genuine external edits made on disk.
#[derive(Debug, Default, Clone)]
pub struct SyncTracker {
    last_saved_hashes: HashMap<PathBuf, [u8; 32]>,
}

impl SyncTracker {
    pub fn record_saved(&mut self, rel_path: PathBuf, hash: [u8; 32]) {
        self.last_saved_hashes.insert(rel_path, hash);
    }

    /// The hash last saved or read for `rel_path`, if any.
    pub fn last_saved(&self, rel_path: &Path) -> Option<[u8; 32]> {
        self.last_saved_hashes.get(rel_path).copied()
    }

    pub fn forget(&mut self, rel_path: &Path) {
        self.last_saved_hashes.remove(rel_path);
    }

    pub fn rename(&mut self, old_path: &Path, new_path: PathBuf) {
        if let Some(hash) = self.last_saved_hashes.remove(old_path) {
            self.last_saved_hashes.insert(new_path, hash);
        }
    }

    pub fn classify_disk_change(
        &self,
        rel_path: &Path,
        disk_hash: [u8; 32],
        has_unsaved_edits: bool,
    ) -> DiskChangeAction {
        if let Some(known) = self.last_saved_hashes.get(rel_path) {
            if *known == disk_hash {
                return DiskChangeAction::IgnoreSelfWrite;
            }
        }
        if has_unsaved_edits {
            DiskChangeAction::ShowConflict
        } else {
            DiskChangeAction::AutoReload
        }
    }
}

/// Debounced filesystem watcher for a vault directory.
pub struct VaultWatcher {
    _watcher: RecommendedWatcher,
    rx: Receiver<DiskEvent>,
    /// Files that aren't notes whose new content is reported (those on screen); other such
    /// files only report being created, removed or renamed, so a busy one (a database, a
    /// build output) doesn't wake the app.
    shown: Arc<Mutex<HashSet<PathBuf>>>,
}

impl VaultWatcher {
    pub fn start(vault_root: PathBuf) -> Result<Self> {
        Self::start_with_wake(vault_root, None)
    }

    pub fn start_with_wake(
        vault_root: PathBuf,
        on_wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<Self> {
        let (raw_tx, raw_rx) = mpsc::channel::<notify::Result<Event>>();
        let shown = Arc::new(Mutex::new(HashSet::new()));
        let shown_for_loop = Arc::clone(&shown);
        let (out_tx, out_rx) = mpsc::channel::<DiskEvent>();

        let mut watcher = notify::recommended_watcher(move |res| {
            let _ = raw_tx.send(res);
        })?;
        watcher.watch(&vault_root, RecursiveMode::Recursive)?;

        thread::Builder::new()
            .name("vault-watcher-debounce".into())
            .spawn(move || debounce_loop(vault_root, raw_rx, out_tx, on_wake, shown_for_loop))?;

        Ok(Self {
            _watcher: watcher,
            rx: out_rx,
            shown,
        })
    }

    /// Report content changes of these files that aren't notes (vault-relative paths).
    pub fn set_shown_files(&self, paths: &[PathBuf]) {
        if let Ok(mut shown) = self.shown.lock() {
            shown.clear();
            shown.extend(paths.iter().cloned());
        }
    }

    pub fn drain_events(&self) -> Vec<DiskEvent> {
        let mut events = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            events.push(ev);
        }
        events
    }
}

/// Quiet period after the last relevant event before a batch is emitted.
const DEBOUNCE_WINDOW: Duration = Duration::from_millis(150);
/// Upper bound on how long relevant events may wait, even if the vault never goes quiet
/// (e.g. a database or build output inside the vault rewritten every few milliseconds).
const MAX_BATCH_LATENCY: Duration = Duration::from_millis(1000);

/// Pending, de-duplicated changes waiting to be emitted as one batch.
#[derive(Default)]
struct PendingBatch {
    created: HashSet<PathBuf>,
    modified: HashSet<PathBuf>,
    removed: HashSet<PathBuf>,
    tree_dirty: bool,
    first_at: Option<Instant>,
    last_at: Option<Instant>,
}

impl PendingBatch {
    /// Record one raw notify event. Returns `true` if it changed anything worth emitting.
    fn record(&mut self, vault_root: &Path, event: &Event, shown: &HashSet<PathBuf>) -> bool {
        let mut relevant = false;
        for abs_path in &event.paths {
            let Ok(rel) = abs_path.strip_prefix(vault_root) else {
                continue;
            };
            if rel
                .components()
                .any(|c| should_ignore_entry(&c.as_os_str().to_string_lossy()))
            {
                continue;
            }
            let rel_buf = rel.to_path_buf();
            if is_markdown_path(&rel_buf) {
                match event.kind {
                    EventKind::Create(_) => {
                        // Whether this is a genuinely new note (tree change) or an atomic
                        // replace of an existing one is decided by the kernel, which knows
                        // the indexed notes.
                        self.removed.remove(&rel_buf);
                        self.created.insert(rel_buf);
                        relevant = true;
                    }
                    EventKind::Modify(_) => {
                        if abs_path.exists() {
                            self.modified.insert(rel_buf);
                        } else {
                            self.removed.insert(rel_buf);
                            self.tree_dirty = true;
                        }
                        relevant = true;
                    }
                    EventKind::Remove(_) => {
                        self.created.remove(&rel_buf);
                        self.modified.remove(&rel_buf);
                        self.removed.insert(rel_buf);
                        self.tree_dirty = true;
                        relevant = true;
                    }
                    _ => {}
                }
            } else {
                use notify::event::ModifyKind;
                match event.kind {
                    // A new, gone or renamed file changes the tree.
                    EventKind::Create(_)
                    | EventKind::Remove(_)
                    | EventKind::Modify(ModifyKind::Name(_)) => {
                        self.tree_dirty = true;
                        relevant = true;
                    }
                    // New content of a file on screen: its view reads it again.
                    EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Any)
                        if shown.contains(&rel_buf) =>
                    {
                        self.modified.insert(rel_buf);
                        relevant = true;
                    }
                    _ => {}
                }
            }
        }
        if relevant {
            let now = Instant::now();
            self.first_at.get_or_insert(now);
            self.last_at = Some(now);
        }
        relevant
    }

    fn is_due(&self, now: Instant) -> bool {
        match (self.first_at, self.last_at) {
            (Some(first), Some(last)) => {
                now.saturating_duration_since(last) >= DEBOUNCE_WINDOW
                    || now.saturating_duration_since(first) >= MAX_BATCH_LATENCY
            }
            _ => false,
        }
    }

    /// Drain into ordered disk events (removed, created, modified, tree change).
    fn drain(&mut self) -> Vec<DiskEvent> {
        let mut out: Vec<DiskEvent> = self.removed.drain().map(DiskEvent::Removed).collect();
        out.extend(self.created.drain().map(DiskEvent::Created));
        out.extend(self.modified.drain().map(DiskEvent::Modified));
        if std::mem::take(&mut self.tree_dirty) {
            out.push(DiskEvent::TreeChanged);
        }
        self.first_at = None;
        self.last_at = None;
        out
    }
}

fn debounce_loop(
    vault_root: PathBuf,
    raw_rx: Receiver<notify::Result<Event>>,
    out_tx: Sender<DiskEvent>,
    on_wake: Option<Arc<dyn Fn() + Send + Sync>>,
    shown: Arc<Mutex<HashSet<PathBuf>>>,
) {
    let mut batch = PendingBatch::default();

    loop {
        let timeout = if batch.first_at.is_some() {
            Duration::from_millis(50)
        } else {
            Duration::from_millis(250)
        };

        match raw_rx.recv_timeout(timeout) {
            Ok(Ok(event)) => {
                let shown = shown.lock().map(|s| s.clone()).unwrap_or_default();
                batch.record(&vault_root, &event, &shown);
            }
            Ok(Err(_)) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if batch.is_due(Instant::now()) {
            let events = batch.drain();
            let emitted = !events.is_empty();
            for ev in events {
                let _ = out_tx.send(ev);
            }
            if emitted && let Some(wake) = &on_wake {
                wake();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::content_hash;

    #[test]
    fn sync_tracker_deduplicates_self_writes_and_detects_conflicts() {
        let mut tracker = SyncTracker::default();
        let path = PathBuf::from("Welcome.md");
        let h1 = content_hash("initial");
        let h2 = content_hash("externally changed");

        tracker.record_saved(path.clone(), h1);
        assert_eq!(
            tracker.classify_disk_change(&path, h1, false),
            DiskChangeAction::IgnoreSelfWrite
        );
        assert_eq!(
            tracker.classify_disk_change(&path, h1, true),
            DiskChangeAction::IgnoreSelfWrite
        );
        assert_eq!(
            tracker.classify_disk_change(&path, h2, false),
            DiskChangeAction::AutoReload
        );
        assert_eq!(
            tracker.classify_disk_change(&path, h2, true),
            DiskChangeAction::ShowConflict
        );
    }

    #[test]
    fn batch_ignores_noise_and_flushes_under_constant_churn() {
        use notify::event::{CreateKind, DataChange, ModifyKind};
        let root = PathBuf::from("/vault");
        let mut batch = PendingBatch::default();

        // Constant churn of a non-Markdown file (e.g. an sqlite db) is not relevant
        let noise = Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Any)))
            .add_path(root.join("cache.sqlite"));
        assert!(!batch.record(&root, &noise, &HashSet::new()));
        assert!(batch.first_at.is_none());
        // ...unless it is on screen: then its new content is reported.
        let shown = HashSet::from([PathBuf::from("cache.sqlite")]);
        let mut seen = PendingBatch::default();
        assert!(seen.record(&root, &noise, &shown));
        assert_eq!(seen.drain(), [DiskEvent::Modified("cache.sqlite".into())]);

        let created = Event::new(EventKind::Create(CreateKind::File)).add_path(root.join("New.md"));
        assert!(batch.record(&root, &created, &HashSet::new()));
        let first = batch.first_at.unwrap();

        // Even if relevant events keep arriving faster than the debounce window,
        // the batch becomes due once MAX_BATCH_LATENCY has elapsed since the first one.
        batch.last_at = Some(first + MAX_BATCH_LATENCY);
        assert!(!batch.is_due(first + MAX_BATCH_LATENCY - Duration::from_millis(1)));
        assert!(batch.is_due(first + MAX_BATCH_LATENCY));

        let events = batch.drain();
        assert_eq!(events, vec![DiskEvent::Created(PathBuf::from("New.md"))]);
        assert!(batch.first_at.is_none());
    }
}
