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
    /// The system dropped events (its queue overflowed, as in a big `git checkout`): any
    /// note may have changed, so everything should be checked against the disk again.
    Rescan,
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
        // Events name real paths (`/private/var/...` on macOS for `/var/...`): compare them
        // with the real root, or none of them is inside it.
        let vault_root = std::fs::canonicalize(&vault_root).unwrap_or(vault_root);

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
    rescan: bool,
    first_at: Option<Instant>,
    last_at: Option<Instant>,
}

impl PendingBatch {
    /// Record one raw notify event. Returns `true` if it changed anything worth emitting.
    fn record(&mut self, vault_root: &Path, event: &Event, shown: &HashSet<PathBuf>) -> bool {
        if event.need_rescan() {
            self.record_lost_events();
            return true;
        }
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
                        // Where the file is now is what counts: never report it both gone
                        // and changed in one batch.
                        if abs_path.exists() {
                            self.removed.remove(&rel_buf);
                            self.modified.insert(rel_buf);
                        } else {
                            self.created.remove(&rel_buf);
                            self.modified.remove(&rel_buf);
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
                        // A file on screen saved atomically (a temp file renamed over it) is
                        // new content too.
                        if !matches!(event.kind, EventKind::Remove(_))
                            && shown.contains(&rel_buf)
                            && abs_path.exists()
                        {
                            self.modified.insert(rel_buf);
                        }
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

    /// The watcher lost events (an error, or the system's queue overflowed).
    fn record_lost_events(&mut self) {
        self.rescan = true;
        self.tree_dirty = true;
        let now = Instant::now();
        self.first_at.get_or_insert(now);
        self.last_at = Some(now);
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
        if std::mem::take(&mut self.rescan) {
            out.push(DiskEvent::Rescan);
        }
        self.first_at = None;
        self.last_at = None;
        out
    }
}

/// Whether a watcher error means events were missed, so the vault must be compared again.
/// Reading the system's event queue failed (I/O), or the watch limit stopped new folders
/// from being watched. Others (a path gone before it could be watched, a watch already
/// removed) lose nothing: what they concern is reported as a change anyway.
fn error_loses_events(e: &notify::Error) -> bool {
    matches!(
        e.kind,
        notify::ErrorKind::Io(_) | notify::ErrorKind::MaxFilesWatch
    )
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
        // Idle, nothing pending: sleep until the next event (or the watcher is dropped).
        let received = if batch.first_at.is_some() {
            raw_rx.recv_timeout(Duration::from_millis(50))
        } else {
            raw_rx
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        };
        match received {
            Ok(Ok(event)) => match shown.lock() {
                Ok(shown) => {
                    batch.record(&vault_root, &event, &shown);
                }
                Err(_) => {
                    batch.record(&vault_root, &event, &HashSet::new());
                }
            },
            // Events were lost: what changed is unknown.
            Ok(Err(e)) if error_loses_events(&e) => batch.record_lost_events(),
            Ok(Err(_)) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if batch.is_due(Instant::now()) {
            let events = batch.drain();
            let emitted = !events.is_empty();
            let mut gone = false;
            for ev in events {
                gone |= out_tx.send(ev).is_err();
            }
            // Nobody listens any more (the watcher was dropped): no more wake-ups.
            if gone {
                break;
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
    fn only_errors_that_lose_events_ask_for_a_rescan() {
        use notify::{Error, ErrorKind};
        assert!(error_loses_events(&Error::new(ErrorKind::MaxFilesWatch)));
        assert!(error_loses_events(&Error::io(std::io::Error::other(
            "read"
        ))));
        assert!(!error_loses_events(&Error::path_not_found()));
        assert!(!error_loses_events(&Error::watch_not_found()));
        assert!(!error_loses_events(&Error::generic("x")));
    }

    #[test]
    fn lost_events_ask_for_a_rescan() {
        use notify::event::Flag;
        let root = PathBuf::from("/vault");
        let mut batch = PendingBatch::default();
        let overflow = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        assert!(batch.record(&root, &overflow, &HashSet::new()));
        assert_eq!(batch.drain(), [DiskEvent::TreeChanged, DiskEvent::Rescan]);
        batch.record_lost_events();
        assert_eq!(batch.drain(), [DiskEvent::TreeChanged, DiskEvent::Rescan]);
    }

    #[test]
    fn a_note_replaced_within_a_batch_is_reported_once_as_it_ends() {
        use notify::event::{DataChange, ModifyKind, RemoveKind};
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path().to_path_buf();
        let note = root.join("A.md");
        let remove = Event::new(EventKind::Remove(RemoveKind::File)).add_path(note.clone());
        let modify =
            Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Any))).add_path(note.clone());

        // Removed, then there again: a change, not a removal.
        std::fs::write(&note, "new").unwrap();
        let mut batch = PendingBatch::default();
        batch.record(&root, &remove, &HashSet::new());
        batch.record(&root, &modify, &HashSet::new());
        let events = batch.drain();
        assert!(
            !events.contains(&DiskEvent::Removed("A.md".into())),
            "{events:?}"
        );
        assert!(events.contains(&DiskEvent::Modified("A.md".into())));

        // Changed, then gone: a removal only.
        std::fs::remove_file(&note).unwrap();
        let mut batch = PendingBatch::default();
        let create =
            Event::new(EventKind::Create(notify::event::CreateKind::File)).add_path(note.clone());
        batch.record(&root, &create, &HashSet::new());
        batch.record(&root, &modify, &HashSet::new());
        let events = batch.drain();
        assert_eq!(
            events,
            [DiskEvent::Removed("A.md".into()), DiskEvent::TreeChanged]
        );
    }

    #[test]
    fn a_shown_file_saved_by_renaming_over_it_reports_new_content() {
        use notify::event::{ModifyKind, RenameMode};
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::write(root.join("pic.png"), "png").unwrap();
        let shown = HashSet::from([PathBuf::from("pic.png")]);
        let renamed = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::To)))
            .add_path(root.join("pic.png"));
        let mut batch = PendingBatch::default();
        assert!(batch.record(&root, &renamed, &shown));
        assert_eq!(
            batch.drain(),
            [
                DiskEvent::Modified("pic.png".into()),
                DiskEvent::TreeChanged
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_watcher_started_on_a_symlinked_path_still_sees_changes() {
        let base = tempfile::TempDir::new().unwrap();
        let real = base.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = base.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let watcher = VaultWatcher::start(link).unwrap();
        std::fs::write(real.join("New.md"), "x").unwrap();
        // Poll for up to 10 s: only the arrival time varies, not the result.
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut seen = Vec::new();
        while Instant::now() < deadline && !seen.contains(&DiskEvent::Created("New.md".into())) {
            seen.extend(watcher.drain_events());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            seen.contains(&DiskEvent::Created("New.md".into())),
            "{seen:?}"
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
