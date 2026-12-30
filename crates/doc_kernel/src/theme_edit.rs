//! The Customize editor's edits to one theme file or style snippet: each change is made to the
//! file's text at once (so the app draws it at once), kept for undo, and written to disk once
//! the edits pause ([`THEME_SAVE_DEBOUNCE`]), the way notes autosave. Comments and the order of
//! the file stay as the user wrote them ([`doc_theme::set_value`]).
//!
//! The session reads and writes its file itself ([`ThemeEditSession::open`],
//! [`ThemeEditSession::flush`]), only as a regular file and never through a link at its name
//! (`doc_storage::themes::read_theme_file_checked`), and a vault's theme only inside the vault.
//! Before each write it reads the file again: if another editor changed it while edits were
//! waiting, nothing is written and the session holds a conflict until the user keeps their
//! edits or takes the file's ([`ThemeEditSession::keep_mine`], [`ThemeEditSession::take_theirs`]),
//! as a note does. A write that fails is reported once and tried again on the next edit, or
//! after a pause that grows ([`SAVE_RETRY`]), never on every poll.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use doc_storage::themes::{MAX_THEME_FILE_BYTES, read_theme_file_checked, save_theme_file};
use doc_theme::{Diagnostic, Scope, ThemeDoc, parse, parse_input, remove_value, set_value};

/// How long edits must pause before the file is written.
pub const THEME_SAVE_DEBOUNCE: Duration = Duration::from_millis(600);

/// The most edits kept for undo.
pub const MAX_UNDO: usize = 200;

/// The most text undo and redo keep between them: the oldest edits go past it.
pub const MAX_HISTORY_BYTES: usize = 16 << 20;

/// How long after a failed write it is tried again (unless an edit comes first); each failure
/// in a row doubles it, up to [`SAVE_RETRY_MAX`].
pub const SAVE_RETRY: Duration = Duration::from_secs(5);
pub const SAVE_RETRY_MAX: Duration = Duration::from_secs(120);

/// What is being edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditTarget {
    /// A theme, by id (`user:<name>`, or `vault` once the user allowed it).
    Theme(String),
    /// A style snippet, by id (its file name).
    Snippet(String),
}

/// What [`ThemeEditSession::flush`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Flushed {
    /// Nothing waited to be written (or a conflict or a failure holds it back).
    Nothing,
    /// The file was written.
    Saved,
    /// The file changed on disk since it was read: not written; see
    /// [`ThemeEditSession::conflict`].
    Conflict,
    /// The write failed, with why; `first` when this failure is new (report it then only).
    Failed { message: String, first: bool },
}

/// What [`ThemeEditSession::disk_changed`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskChange {
    /// The file is as last read or written (or can't be read now).
    Same,
    /// It changed, and with no edits waiting it was taken as it is.
    Taken,
    /// It changed while edits were waiting: a conflict.
    Conflict,
}

/// A write that failed: why, when to try again, and how long the next wait is.
#[derive(Debug, Clone)]
struct SaveFailure {
    message: String,
    retry_at: Instant,
    backoff: Duration,
}

/// One file's edits.
#[derive(Debug, Clone)]
pub struct ThemeEditSession {
    pub target: EditTarget,
    pub path: PathBuf,
    /// How the file is named in its problems.
    pub shown: String,
    /// The vault a vault's theme must stay in (none for the user's own files).
    pub vault_root: Option<PathBuf>,
    /// The file as edited.
    text: String,
    /// The file as it was when editing began, for "Revert all".
    opened: String,
    /// The file as last written (or read).
    saved: String,
    undo: Vec<String>,
    redo: Vec<String>,
    /// The bytes `undo` and `redo` hold.
    history_bytes: usize,
    last_edit: Option<Instant>,
    /// Bumped on every change of `text`.
    revision: u64,
    /// `text` read as a theme, worked out once per revision.
    parsed: OnceCell<Arc<(ThemeDoc, Vec<Diagnostic>)>>,
    /// The file as another editor left it, while edits here wait: nothing is written until the
    /// user chooses.
    conflict: Option<String>,
    failure: Option<SaveFailure>,
}

impl ThemeEditSession {
    /// Edits `text`, the file at `path` as just read.
    pub fn new(target: EditTarget, path: PathBuf, shown: String, text: String) -> Self {
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned();
        ThemeEditSession {
            target,
            path,
            shown,
            vault_root: None,
            opened: text.clone(),
            saved: text.clone(),
            text,
            undo: Vec::new(),
            redo: Vec::new(),
            history_bytes: 0,
            last_edit: None,
            revision: 0,
            parsed: OnceCell::new(),
            conflict: None,
            failure: None,
        }
    }

    /// Reads the file at `path` and edits it. `vault_root` is the vault a vault's theme belongs
    /// to: its file is then written only inside it. A link, a pipe or anything but a regular
    /// file is refused, with why.
    pub fn open(
        target: EditTarget,
        path: PathBuf,
        shown: String,
        vault_root: Option<&Path>,
    ) -> Result<Self, String> {
        let text = read_theme_file_checked(&path)?;
        let mut s = Self::new(target, path, shown, text);
        s.vault_root = vault_root.map(Path::to_path_buf);
        Ok(s)
    }

    /// The file's text as edited.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Changes every time the text does.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The file read as a theme, with its problems: worked out once per revision.
    pub fn doc(&self) -> Arc<(ThemeDoc, Vec<Diagnostic>)> {
        self.parsed
            .get_or_init(|| Arc::new(parse(&self.text, &self.shown)))
            .clone()
    }

    fn set_text(&mut self, next: String) {
        self.text = next;
        self.revision += 1;
        self.parsed = OnceCell::new();
    }

    fn replace(&mut self, next: String) -> bool {
        if next == self.text {
            return false;
        }
        let prev = std::mem::take(&mut self.text);
        self.set_text(next);
        self.history_bytes += prev.len();
        self.undo.push(prev);
        self.history_bytes -= self.redo.drain(..).map(|r| r.len()).sum::<usize>();
        self.trim_history();
        self.touched();
        true
    }

    /// Drops the oldest undo steps past [`MAX_UNDO`] or [`MAX_HISTORY_BYTES`].
    fn trim_history(&mut self) {
        while self.undo.len() > MAX_UNDO
            || (self.history_bytes > MAX_HISTORY_BYTES && !self.undo.is_empty())
        {
            self.history_bytes -= self.undo.remove(0).len();
        }
        while self.history_bytes > MAX_HISTORY_BYTES && !self.redo.is_empty() {
            self.history_bytes -= self.redo.remove(0).len();
        }
    }

    /// The bytes undo and redo keep.
    pub fn history_bytes(&self) -> usize {
        self.history_bytes
    }

    fn touched(&mut self) {
        let now = Instant::now();
        self.last_edit = Some(now);
        // A failed write is tried again with this edit, once edits pause.
        if let Some(f) = &mut self.failure {
            f.retry_at = now;
        }
    }

    /// `next` as the new text, unless the file would be larger than a theme file may be.
    fn checked(next: String) -> Result<String, String> {
        if next.len() as u64 > MAX_THEME_FILE_BYTES {
            return Err(format!(
                "The file would be larger than {} KB, the most a theme file may be",
                MAX_THEME_FILE_BYTES / 1024
            ));
        }
        Ok(next)
    }

    /// Sets `key` in `scope` to what was typed, `input`, checked first (a value that can't be
    /// used, a number out of its range, or a file grown past [`MAX_THEME_FILE_BYTES`] is
    /// refused with why). Returns whether it changed.
    pub fn set(&mut self, scope: Scope, key: &str, input: &str) -> Result<bool, String> {
        let value = parse_input(key, input)?;
        let next = Self::checked(set_value(&self.text, scope, key, &value)?)?;
        Ok(self.replace(next))
    }

    /// Takes `key` out of `scope`, so the value it builds on shows again. Returns whether the
    /// file set it there.
    pub fn reset(&mut self, scope: Scope, key: &str) -> Result<bool, String> {
        let next = Self::checked(remove_value(&self.text, scope, key)?)?;
        Ok(self.replace(next))
    }

    /// Goes back one edit. Returns whether there was one.
    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo.pop() else {
            return false;
        };
        let cur = std::mem::take(&mut self.text);
        self.set_text(prev);
        self.redo.push(cur);
        self.recount();
        self.touched();
        true
    }

    /// Goes forward one undone edit.
    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        let cur = std::mem::take(&mut self.text);
        self.set_text(next);
        self.undo.push(cur);
        self.recount();
        self.touched();
        true
    }

    fn recount(&mut self) {
        self.history_bytes = self.undo.iter().chain(&self.redo).map(String::len).sum();
        self.trim_history();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Back to the file as it was when editing began (one edit, so it can be undone).
    pub fn revert_all(&mut self) -> bool {
        let opened = self.opened.clone();
        self.replace(opened)
    }

    /// Whether anything changed since editing began.
    pub fn changed_since_opened(&self) -> bool {
        self.text != self.opened
    }

    /// Whether the text differs from the file as last written.
    pub fn unsaved(&self) -> bool {
        self.text != self.saved
    }

    /// Whether the file should be written now: there are edits, none for
    /// [`THEME_SAVE_DEBOUNCE`], no conflict waits for the user, and a failed write's pause is
    /// over.
    pub fn save_due(&self, now: Instant) -> bool {
        self.save_at().is_some_and(|at| now >= at)
    }

    /// When the next write is due, if one is waiting (to wake the app then).
    pub fn save_at(&self) -> Option<Instant> {
        if !self.unsaved() || self.conflict.is_some() {
            return None;
        }
        let at = self.last_edit? + THEME_SAVE_DEBOUNCE;
        Some(match &self.failure {
            Some(f) => at.max(f.retry_at),
            None => at,
        })
    }

    /// The text was written.
    pub fn saved(&mut self, text: &str) {
        self.saved = text.to_owned();
        self.failure = None;
    }

    /// Why the last write failed, while it waits to be tried again.
    pub fn failure(&self) -> Option<&str> {
        self.failure.as_ref().map(|f| f.message.as_str())
    }

    /// The file as another editor saved it, while edits here wait for the user's choice.
    pub fn conflict(&self) -> Option<&str> {
        self.conflict.as_deref()
    }

    /// Writes the edits now, if any wait (debounce or not; a conflict or a failure's pause
    /// still holds them). The file is read first: if it changed since it was read or written
    /// here, it isn't written over, and the session holds a conflict instead.
    pub fn flush(&mut self) -> Flushed {
        self.flush_at(Instant::now())
    }

    fn flush_at(&mut self, now: Instant) -> Flushed {
        if !self.unsaved() || self.conflict.is_some() {
            return Flushed::Nothing;
        }
        if self.failure.as_ref().is_some_and(|f| now < f.retry_at) {
            return Flushed::Nothing;
        }
        let text = self.text.clone();
        let written = match read_theme_file_checked(&self.path) {
            // Someone else's edits are the same as these: nothing to write.
            Ok(disk) if disk == text => Ok(()),
            Ok(disk) if disk != self.saved => {
                self.conflict = Some(disk);
                return Flushed::Conflict;
            }
            // As read, or gone (written again).
            Ok(_) => save_theme_file(&self.path, &text, self.vault_root.as_deref()),
            Err(_) if is_gone(&self.path) => {
                save_theme_file(&self.path, &text, self.vault_root.as_deref())
            }
            // There, but it can't be read (a link, too large, not allowed): it isn't
            // written over, and the write is tried again later.
            Err(message) => Err(message),
        };
        match written {
            Ok(()) => {
                self.saved(&text);
                Flushed::Saved
            }
            Err(message) => {
                let first = self.failure.as_ref().is_none_or(|f| f.message != message);
                let backoff = match &self.failure {
                    Some(f) => (f.backoff * 2).min(SAVE_RETRY_MAX),
                    None => SAVE_RETRY,
                };
                self.failure = Some(SaveFailure {
                    message: message.clone(),
                    retry_at: now + backoff,
                    backoff,
                });
                Flushed::Failed { message, first }
            }
        }
    }

    /// The file may have changed on disk, not by this editor (the watcher saw a change): it is
    /// read again. With no edits waiting it is taken as is, and undo can't go back past it;
    /// with edits waiting the session holds a conflict.
    pub fn disk_changed(&mut self) -> DiskChange {
        match read_theme_file_checked(&self.path) {
            Ok(text) => self.file_changed(&text),
            Err(_) => DiskChange::Same,
        }
    }

    /// [`Self::disk_changed`] with the file's text, `text`.
    pub fn file_changed(&mut self, text: &str) -> DiskChange {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        if text == self.saved {
            // Back to what was written: an older conflict is gone.
            self.conflict = None;
            return DiskChange::Same;
        }
        if text == self.text {
            // Saved elsewhere as edited here: these edits are written.
            self.saved(text);
            self.conflict = None;
            return DiskChange::Same;
        }
        if self.unsaved() {
            if self.conflict.as_deref() == Some(text) {
                return DiskChange::Same;
            }
            self.conflict = Some(text.to_owned());
            return DiskChange::Conflict;
        }
        self.set_text(text.to_owned());
        self.saved = text.to_owned();
        self.opened = text.to_owned();
        self.undo.clear();
        self.redo.clear();
        self.history_bytes = 0;
        self.conflict = None;
        DiskChange::Taken
    }

    /// Keep the edits made here over the file's: they are written at once over it.
    pub fn keep_mine(&mut self) {
        if let Some(theirs) = self.conflict.take() {
            self.saved = theirs;
            self.make_save_due();
        }
    }

    /// Take the file as the other editor saved it, in place of the edits here (which undo can
    /// bring back). Returns whether there was a conflict.
    pub fn take_theirs(&mut self) -> bool {
        let Some(theirs) = self.conflict.take() else {
            return false;
        };
        self.saved = theirs.clone();
        self.replace(theirs);
        true
    }

    /// Keeps the edits that can't be written (a conflict, a failed write) as a copy beside
    /// the file, `.<name> (unsaved <stamp>).toml`: hidden, so it is no theme of its own, and
    /// with the checks of a write (a vault's theme's copy stays in the vault). Its path.
    pub fn save_copy(&self, stamp: &str) -> Result<PathBuf, String> {
        let stem = self
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "theme".into());
        let copy = self
            .path
            .with_file_name(format!(".{stem} (unsaved {stamp}).toml"));
        doc_storage::themes::create_theme_copy(&copy, &self.text, self.vault_root.as_deref())?;
        Ok(copy)
    }

    /// Makes the waiting write due now (quitting, tests and scenes, which can't wait).
    pub fn make_save_due(&mut self) {
        if self.unsaved() {
            let past = Instant::now()
                .checked_sub(THEME_SAVE_DEBOUNCE * 2)
                .unwrap_or_else(Instant::now);
            self.last_edit = Some(past);
            if let Some(f) = &mut self.failure {
                f.retry_at = past;
            }
        }
    }
}

/// Whether nothing is at `path` (so writing it makes it again).
fn is_gone(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "# Mine: my theme.\nname = \"Mine\"\n\n[row]\n# rounder rows\nradius = 9\n";

    fn session() -> ThemeEditSession {
        ThemeEditSession::new(
            EditTarget::Theme("user:mine".into()),
            "themes/mine.toml".into(),
            "themes/mine.toml".into(),
            FILE.into(),
        )
    }

    fn radius(s: &ThemeEditSession) -> Option<String> {
        s.doc()
            .0
            .shared
            .iter()
            .find(|e| e.key == "row.radius")
            .map(|e| doc_theme::expr_text(&e.expr))
    }

    #[test]
    fn edits_keep_comments_and_undo_walks_them_back() {
        let mut s = session();
        assert!(s.set(Scope::Shared, "row.radius", "lg").unwrap());
        assert!(s.text().contains("# rounder rows"));
        assert_eq!(radius(&s).as_deref(), Some("lg"));
        assert!(s.set(Scope::Shared, "row.radius", "14").unwrap());
        assert!(
            !s.set(Scope::Shared, "row.radius", "14").unwrap(),
            "no change"
        );
        assert!(s.undo());
        assert_eq!(radius(&s).as_deref(), Some("lg"));
        assert!(s.redo());
        assert_eq!(radius(&s).as_deref(), Some("14"));
        assert!(s.undo() && s.undo());
        assert_eq!(s.text(), FILE);
        assert!(!s.undo());
    }

    #[test]
    fn reset_takes_the_key_out_of_the_file() {
        let mut s = session();
        assert!(s.reset(Scope::Shared, "row.radius").unwrap());
        assert_eq!(radius(&s), None);
        assert!(s.text().contains("# Mine: my theme."));
        assert!(!s.reset(Scope::Shared, "row.radius").unwrap());
        assert!(s.revert_all());
        assert_eq!(s.text(), FILE);
        assert!(s.undo(), "revert all can be undone");
        assert_eq!(radius(&s), None);
    }

    #[test]
    fn values_out_of_range_are_refused() {
        let mut s = session();
        let err = s.set(Scope::Shared, "row.radius", "100000").unwrap_err();
        assert!(err.contains("0 to 999"), "{err}");
        assert!(
            s.set(Scope::Shared, "surface.page", "not a colour(")
                .is_err()
        );
        assert_eq!(s.text(), FILE);
        assert!(!s.can_undo());
    }

    #[test]
    fn the_file_is_written_once_edits_pause() {
        let mut s = session();
        assert!(!s.save_due(Instant::now()));
        s.set(Scope::Dark, "surface.page", "#101010").unwrap();
        assert!(s.unsaved());
        assert!(!s.save_due(Instant::now()), "not while editing");
        assert!(s.save_due(Instant::now() + THEME_SAVE_DEBOUNCE));
        let text = s.text().to_owned();
        s.saved(&text);
        assert!(!s.unsaved() && !s.save_due(Instant::now() + THEME_SAVE_DEBOUNCE * 2));
        // Undoing to what is on disk leaves nothing to write.
        s.set(Scope::Dark, "surface.page", "#202020").unwrap();
        s.undo();
        assert!(!s.unsaved());
    }

    #[test]
    fn a_change_made_elsewhere_is_taken_only_without_waiting_edits() {
        let mut s = session();
        assert_eq!(
            s.file_changed("name = \"Mine\"\n[row]\nradius = 3\n"),
            DiskChange::Taken
        );
        assert_eq!(radius(&s).as_deref(), Some("3"));
        assert!(!s.can_undo());
        s.set(Scope::Shared, "row.radius", "4").unwrap();
        assert_eq!(s.file_changed("name = \"Other\"\n"), DiskChange::Conflict);
        assert_eq!(radius(&s).as_deref(), Some("4"), "the edits stay");
        assert_eq!(s.conflict(), Some("name = \"Other\"\n"));
        assert!(
            !s.save_due(Instant::now() + THEME_SAVE_DEBOUNCE * 4),
            "held"
        );
    }

    fn on_disk(dir: &tempfile::TempDir) -> ThemeEditSession {
        let path = dir.path().join("mine.toml");
        std::fs::write(&path, FILE).unwrap();
        ThemeEditSession::open(
            EditTarget::Theme("user:mine".into()),
            path,
            "themes/mine.toml".into(),
            None,
        )
        .unwrap()
    }

    #[test]
    fn a_change_on_disk_while_edits_wait_is_never_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = on_disk(&dir);
        s.set(Scope::Shared, "row.radius", "4").unwrap();
        let theirs = "name = \"Mine\"\n# theirs\n";
        std::fs::write(&s.path, theirs).unwrap();
        // The watcher hasn't said so yet: the write reads the file first.
        assert_eq!(s.flush(), Flushed::Conflict);
        assert_eq!(std::fs::read_to_string(&s.path).unwrap(), theirs);
        assert_eq!(s.flush(), Flushed::Nothing, "held until the user chooses");

        // Keep mine: written over theirs.
        s.keep_mine();
        assert!(s.save_due(Instant::now()));
        assert_eq!(s.flush(), Flushed::Saved);
        assert!(
            std::fs::read_to_string(&s.path)
                .unwrap()
                .contains("radius = 4")
        );

        // Take theirs: their file, and undo brings mine back.
        s.set(Scope::Shared, "row.radius", "5").unwrap();
        std::fs::write(&s.path, theirs).unwrap();
        assert_eq!(s.disk_changed(), DiskChange::Conflict);
        assert!(s.take_theirs());
        assert_eq!(s.text(), theirs);
        assert!(!s.unsaved());
        assert_eq!(s.flush(), Flushed::Nothing);
        assert!(s.undo());
        assert_eq!(radius(&s).as_deref(), Some("5"));
    }

    #[test]
    fn a_failed_write_is_reported_once_and_tried_again_later_or_on_an_edit() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = on_disk(&dir);
        // A folder where the file was: every write fails.
        std::fs::remove_file(&s.path).unwrap();
        std::fs::create_dir(&s.path).unwrap();
        s.set(Scope::Shared, "row.radius", "4").unwrap();
        let now = Instant::now() + THEME_SAVE_DEBOUNCE;
        assert!(s.save_due(now));
        let Flushed::Failed { first: true, .. } = s.flush_at(now) else {
            panic!("fails");
        };
        assert!(s.failure().is_some());
        // Not again on the next poll, only after the pause.
        assert!(!s.save_due(now + Duration::from_millis(10)));
        assert_eq!(s.flush_at(now), Flushed::Nothing);
        let later = now + SAVE_RETRY;
        assert!(s.save_due(later));
        assert!(matches!(
            s.flush_at(later),
            Flushed::Failed { first: false, .. }
        ));
        assert!(!s.save_due(later + SAVE_RETRY), "the pause doubles");
        // An edit tries again once edits pause.
        s.set(Scope::Shared, "row.radius", "6").unwrap();
        assert!(s.save_due(Instant::now() + THEME_SAVE_DEBOUNCE));
        // Fixed: saved, and the failure is gone.
        std::fs::remove_dir(&s.path).unwrap();
        assert_eq!(
            s.flush_at(Instant::now() + THEME_SAVE_DEBOUNCE),
            Flushed::Saved
        );
        assert!(s.failure().is_none());
    }

    /// Edits that can't be written are kept as a hidden copy beside the file, which no list
    /// of themes takes for a theme.
    #[test]
    fn edits_that_cant_be_written_are_kept_as_a_hidden_copy() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = on_disk(&dir);
        s.set(Scope::Shared, "row.radius", "4").unwrap();
        std::fs::write(&s.path, "name = \"Theirs\"\n").unwrap();
        assert_eq!(s.flush(), Flushed::Conflict);
        let copy = s.save_copy("2026-12-29 2200").unwrap();
        assert_eq!(
            copy.file_name().unwrap(),
            ".mine (unsaved 2026-12-29 2200).toml"
        );
        assert!(
            std::fs::read_to_string(&copy)
                .unwrap()
                .contains("radius = 4")
        );
        assert!(
            s.save_copy("2026-12-29 2200").is_err(),
            "never written over"
        );
        let listed: Vec<String> = doc_storage::themes::list_theme_files(dir.path())
            .into_iter()
            .map(|f| f.stem)
            .collect();
        assert_eq!(listed, ["mine"]);
    }

    /// A vault's theme in a folder that links out of the vault: neither the file nor its
    /// copy is written there.
    #[cfg(unix)]
    #[test]
    fn a_vault_themes_copy_stays_in_the_vault() {
        let vault = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("theme.toml"), FILE).unwrap();
        std::os::unix::fs::symlink(outside.path(), vault.path().join(".doc-editor")).unwrap();
        let mut s = ThemeEditSession::new(
            EditTarget::Theme("vault".into()),
            vault.path().join(".doc-editor/theme.toml"),
            ".doc-editor/theme.toml".into(),
            FILE.into(),
        );
        s.vault_root = Some(vault.path().to_path_buf());
        s.set(Scope::Shared, "row.radius", "4").unwrap();
        s.make_save_due();
        assert!(matches!(s.flush(), Flushed::Failed { .. }));
        assert!(s.save_copy("2026-12-29 2200").is_err());
        let names: Vec<_> = std::fs::read_dir(outside.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["theme.toml"]);
        assert_eq!(
            std::fs::read_to_string(outside.path().join("theme.toml")).unwrap(),
            FILE
        );
    }

    /// A file that is there but can't be read is never written over; one that is gone is
    /// written again; one saved elsewhere as edited here counts as written.
    #[cfg(unix)]
    #[test]
    fn only_a_missing_file_is_written_without_reading_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = on_disk(&dir);
        s.set(Scope::Shared, "row.radius", "4").unwrap();
        // A link where the file was: not read, not written through.
        let elsewhere = dir.path().join("elsewhere.toml");
        std::fs::write(&elsewhere, "name = \"Other\"\n").unwrap();
        std::fs::remove_file(&s.path).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &s.path).unwrap();
        s.make_save_due();
        assert!(matches!(s.flush(), Flushed::Failed { .. }));
        assert_eq!(
            std::fs::read_to_string(&elsewhere).unwrap(),
            "name = \"Other\"\n"
        );
        // Gone: written again.
        std::fs::remove_file(&s.path).unwrap();
        s.make_save_due();
        assert_eq!(s.flush(), Flushed::Saved);
        assert!(
            std::fs::read_to_string(&s.path)
                .unwrap()
                .contains("radius = 4")
        );
        // Saved elsewhere just as edited here: written, no conflict.
        s.set(Scope::Shared, "row.radius", "5").unwrap();
        let mine = s.text().to_owned();
        assert_eq!(s.file_changed(&mine), DiskChange::Same);
        assert!(!s.unsaved());
        assert!(s.conflict().is_none());
    }

    #[test]
    fn edits_past_the_file_limit_are_refused_and_undo_keeps_at_most_its_bytes() {
        let mut s = session();
        let long = format!("\"{}\"", "x".repeat(MAX_THEME_FILE_BYTES as usize));
        let err = s
            .set(Scope::Shared, "typography.fonts.ui", &long)
            .unwrap_err();
        assert!(err.contains("larger than"), "{err}");
        assert_eq!(s.text(), FILE);

        // Edits of half a MiB each: undo keeps no more than its limit.
        for i in 0..40 {
            let name = format!("{i}{}", "y".repeat(512 * 1024));
            s.set(Scope::Shared, "typography.fonts.ui", &name).unwrap();
            assert!(s.history_bytes() <= MAX_HISTORY_BYTES);
        }
        assert!(s.can_undo());
        while s.undo() {}
        assert!(s.history_bytes() <= MAX_HISTORY_BYTES);
        assert_ne!(s.text(), FILE, "the oldest edits went");
    }

    #[test]
    fn the_parsed_file_is_worked_out_once_per_revision() {
        let mut s = session();
        let a = s.doc();
        assert!(Arc::ptr_eq(&a, &s.doc()));
        let rev = s.revision();
        s.set(Scope::Shared, "row.radius", "3").unwrap();
        assert!(s.revision() > rev);
        assert!(!Arc::ptr_eq(&a, &s.doc()));
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_is_a_link_or_a_pipe_isnt_opened() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.toml");
        std::fs::write(&real, FILE).unwrap();
        let link = dir.path().join("link.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let err = ThemeEditSession::open(
            EditTarget::Theme("user:link".into()),
            link,
            "themes/link.toml".into(),
            None,
        )
        .unwrap_err();
        assert!(err.contains("link"), "{err}");
    }
}
