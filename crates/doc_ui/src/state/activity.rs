//! The agent activity log, app side: recording what agents do (from the editor API's and the
//! Agent panel's hooks, through the kernel's [`doc_kernel::ActivityLog`]), the "Agent
//! Activity" window that lists it, and the words both use (the kernel keeps only data).
//!
//! The window shows the open vault's log, newest first, grouped by day. It loads the current
//! file when it opens; the older (rotated) file only on "Load older". New entries join the
//! list as they are recorded, so the file isn't read again for each. Its state belongs to one
//! vault: another vault's window starts afresh.
//!
//! A terminal tool names itself, so its name is shown only as "Terminal tool (name)", in its
//! own style: it can never read as "You" or as the Agent panel's agent.

use std::path::{Component, Path, PathBuf};

use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use doc_kernel::activity::{ActivityFilter, MAX_NAME, MAX_PATH, clean_untrusted};
use doc_kernel::{
    ActivityAction, ActivityEntry, ActivitySource, RefusalReason, RenameTracker, SourceFilter,
};
use rune::{TextEdit, Tx};

use super::{AppState, NoteJump};
use crate::windows::{MAIN_WINDOW, WindowContent};

/// Entries the window draws before "Show more", and how many more each press (or "Load
/// older") draws.
pub const ACTIVITY_PAGE: usize = 200;
/// The most entries the window holds (the oldest go first).
pub const MAX_WINDOW_ENTRIES: usize = 20_000;

/// One entry of the window's list, with a number that stays its own while the list grows (a
/// stable key for its row).
#[derive(Debug, Clone, PartialEq)]
pub struct WindowEntry {
    pub seq: u64,
    pub entry: ActivityEntry,
}

/// The activity window's state, for one vault.
pub struct ActivityWindow {
    /// The vault this state belongs to.
    pub vault: Option<PathBuf>,
    /// The entries loaded, oldest first.
    pub entries: Vec<WindowEntry>,
    next_seq: u64,
    /// The log generation they were loaded from; `None`: not loaded.
    pub loaded: Option<u64>,
    /// The older (rotated) file is loaded too.
    pub older_loaded: bool,
    /// There is an older file not loaded yet.
    pub has_older: bool,
    /// Lines of the files that weren't records (skipped).
    pub skipped: usize,
    /// A file of the log couldn't be read: why.
    pub read_error: Option<String>,
    pub source: SourceFilter,
    pub refusals_only: bool,
    /// Only reads of notes clipped from the web, and changes made after one.
    pub web_only: bool,
    /// Text the note paths shown must contain.
    pub filter: TextEdit,
    /// How many matching entries are drawn, and for which filters (other filters draw the
    /// first page).
    shown: (ActivityFilter, usize),
    /// "Clear log" was pressed: it asks before clearing.
    pub confirm_clear: bool,
    /// The window has focus: refusals recorded now are seen as they happen.
    pub focused: bool,
}

impl Default for ActivityWindow {
    fn default() -> Self {
        Self {
            vault: None,
            entries: Vec::new(),
            next_seq: 0,
            loaded: None,
            older_loaded: false,
            has_older: false,
            skipped: 0,
            read_error: None,
            source: SourceFilter::All,
            refusals_only: false,
            web_only: false,
            filter: TextEdit::new(""),
            shown: (ActivityFilter::default(), ACTIVITY_PAGE),
            confirm_clear: false,
            focused: false,
        }
    }
}

impl ActivityWindow {
    /// The window's filters as the kernel matches them.
    pub fn filter(&self) -> ActivityFilter {
        ActivityFilter {
            source: self.source,
            refusals_only: self.refusals_only,
            web_only: self.web_only,
            text: self.filter.text.clone(),
        }
    }

    /// How many matching entries are drawn: a page more for each "Show more" under the
    /// current filters; a filter change starts again from one page.
    pub fn shown(&self) -> usize {
        if self.shown.0 == self.filter() {
            self.shown.1
        } else {
            ACTIVITY_PAGE
        }
    }

    /// Show entries from `source` only (from one page again).
    pub fn set_source(&mut self, source: SourceFilter) {
        self.source = source;
        self.shown = (self.filter(), ACTIVITY_PAGE);
    }

    /// Show refusals only, or everything (from one page again).
    pub fn toggle_refusals_only(&mut self) {
        self.refusals_only = !self.refusals_only;
        self.shown = (self.filter(), ACTIVITY_PAGE);
    }

    /// Show web reads (and changes made after one) only, or everything.
    pub fn toggle_web_only(&mut self) {
        self.web_only = !self.web_only;
        self.shown = (self.filter(), ACTIVITY_PAGE);
    }

    /// Draw a page more of the matching entries.
    pub fn show_more(&mut self) {
        self.shown = (self.filter(), self.shown() + ACTIVITY_PAGE);
    }

    /// Add an entry at the newest end.
    pub fn push(&mut self, entry: ActivityEntry) {
        self.entries.push(WindowEntry {
            seq: self.next_seq,
            entry,
        });
        self.next_seq += 1;
        let extra = self.entries.len().saturating_sub(MAX_WINDOW_ENTRIES);
        self.entries.drain(..extra);
    }

    /// Whether the log has anything "Clear log" would delete: entries, damaged lines, or an
    /// older file.
    pub fn has_anything(&self) -> bool {
        !self.entries.is_empty() || self.skipped > 0 || self.has_older || self.older_loaded
    }
}

/// How a row's source is drawn: the user, the Agent panel's agent, and terminal tools each
/// in their own style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    You,
    Panel,
    Terminal,
    Unknown,
}

/// Whether entry `e` is a change (an agent's, or what became of one) to a file that gives
/// instructions to agents: marked when it was logged, or by its note's name (or a rename's
/// old name). Refusals and reads aren't changes.
fn changes_agent_instructions(e: &ActivityEntry) -> bool {
    let named = || {
        [Some(e.note.as_str()), e.from.as_deref()]
            .into_iter()
            .flatten()
            .any(|p| doc_kernel::is_agent_instruction_file(Path::new(p)))
    };
    e.agent_instructions || (!e.is_refusal() && e.action != ActivityAction::ReadWeb && named())
}

/// One row of the window, ready to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct ActivityRow {
    /// The day heading, on the first row of each day.
    pub day: Option<String>,
    pub time: String,
    pub source: String,
    pub source_kind: SourceKind,
    pub summary: String,
    /// The note as the entry names it (`A.md → B.md` for a rename).
    pub note: String,
    /// Where the note is now, when a later rename moved it: "(now B.md)".
    pub now_at: Option<String>,
    /// The note to open, if it exists (where it is now).
    pub open: Option<PathBuf>,
    /// The note no longer exists (or the path was never a note).
    pub gone: bool,
    /// `+3 −1`, when lines changed.
    pub lines: Option<String>,
    /// A refusal's reason, in words.
    pub reason: Option<String>,
    /// An agent's change made after it read web content in the same session.
    pub after_web: bool,
    /// What became of an agent's change to a file that gives instructions to agents.
    pub agent_instructions: bool,
    /// The row's stable key.
    pub key: u64,
}

/// Who did it, as the window says it. A terminal tool is always "Terminal tool (name)": its
/// name is its own claim.
pub fn source_label(source: &ActivitySource) -> String {
    match source {
        ActivitySource::Panel { name } => clean_untrusted(name, MAX_NAME),
        ActivitySource::PanelMcp { name } => panel_mcp_label(name),
        ActivitySource::Api { client } => {
            match client.as_deref().map(|c| clean_untrusted(c, MAX_NAME)) {
                Some(c) if !c.is_empty() => format!("Terminal tool ({c})"),
                _ => "Terminal tool".to_owned(),
            }
        }
        ActivitySource::User => "You".to_owned(),
        ActivitySource::Unknown => "Unknown".to_owned(),
    }
}

/// The Agent panel's agent through the editor's tools: "Agent panel (Gemini CLI) via MCP".
pub fn panel_mcp_label(name: &str) -> String {
    let name = clean_untrusted(name, MAX_NAME);
    if name.is_empty() {
        "Agent panel via MCP".to_owned()
    } else {
        format!("Agent panel ({name}) via MCP")
    }
}

/// The style a source is drawn in.
pub fn source_kind(source: &ActivitySource) -> SourceKind {
    match source {
        ActivitySource::Panel { .. } | ActivitySource::PanelMcp { .. } => SourceKind::Panel,
        ActivitySource::Api { .. } => SourceKind::Terminal,
        ActivitySource::User => SourceKind::You,
        ActivitySource::Unknown => SourceKind::Unknown,
    }
}

/// What an action did, after its source: "edited", "appended to"…
pub fn action_label(action: ActivityAction) -> &'static str {
    match action {
        ActivityAction::Created => "created",
        ActivityAction::Edited => "edited",
        ActivityAction::Appended => "appended to",
        ActivityAction::Replaced => "replaced",
        ActivityAction::Renamed => "renamed",
        ActivityAction::LinksUpdated => "updated links in",
        ActivityAction::LinksNotUpdated => "renamed, but links weren't updated in",
        ActivityAction::Captured => "captured to",
        ActivityAction::Refused => "refused",
        ActivityAction::Reverted => "reverted",
        ActivityAction::Kept => "kept",
        ActivityAction::PartKept => "kept part of",
        ActivityAction::PartUndone => "undid part of",
        ActivityAction::Approved => "applied a change to",
        ActivityAction::Rejected => "rejected a change to",
        ActivityAction::Expired => "got no answer in time to change",
        ActivityAction::Withdrawn => "withdrew a change to",
        ActivityAction::ReadWeb => "read web source",
        ActivityAction::Other => "changed",
    }
}

/// What the window says the entry did: "edited", "refused note.edit"…
pub fn summary(e: &ActivityEntry) -> String {
    match (e.action, &e.attempted) {
        (ActivityAction::Refused, Some(what)) => {
            format!("refused {}", clean_untrusted(what, MAX_NAME))
        }
        (action, _) => action_label(action).to_owned(),
    }
}

/// A refusal's reason, in words.
pub fn reason_label(reason: RefusalReason) -> &'static str {
    match reason {
        RefusalReason::AccessOff => "Access is off",
        RefusalReason::ReadOnly => "Read only",
        RefusalReason::NoFoldersAllowed => "No folders allowed",
        RefusalReason::OutsideAllowedFolders => "Outside the allowed folders",
        RefusalReason::LinksOutsideAllowedFolders => {
            "Would update links outside the allowed folders"
        }
        RefusalReason::OutsideVault => "Outside the vault",
        RefusalReason::HiddenPath => "A hidden path",
        RefusalReason::Other => "Refused",
    }
}

/// An entry's day and clock time (`14:05`) in time zone `tz`.
pub fn local_day_and_time<Tz: TimeZone>(time: &DateTime<Utc>, tz: &Tz) -> (NaiveDate, String) {
    let local = time.with_timezone(tz).naive_local();
    (local.date(), local.format("%H:%M").to_string())
}

/// A day's heading: "Today", "Yesterday", or the date ("Mon 21 Dec 2026").
pub fn day_label(day: NaiveDate, today: NaiveDate) -> String {
    if day == today {
        "Today".to_owned()
    } else if today.pred_opt() == Some(day) {
        "Yesterday".to_owned()
    } else {
        day.format("%a %-d %b %Y").to_string()
    }
}

/// `text` as a note path the window may open: relative, inside the vault (no `..`, no root
/// or drive), and not hidden. A path an agent made up can't reach anything else.
fn safe_note_path(text: &str) -> Option<PathBuf> {
    let path = PathBuf::from(text);
    let safe = !text.is_empty()
        && path.components().all(|c| match c {
            Component::Normal(part) => !part.to_string_lossy().starts_with('.'),
            _ => false,
        });
    safe.then_some(path)
}

impl AppState {
    /// Now, for the log: the fixed clock of tests and scenes (taken as UTC), or the real one.
    pub fn activity_now(&self) -> DateTime<Utc> {
        match self.clock_override {
            Some(t) => Utc.from_utc_datetime(&t),
            None => Utc::now(),
        }
    }

    /// Fix the clock (tests and scenes) at `hour:minute` (UTC) on the given day.
    pub fn set_fixed_clock(&mut self, year: i32, month: u32, day: u32, hour: u32, minute: u32) {
        self.clock_override =
            NaiveDate::from_ymd_opt(year, month, day).and_then(|d| d.and_hms_opt(hour, minute, 0));
    }

    /// `hour:minute` (UTC) on the day `days_ago` days before [`Self::activity_now`]'s (for
    /// scenes that fill the log).
    pub fn activity_time(&self, days_ago: i64, hour: u32, minute: u32) -> DateTime<Utc> {
        let day = self.activity_now().date_naive() - Duration::days(days_ago);
        let time = day.and_hms_opt(hour, minute, 0).unwrap_or_default();
        Utc.from_utc_datetime(&time)
    }

    /// Add an entry to the open vault's log (written at the next [`Self::flush_activity`]),
    /// and to the window's list if it is loaded. An agent's write that changed nothing is
    /// left out.
    pub(crate) fn log_activity(&mut self, mut entry: ActivityEntry) {
        if entry.is_no_op() {
            return;
        }
        // A change from a session that read web content says so.
        if entry.is_agent_change()
            && (self.applying_after_web
                || super::web_exposure::ExposureKey::of(&entry.source)
                    .is_some_and(|key| !self.web_reads(key).is_empty()))
        {
            entry.after_web = true;
        }
        self.kernel.activity.record(entry.clone());
        if self.activity.focused && self.activity_window_showing() {
            // Seen as it happens (saved with the config later).
            self.kernel.mark_activity_seen(self.activity_now());
        }
        if self.activity.loaded.is_some() {
            self.activity.push(entry.cleaned());
        }
    }

    /// Write what was recorded (free when nothing waits; after a failure, tried again at
    /// most every few seconds). A failure never fails what an agent did: the status bar
    /// says so once, and the entries wait for a later flush.
    pub(crate) fn flush_activity(&mut self) {
        if !self.kernel.activity.has_pending() {
            return;
        }
        if let Err(e) = self.kernel.activity.flush() {
            self.report_activity_failure(&e);
        }
    }

    /// [`Self::flush_activity`] without waiting after a failure, for a quit.
    pub(crate) fn flush_activity_now(&mut self) {
        if let Err(e) = self.kernel.activity.flush_now() {
            self.report_activity_failure(&e);
        }
    }

    fn report_activity_failure(&mut self, e: &doc_kernel::activity::ActivityWriteError) {
        eprintln!("doc-editor: {e}");
        self.set_status("Agent activity couldn't be saved to its log; it is kept for now");
    }

    /// Keep the agent activity log in the app's data folder (the app does this at start;
    /// tests, tools and scenes keep it in memory).
    pub fn use_activity_data_dir(&mut self) {
        self.kernel
            .activity
            .set_dir(doc_storage::activity::default_activity_dir());
    }

    /// Whether the activity window is open.
    pub fn activity_window_showing(&self) -> bool {
        self.windows
            .registry
            .entries()
            .iter()
            .any(|e| e.content == WindowContent::AgentActivity)
    }

    /// The user looked at the log now: refusals so far are no longer counted, and the time
    /// is saved in the config.
    fn mark_activity_seen(&mut self) {
        self.kernel.mark_activity_seen(self.activity_now());
        self.persist_config();
    }

    /// The activity window gained or lost focus.
    pub(crate) fn activity_focus_changed(&mut self, focused: bool) {
        self.activity.focused = focused;
        if focused && self.has_vault() {
            self.mark_activity_seen();
        }
    }

    /// Open the Agent Activity window (or bring it forward).
    pub fn open_agent_activity(&mut self) {
        if !self.has_vault() {
            self.set_status("Open a vault to see what agents did in it");
            return;
        }
        self.mark_activity_seen();
        self.activity.confirm_clear = false;
        self.open_window(WindowContent::AgentActivity);
        self.reload_activity();
    }

    /// The activity log showing web reads, and changes made after one (from the panel's
    /// strip and the status bar's count).
    pub fn open_agent_activity_web(&mut self) {
        self.open_agent_activity();
        if self.has_vault() && !self.activity.web_only {
            self.activity.toggle_web_only();
        }
    }

    /// Read the open vault's log again (the current file; the older one too if it was
    /// loaded), oldest first by time.
    pub fn reload_activity(&mut self) {
        let vault = self.kernel.vault_root().map(Path::to_path_buf);
        if self.activity.vault != vault {
            self.activity = ActivityWindow {
                vault,
                ..Default::default()
            };
        }
        let log = &self.kernel.activity;
        let mut page = log.load_current();
        let mut has_older = log.has_older();
        if self.activity.older_loaded && has_older {
            let mut older = log.load_older();
            older.entries.append(&mut page.entries);
            older.skipped += page.skipped;
            older.error = older.error.or(page.error);
            page = older;
            has_older = false;
        } else {
            self.activity.older_loaded = false;
        }
        // Lines written out of order (two processes, a clock change) still group by day.
        page.entries.sort_by_key(|e| e.time);
        let generation = log.generation;
        let w = &mut self.activity;
        w.entries.clear();
        for e in page.entries {
            w.push(e);
        }
        w.skipped = page.skipped;
        w.read_error = page.error;
        w.has_older = has_older;
        w.loaded = Some(generation);
    }

    /// Add the older (rotated) file's entries below the current ones, and draw a page more.
    pub fn activity_load_older(&mut self) {
        self.activity.older_loaded = true;
        self.reload_activity();
        self.activity.show_more();
    }

    /// Draw more of the matching entries.
    pub fn activity_show_more(&mut self) {
        self.activity.show_more();
    }

    /// Clear the open vault's log (after the window's confirmation). Only the log the window
    /// shows: if the vault changed since, nothing is cleared.
    pub fn activity_clear(&mut self) {
        self.activity.confirm_clear = false;
        if self.activity.vault.as_deref() != self.kernel.vault_root() {
            self.reload_activity();
            return;
        }
        match self.kernel.activity.clear() {
            Ok(()) => self.set_status("Cleared the agent activity log"),
            Err(e) => self.set_status(format!("Couldn't clear the log: {}", e.0)),
        }
        self.reload_activity();
    }

    /// Keep the window's list in step with the log: loaded when the window is open (after a
    /// vault switch or a clear, again), dropped when it closes. Another vault's state is
    /// never kept. Runs on every poll.
    pub fn sync_activity_window(&mut self) -> bool {
        let vault = self.kernel.vault_root().map(Path::to_path_buf);
        if self.activity.vault != vault {
            self.activity = ActivityWindow {
                vault,
                ..Default::default()
            };
        }
        let showing = self.activity_window_showing();
        match (showing, self.activity.loaded) {
            (true, Some(g)) if g == self.kernel.activity.generation => false,
            (true, _) => {
                self.reload_activity();
                true
            }
            (false, Some(_)) => {
                let w = &self.activity;
                self.activity = ActivityWindow {
                    vault: w.vault.clone(),
                    source: w.source,
                    refusals_only: w.refusals_only,
                    web_only: w.web_only,
                    ..Default::default()
                };
                false
            }
            (false, None) => false,
        }
    }

    /// Open an entry's note in the main window, if it is a note of this vault.
    pub fn activity_open_note(&mut self, rel: &Path, tx: &mut Tx) {
        let Some(rel) =
            safe_note_path(&rel.to_string_lossy()).filter(|p| self.kernel.index.contains_note(p))
        else {
            return;
        };
        self.open_note_and_scroll(&rel, None::<NoteJump>, tx);
        tx.focus_window(MAIN_WINDOW);
    }

    /// The note an entry's path names, to open, if it is a note of this vault.
    fn openable_note(&self, path: &str) -> Option<PathBuf> {
        safe_note_path(path).filter(|p| self.kernel.index.contains_note(p))
    }

    /// The rows the window draws: the matching entries, newest first, at most
    /// [`ActivityWindow::shown`], with a day heading on each day's first. Times are local
    /// (UTC under a fixed test clock). Also returns how many entries match in all.
    pub fn activity_rows(&self) -> (Vec<ActivityRow>, usize) {
        match self.clock_override {
            Some(_) => self.activity_rows_in(&Utc),
            None => self.activity_rows_in(&chrono::Local),
        }
    }

    fn activity_rows_in<Tz: TimeZone>(&self, tz: &Tz) -> (Vec<ActivityRow>, usize) {
        let today: NaiveDate = self.activity_now().with_timezone(tz).date_naive();
        let matcher = self.activity.filter().matcher();
        let shown = self.activity.shown();
        let mut renames = RenameTracker::default();
        let mut rows = Vec::new();
        let mut matching = 0;
        let mut last_day = None;
        for WindowEntry { seq, entry: e } in self.activity.entries.iter().rev() {
            let now_path = renames.current(&e.note).to_owned();
            renames.see(e);
            if !matcher.matches(e) {
                continue;
            }
            matching += 1;
            if rows.len() >= shown {
                continue;
            }
            let (day, time) = local_day_and_time(&e.time, tz);
            let heading = (last_day != Some(day)).then(|| day_label(day, today));
            last_day = Some(day);
            let open = self.openable_note(&now_path);
            let show = |p: &str| clean_untrusted(p, MAX_PATH);
            let note = match (&e.from, e.action) {
                (
                    Some(from),
                    ActivityAction::Renamed
                    | ActivityAction::Approved
                    | ActivityAction::Rejected
                    | ActivityAction::Expired
                    | ActivityAction::Withdrawn,
                ) => {
                    format!("{} → {}", show(from), show(&e.note))
                }
                _ if e.note.is_empty() => "(no note named)".to_owned(),
                _ => show(&e.note),
            };
            let now_at = (now_path != e.note && open.is_some()).then(|| show(&now_path));
            let lines = (e.added + e.removed > 0).then(|| format!("+{} −{}", e.added, e.removed));
            rows.push(ActivityRow {
                day: heading,
                time,
                source: source_label(&e.source),
                source_kind: source_kind(&e.source),
                summary: summary(e),
                note,
                now_at,
                gone: open.is_none() && !e.note.is_empty() && !e.is_refusal(),
                open,
                lines,
                reason: e.reason.map(|r| reason_label(r).to_owned()),
                after_web: e.after_web,
                agent_instructions: changes_agent_instructions(e),
                key: *seq,
            });
        }
        (rows, matching)
    }

    /// Writes the editor refused since the user last looked at the activity log (the status
    /// bar shows them).
    pub fn unseen_agent_refusals(&self) -> usize {
        self.kernel.activity.unseen_refusals()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::config::AppConfig;

    fn state_with_vault(files: &[(&str, &str)]) -> (tempfile::TempDir, AppState) {
        let dir = tempfile::tempdir().unwrap();
        for (rel, content) in files {
            let p = dir.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, content).unwrap();
        }
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.set_fixed_clock(2026, 12, 26, 12, 0);
        s.open_vault_path(dir.path().to_path_buf());
        (dir, s)
    }

    fn edit(s: &AppState, minutes_ago: i64, note: &str) -> ActivityEntry {
        ActivityEntry::change(
            s.activity_now() - Duration::minutes(minutes_ago),
            ActivitySource::api(Some("doc")),
            ActivityAction::Edited,
            Path::new(note),
            Some("a\n"),
            Some("b\n"),
        )
    }

    fn refused(s: &AppState, note: &str) -> ActivityEntry {
        ActivityEntry::refused(
            s.activity_now(),
            ActivitySource::api(None),
            note,
            "note.write",
            RefusalReason::ReadOnly,
        )
    }

    #[test]
    fn a_terminal_tools_name_never_reads_as_you_or_the_panel_agent() {
        let you = ActivitySource::api(Some("You"));
        assert_eq!(source_label(&you), "Terminal tool (You)");
        assert_eq!(source_kind(&you), SourceKind::Terminal);
        let spoof = ActivitySource::Api {
            client: Some("Gemini CLI\u{202e}".into()),
        };
        assert_eq!(source_label(&spoof), "Terminal tool (Gemini CLI)");
        assert_eq!(source_kind(&spoof), SourceKind::Terminal);
        assert_eq!(source_label(&ActivitySource::api(None)), "Terminal tool");
        let panel = ActivitySource::Panel {
            name: "Gemini CLI".into(),
        };
        assert_eq!(source_label(&panel), "Gemini CLI");
        assert_eq!(source_kind(&panel), SourceKind::Panel);
        // Its calls through the editor's tools, named from their token: never "Terminal".
        let tools = ActivitySource::PanelMcp {
            name: "Gemini CLI".into(),
        };
        assert_eq!(source_label(&tools), "Agent panel (Gemini CLI) via MCP");
        assert_eq!(source_kind(&tools), SourceKind::Panel);
        assert_eq!(
            source_label(&ActivitySource::PanelMcp { name: " ".into() }),
            "Agent panel via MCP"
        );
        assert_eq!(source_label(&ActivitySource::User), "You");
        assert_eq!(source_kind(&ActivitySource::User), SourceKind::You);
    }

    #[test]
    fn labels_and_days() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 26).unwrap();
        assert_eq!(day_label(today, today), "Today");
        assert_eq!(day_label(today.pred_opt().unwrap(), today), "Yesterday");
        assert_eq!(
            day_label(NaiveDate::from_ymd_opt(2026, 12, 21).unwrap(), today),
            "Mon 21 Dec 2026"
        );
        let t = Utc.with_ymd_and_hms(2026, 12, 26, 23, 30, 0).unwrap();
        let (day, time) = local_day_and_time(&t, &chrono::FixedOffset::east_opt(3600).unwrap());
        assert_eq!(
            (day, time.as_str()),
            (NaiveDate::from_ymd_opt(2026, 12, 27).unwrap(), "00:30")
        );
        let e = ActivityEntry::refused(
            t,
            ActivitySource::api(None),
            "A.md",
            "note.edit",
            RefusalReason::OutsideVault,
        );
        assert_eq!(summary(&e), "refused note.edit");
        assert_eq!(reason_label(e.reason.unwrap()), "Outside the vault");
    }

    /// The panel agent's change list (in `doc_agent`) and the log (`doc_markdown`) count lines
    /// the same way.
    #[test]
    fn both_copies_of_line_stats_agree() {
        let cases = [
            ("", ""),
            ("", "a\n"),
            ("a\nb\n", "a\nB\nc\n"),
            ("a\nb\nc\nd\n", "a\nd\n"),
            ("x\ny", "x\ny\nz"),
            ("one\ntwo\n", "zero\none\ntwo\nthree\n"),
        ];
        for (before, after) in cases {
            let agent = doc_agent::changes::line_stats(before, after);
            assert_eq!(
                (agent.added, agent.removed),
                doc_markdown::line_stats(before, after),
                "{before:?} → {after:?}"
            );
        }
    }

    #[test]
    fn crafted_paths_outside_the_vault_cannot_be_opened() {
        let (_dir, mut s) = state_with_vault(&[("A.md", "a\n")]);
        // As a log file someone edited could hold them.
        for note in ["../A.md", "/A.md", "./A.md", ".git/A.md", "C:/A.md", "A.md"] {
            let mut e = edit(&s, 1, "A.md");
            e.note = note.to_owned();
            s.log_activity(e);
        }
        s.open_agent_activity();
        let (rows, _) = s.activity_rows();
        let openable: Vec<_> = rows.iter().filter_map(|r| r.open.clone()).collect();
        assert_eq!(openable, vec![PathBuf::from("A.md")]);
        assert!(rows.iter().filter(|r| r.open.is_none()).all(|r| r.gone));
        assert_eq!(safe_note_path("../A.md"), None);
        assert_eq!(safe_note_path("/etc/passwd"), None);
        assert_eq!(safe_note_path(""), None);
        assert_eq!(
            safe_note_path("Notes/A.md"),
            Some(PathBuf::from("Notes/A.md"))
        );
    }

    #[test]
    fn older_entries_open_the_note_where_a_rename_moved_it() {
        let (_dir, mut s) = state_with_vault(&[("B.md", "b\n"), ("Other.md", "")]);
        s.log_activity(edit(&s, 30, "A.md"));
        s.log_activity(ActivityEntry::renamed(
            s.activity_now() - Duration::minutes(20),
            ActivitySource::api(None),
            Path::new("A.md"),
            Path::new("B.md"),
        ));
        s.log_activity(edit(&s, 10, "Gone.md"));
        s.open_agent_activity();
        let (rows, matching) = s.activity_rows();
        assert_eq!(matching, 3);
        // Newest first.
        assert_eq!(rows[0].note, "Gone.md");
        assert!(rows[0].gone && rows[0].open.is_none());
        assert_eq!(rows[1].note, "A.md → B.md");
        assert_eq!(rows[1].open, Some(PathBuf::from("B.md")));
        assert_eq!(rows[1].now_at, None);
        assert_eq!(rows[2].note, "A.md");
        assert_eq!(rows[2].open, Some(PathBuf::from("B.md")));
        assert_eq!(rows[2].now_at.as_deref(), Some("B.md"));
        assert!(!rows[2].gone);
        // Each row keeps its key while new entries arrive.
        let keys: Vec<u64> = rows.iter().map(|r| r.key).collect();
        s.log_activity(edit(&s, 0, "Other.md"));
        let (rows, _) = s.activity_rows();
        assert_eq!(rows[1..].iter().map(|r| r.key).collect::<Vec<_>>(), keys);
    }

    #[test]
    fn pages_and_filters() {
        let (_dir, mut s) = state_with_vault(&[]);
        for i in 0..(ACTIVITY_PAGE as i64 * 2 + 5) {
            s.log_activity(edit(&s, i, "A.md"));
        }
        s.log_activity(refused(&s, "B.md"));
        s.open_agent_activity();
        let total = ACTIVITY_PAGE * 2 + 6;
        let (rows, matching) = s.activity_rows();
        assert_eq!((rows.len(), matching), (ACTIVITY_PAGE, total));
        s.activity_show_more();
        assert_eq!(s.activity_rows().0.len(), ACTIVITY_PAGE * 2);
        // Any filter change starts from one page again, even back to the same filters.
        s.activity.toggle_refusals_only();
        assert_eq!(s.activity_rows().1, 1);
        s.activity.toggle_refusals_only();
        assert_eq!(s.activity_rows().0.len(), ACTIVITY_PAGE);
        s.activity_show_more();
        s.activity.set_source(SourceFilter::Terminal);
        assert_eq!(s.activity_rows().0.len(), ACTIVITY_PAGE);
        s.activity.set_source(SourceFilter::All);
        s.activity.filter.replace_text("a.md");
        let (rows, matching) = s.activity_rows();
        assert_eq!((rows.len(), matching), (ACTIVITY_PAGE, total - 1));
    }

    #[test]
    fn the_older_file_loads_below_the_current_one_a_page_at_a_time() {
        let (_dir, mut s) = state_with_vault(&[]);
        let logs = tempfile::tempdir().unwrap();
        s.kernel.activity.set_dir(Some(logs.path().to_path_buf()));
        let file = s.kernel.activity.file().unwrap().clone().with_rotate_at(1);
        let older: Vec<String> = (0..(ACTIVITY_PAGE as i64 * 2 + 10))
            .map(|i| edit(&s, 1000 - i, "Old.md").to_line())
            .collect();
        file.append(&older).unwrap();
        file.append(&[edit(&s, 5, "Current.md").to_line()]).unwrap();
        s.open_agent_activity();
        assert!(s.activity.has_older && s.activity.has_anything());
        assert_eq!(s.activity_rows().1, 1);
        s.activity_load_older();
        assert!(!s.activity.has_older && s.activity.older_loaded);
        let (rows, matching) = s.activity_rows();
        assert_eq!(matching, ACTIVITY_PAGE * 2 + 11);
        // One page more than before, not every entry at once.
        assert_eq!(rows.len(), ACTIVITY_PAGE * 2);
        assert_eq!(rows[0].note, "Current.md");
        assert!(rows[1..].iter().all(|r| r.note == "Old.md"));
        // Oldest last: the older file's entries are in time order below.
        let times: Vec<_> = s.activity.entries.iter().map(|e| e.entry.time).collect();
        assert!(times.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn clear_removes_what_waits_the_current_file_and_the_older_one() {
        let (_dir, mut s) = state_with_vault(&[]);
        let logs = tempfile::tempdir().unwrap();
        s.kernel.activity.set_dir(Some(logs.path().to_path_buf()));
        let file = s.kernel.activity.file().unwrap().clone().with_rotate_at(1);
        file.append(&[edit(&s, 9, "Old.md").to_line()]).unwrap();
        file.append(&["not a record".to_owned()]).unwrap();
        s.open_agent_activity();
        // Only an older file and a damaged line: Clear is still offered.
        assert!(s.activity.entries.is_empty());
        assert!(s.activity.has_anything());
        s.log_activity(edit(&s, 1, "Pending.md"));
        s.activity.confirm_clear = true;
        s.activity_clear();
        assert!(!s.activity.confirm_clear);
        assert!(!s.activity.has_anything());
        assert!(!s.kernel.activity.has_pending());
        assert_eq!(
            std::fs::read_dir(logs.path())
                .unwrap()
                .filter(|e| {
                    e.as_ref()
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .ends_with(".jsonl")
                })
                .count(),
            0
        );
    }

    /// A window restored for another vault starts afresh: a "Clear log" asked in the first
    /// vault can never clear the second's.
    #[test]
    fn a_vault_switch_resets_the_window() {
        let (_one, mut s) = state_with_vault(&[("A.md", "")]);
        let logs = tempfile::tempdir().unwrap();
        s.kernel.activity.set_dir(Some(logs.path().to_path_buf()));
        s.log_activity(edit(&s, 1, "A.md"));
        s.flush_activity();
        s.open_agent_activity();
        s.activity.confirm_clear = true;
        s.activity.refusals_only = true;
        s.activity.filter.replace_text("A");
        s.activity.show_more();

        let two = tempfile::tempdir().unwrap();
        std::fs::write(two.path().join("B.md"), "").unwrap();
        s.open_vault_path(two.path().to_path_buf());
        s.log_activity(edit(&s, 1, "B.md"));
        s.flush_activity();
        let w = &s.activity;
        assert!(!w.confirm_clear && !w.refusals_only && w.filter.text.is_empty());
        assert_eq!(w.shown(), ACTIVITY_PAGE);
        assert!(!w.older_loaded && w.loaded.is_none());
        // A confirmation from before the switch clears nothing of the second vault.
        s.activity.vault = Some(PathBuf::from("/somewhere/else"));
        s.activity_clear();
        assert_eq!(s.kernel.activity.load_current().entries.len(), 1);
        // The window shown again lists the second vault's entries only.
        s.open_agent_activity();
        let notes: Vec<_> = s
            .activity
            .entries
            .iter()
            .map(|e| e.entry.note.clone())
            .collect();
        assert_eq!(notes, vec!["B.md"]);
    }

    #[test]
    fn the_refused_count_is_kept_per_vault_until_the_user_looks() {
        let (dir, mut s) = state_with_vault(&[]);
        let logs = tempfile::tempdir().unwrap();
        s.kernel.activity.set_dir(Some(logs.path().to_path_buf()));
        s.log_activity(refused(&s, "A.md"));
        s.log_activity(refused(&s, "B.md"));
        s.flush_activity();
        assert_eq!(s.unseen_agent_refusals(), 2);
        // Another vault, and back: still counted (from the file).
        let other = tempfile::tempdir().unwrap();
        s.open_vault_path(other.path().to_path_buf());
        assert_eq!(s.unseen_agent_refusals(), 0);
        s.open_vault_path(dir.path().to_path_buf());
        assert_eq!(s.unseen_agent_refusals(), 2);
        // Opening the window sees them, and the config remembers when.
        s.open_agent_activity();
        assert_eq!(s.unseen_agent_refusals(), 0);
        let root = s.kernel.vault_root().unwrap().to_path_buf();
        assert_eq!(
            s.kernel.config.activity_seen_for(&root),
            Some(s.activity_now().timestamp_millis())
        );
        // A refusal while the window is open but not focused is new; focused, it is seen.
        s.set_fixed_clock(2026, 12, 26, 12, 5);
        s.log_activity(refused(&s, "C.md"));
        assert_eq!(s.unseen_agent_refusals(), 1);
        s.activity_focus_changed(true);
        assert_eq!(s.unseen_agent_refusals(), 0);
        s.set_fixed_clock(2026, 12, 26, 12, 10);
        s.log_activity(refused(&s, "D.md"));
        assert_eq!(s.unseen_agent_refusals(), 0);
    }
}
