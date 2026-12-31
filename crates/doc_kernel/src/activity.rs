//! The agent activity log: a lasting record of what agents did in a vault through the editor.
//!
//! Each change an agent makes (created, edited, appended, replaced, renamed, links updated by
//! a rename, a capture) and each write the editor refused (the vault's access settings, or a
//! path outside the vault) is one [`ActivityEntry`], with when (UTC), who (the Agent panel's
//! agent by name, or a terminal tool by the client name it gave), the note, lines added and
//! removed, and short hashes of the text before and after. The user's own Revert and Keep all
//! (and, in the review window, each part kept or undone), and what became of the changes the
//! vault asked the user about (applied, rejected, expired, withdrawn), are recorded too, so the
//! log reads as a history. Reads are not recorded (too many to be useful), except an agent's
//! first read of each note clipped from the web in a session ([`ActivityAction::ReadWeb`],
//! with a short hash of the text read); a change an agent makes after reading web content in
//! the same session is marked ([`ActivityEntry::after_web`]). Writes that changed nothing are
//! not recorded.
//!
//! This module is data and logic only: the words the window shows for sources, actions and
//! reasons are the UI's (`doc_ui::state::activity`).
//!
//! Text an agent supplies (a terminal tool's name, a path it asked for) is untrusted: it is
//! cleaned before it is recorded and again when a line is read back ([`clean_untrusted`]), so
//! it can't hide characters (bidi overrides, zero-width marks) or flood the window, and a
//! whole line is capped at [`MAX_LINE`] bytes.
//!
//! [`ActivityLog`] holds the open vault's log. The UI records entries through it; they are
//! written to the vault's file (`doc_storage::activity`, one JSON object per line, in the
//! app's data directory) when the UI flushes: after each batch of agent requests, before it
//! answers an API write, and before quitting. A write that fails never fails the agent's
//! action: the entries wait in memory (each vault's apart, across a vault switch), the next
//! try waits [`RETRY_AFTER`] (a quit tries at once), and the first failure is reported once.
//! Without a data directory (tests, scenes) the log is kept in memory for the session.
//!
//! Honest limits: an activity record, not a tamper-proof audit. An agent with shell access
//! (or any program running as the user) could edit or delete the file, and only actions that
//! go through the editor are recorded: an agent's own file tools or shell commands are not,
//! nor are changes plugins make in response to an agent's action.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use doc_storage::activity::ActivityFile;
use doc_storage::config::ApiAccess;
use doc_storage::normalize_slash_path;
use serde::{Deserialize, Serialize};
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

use crate::agent_access::AccessRefusal;
use crate::agent_fs::AgentFsError;
use crate::api::{ApiError, text_hash};

/// Digits of the content hashes kept in an entry.
pub const SHORT_HASH: usize = 12;
/// The most entries kept in memory while they can't be written (oldest dropped first), and
/// the most a session without a file keeps.
pub const MAX_IN_MEMORY: usize = 5000;
/// The longest name (of an agent or terminal tool) kept, in characters.
pub const MAX_NAME: usize = 64;
/// The longest path an agent gave that is kept (a refusal's), in characters.
pub const MAX_PATH: usize = 200;
/// The longest line written, in bytes: longer records have their text fields cut.
pub const MAX_LINE: usize = 4096;
/// How long a write that failed waits before it is tried again (a quit tries at once).
pub const RETRY_AFTER: Duration = Duration::from_secs(5);

/// `text` made safe to record and show: control and format characters (bidi overrides,
/// zero-width marks) dropped, runs of whitespace made one space, trimmed, and cut to `max`
/// characters with an ellipsis.
pub fn clean_untrusted(text: &str, max: usize) -> String {
    let mut out = String::with_capacity(text.len().min(max * 4));
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if c.is_control() || c.general_category() == GeneralCategory::Format {
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
    }
    cut_chars(out, max)
}

/// `text` cut to at most `max` characters, the last one an ellipsis when it was longer.
fn cut_chars(text: String, max: usize) -> String {
    if text.chars().count() <= max {
        return text;
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

/// Who did it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActivitySource {
    /// The Agent panel's agent, by the name of its preset (or its command).
    Panel { name: String },
    /// The Agent panel's agent through the editor's tools (`doc mcp`, given to it when its
    /// session started) with the token the editor made for that session, by the same name
    /// as [`ActivitySource::Panel`]. The editor names it from the token, so unlike a terminal
    /// tool's name it isn't the caller's own claim.
    PanelMcp { name: String },
    /// A terminal tool through the editor API, by the name it gave (`doc`, `doc mcp`), if
    /// any. The name is self-declared: informational only.
    Api {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client: Option<String>,
    },
    /// The user (Revert, Keep all).
    User,
    /// A source from a newer version.
    #[serde(other)]
    Unknown,
}

impl ActivitySource {
    /// A terminal tool, by the name its connection gave (cleaned; none if nothing is left).
    pub fn api(client: Option<&str>) -> ActivitySource {
        ActivitySource::Api {
            client: client
                .map(|c| clean_untrusted(c, MAX_NAME))
                .filter(|c| !c.is_empty()),
        }
    }

    /// The same source with its name cleaned (see [`clean_untrusted`]), as the log keeps it.
    pub fn cleaned(self) -> ActivitySource {
        match self {
            ActivitySource::Panel { name } => ActivitySource::Panel {
                name: clean_untrusted(&name, MAX_NAME),
            },
            ActivitySource::PanelMcp { name } => ActivitySource::PanelMcp {
                name: clean_untrusted(&name, MAX_NAME),
            },
            ActivitySource::Api { client } => ActivitySource::api(client.as_deref()),
            other => other,
        }
    }
}

/// What happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityAction {
    Created,
    /// Part of a note changed (an edit, or the panel agent's write of a note that existed).
    Edited,
    Appended,
    /// A whole note's text replaced.
    Replaced,
    /// `from` → `to`; the entry's note is the new path.
    Renamed,
    /// Links in this note were rewritten for a rename (`from` → `to`).
    LinksUpdated,
    /// A rename (`from` → `to`) should have rewritten links in this note but couldn't (it
    /// was in conflict with its file, or a link couldn't be written to keep its note): the
    /// note was left as it was. `attempted` says why.
    LinksNotUpdated,
    /// Added to the capture note.
    Captured,
    /// The editor refused a write; `reason` says why.
    Refused,
    /// The user reverted an agent's change.
    Reverted,
    /// The user kept an agent's change (Keep all, or Keep file in the review window).
    Kept,
    /// The user kept one part (hunk) of an agent's change.
    PartKept,
    /// The user undid one part (hunk) of an agent's change; the counts are of that part.
    PartUndone,
    /// The vault asks before each change, and the user applied this one (the change itself
    /// is the agent's own entry, next).
    Approved,
    /// The vault asks before each change, and the user rejected this one: nothing changed.
    Rejected,
    /// A change waiting for the user wasn't answered in time: nothing changed.
    Expired,
    /// A change waiting for the user was given up by the agent (it stopped, or its caller
    /// stopped waiting): nothing changed.
    Withdrawn,
    /// An agent read a note clipped from the web (its first read of that note in a
    /// session); `after` is the short hash of the text it read.
    ReadWeb,
    /// An action from a newer version.
    #[serde(other)]
    Other,
}

/// Why the editor refused a write. Stored as its snake_case name; a reason this version
/// doesn't know reads as [`RefusalReason::Other`], and the plain words early logs used read
/// as the reason they named.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalReason {
    /// The vault's access is off.
    #[serde(alias = "access is off")]
    AccessOff,
    /// Agents may only read the vault.
    #[serde(alias = "read only")]
    ReadOnly,
    /// Writes are limited to folders, and none are listed.
    #[serde(alias = "no folders allowed")]
    NoFoldersAllowed,
    /// The note is outside the folders agents may write in.
    #[serde(alias = "outside allowed folders")]
    OutsideAllowedFolders,
    /// A rename would rewrite links in notes outside those folders.
    #[serde(alias = "links outside allowed folders")]
    LinksOutsideAllowedFolders,
    /// The path is outside the vault.
    #[serde(alias = "outside the vault")]
    OutsideVault,
    /// The path is hidden (`.git/…`).
    #[serde(alias = "hidden path")]
    HiddenPath,
    #[serde(other)]
    Other,
}

impl RefusalReason {
    /// The reason's stored name (`read_only`), as the API's error data gives it too.
    pub fn as_str(self) -> &'static str {
        match self {
            RefusalReason::AccessOff => "access_off",
            RefusalReason::ReadOnly => "read_only",
            RefusalReason::NoFoldersAllowed => "no_folders_allowed",
            RefusalReason::OutsideAllowedFolders => "outside_allowed_folders",
            RefusalReason::LinksOutsideAllowedFolders => "links_outside_allowed_folders",
            RefusalReason::OutsideVault => "outside_vault",
            RefusalReason::HiddenPath => "hidden_path",
            RefusalReason::Other => "other",
        }
    }

    /// The reason a stored name stands for ([`RefusalReason::Other`] if none).
    pub fn parse(name: &str) -> RefusalReason {
        serde_json::from_value(serde_json::Value::String(name.to_owned()))
            .unwrap_or(RefusalReason::Other)
    }
}

/// One record of the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityEntry {
    #[serde(with = "rfc3339")]
    pub time: DateTime<Utc>,
    pub source: ActivitySource,
    pub action: ActivityAction,
    /// The vault-relative note (`/`-separated). For a refusal, the path the agent gave
    /// (cleaned), or the note it named.
    pub note: String,
    /// A rename's old and new paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(default)]
    pub added: usize,
    #[serde(default)]
    pub removed: usize,
    /// Short hashes of the text before and after (`None`: no text, as for a new note's
    /// before). Kept in the file; the window doesn't show them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// A refusal's reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<RefusalReason>,
    /// What a refused request tried (`note.edit`, `write`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempted: Option<String>,
    /// An agent's change made after it read web content in the same session.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub after_web: bool,
    /// What became of an agent's change to a file that gives instructions to agents (see
    /// [`crate::agent_access::is_agent_instruction_file`]), which always waits for the user.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_instructions: bool,
}

impl ActivityEntry {
    /// A change of `note` from `before` (`None`: it didn't exist) to `after` (`None`: it is
    /// gone), with its line counts and hashes.
    pub fn change(
        time: DateTime<Utc>,
        source: ActivitySource,
        action: ActivityAction,
        note: &Path,
        before: Option<&str>,
        after: Option<&str>,
    ) -> ActivityEntry {
        let (added, removed) = doc_markdown::line_stats(before.unwrap_or(""), after.unwrap_or(""));
        ActivityEntry {
            time,
            source,
            action,
            note: normalize_slash_path(note),
            from: None,
            to: None,
            added,
            removed,
            before: before.map(short_hash),
            after: after.map(short_hash),
            reason: None,
            attempted: None,
            after_web: false,
            agent_instructions: false,
        }
    }

    /// `source`'s first read in its session of `note`, clipped from the web; `hash` is the
    /// short hash of the text it read, when known.
    pub fn read_web(
        time: DateTime<Utc>,
        source: ActivitySource,
        note: &Path,
        hash: Option<String>,
    ) -> ActivityEntry {
        let mut e = Self::change(time, source, ActivityAction::ReadWeb, note, None, None);
        e.after = hash;
        e
    }

    /// Whether the entry is a change an agent made (not a refusal, a read, or the user's).
    pub fn is_agent_change(&self) -> bool {
        // Every action is named, so a new one has to be placed on one side or the other.
        let changes = match self.action {
            ActivityAction::Created
            | ActivityAction::Edited
            | ActivityAction::Appended
            | ActivityAction::Replaced
            | ActivityAction::Renamed
            | ActivityAction::LinksUpdated
            | ActivityAction::Captured => true,
            ActivityAction::Refused
            | ActivityAction::LinksNotUpdated
            | ActivityAction::Reverted
            | ActivityAction::Kept
            | ActivityAction::PartKept
            | ActivityAction::PartUndone
            | ActivityAction::Approved
            | ActivityAction::Rejected
            | ActivityAction::Expired
            | ActivityAction::Withdrawn
            | ActivityAction::ReadWeb
            | ActivityAction::Other => false,
        };
        let agent = match self.source {
            ActivitySource::Panel { .. }
            | ActivitySource::PanelMcp { .. }
            | ActivitySource::Api { .. } => true,
            ActivitySource::User | ActivitySource::Unknown => false,
        };
        changes && agent
    }

    /// A rename of a note from `from` to `to`.
    pub fn renamed(time: DateTime<Utc>, source: ActivitySource, from: &Path, to: &Path) -> Self {
        let mut e = Self::change(time, source, ActivityAction::Renamed, to, None, None);
        e.from = Some(normalize_slash_path(from));
        e.to = Some(normalize_slash_path(to));
        e
    }

    /// A refused write of `note` (empty if the request named none), trying `attempted`.
    pub fn refused(
        time: DateTime<Utc>,
        source: ActivitySource,
        note: &str,
        attempted: &str,
        reason: RefusalReason,
    ) -> ActivityEntry {
        ActivityEntry {
            time,
            source,
            action: ActivityAction::Refused,
            note: note.replace('\\', "/"),
            from: None,
            to: None,
            added: 0,
            removed: 0,
            before: None,
            after: None,
            reason: Some(reason),
            attempted: Some(attempted.to_owned()),
            after_web: false,
            agent_instructions: false,
        }
        .cleaned()
    }

    /// The entry with the text an agent could have supplied cleaned (see
    /// [`clean_untrusted`]): the source's name, and a refusal's path and request. The paths of
    /// changes are the vault's own and are kept exactly, so they can be opened.
    pub fn cleaned(mut self) -> ActivityEntry {
        self.source = self.source.cleaned();
        if self.is_refusal() {
            self.note = clean_untrusted(&self.note, MAX_PATH);
        }
        self.attempted = self
            .attempted
            .map(|a| clean_untrusted(&a, MAX_NAME))
            .filter(|a| !a.is_empty());
        self
    }

    /// The record as one JSON line (no newline), at most [`MAX_LINE`] bytes: a longer one
    /// has its text fields cut.
    pub fn to_line(&self) -> String {
        let line = serde_json::to_string(self).unwrap_or_default();
        if line.len() <= MAX_LINE {
            return line;
        }
        for max in [MAX_PATH, 40] {
            let mut short = self.clone();
            for field in [&mut short.note]
                .into_iter()
                .chain(short.from.as_mut())
                .chain(short.to.as_mut())
                .chain(short.attempted.as_mut())
            {
                *field = cut_chars(std::mem::take(field), max);
            }
            match &mut short.source {
                ActivitySource::Panel { name } | ActivitySource::PanelMcp { name } => {
                    *name = cut_chars(std::mem::take(name), max)
                }
                ActivitySource::Api { client: Some(c) } => *c = cut_chars(std::mem::take(c), max),
                _ => {}
            }
            let line = serde_json::to_string(&short).unwrap_or_default();
            if line.len() <= MAX_LINE {
                return line;
            }
        }
        String::new()
    }

    /// The record a line holds, if it is one (cleaned, as when it was recorded: the file
    /// may have been edited).
    pub fn from_line(line: &str) -> Option<ActivityEntry> {
        serde_json::from_str::<ActivityEntry>(line.trim())
            .ok()
            .map(ActivityEntry::cleaned)
    }

    pub fn is_refusal(&self) -> bool {
        self.action == ActivityAction::Refused
    }

    /// Whether an agent's change left the note as it was (the same text before and after):
    /// not worth an entry.
    pub fn is_no_op(&self) -> bool {
        matches!(
            self.action,
            ActivityAction::Edited
                | ActivityAction::Appended
                | ActivityAction::Replaced
                | ActivityAction::LinksUpdated
                | ActivityAction::Captured
        ) && self.before.is_some()
            && self.before == self.after
    }
}

/// `text`'s hash, shortened to [`SHORT_HASH`] digits.
pub fn short_hash(text: &str) -> String {
    let mut h = text_hash(text);
    h.truncate(SHORT_HASH);
    h
}

/// A refused access level, as the log records it.
pub fn access_reason(refusal: AccessRefusal) -> RefusalReason {
    match refusal {
        AccessRefusal::Off => RefusalReason::AccessOff,
        AccessRefusal::ReadOnly => RefusalReason::ReadOnly,
    }
}

/// The reason for the current access level refusing a write, if it does.
pub fn reason_for_access(access: ApiAccess) -> Option<RefusalReason> {
    crate::agent_access::check_agent_access(access, crate::agent_access::AgentOp::Write)
        .err()
        .map(access_reason)
}

fn folders_reason(folders: &[String]) -> RefusalReason {
    if folders.is_empty() {
        RefusalReason::NoFoldersAllowed
    } else {
        RefusalReason::OutsideAllowedFolders
    }
}

/// Why the panel agent's file request was refused, when it is a refusal worth recording
/// (the access settings, or a path outside the vault or hidden); `None` for other failures
/// (a missing file, a conflict).
pub fn fs_refusal_reason(err: &AgentFsError) -> Option<RefusalReason> {
    match err {
        AgentFsError::Refused(r) => Some(access_reason(*r)),
        AgentFsError::NotAllowed { folders, .. } => Some(folders_reason(folders)),
        AgentFsError::OutsideVault(_) => Some(RefusalReason::OutsideVault),
        AgentFsError::Hidden(_) => Some(RefusalReason::HiddenPath),
        _ => None,
    }
}

/// Why an editor API write was refused (the access settings, or a path outside the vault
/// or hidden), and the path the error names if it does; `None` for other failures.
pub fn api_refusal(err: &ApiError) -> Option<(RefusalReason, Option<String>)> {
    match err {
        ApiError::Refused(r) => Some((access_reason(*r), None)),
        ApiError::NotAllowed { path, folders } => {
            Some((folders_reason(folders), Some(normalize_slash_path(path))))
        }
        ApiError::LinksOutside { .. } => Some((RefusalReason::LinksOutsideAllowedFolders, None)),
        ApiError::OutsideVault(p) => Some((RefusalReason::OutsideVault, Some(p.clone()))),
        ApiError::Hidden(p) => Some((RefusalReason::HiddenPath, Some(p.clone()))),
        _ => None,
    }
}

/// Entries read from log text, oldest first. Lines that aren't records (a line cut short
/// when the app stopped mid-write, a damaged file) are skipped and counted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivityPage {
    pub entries: Vec<ActivityEntry>,
    pub skipped: usize,
    /// The file couldn't be read (it isn't a plain file, say): why.
    pub error: Option<String>,
}

/// Read log text leniently (see [`ActivityPage`]).
pub fn parse_log(text: &str) -> ActivityPage {
    let mut page = ActivityPage::default();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        match ActivityEntry::from_line(line) {
            Some(e) => page.entries.push(e),
            None => page.skipped += 1,
        }
    }
    page
}

/// Which entries the window shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SourceFilter {
    #[default]
    All,
    /// The Agent panel's agent.
    Panel,
    /// Terminal tools (the editor API).
    Terminal,
}

/// The window's filters: by source, refusals only, web reads only, and text in the note's
/// path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivityFilter {
    pub source: SourceFilter,
    pub refusals_only: bool,
    /// Reads of notes clipped from the web, and changes made after one.
    pub web_only: bool,
    pub text: String,
}

impl ActivityFilter {
    /// The filter ready to match many entries (its text lowercased once).
    pub fn matcher(&self) -> ActivityMatcher {
        ActivityMatcher {
            source: self.source,
            refusals_only: self.refusals_only,
            web_only: self.web_only,
            needle: self.text.trim().to_lowercase(),
        }
    }

    pub fn is_active(&self) -> bool {
        self.source != SourceFilter::All
            || self.refusals_only
            || self.web_only
            || !self.text.trim().is_empty()
    }
}

/// An [`ActivityFilter`] ready to match entries.
#[derive(Debug, Clone)]
pub struct ActivityMatcher {
    source: SourceFilter,
    refusals_only: bool,
    web_only: bool,
    needle: String,
}

impl ActivityMatcher {
    pub fn matches(&self, e: &ActivityEntry) -> bool {
        let source = match self.source {
            SourceFilter::All => true,
            SourceFilter::Panel => matches!(
                e.source,
                ActivitySource::Panel { .. } | ActivitySource::PanelMcp { .. }
            ),
            SourceFilter::Terminal => matches!(e.source, ActivitySource::Api { .. }),
        };
        let in_path = |p: &str| p.to_lowercase().contains(&self.needle);
        source
            && (!self.refusals_only || e.is_refusal())
            && (!self.web_only || e.action == ActivityAction::ReadWeb || e.after_web)
            && (self.needle.is_empty()
                || in_path(&e.note)
                || e.from.as_deref().is_some_and(in_path)
                || e.to.as_deref().is_some_and(in_path))
    }
}

/// Where notes named by older entries are now, from the renames after them: feed it the
/// entries newest first, asking [`Self::current`] for each before [`Self::see`]ing it.
#[derive(Debug, Clone, Default)]
pub struct RenameTracker {
    /// An old path → its path now.
    now: HashMap<String, String>,
}

impl RenameTracker {
    /// Where `path` (as an entry older than those seen so far names it) is now.
    pub fn current<'a>(&'a self, path: &'a str) -> &'a str {
        self.now.get(path).map_or(path, String::as_str)
    }

    /// Take in an entry (the next older one): a rename sends its old path where its new
    /// path is now.
    pub fn see(&mut self, e: &ActivityEntry) {
        if e.action == ActivityAction::Renamed
            && let (Some(from), Some(to)) = (&e.from, &e.to)
            && from != to
        {
            let now = self.current(to).to_owned();
            self.now.insert(from.clone(), now);
        }
    }
}

/// Why the log couldn't be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityWriteError(pub String);

impl fmt::Display for ActivityWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the agent activity log couldn't be saved: {}", self.0)
    }
}

/// The open vault's activity log.
#[derive(Debug, Default)]
pub struct ActivityLog {
    /// Where logs go; `None`: kept in memory (tests, scenes).
    dir: Option<PathBuf>,
    /// The open vault's root.
    vault: Option<PathBuf>,
    /// The open vault's files, when there is a `dir` and a vault.
    file: Option<ActivityFile>,
    /// Recorded, not written yet (waiting for the flush, or for a write that failed).
    pending: Vec<ActivityEntry>,
    /// Other vaults' entries whose write failed, kept for their own files across a vault
    /// switch and tried again at each flush.
    parked: Vec<(ActivityFile, Vec<ActivityEntry>)>,
    /// Without a file: the session's entries.
    memory: Vec<ActivityEntry>,
    /// A write failed and was reported; reset by the next write that works.
    failure_reported: bool,
    /// After a failure: no write is tried before this (but a quit tries at once).
    retry_at: Option<Instant>,
    /// When the user last looked at the open vault's log.
    seen: Option<DateTime<Utc>>,
    /// Refusals newer than `seen`.
    unseen_refusals: usize,
    /// Bumped when the log is cleared or another vault's log is shown: what was loaded from
    /// it is out of date.
    pub generation: u64,
}

impl ActivityLog {
    /// Keep logs in `dir` (the app's data dir), or in memory with `None`.
    pub fn set_dir(&mut self, dir: Option<PathBuf>) {
        let _ = self.flush();
        self.park_pending();
        self.dir = dir;
        let (vault, seen) = (self.vault.take(), self.seen);
        self.switch(vault.as_deref(), seen);
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Switch to the log of the vault at `root` (`None`: no vault), whose user last looked at
    /// it at `seen`. What the previous vault recorded is written to its own file first, or
    /// kept for it if that fails.
    pub fn set_vault(&mut self, root: Option<&Path>, seen: Option<DateTime<Utc>>) {
        let _ = self.flush();
        self.park_pending();
        self.switch(root, seen);
    }

    fn switch(&mut self, root: Option<&Path>, seen: Option<DateTime<Utc>>) {
        let file = match (&self.dir, root) {
            (Some(dir), Some(root)) => Some(ActivityFile::for_vault(dir, root)),
            _ => None,
        };
        if file != self.file || root != self.vault.as_deref() {
            self.vault = root.map(Path::to_path_buf);
            self.file = file;
            self.memory.clear();
            self.generation += 1;
        }
        // Entries this vault couldn't write before are its again.
        if let Some(file) = &self.file
            && let Some(i) = self.parked.iter().position(|(f, _)| f == file)
        {
            let (_, mut entries) = self.parked.remove(i);
            entries.append(&mut self.pending);
            self.pending = entries;
        }
        self.seen = seen;
        self.unseen_refusals = self.count_unseen();
    }

    /// Set the pending entries aside for their own file, if they have one (in memory, a
    /// session's entries of another vault are dropped with it).
    fn park_pending(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending);
        let Some(file) = &self.file else {
            return;
        };
        match self.parked.iter_mut().find(|(f, _)| f == file) {
            Some((_, entries)) => entries.extend(pending),
            None => self.parked.push((file.clone(), pending)),
        }
        let total: usize = self.parked.iter().map(|(_, e)| e.len()).sum();
        let mut extra = total.saturating_sub(MAX_IN_MEMORY);
        for (_, entries) in &mut self.parked {
            let n = extra.min(entries.len());
            entries.drain(..n);
            extra -= n;
        }
        self.parked.retain(|(_, e)| !e.is_empty());
    }

    /// Refusals newer than when the user last looked, in the current file and not written.
    fn count_unseen(&self) -> usize {
        self.load_current()
            .entries
            .iter()
            .filter(|e| e.is_refusal() && self.is_unseen(e))
            .count()
    }

    fn is_unseen(&self, e: &ActivityEntry) -> bool {
        self.seen.is_none_or(|seen| e.time > seen)
    }

    /// The open vault's files, if the log is kept on disk.
    pub fn file(&self) -> Option<&ActivityFile> {
        self.file.as_ref()
    }

    /// Add an entry (cleaned); it is written at the next [`Self::flush`].
    pub fn record(&mut self, entry: ActivityEntry) {
        let entry = entry.cleaned();
        if entry.is_refusal() && self.is_unseen(&entry) {
            self.unseen_refusals += 1;
        }
        self.pending.push(entry);
        let extra = self.pending.len().saturating_sub(MAX_IN_MEMORY);
        self.pending.drain(..extra);
    }

    /// Whether entries wait to be written.
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty() || !self.parked.is_empty()
    }

    /// Refusals recorded after the user last looked at the log.
    pub fn unseen_refusals(&self) -> usize {
        self.unseen_refusals
    }

    /// The user looked at the log at `now`: no refusal before it is new.
    pub fn mark_seen(&mut self, now: DateTime<Utc>) {
        self.seen = Some(now);
        self.unseen_refusals = 0;
    }

    /// Write what was recorded, unless a failed write is still waiting to be tried again.
    /// Free when nothing waits. On failure the entries are kept for a later flush (up to
    /// [`MAX_IN_MEMORY`]) and the error is returned the first time only, so the UI says it
    /// once; later failures are quiet until a write works again.
    pub fn flush(&mut self) -> Result<(), ActivityWriteError> {
        if !self.has_pending() {
            return Ok(());
        }
        self.flush_at(Instant::now(), false)
    }

    /// [`Self::flush`] without waiting after a failure (for a quit).
    pub fn flush_now(&mut self) -> Result<(), ActivityWriteError> {
        if !self.has_pending() {
            return Ok(());
        }
        self.flush_at(Instant::now(), true)
    }

    fn flush_at(&mut self, now: Instant, force: bool) -> Result<(), ActivityWriteError> {
        if !self.has_pending() {
            return Ok(());
        }
        if !force && self.retry_at.is_some_and(|at| now < at) {
            return Ok(());
        }
        let mut failure = None;
        for (file, entries) in &mut self.parked {
            if let Err(e) = append_entries(file, entries) {
                failure.get_or_insert(e);
            }
        }
        self.parked.retain(|(_, e)| !e.is_empty());
        match &self.file {
            Some(file) => {
                if let Err(e) = append_entries(file, &mut self.pending) {
                    failure.get_or_insert(e);
                }
            }
            None => {
                self.memory.append(&mut self.pending);
                let extra = self.memory.len().saturating_sub(MAX_IN_MEMORY);
                self.memory.drain(..extra);
            }
        }
        match failure {
            None => {
                self.retry_at = None;
                self.failure_reported = false;
                Ok(())
            }
            Some(e) => {
                self.retry_at = Some(now + RETRY_AFTER);
                if self.failure_reported {
                    Ok(())
                } else {
                    self.failure_reported = true;
                    Err(ActivityWriteError(e))
                }
            }
        }
    }

    /// The current file's entries (or the session's), then any not written yet: oldest
    /// first.
    pub fn load_current(&self) -> ActivityPage {
        let mut page = match &self.file {
            Some(file) => read_page(file.read_current()),
            None => ActivityPage {
                entries: self.memory.clone(),
                ..Default::default()
            },
        };
        page.entries.extend(self.pending.iter().cloned());
        page
    }

    /// The older (rotated) file's entries, oldest first.
    pub fn load_older(&self) -> ActivityPage {
        self.file
            .as_ref()
            .map(|f| read_page(f.read_older()))
            .unwrap_or_default()
    }

    pub fn has_older(&self) -> bool {
        self.file.as_ref().is_some_and(ActivityFile::has_older)
    }

    /// Forget every entry of the open vault's log: those waiting to be written, and both
    /// files.
    pub fn clear(&mut self) -> Result<(), ActivityWriteError> {
        self.pending.clear();
        self.memory.clear();
        if let Some(file) = &self.file {
            self.parked.retain(|(f, _)| f != file);
        }
        self.unseen_refusals = 0;
        self.generation += 1;
        match &self.file {
            Some(file) => file.clear().map_err(|e| ActivityWriteError(e.to_string())),
            None => Ok(()),
        }
    }
}

impl crate::WorkspaceKernel {
    /// When the user last looked at the activity log of the vault at `root` (from the config).
    pub fn activity_seen_for(&self, root: &Path) -> Option<DateTime<Utc>> {
        self.config
            .activity_seen_for(root)
            .and_then(DateTime::from_timestamp_millis)
    }

    /// The user looked at the open vault's activity log at `now`: its refusals so far are
    /// no longer new, and the config says so (the caller saves it).
    pub fn mark_activity_seen(&mut self, now: DateTime<Utc>) {
        self.activity.mark_seen(now);
        if let Some(root) = self.vault_root().map(Path::to_path_buf) {
            self.config
                .set_activity_seen_for(&root, now.timestamp_millis());
        }
    }
}

/// Write `entries` to `file` in one append; those written leave `entries` (all of them, or
/// on a failure those the file kept), so none is written twice.
fn append_entries(file: &ActivityFile, entries: &mut Vec<ActivityEntry>) -> Result<(), String> {
    if entries.is_empty() {
        return Ok(());
    }
    let lines: Vec<String> = entries
        .iter()
        .map(ActivityEntry::to_line)
        .filter(|l| !l.is_empty())
        .collect();
    match file.append(&lines) {
        Ok(()) => {
            entries.clear();
            Ok(())
        }
        Err(e) => {
            entries.drain(..e.landed.min(entries.len()));
            Err(e.to_string())
        }
    }
}

fn read_page(text: std::io::Result<String>) -> ActivityPage {
    match text {
        Ok(text) => parse_log(&text),
        Err(e) => ActivityPage {
            error: Some(e.to_string()),
            ..Default::default()
        },
    }
}

/// RFC 3339 times (`2026-12-26T10:04:00Z`) in the JSON.
mod rfc3339 {
    use chrono::{DateTime, SecondsFormat, Utc};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(t: &DateTime<Utc>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&t.to_rfc3339_opts(SecondsFormat::Millis, true))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<DateTime<Utc>, D::Error> {
        let s = String::deserialize(d)?;
        DateTime::parse_from_rfc3339(&s)
            .map(|t| t.with_timezone(&Utc))
            .map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(h: u32, m: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 26, h, m, 0).unwrap()
    }

    fn api(client: Option<&str>) -> ActivitySource {
        ActivitySource::api(client)
    }

    fn refusal(h: u32, note: &str) -> ActivityEntry {
        ActivityEntry::refused(
            at(h, 0),
            api(Some("doc")),
            note,
            "note.write",
            RefusalReason::ReadOnly,
        )
    }

    /// The Agent panel's agent through the editor's tools is its own kind of source: it
    /// round-trips, its name is cleaned, it counts as the panel's in the filter, and an older
    /// version reads it as unknown rather than failing the log.
    #[test]
    fn the_panel_agents_tool_calls_are_their_own_source() {
        let source = ActivitySource::PanelMcp {
            name: "Gemini\u{7} CLI".into(),
        };
        let entry = ActivityEntry::change(
            at(9, 0),
            source,
            ActivityAction::Appended,
            Path::new("Plan.md"),
            Some("a\n"),
            Some("a\nb\n"),
        );
        let line = entry.to_line();
        assert!(line.contains(r#""kind":"panel_mcp""#), "{line}");
        let back = ActivityEntry::from_line(&line).unwrap();
        assert_eq!(
            back.source,
            ActivitySource::PanelMcp {
                name: "Gemini CLI".into()
            }
        );
        let panel = ActivityFilter {
            source: SourceFilter::Panel,
            ..Default::default()
        };
        let terminal = ActivityFilter {
            source: SourceFilter::Terminal,
            ..Default::default()
        };
        assert!(panel.matcher().matches(&back));
        assert!(!terminal.matcher().matches(&back));
        // As a version without it reads the line.
        #[derive(serde::Deserialize, Debug, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum Older {
            Panel {
                #[allow(dead_code)]
                name: String,
            },
            #[serde(other)]
            Unknown,
        }
        let raw: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(
            serde_json::from_value::<Older>(raw["source"].clone()).unwrap(),
            Older::Unknown
        );
    }

    #[test]
    fn entries_round_trip_through_their_json_line() {
        let edit = ActivityEntry::change(
            at(9, 30),
            ActivitySource::Panel {
                name: "Claude Code".into(),
            },
            ActivityAction::Edited,
            Path::new("Research/Pricing.md"),
            Some("a\nb\n"),
            Some("a\nB\nc\n"),
        );
        assert_eq!((edit.added, edit.removed), (2, 1));
        assert_eq!(edit.before.as_deref().map(str::len), Some(SHORT_HASH));
        let line = edit.to_line();
        assert!(!line.contains('\n'));
        assert!(
            line.contains("\"time\":\"2026-12-26T09:30:00.000Z\""),
            "{line}"
        );
        assert!(line.contains("\"kind\":\"panel\""), "{line}");
        assert_eq!(ActivityEntry::from_line(&line), Some(edit));

        let rename = ActivityEntry::renamed(
            at(9, 31),
            api(Some("doc")),
            Path::new("A.md"),
            Path::new("Notes/B.md"),
        );
        assert_eq!(
            ActivityEntry::from_line(&rename.to_line()),
            Some(rename.clone())
        );
        assert_eq!(rename.note, "Notes/B.md");
        assert_eq!(rename.from.as_deref(), Some("A.md"));

        let refused = ActivityEntry::refused(
            at(9, 32),
            api(None),
            "Top.md",
            "note.edit",
            RefusalReason::ReadOnly,
        );
        let line = refused.to_line();
        assert!(
            !line.contains("client"),
            "an unknown client is left out: {line}"
        );
        assert!(line.contains("\"reason\":\"read_only\""), "{line}");
        assert_eq!(ActivityEntry::from_line(&line), Some(refused.clone()));

        // A web read, and a change made after one, keep their marks; others don't write one.
        let read = ActivityEntry::read_web(
            refused.time,
            ActivitySource::PanelMcp {
                name: "Gemini".into(),
            },
            Path::new("Sources/Acme.md"),
            Some(short_hash("page")),
        );
        let line = read.to_line();
        assert!(line.contains("\"action\":\"read_web\""), "{line}");
        assert!(!line.contains("after_web"), "{line}");
        assert_eq!(ActivityEntry::from_line(&line), Some(read.clone()));
        assert!(!read.is_agent_change() && !read.is_no_op());
        let mut after = ActivityEntry::change(
            refused.time,
            ActivitySource::api(Some("doc")),
            ActivityAction::Appended,
            Path::new("Plan.md"),
            Some("a\n"),
            Some("a\nb\n"),
        );
        assert!(after.is_agent_change());
        after.after_web = true;
        let line = after.to_line();
        assert!(line.contains("\"after_web\":true"), "{line}");
        assert_eq!(ActivityEntry::from_line(&line), Some(after));

        // A record from a newer version still reads, as something unknown.
        let newer = r#"{"time":"2026-12-26T10:00:00Z","source":{"kind":"robot"},"action":"teleported","note":"X.md","reason":"too_tired","extra":1}"#;
        let e = ActivityEntry::from_line(newer).unwrap();
        assert_eq!(
            (e.source, e.action, e.reason),
            (
                ActivitySource::Unknown,
                ActivityAction::Other,
                Some(RefusalReason::Other)
            )
        );
        // Early lines gave reasons in words: they still read as the reason.
        let early = r#"{"time":"2026-12-26T10:00:00Z","source":{"kind":"user"},"action":"refused","note":"X.md","reason":"outside allowed folders"}"#;
        assert_eq!(
            ActivityEntry::from_line(early).unwrap().reason,
            Some(RefusalReason::OutsideAllowedFolders)
        );
        assert_eq!(
            RefusalReason::parse("hidden_path"),
            RefusalReason::HiddenPath
        );
        assert_eq!(RefusalReason::parse("??"), RefusalReason::Other);
        for r in [
            RefusalReason::AccessOff,
            RefusalReason::ReadOnly,
            RefusalReason::NoFoldersAllowed,
            RefusalReason::OutsideAllowedFolders,
            RefusalReason::LinksOutsideAllowedFolders,
            RefusalReason::OutsideVault,
            RefusalReason::HiddenPath,
            RefusalReason::Other,
        ] {
            assert_eq!(RefusalReason::parse(r.as_str()), r);
            assert_eq!(
                serde_json::to_value(r).unwrap(),
                serde_json::Value::String(r.as_str().into())
            );
        }
    }

    #[test]
    fn untrusted_text_is_cleaned_and_capped() {
        assert_eq!(clean_untrusted("  doc \t\n mcp  ", 64), "doc mcp");
        // Bidi overrides, zero-width characters and controls are dropped.
        assert_eq!(clean_untrusted("Gemini CLI\u{202e}", 64), "Gemini CLI");
        assert_eq!(clean_untrusted("a\u{200b}b\u{7}c\u{2066}d", 64), "abcd");
        assert_eq!(clean_untrusted("\u{202e}\u{200d}", 64), "");
        let long = clean_untrusted(&"x".repeat(500), 64);
        assert_eq!(long.chars().count(), 64);
        assert!(long.ends_with('…'));

        // A terminal tool's name, and a refused path, are cleaned when recorded.
        let mut log = ActivityLog::default();
        log.set_vault(Some(Path::new("/vault")), None);
        log.record(ActivityEntry::refused(
            at(1, 0),
            ActivitySource::Api {
                client: Some("Gemini CLI\u{202e}".into()),
            },
            &format!("{}\u{202e}.md", "deep/".repeat(400)),
            "note.write\u{200b}",
            RefusalReason::ReadOnly,
        ));
        log.record(ActivityEntry::refused(
            at(1, 1),
            ActivitySource::Api {
                client: Some("\u{202e} ".into()),
            },
            "A.md",
            "note.write",
            RefusalReason::ReadOnly,
        ));
        let entries = log.load_current().entries;
        assert_eq!(
            entries[0].source,
            ActivitySource::Api {
                client: Some("Gemini CLI".into())
            }
        );
        assert_eq!(entries[0].note.chars().count(), MAX_PATH);
        assert!(!entries[0].note.contains('\u{202e}'));
        assert_eq!(entries[0].attempted.as_deref(), Some("note.write"));
        assert_eq!(entries[1].source, ActivitySource::Api { client: None });

        // A line read back from a file someone edited is cleaned too.
        let edited = r#"{"time":"2026-12-26T10:00:00Z","source":{"kind":"api","client":"You\u202e"},"action":"refused","note":"x\u200b.md"}"#;
        let e = ActivityEntry::from_line(edited).unwrap();
        assert_eq!(
            (e.source, e.note.as_str()),
            (
                ActivitySource::Api {
                    client: Some("You".into())
                },
                "x.md"
            )
        );
    }

    #[test]
    fn a_line_is_never_longer_than_the_cap() {
        let long = format!("{}.md", "Folder/".repeat(2000));
        let mut e = ActivityEntry::change(
            at(1, 0),
            api(Some("doc")),
            ActivityAction::Renamed,
            Path::new(&long),
            None,
            None,
        );
        e.from = Some(long.clone());
        e.to = Some(long.clone());
        let line = e.to_line();
        assert!(line.len() <= MAX_LINE, "{}", line.len());
        let back = ActivityEntry::from_line(&line).unwrap();
        assert!(back.note.ends_with('…'));
        assert_eq!(back.action, ActivityAction::Renamed);
    }

    #[test]
    fn a_change_that_changed_nothing_is_a_no_op() {
        let same = ActivityEntry::change(
            at(1, 0),
            api(None),
            ActivityAction::Edited,
            Path::new("A.md"),
            Some("x\n"),
            Some("x\n"),
        );
        assert!(same.is_no_op());
        let created = ActivityEntry::change(
            at(1, 0),
            api(None),
            ActivityAction::Created,
            Path::new("A.md"),
            None,
            Some(""),
        );
        assert!(!created.is_no_op());
        let reverted = ActivityEntry::change(
            at(1, 0),
            ActivitySource::User,
            ActivityAction::Reverted,
            Path::new("A.md"),
            Some("x\n"),
            Some("x\n"),
        );
        assert!(!reverted.is_no_op(), "only agents' writes are skipped");
    }

    #[test]
    fn a_damaged_or_cut_short_line_is_skipped() {
        let a = ActivityEntry::change(
            at(1, 0),
            api(None),
            ActivityAction::Created,
            Path::new("A.md"),
            None,
            Some("x\n"),
        );
        let b = ActivityEntry::change(
            at(1, 1),
            api(None),
            ActivityAction::Appended,
            Path::new("A.md"),
            Some("x\n"),
            Some("x\ny\n"),
        );
        let text = format!(
            "{}\nnot json\n\n{}\n{}",
            a.to_line(),
            b.to_line(),
            &b.to_line()[..20]
        );
        let page = parse_log(&text);
        assert_eq!(page.entries, vec![a, b]);
        assert_eq!(page.skipped, 2);
    }

    #[test]
    fn the_log_writes_its_vaults_file_and_keeps_entries_when_a_write_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let mut log = ActivityLog::default();
        log.set_vault(Some(Path::new("/vault/one")), None);
        log.set_dir(Some(tmp.path().join("logs")));
        let e = refusal(2, "A.md");
        log.record(e.clone());
        assert_eq!(log.unseen_refusals(), 1);
        // Shown before it is written.
        assert_eq!(log.load_current().entries, vec![e.clone()]);
        log.flush().unwrap();
        assert!(!log.has_pending());
        assert_eq!(log.load_current().entries, vec![e.clone()]);
        let path = log.file().unwrap().current_path().to_path_buf();
        assert!(std::fs::read_to_string(&path).unwrap().ends_with('\n'));

        // Another vault: its own (empty) log.
        log.set_vault(Some(Path::new("/vault/two")), None);
        assert!(log.load_current().entries.is_empty());
        assert_eq!(log.unseen_refusals(), 0);
        log.set_vault(Some(Path::new("/vault/one")), None);
        assert_eq!(log.load_current().entries, vec![e.clone()]);
        assert_eq!(log.unseen_refusals(), 1, "counted again from the file");

        // The folder goes away and a file takes its place: the write fails, reported once.
        std::fs::remove_dir_all(tmp.path().join("logs")).unwrap();
        std::fs::write(tmp.path().join("logs"), "in the way").unwrap();
        log.record(e.clone());
        let start = Instant::now();
        assert!(log.flush_at(start, false).is_err());
        log.record(e.clone());
        assert!(
            log.flush_at(start + Duration::from_secs(1), false).is_ok(),
            "not tried again so soon"
        );
        assert!(
            log.flush_at(start + RETRY_AFTER, false).is_ok(),
            "the second failure is quiet"
        );
        // Still shown, and written once the folder can be made again.
        assert_eq!(log.load_current().entries.len(), 2);
        std::fs::remove_file(tmp.path().join("logs")).unwrap();
        log.flush_now().unwrap();
        assert!(!log.has_pending());
        assert_eq!(log.load_current().entries.len(), 2);

        log.clear().unwrap();
        assert!(log.load_current().entries.is_empty());
        assert!(!path.exists());
    }

    #[test]
    fn a_vault_switch_keeps_entries_that_could_not_be_written() {
        let tmp = tempfile::tempdir().unwrap();
        let logs = tmp.path().join("logs");
        let mut log = ActivityLog::default();
        log.set_dir(Some(logs.clone()));
        log.set_vault(Some(Path::new("/vault/one")), None);
        // The log can't be written for now.
        std::fs::write(&logs, "in the way").unwrap();
        log.record(refusal(1, "A.md"));
        assert!(log.flush().is_err());
        log.set_vault(Some(Path::new("/vault/two")), None);
        assert!(log.load_current().entries.is_empty());
        assert!(log.has_pending(), "vault one's entry is kept");
        // Once the disk allows it, the next flush writes it to vault one's file.
        std::fs::remove_file(&logs).unwrap();
        log.flush_now().unwrap();
        assert!(!log.has_pending());
        log.set_vault(Some(Path::new("/vault/one")), None);
        assert_eq!(log.load_current().entries.len(), 1);

        // Switching back before it is written: the entry is the vault's again.
        std::fs::remove_dir_all(&logs).unwrap();
        std::fs::write(&logs, "in the way").unwrap();
        log.record(refusal(2, "B.md"));
        let _ = log.flush_now();
        log.set_vault(Some(Path::new("/vault/two")), None);
        log.set_vault(Some(Path::new("/vault/one")), None);
        let notes: Vec<String> = log
            .load_current()
            .entries
            .into_iter()
            .map(|e| e.note)
            .collect();
        assert_eq!(notes, vec!["B.md"]);
    }

    #[test]
    fn a_flush_with_nothing_to_write_touches_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let logs = tmp.path().join("logs");
        let mut log = ActivityLog::default();
        log.set_dir(Some(logs.clone()));
        log.set_vault(Some(Path::new("/vault")), None);
        log.flush().unwrap();
        log.flush_now().unwrap();
        assert!(!logs.exists());
    }

    #[test]
    fn refusals_count_from_when_the_user_last_looked() {
        let tmp = tempfile::tempdir().unwrap();
        let mut log = ActivityLog::default();
        log.set_dir(Some(tmp.path().to_path_buf()));
        log.set_vault(Some(Path::new("/vault")), None);
        log.record(refusal(1, "A.md"));
        log.record(refusal(3, "B.md"));
        log.flush().unwrap();
        assert_eq!(log.unseen_refusals(), 2);
        log.mark_seen(at(2, 0));
        assert_eq!(log.unseen_refusals(), 0);
        log.record(refusal(4, "C.md"));
        assert_eq!(log.unseen_refusals(), 1);
        log.flush().unwrap();
        // Opened again (another session) with the time last seen: counted from the file.
        log.set_vault(None, None);
        log.set_vault(Some(Path::new("/vault")), Some(at(2, 0)));
        assert_eq!(log.unseen_refusals(), 2, "B and C are newer");
        log.set_vault(Some(Path::new("/vault")), Some(at(5, 0)));
        assert_eq!(log.unseen_refusals(), 0);
    }

    #[test]
    fn without_a_folder_the_session_keeps_it() {
        let mut log = ActivityLog::default();
        log.set_vault(Some(Path::new("/vault")), None);
        let e = ActivityEntry::change(
            at(3, 0),
            api(None),
            ActivityAction::Captured,
            Path::new("Inbox.md"),
            Some(""),
            Some("- x\n"),
        );
        log.record(e.clone());
        log.flush().unwrap();
        assert_eq!(log.load_current().entries, vec![e]);
        assert!(!log.has_older());
        log.set_vault(Some(Path::new("/another")), None);
        assert!(log.load_current().entries.is_empty());
    }

    #[test]
    fn clear_forgets_what_waits_and_both_files() {
        let tmp = tempfile::tempdir().unwrap();
        let mut log = ActivityLog::default();
        log.set_dir(Some(tmp.path().to_path_buf()));
        log.set_vault(Some(Path::new("/vault")), None);
        let file = log.file().unwrap().clone().with_rotate_at(1);
        file.append(&[refusal(1, "Old.md").to_line()]).unwrap();
        file.append(&[refusal(2, "Current.md").to_line()]).unwrap();
        assert!(log.has_older());
        log.record(refusal(3, "Pending.md"));
        log.clear().unwrap();
        assert!(!log.has_pending());
        assert!(!log.has_older());
        assert!(log.load_current().entries.is_empty());
        assert_eq!(log.unseen_refusals(), 0);
    }

    #[test]
    fn filters() {
        let panel = ActivityEntry::change(
            at(4, 0),
            ActivitySource::Panel {
                name: "Gemini CLI".into(),
            },
            ActivityAction::Edited,
            Path::new("Research/Pricing.md"),
            Some(""),
            Some("x"),
        );
        let refused = ActivityEntry::refused(
            at(4, 1),
            api(Some("doc mcp")),
            "Top.md",
            "note.edit",
            RefusalReason::ReadOnly,
        );
        let renamed = ActivityEntry::renamed(
            at(4, 2),
            api(None),
            Path::new("Old.md"),
            Path::new("Archive/New.md"),
        );
        let all = [&panel, &refused, &renamed];
        let shown = |f: &ActivityFilter| {
            let m = f.matcher();
            all.iter().filter(|e| m.matches(e)).count()
        };
        assert_eq!(shown(&ActivityFilter::default()), 3);
        let mut f = ActivityFilter {
            source: SourceFilter::Terminal,
            ..Default::default()
        };
        assert_eq!(shown(&f), 2);
        f.refusals_only = true;
        assert_eq!(shown(&f), 1);
        let f = ActivityFilter {
            text: "old".into(),
            ..Default::default()
        };
        assert_eq!(shown(&f), 1, "a rename matches its old path");
        let f = ActivityFilter {
            text: "RESEARCH".into(),
            ..Default::default()
        };
        assert_eq!(shown(&f), 1);
        // Web reads, and changes made after one.
        let read = ActivityEntry::read_web(at(1, 0), api(None), Path::new("S/A.md"), None);
        let mut after = panel.clone();
        after.after_web = true;
        let all = [&panel, &read, &after];
        let f = ActivityFilter {
            web_only: true,
            ..Default::default()
        };
        assert!(f.is_active());
        let m = f.matcher();
        assert_eq!(all.iter().filter(|e| m.matches(e)).count(), 2);
    }

    #[test]
    fn older_entries_follow_later_renames_to_where_the_note_is_now() {
        let edit = |note: &str| {
            ActivityEntry::change(
                at(1, 0),
                api(None),
                ActivityAction::Edited,
                Path::new(note),
                Some("a"),
                Some("b"),
            )
        };
        let rename = |from: &str, to: &str| {
            ActivityEntry::renamed(at(2, 0), api(None), Path::new(from), Path::new(to))
        };
        // Oldest first: A edited, A → B, B edited, B → C, a new A edited.
        let entries = [
            edit("A.md"),
            rename("A.md", "B.md"),
            edit("B.md"),
            rename("B.md", "C.md"),
            edit("A.md"),
        ];
        let mut tracker = RenameTracker::default();
        let mut now = Vec::new();
        for e in entries.iter().rev() {
            now.push(tracker.current(&e.note).to_owned());
            tracker.see(e);
        }
        now.reverse();
        assert_eq!(now, vec!["C.md", "C.md", "C.md", "C.md", "A.md"]);
    }
}
