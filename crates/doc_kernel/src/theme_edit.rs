//! The Customize editor's edits to one theme file or style snippet: each change is made to the
//! file's text at once (so the app draws it at once), kept for undo, and written to disk once
//! the edits pause ([`THEME_SAVE_DEBOUNCE`]), the way notes autosave. Comments and the order of
//! the file stay as the user wrote them ([`doc_theme::set_value`]).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use doc_theme::{Diagnostic, Scope, ThemeDoc, parse, parse_input, remove_value, set_value};

/// How long edits must pause before the file is written.
pub const THEME_SAVE_DEBOUNCE: Duration = Duration::from_millis(600);

/// The most edits kept for undo.
pub const MAX_UNDO: usize = 200;

/// What is being edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditTarget {
    /// A theme, by id (`user:<name>`, or `vault` once the user allowed it).
    Theme(String),
    /// A style snippet, by id (its file name).
    Snippet(String),
}

/// One file's edits.
#[derive(Debug, Clone)]
pub struct ThemeEditSession {
    pub target: EditTarget,
    pub path: PathBuf,
    /// How the file is named in its problems.
    pub shown: String,
    /// The file as edited.
    text: String,
    /// The file as it was when editing began, for "Revert all".
    opened: String,
    /// The file as last written (or read).
    saved: String,
    undo: Vec<String>,
    redo: Vec<String>,
    /// The first edit not written yet; the file is written once edits pause.
    pending_since: Option<Instant>,
    last_edit: Option<Instant>,
}

impl ThemeEditSession {
    /// Edits `text`, the file at `path` as just read.
    pub fn new(target: EditTarget, path: PathBuf, shown: String, text: String) -> Self {
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned();
        ThemeEditSession {
            target,
            path,
            shown,
            opened: text.clone(),
            saved: text.clone(),
            text,
            undo: Vec::new(),
            redo: Vec::new(),
            pending_since: None,
            last_edit: None,
        }
    }

    /// The file's text as edited.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The file read as a theme, with its problems.
    pub fn doc(&self) -> (ThemeDoc, Vec<Diagnostic>) {
        parse(&self.text, &self.shown)
    }

    fn replace(&mut self, next: String) -> bool {
        if next == self.text {
            return false;
        }
        self.undo.push(std::mem::replace(&mut self.text, next));
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.touched();
        true
    }

    fn touched(&mut self) {
        let now = Instant::now();
        self.last_edit = Some(now);
        if self.text == self.saved {
            self.pending_since = None;
        } else if self.pending_since.is_none() {
            self.pending_since = Some(now);
        }
    }

    /// Sets `key` in `scope` to what was typed, `input`, checked first (a value that can't be
    /// used, or a number out of its range, is refused with why). Returns whether it changed.
    pub fn set(&mut self, scope: Scope, key: &str, input: &str) -> Result<bool, String> {
        let value = parse_input(key, input)?;
        let next = set_value(&self.text, scope, key, &value)?;
        Ok(self.replace(next))
    }

    /// Takes `key` out of `scope`, so the value it builds on shows again. Returns whether the
    /// file set it there.
    pub fn reset(&mut self, scope: Scope, key: &str) -> Result<bool, String> {
        let next = remove_value(&self.text, scope, key)?;
        Ok(self.replace(next))
    }

    /// Goes back one edit. Returns whether there was one.
    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo.pop() else {
            return false;
        };
        self.redo.push(std::mem::replace(&mut self.text, prev));
        self.touched();
        true
    }

    /// Goes forward one undone edit.
    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(std::mem::replace(&mut self.text, next));
        self.touched();
        true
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

    /// Whether the file should be written now: there are edits, and none for
    /// [`THEME_SAVE_DEBOUNCE`].
    pub fn save_due(&self, now: Instant) -> bool {
        self.unsaved()
            && self
                .last_edit
                .is_some_and(|t| now.duration_since(t) >= THEME_SAVE_DEBOUNCE)
    }

    /// When the next write is due, if one is waiting (to wake the app then).
    pub fn save_at(&self) -> Option<Instant> {
        self.unsaved()
            .then(|| self.last_edit.map(|t| t + THEME_SAVE_DEBOUNCE))
            .flatten()
    }

    /// The text was written.
    pub fn saved(&mut self, text: &str) {
        self.saved = text.to_owned();
        if self.text == self.saved {
            self.pending_since = None;
        }
    }

    /// The file changed on disk to `text`, not by this editor (another editor saved it): with
    /// no edits waiting it is taken as is, and undo can't go back past it. Returns whether
    /// it was taken.
    pub fn file_changed(&mut self, text: &str) -> bool {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        if self.unsaved() || text == self.saved {
            return false;
        }
        self.text = text.to_owned();
        self.saved = text.to_owned();
        self.opened = text.to_owned();
        self.undo.clear();
        self.redo.clear();
        true
    }

    /// Makes the waiting write due now (tests and scenes, which can't wait).
    pub fn make_save_due(&mut self) {
        if self.unsaved() {
            let past = Instant::now()
                .checked_sub(THEME_SAVE_DEBOUNCE * 2)
                .unwrap_or_else(Instant::now);
            self.last_edit = Some(past);
        }
    }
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
        assert!(s.file_changed("name = \"Mine\"\n[row]\nradius = 3\n"));
        assert_eq!(radius(&s).as_deref(), Some("3"));
        assert!(!s.can_undo());
        s.set(Scope::Shared, "row.radius", "4").unwrap();
        assert!(!s.file_changed("name = \"Other\"\n"));
        assert_eq!(radius(&s).as_deref(), Some("4"));
    }
}
