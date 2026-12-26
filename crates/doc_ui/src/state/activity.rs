//! The agent activity log, app side: recording what agents do (from the editor API's and the
//! Agent panel's hooks, through the kernel's [`doc_kernel::ActivityLog`]) and the "Agent
//! Activity" window that lists it.
//!
//! The window shows the open vault's log, newest first, grouped by day. It loads the current
//! file when it opens; the older (rotated) file only on "Load older". New entries join the
//! list as they are recorded, so the file isn't read again for each.

use std::path::{Path, PathBuf};

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use doc_kernel::ActivityEntry;
use doc_kernel::activity::{ActivityFilter, SourceFilter, day_label, local_day_and_time};
use rune::{TextEdit, Tx};

use super::{AppState, NoteJump};
use crate::windows::{MAIN_WINDOW, WindowContent};

/// Entries the window draws before "Show more".
pub const ACTIVITY_PAGE: usize = 200;

/// The activity window's state.
pub struct ActivityWindow {
    /// The entries loaded, newest first.
    pub entries: Vec<ActivityEntry>,
    /// The log generation they were loaded from; `None`: not loaded.
    pub loaded: Option<u64>,
    /// The older (rotated) file is loaded too.
    pub older_loaded: bool,
    /// There is an older file not loaded yet.
    pub has_older: bool,
    /// Lines of the files that weren't records (skipped).
    pub skipped: usize,
    pub source: SourceFilter,
    pub refusals_only: bool,
    /// Text the note paths shown must contain.
    pub filter: TextEdit,
    /// How many matching entries are drawn.
    pub shown: usize,
    /// "Clear log" was pressed: it asks before clearing.
    pub confirm_clear: bool,
}

impl Default for ActivityWindow {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            loaded: None,
            older_loaded: false,
            has_older: false,
            skipped: 0,
            source: SourceFilter::All,
            refusals_only: false,
            filter: TextEdit::new(""),
            shown: ACTIVITY_PAGE,
            confirm_clear: false,
        }
    }
}

impl ActivityWindow {
    /// The window's filters as the kernel matches them.
    pub fn filter(&self) -> ActivityFilter {
        ActivityFilter {
            source: self.source,
            refusals_only: self.refusals_only,
            text: self.filter.text.clone(),
        }
    }
}

/// One row of the window, ready to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct ActivityRow {
    /// The day heading, on the first row of each day.
    pub day: Option<String>,
    pub time: String,
    pub source: String,
    pub summary: String,
    pub note: String,
    /// The note to open, if it still exists.
    pub open: Option<PathBuf>,
    /// The note no longer exists (or the path was never a note).
    pub gone: bool,
    /// `+3 −1`, when lines changed.
    pub lines: Option<String>,
    /// A refusal's reason.
    pub reason: Option<String>,
    pub index: usize,
}

impl AppState {
    /// Now, for the log: the fixed clock of tests and scenes (taken as UTC), or the real one.
    pub fn activity_now(&self) -> DateTime<Utc> {
        match self.clock_override {
            Some(t) => Utc.from_utc_datetime(&t),
            None => Utc::now(),
        }
    }

    /// Add an entry to the open vault's log (written at the next [`Self::flush_activity`]),
    /// and to the window's list if it is loaded.
    pub(crate) fn log_activity(&mut self, entry: ActivityEntry) {
        self.kernel.activity.record(entry.clone());
        if self.activity_window_showing() {
            // Seen as it happens.
            self.kernel.activity.unseen_refusals = 0;
        }
        if self.activity.loaded.is_some() {
            self.activity.entries.insert(0, entry);
        }
    }

    /// Write what was recorded. A failure never fails what an agent did: the status bar
    /// says so once, and the entries wait for the next flush.
    pub(crate) fn flush_activity(&mut self) {
        if let Err(e) = self.kernel.activity.flush() {
            eprintln!("doc-editor: {e}");
            self.set_status("Agent activity couldn't be saved to its log; it is kept for now");
        }
    }

    /// Whether the activity window is open.
    pub fn activity_window_showing(&self) -> bool {
        self.windows
            .registry
            .entries()
            .iter()
            .any(|e| e.content == WindowContent::AgentActivity)
    }

    /// Open the Agent Activity window (or bring it forward).
    pub fn open_agent_activity(&mut self) {
        if !self.has_vault() {
            self.set_status("Open a vault to see what agents did in it");
            return;
        }
        self.kernel.activity.unseen_refusals = 0;
        self.activity.confirm_clear = false;
        self.open_window(WindowContent::AgentActivity);
        self.reload_activity();
    }

    /// Read the open vault's log again (the current file; the older one too if it was
    /// loaded).
    pub fn reload_activity(&mut self) {
        let log = &self.kernel.activity;
        let mut page = log.load_current();
        let mut has_older = log.has_older();
        if self.activity.older_loaded && has_older {
            let mut older = log.load_older();
            older.entries.append(&mut page.entries);
            older.skipped += page.skipped;
            page = older;
            has_older = false;
        } else {
            self.activity.older_loaded = false;
        }
        page.entries.reverse();
        let w = &mut self.activity;
        w.entries = page.entries;
        w.skipped = page.skipped;
        w.has_older = has_older;
        w.loaded = Some(log.generation);
        w.shown = ACTIVITY_PAGE;
    }

    /// Add the older (rotated) file's entries below the current ones.
    pub fn activity_load_older(&mut self) {
        self.activity.older_loaded = true;
        self.reload_activity();
        // They are below what was shown: show them too.
        self.activity.shown = self.activity.entries.len();
    }

    /// Draw more of the matching entries.
    pub fn activity_show_more(&mut self) {
        self.activity.shown += ACTIVITY_PAGE;
    }

    /// Clear the open vault's log (after the window's confirmation).
    pub fn activity_clear(&mut self) {
        self.activity.confirm_clear = false;
        match self.kernel.activity.clear() {
            Ok(()) => self.set_status("Cleared the agent activity log"),
            Err(e) => self.set_status(format!("Couldn't clear the log: {}", e.0)),
        }
        self.reload_activity();
    }

    /// Keep the window's list in step with the log: loaded when the window is open (after a
    /// vault switch or a clear, again), dropped when it closes. Runs on every poll.
    pub fn sync_activity_window(&mut self) -> bool {
        let showing = self.activity_window_showing();
        match (showing, self.activity.loaded) {
            (true, Some(g)) if g == self.kernel.activity.generation => false,
            (true, _) => {
                self.reload_activity();
                true
            }
            (false, Some(_)) => {
                self.activity = ActivityWindow {
                    source: self.activity.source,
                    refusals_only: self.activity.refusals_only,
                    ..Default::default()
                };
                false
            }
            (false, None) => false,
        }
    }

    /// Open an entry's note in the main window.
    pub fn activity_open_note(&mut self, rel: &Path, tx: &mut Tx) {
        self.open_note_and_scroll(rel, None::<NoteJump>, tx);
        tx.focus_window(MAIN_WINDOW);
    }

    /// The rows the window draws: the matching entries, newest first, at most `shown`, with
    /// a day heading on each day's first. Times are local (UTC under a fixed test clock).
    /// Also returns how many entries match in all.
    pub fn activity_rows(&self) -> (Vec<ActivityRow>, usize) {
        match self.clock_override {
            Some(_) => self.activity_rows_in(&Utc),
            None => self.activity_rows_in(&chrono::Local),
        }
    }

    fn activity_rows_in<Tz: TimeZone>(&self, tz: &Tz) -> (Vec<ActivityRow>, usize) {
        let today: NaiveDate = self.activity_now().with_timezone(tz).date_naive();
        let filter = self.activity.filter();
        let mut rows = Vec::new();
        let mut matching = 0;
        let mut last_day = None;
        for (index, e) in self.activity.entries.iter().enumerate() {
            if !filter.matches(e) {
                continue;
            }
            matching += 1;
            if rows.len() >= self.activity.shown {
                continue;
            }
            let (day, time) = local_day_and_time(&e.time, tz);
            let heading = (last_day != Some(day)).then(|| day_label(day, today));
            last_day = Some(day);
            let rel = PathBuf::from(&e.note);
            let exists = !e.note.is_empty() && self.kernel.index.contains_note(&rel);
            let note = match (&e.from, e.action) {
                (Some(from), doc_kernel::ActivityAction::Renamed) => {
                    format!("{from} → {}", e.note)
                }
                _ if e.note.is_empty() => "(no note named)".to_owned(),
                _ => e.note.clone(),
            };
            let lines = (e.added + e.removed > 0).then(|| format!("+{} −{}", e.added, e.removed));
            rows.push(ActivityRow {
                day: heading,
                time,
                source: e.source.label(),
                summary: e.summary(),
                note,
                open: exists.then_some(rel),
                gone: !exists && !e.note.is_empty() && !e.is_refusal(),
                lines,
                reason: e.reason.clone(),
                index,
            });
        }
        (rows, matching)
    }

    /// Refusals since the activity window was last opened (the status bar's access chip
    /// shows them).
    pub fn unseen_agent_refusals(&self) -> usize {
        self.kernel.activity.unseen_refusals
    }
}
