//! The agent activity log: a lasting record of what agents did in a vault through the editor.
//!
//! Each change an agent makes (created, edited, appended, replaced, renamed, links updated by
//! a rename, a capture) and each write the vault's access settings refused is one
//! [`ActivityEntry`], with when (UTC), who (the Agent panel's agent by name, or a terminal tool
//! by the client name it gave), the note, lines added and removed, and short hashes of the
//! text before and after. The user's own Revert and Keep all are recorded too, so the log
//! reads as a history. Reads are not recorded (too many to be useful).
//!
//! [`ActivityLog`] holds the open vault's log. The UI records entries through it; they are
//! written to the vault's file (`doc_storage::activity`, one JSON object per line, in the
//! app's data directory) when the UI flushes, which it does after each batch of agent
//! requests and before quitting. A write that fails never fails the agent's action: the
//! entries wait in memory for the next flush, and the first failure is reported once.
//! Without a data directory (tests, scenes) the log is kept in memory for the session.
//!
//! Honest limits: an activity record, not a tamper-proof audit. An agent with shell access
//! (or any program running as the user) could edit or delete the file, and only actions that
//! go through the editor are recorded: an agent's own file tools or shell commands are not.

use std::fmt;
use std::path::{Path, PathBuf};

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use doc_storage::activity::ActivityFile;
use doc_storage::config::ApiAccess;
use doc_storage::normalize_slash_path;
use serde::{Deserialize, Serialize};

use crate::agent_access::AccessRefusal;
use crate::agent_fs::AgentFsError;
use crate::api::{ApiError, text_hash};

/// Digits of the content hashes kept in an entry.
pub const SHORT_HASH: usize = 12;
/// The most entries kept in memory while they can't be written (oldest dropped first), and
/// the most a session without a file keeps.
pub const MAX_IN_MEMORY: usize = 5000;

/// Who did it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActivitySource {
    /// The Agent panel's agent, by the name of its preset (or its command).
    Panel { name: String },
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
    /// How the window names it.
    pub fn label(&self) -> String {
        match self {
            ActivitySource::Panel { name } => name.clone(),
            ActivitySource::Api { client: Some(c) } => c.clone(),
            ActivitySource::Api { client: None } => "Terminal tool".to_owned(),
            ActivitySource::User => "You".to_owned(),
            ActivitySource::Unknown => "Unknown".to_owned(),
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
    /// Added to the capture note.
    Captured,
    /// The access settings refused a write; `reason` says why.
    Refused,
    /// The user reverted an agent's change.
    Reverted,
    /// The user kept an agent's change (Keep all).
    Kept,
    /// An action from a newer version.
    #[serde(other)]
    Other,
}

impl ActivityAction {
    pub fn label(self) -> &'static str {
        match self {
            ActivityAction::Created => "created",
            ActivityAction::Edited => "edited",
            ActivityAction::Appended => "appended to",
            ActivityAction::Replaced => "replaced",
            ActivityAction::Renamed => "renamed",
            ActivityAction::LinksUpdated => "updated links in",
            ActivityAction::Captured => "captured to",
            ActivityAction::Refused => "refused",
            ActivityAction::Reverted => "reverted",
            ActivityAction::Kept => "kept",
            ActivityAction::Other => "changed",
        }
    }
}

/// One record of the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityEntry {
    #[serde(with = "rfc3339")]
    pub time: DateTime<Utc>,
    pub source: ActivitySource,
    pub action: ActivityAction,
    /// The vault-relative note (`/`-separated). For a refusal outside the vault, the path
    /// the agent gave.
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
    /// before).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// A refusal's reason, short: "read only", "outside allowed folders"…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// What a refused request tried (`note.edit`, `write`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempted: Option<String>,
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
        let (added, removed) = line_stats(before.unwrap_or(""), after.unwrap_or(""));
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
        }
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
        reason: &str,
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
            reason: Some(reason.to_owned()),
            attempted: Some(attempted.to_owned()),
        }
    }

    /// The record as one JSON line (no newline).
    pub fn to_line(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// The record a line holds, if it is one.
    pub fn from_line(line: &str) -> Option<ActivityEntry> {
        serde_json::from_str(line.trim()).ok()
    }

    pub fn is_refusal(&self) -> bool {
        self.action == ActivityAction::Refused
    }

    /// What the window says the entry did, after its source: "edited", "renamed", "refused
    /// note.edit"…
    pub fn summary(&self) -> String {
        match (self.action, &self.attempted) {
            (ActivityAction::Refused, Some(what)) => format!("refused {what}"),
            (action, _) => action.label().to_owned(),
        }
    }
}

/// `text`'s hash, shortened to [`SHORT_HASH`] digits.
pub fn short_hash(text: &str) -> String {
    let mut h = text_hash(text);
    h.truncate(SHORT_HASH);
    h
}

/// Lines added and removed between two texts: the common first and last lines are left out
/// and the rest counted. Exact for one changed region, an upper bound for scattered edits.
/// (The same count as the agent panel's change list, which lives in a crate the kernel
/// can't use.)
pub fn line_stats(before: &str, after: &str) -> (usize, usize) {
    let old: Vec<&str> = before.lines().collect();
    let new: Vec<&str> = after.lines().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let max_suffix = old.len().min(new.len()) - prefix;
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    (new.len() - prefix - suffix, old.len() - prefix - suffix)
}

/// A refused access level, in the log's words.
pub fn access_reason(refusal: AccessRefusal) -> &'static str {
    match refusal {
        AccessRefusal::Off => "access is off",
        AccessRefusal::ReadOnly => "read only",
    }
}

/// The reason for the current access level refusing a write, if it does.
pub fn reason_for_access(access: ApiAccess) -> Option<&'static str> {
    crate::agent_access::check_agent_access(access, crate::agent_access::AgentOp::Write)
        .err()
        .map(access_reason)
}

fn folders_reason(folders: &[String]) -> &'static str {
    if folders.is_empty() {
        "no folders allowed"
    } else {
        "outside allowed folders"
    }
}

/// Why the panel agent's file request was refused, when it is a refusal worth recording
/// (the access settings, or a path outside the vault); `None` for other failures (a
/// missing file, a conflict).
pub fn fs_refusal_reason(err: &AgentFsError) -> Option<&'static str> {
    match err {
        AgentFsError::Refused(r) => Some(access_reason(*r)),
        AgentFsError::NotAllowed { folders, .. } => Some(folders_reason(folders)),
        AgentFsError::OutsideVault(_) => Some("outside the vault"),
        AgentFsError::Hidden(_) => Some("hidden path"),
        _ => None,
    }
}

/// Why an editor API write was refused by the access settings, and the note it names if
/// the error does; `None` for other failures.
pub fn api_refusal(err: &ApiError) -> Option<(&'static str, Option<PathBuf>)> {
    match err {
        ApiError::Refused(r) => Some((access_reason(*r), None)),
        ApiError::NotAllowed { path, folders } => {
            Some((folders_reason(folders), Some(path.clone())))
        }
        ApiError::LinksOutside { .. } => Some(("links outside allowed folders", None)),
        _ => None,
    }
}

/// Entries read from log text, oldest first. Lines that aren't records (a line cut short
/// when the app stopped mid-write, a damaged file) are skipped and counted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivityPage {
    pub entries: Vec<ActivityEntry>,
    pub skipped: usize,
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

/// The window's filters: by source, refusals only, and text in the note's path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivityFilter {
    pub source: SourceFilter,
    pub refusals_only: bool,
    pub text: String,
}

impl ActivityFilter {
    pub fn matches(&self, e: &ActivityEntry) -> bool {
        let source = match self.source {
            SourceFilter::All => true,
            SourceFilter::Panel => matches!(e.source, ActivitySource::Panel { .. }),
            SourceFilter::Terminal => matches!(e.source, ActivitySource::Api { .. }),
        };
        let text = self.text.trim().to_lowercase();
        let in_path = |p: &str| p.to_lowercase().contains(&text);
        source
            && (!self.refusals_only || e.is_refusal())
            && (text.is_empty()
                || in_path(&e.note)
                || e.from.as_deref().is_some_and(in_path)
                || e.to.as_deref().is_some_and(in_path))
    }

    pub fn is_active(&self) -> bool {
        self.source != SourceFilter::All || self.refusals_only || !self.text.trim().is_empty()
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
    /// Without a file: the session's entries.
    memory: Vec<ActivityEntry>,
    /// A write failed and was reported; reset by the next write that works.
    failure_reported: bool,
    /// Refusals recorded since the user last looked at the log.
    pub unseen_refusals: usize,
    /// Bumped when the log is cleared or another vault's log is shown: what was loaded from
    /// it is out of date.
    pub generation: u64,
}

impl ActivityLog {
    /// Keep logs in `dir` (the app's data dir), or in memory with `None`.
    pub fn set_dir(&mut self, dir: Option<PathBuf>) {
        let _ = self.flush();
        self.dir = dir;
        let vault = self.vault.take();
        self.set_vault(vault.as_deref());
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Switch to the log of the vault at `root` (`None`: no vault). What the previous vault
    /// recorded is written to its own file first.
    pub fn set_vault(&mut self, root: Option<&Path>) {
        let _ = self.flush();
        let file = match (&self.dir, root) {
            (Some(dir), Some(root)) => Some(ActivityFile::for_vault(dir, root)),
            _ => None,
        };
        if file != self.file || root != self.vault.as_deref() {
            self.vault = root.map(Path::to_path_buf);
            self.file = file;
            self.pending.clear();
            self.memory.clear();
            self.unseen_refusals = 0;
            self.generation += 1;
        }
    }

    /// The open vault's files, if the log is kept on disk.
    pub fn file(&self) -> Option<&ActivityFile> {
        self.file.as_ref()
    }

    /// Add an entry; it is written at the next [`Self::flush`].
    pub fn record(&mut self, entry: ActivityEntry) {
        if entry.is_refusal() {
            self.unseen_refusals += 1;
        }
        self.pending.push(entry);
        let extra = self.pending.len().saturating_sub(MAX_IN_MEMORY);
        self.pending.drain(..extra);
    }

    /// Write what was recorded. On failure the entries are kept for the next flush (up to
    /// [`MAX_IN_MEMORY`]) and the error is returned the first time only, so the UI says it
    /// once; later failures are quiet until a write works again.
    pub fn flush(&mut self) -> Result<(), ActivityWriteError> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let Some(file) = &self.file else {
            self.memory.append(&mut self.pending);
            let extra = self.memory.len().saturating_sub(MAX_IN_MEMORY);
            self.memory.drain(..extra);
            return Ok(());
        };
        let lines: Vec<String> = self.pending.iter().map(ActivityEntry::to_line).collect();
        match file.append(&lines) {
            Ok(()) => {
                self.pending.clear();
                self.failure_reported = false;
                Ok(())
            }
            Err(e) if !self.failure_reported => {
                self.failure_reported = true;
                Err(ActivityWriteError(e.to_string()))
            }
            Err(_) => Ok(()),
        }
    }

    /// The current file's entries (or the session's), then any not written yet: oldest
    /// first.
    pub fn load_current(&self) -> ActivityPage {
        let mut page = match &self.file {
            Some(file) => parse_log(&file.read_current().unwrap_or_default()),
            None => ActivityPage {
                entries: self.memory.clone(),
                skipped: 0,
            },
        };
        page.entries.extend(self.pending.iter().cloned());
        page
    }

    /// The older (rotated) file's entries, oldest first.
    pub fn load_older(&self) -> ActivityPage {
        self.file
            .as_ref()
            .map(|f| parse_log(&f.read_older().unwrap_or_default()))
            .unwrap_or_default()
    }

    pub fn has_older(&self) -> bool {
        self.file.as_ref().is_some_and(ActivityFile::has_older)
    }

    /// Forget every entry of the open vault's log, on disk too.
    pub fn clear(&mut self) -> Result<(), ActivityWriteError> {
        self.pending.clear();
        self.memory.clear();
        self.unseen_refusals = 0;
        self.generation += 1;
        match &self.file {
            Some(file) => file.clear().map_err(|e| ActivityWriteError(e.to_string())),
            None => Ok(()),
        }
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

    fn at(h: u32, m: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 26, h, m, 0).unwrap()
    }

    fn api(client: Option<&str>) -> ActivitySource {
        ActivitySource::Api {
            client: client.map(str::to_owned),
        }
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

        let refused =
            ActivityEntry::refused(at(9, 32), api(None), "Top.md", "note.edit", "read only");
        let line = refused.to_line();
        assert!(
            !line.contains("client"),
            "an unknown client is left out: {line}"
        );
        assert_eq!(ActivityEntry::from_line(&line), Some(refused.clone()));
        assert_eq!(refused.summary(), "refused note.edit");

        // A record from a newer version still reads, as something unknown.
        let newer = r#"{"time":"2026-12-26T10:00:00Z","source":{"kind":"robot"},"action":"teleported","note":"X.md","extra":1}"#;
        let e = ActivityEntry::from_line(newer).unwrap();
        assert_eq!(
            (e.source, e.action),
            (ActivitySource::Unknown, ActivityAction::Other)
        );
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
        log.set_vault(Some(Path::new("/vault/one")));
        log.set_dir(Some(tmp.path().join("logs")));
        let e = ActivityEntry::refused(
            at(2, 0),
            api(Some("doc")),
            "A.md",
            "note.write",
            "read only",
        );
        log.record(e.clone());
        assert_eq!(log.unseen_refusals, 1);
        // Shown before it is written.
        assert_eq!(log.load_current().entries, vec![e.clone()]);
        log.flush().unwrap();
        assert_eq!(log.load_current().entries, vec![e.clone()]);
        let path = log.file().unwrap().current_path().to_path_buf();
        assert!(std::fs::read_to_string(&path).unwrap().ends_with('\n'));

        // Another vault: its own (empty) log.
        log.set_vault(Some(Path::new("/vault/two")));
        assert!(log.load_current().entries.is_empty());
        assert_eq!(log.unseen_refusals, 0);
        log.set_vault(Some(Path::new("/vault/one")));
        assert_eq!(log.load_current().entries, vec![e.clone()]);

        // The folder goes away and a file takes its place: the write fails, reported once.
        std::fs::remove_dir_all(tmp.path().join("logs")).unwrap();
        std::fs::write(tmp.path().join("logs"), "in the way").unwrap();
        log.record(e.clone());
        assert!(log.flush().is_err());
        log.record(e.clone());
        assert!(log.flush().is_ok(), "the second failure is quiet");
        // Still shown, and written once the folder can be made again.
        assert_eq!(log.load_current().entries.len(), 2);
        std::fs::remove_file(tmp.path().join("logs")).unwrap();
        log.flush().unwrap();
        assert_eq!(log.load_current().entries.len(), 2);

        log.clear().unwrap();
        assert!(log.load_current().entries.is_empty());
        assert!(!path.exists());
    }

    #[test]
    fn without_a_folder_the_session_keeps_it() {
        let mut log = ActivityLog::default();
        log.set_vault(Some(Path::new("/vault")));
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
        log.set_vault(Some(Path::new("/another")));
        assert!(log.load_current().entries.is_empty());
    }

    #[test]
    fn filters_and_day_labels() {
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
            "read only",
        );
        let renamed = ActivityEntry::renamed(
            at(4, 2),
            api(None),
            Path::new("Old.md"),
            Path::new("Archive/New.md"),
        );
        let all = [&panel, &refused, &renamed];
        let shown = |f: &ActivityFilter| all.iter().filter(|e| f.matches(e)).count();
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

        let today = NaiveDate::from_ymd_opt(2026, 12, 26).unwrap();
        assert_eq!(day_label(today, today), "Today");
        assert_eq!(day_label(today.pred_opt().unwrap(), today), "Yesterday");
        assert_eq!(
            day_label(NaiveDate::from_ymd_opt(2026, 12, 21).unwrap(), today),
            "Mon 21 Dec 2026"
        );
        let (day, time) =
            local_day_and_time(&at(23, 30), &chrono::FixedOffset::east_opt(3600).unwrap());
        assert_eq!(
            (day, time.as_str()),
            (NaiveDate::from_ymd_opt(2026, 12, 27).unwrap(), "00:30")
        );
    }
}
