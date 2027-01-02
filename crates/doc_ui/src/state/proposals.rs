//! "Ask before each change": when the vault asks (a per-vault setting next to the access
//! level, off by default), every change an agent asks for through the editor — the Agent
//! panel's agent's `fs/write_text_file`, or an editor API write (`note.create`, `.append`,
//! `.edit`, `.write`, `.rename`, `capture`) — becomes a [`Proposal`]: shown to the user as a
//! diff (a rename as from → to, with the notes whose links would change) with Apply and
//! Reject, and not made until they apply it.
//!
//! The request waits meanwhile. The panel agent's write isn't answered until the user does
//! (Reject answers "The user rejected this change"). An API call is held
//! ([`doc_api::Call::hold`]): its connection waits for it (other clients' calls go on being
//! answered, and the connection's own next call waits behind it, in order). A held call
//! expires after [`ASK_TIMEOUT`], answered [`codes::NOT_APPROVED`]; a caller that disconnects
//! (or gives up) meanwhile withdraws it. So that waiting changes can't crowd the editor out,
//! each source may keep only a few waiting ([`MAX_WAITING_PANEL`], [`MAX_WAITING_PER_CLIENT`],
//! [`MAX_WAITING_API`]), and a change too large to show ([`MAX_PROPOSED_BYTES`]) isn't
//! proposed: both are answered [`codes::NOT_APPROVED`] at once, nothing changed.
//!
//! What the user saw is what is applied: each proposal is worked out again against the note
//! as it is now (and against the access settings now) when either changes, and once more on
//! Apply. A write whose note changed since is carried over to the new text where it still
//! fits; where it doesn't, the proposal says so and offers only Reject. A proposal worked out
//! anew says so, and its Apply waits a moment ([`SETTLE`]); an Apply pressed on what was shown
//! before ([`Proposal::revision`]), or that finds the change different from what was shown,
//! isn't applied: the card shows the new change, to be applied again. Access lowered (off,
//! read only, or folders that leave the note out) refuses the waiting changes it no longer
//! allows, as it would refuse them new.
//!
//! Each proposal's outcome — applied (logged once the change is made), rejected, expired,
//! withdrawn, refused — goes to the activity log, and its caller is answered: a vault closed
//! or the app quitting withdraws them first, logged in that vault.
//!
//! Changes to files that give instructions to agents (`CLAUDE.md`, `AGENTS.md`, `AGENT.md`,
//! `GEMINI.md`, `CLAUDE.local.md` in any folder, a `SKILL.md` under a `skills` folder; see
//! [`doc_kernel::is_agent_instruction_file`]) always become proposals, even when the vault
//! doesn't ask before each change: every later agent session obeys what they say, so an agent
//! that read something hostile (a page clipped from the web) could otherwise plant orders
//! there unseen. A rename counts when either name is one, or when it would rewrite links
//! inside one. Both the path as asked and where it really points are checked, so a symlink
//! doesn't take a write past it ([`doc_kernel::WorkspaceKernel::writes_agent_instructions`]).
//!
//! Honest limit: like the access settings, this covers what agents do through the editor;
//! an agent's own file tools and shell commands are not asked about.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::NaiveDateTime;
use doc_agent::acp;
use doc_api::{MethodKind, RpcError, codes, method};
use doc_kernel::{
    ActivityAction, ActivityEntry, ActivitySource, AgentFsError, AgentOp, PlannedChange,
    RefusalReason, TextStamp,
};
use doc_markdown::diff::{self as md_diff, CONTEXT, DisplayItem, LineDiff};
use doc_storage::config::ApiAccess;
use doc_storage::normalize_slash_path;
use serde_json::{Value, json};

use super::agent::CARD_DIFF_ROWS;
use super::api::{api_error, refusal, refusal_reason};
use super::review::{
    MAX_DRAWN_ROWS, MAX_LINE_CHARS, MAX_RENAME_LINKS_SHOWN, diff_line_key, rename_hidden_count,
};
use super::web_exposure::ExposureKey;
use super::{AppState, WakeKind};
use crate::windows::WindowContent;

/// How long a change waits for the user before it expires.
pub const ASK_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// How often a waiting change is checked against the note as it is now (it is worked out
/// again only when the note or the settings changed).
const REFRESH_EVERY: Duration = Duration::from_millis(500);
/// After a waiting change is worked out anew, how long its Apply waits, so a click meant for
/// what was shown before doesn't apply the new change unread.
pub const SETTLE: Duration = Duration::from_secs(1);
/// After a change is answered, how long a press on another one is taken for the same click
/// (a double click on Apply) and ignored.
pub const PRESS_GUARD: Duration = Duration::from_millis(500);
/// Most of the Agent panel's agent's changes waiting at once.
pub const MAX_WAITING_PANEL: usize = 20;
/// Most changes waiting at once from one editor API client: by the name it gave, or for a
/// token the app made, by the token.
pub const MAX_WAITING_PER_CLIENT: usize = 4;
/// Most changes of the terminals' tools (the launch token's) waiting at once in all (each
/// holds one of the API's connections).
pub const MAX_WAITING_API: usize = 16;
/// The largest text a proposed write may leave a note with: a larger one can't be shown
/// for review, and isn't proposed.
pub const MAX_PROPOSED_BYTES: usize = 2 * 1024 * 1024;

/// What a rejected change is answered.
pub const REJECTED: &str = "The user rejected this change";
/// What an expired change is answered.
pub const NOT_APPROVED_IN_TIME: &str =
    "The user didn't approve this change in time; nothing was changed";
/// What a change is answered when too many are waiting already.
pub const TOO_MANY_WAITING: &str = "Too many changes are already waiting for the user to \
     approve; nothing was changed. Ask the user to answer those first";
/// What a change too large to show is answered.
pub const TOO_LARGE_TO_REVIEW: &str =
    "This change is too large to show the user for approval; nothing was changed";

/// Who asked for the change, and how to answer them.
pub enum ProposalOrigin {
    /// An editor API call, held.
    Api {
        call: Option<doc_api::Call>,
        method: String,
        params: Value,
        client: Option<String>,
        /// The id of the token the app made that asked with ([`doc_api::Call::scope_id`]).
        scope: Option<u64>,
    },
    /// The Agent panel's agent's `fs/write_text_file`, not answered yet.
    Panel {
        request_id: acp::RequestId,
        /// The path the agent gave.
        path: PathBuf,
        /// The text it wants the file to hold.
        content: String,
        /// The file's text when it asked (`None`: it didn't exist).
        base: Option<String>,
    },
}

/// The session an API call belongs to: the panel's agent's when made with a token the app
/// made for it, else the terminal tools'.
pub(crate) fn exposure_key(call: &doc_api::Call) -> ExposureKey {
    if call.scope.is_some() {
        ExposureKey::Panel
    } else {
        ExposureKey::Terminal
    }
}

/// What a proposal's card says when it waits only because its agent read web content.
pub const BECAUSE_WEB: &str = "Asked because the agent read web content";

/// What a proposal's card says when it changes a file that gives instructions to agents or
/// configures them (the note itself, or one whose links a rename rewrites).
pub const BECAUSE_INSTRUCTIONS: &str = "This changes a file that gives instructions to agents or \
     configures them, so it always waits for you.";

/// The label for a file that gives instructions to agents, wherever one is marked.
pub const AGENT_INSTRUCTIONS: &str = "Agent instructions";

/// Who asked for a change, as the limits on waiting changes count them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Asker<'a> {
    /// The Agent panel's agent, through ACP.
    Panel,
    /// An editor API caller with a token the app made for it (the panel's agent's editor
    /// tools): known by the token, never by the name it gives itself.
    Token(u64),
    /// An editor API caller with the launch token (a terminal's tool), by the name it gave.
    Client(Option<&'a str>),
}

/// A change waiting for the user.
pub struct Proposal {
    pub id: u64,
    pub source: ActivitySource,
    pub origin: ProposalOrigin,
    /// What the request was (`note.append`, `write`), for the card.
    pub request: String,
    /// The change as the user sees it now.
    pub shown: PlannedChange,
    /// Goes up each time `shown` changes: an Apply names the revision it was pressed on.
    pub revision: u64,
    /// When `shown` was last worked out anew after it was first shown (the note changed
    /// since): the card says so, and Apply waits [`SETTLE`] after it.
    pub changed_at: Option<Instant>,
    /// A write's diff, computed when `shown` changes.
    pub diff: Arc<LineDiff>,
    pub items: Arc<Vec<DisplayItem>>,
    /// Why it no longer applies (only Reject is offered), if it doesn't.
    pub stale: Option<String>,
    /// It waits only because its agent read web content in this session (the vault doesn't
    /// ask before each change): the card says so.
    pub because_web: bool,
    /// It changes a file that gives instructions to agents (`CLAUDE.md`, `AGENTS.md`, a
    /// skill's `SKILL.md`, …; see [`doc_kernel::is_agent_instruction_file`]), which always
    /// waits for the user, whether or not the vault asks before each change: the card says so.
    pub because_instructions: bool,
    /// When it was asked for (dates in templates and captures are of this time).
    pub asked_at: NaiveDateTime,
    pub deadline: Instant,
    checked_at: Instant,
    /// What it was last worked out from (the note's text, the index, the settings).
    stamp: Option<ProposalStamp>,
}

/// What a proposal depends on: when none of it changed, working it out again would give the
/// same change.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ProposalStamp {
    notes: Vec<TextStamp>,
    index: (u64, u64),
    access: (ApiAccess, bool, Vec<String>, bool),
}

impl Proposal {
    /// `true` for a proposal from the Agent panel's agent.
    pub fn is_panel(&self) -> bool {
        matches!(self.origin, ProposalOrigin::Panel { .. })
    }

    /// Who asked, as the limits on waiting changes count them.
    fn asker(&self) -> Asker<'_> {
        match &self.origin {
            ProposalOrigin::Api {
                scope: Some(id), ..
            } => Asker::Token(*id),
            ProposalOrigin::Api { client, .. } => Asker::Client(client.as_deref()),
            ProposalOrigin::Panel { .. } => Asker::Panel,
        }
    }

    /// Whether it was worked out anew so recently that its Apply waits.
    pub fn settling(&self, now: Instant) -> bool {
        self.changed_at
            .is_some_and(|at| now.saturating_duration_since(at) < SETTLE)
    }

    fn set_shown(&mut self, shown: PlannedChange, now: Instant) {
        let (diff, items) = plan_diff(&shown);
        self.shown = shown;
        self.diff = diff;
        self.items = items;
        self.revision += 1;
        self.changed_at = Some(now);
    }
}

/// A write's diff and its rows (empty for a rename).
fn plan_diff(plan: &PlannedChange) -> (Arc<LineDiff>, Arc<Vec<DisplayItem>>) {
    match plan {
        PlannedChange::Write { before, after, .. } => {
            let d = md_diff::diff(before.as_deref().unwrap_or(""), after);
            let items = md_diff::display(&d, CONTEXT);
            (Arc::new(d), Arc::new(items))
        }
        PlannedChange::Rename { .. } => (Arc::default(), Arc::default()),
    }
}

/// The changes waiting for the user.
pub struct Proposals {
    pub items: Vec<Proposal>,
    next_id: u64,
    /// How long a change waits before it expires ([`ASK_TIMEOUT`]; tests shorten it).
    pub timeout: Duration,
    /// The proposal shown in the review window, if one is.
    pub selected: Option<u64>,
    /// The last change answered: what was done, and when (presses on others are ignored for
    /// [`PRESS_GUARD`] after, and the review window says what was done).
    pub last_answered: Option<(String, Instant)>,
}

impl Default for Proposals {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            next_id: 0,
            timeout: ASK_TIMEOUT,
            selected: None,
            last_answered: None,
        }
    }
}

impl Proposals {
    pub fn get(&self, id: u64) -> Option<&Proposal> {
        self.items.iter().find(|p| p.id == id)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The proposals from the Agent panel's agent.
    pub fn panel(&self) -> impl Iterator<Item = &Proposal> {
        self.items.iter().filter(|p| p.is_panel())
    }

    /// Whether a press now could be the second click of one that answered a change.
    pub fn just_answered(&self, now: Instant) -> bool {
        self.last_answered
            .as_ref()
            .is_some_and(|(_, at)| now.saturating_duration_since(*at) < PRESS_GUARD)
    }
}

/// How the status bar counts the changes waiting: "1 change waiting for you".
pub fn waiting_label(n: usize) -> String {
    match n {
        1 => "1 change waiting for you".to_owned(),
        n => format!("{n} changes waiting for you"),
    }
}

/// Who asked for a change, as its card says: the Agent panel's agent by the name the user
/// set it up with, an editor API client always marked as one (its name is its own word).
pub fn asker_label(source: &ActivitySource) -> String {
    match source {
        ActivitySource::Api { client } => match client.as_deref() {
            Some(c) if !c.is_empty() => format!("via editor API: {c}"),
            _ => "via editor API (unnamed tool)".to_owned(),
        },
        other => crate::state::activity::source_label(other),
    }
}

/// What a rejected API call is answered.
fn rejected_error() -> RpcError {
    RpcError::new(codes::FORBIDDEN, REJECTED).with_data(json!({ "refusal": "rejected" }))
}

fn not_approved_error(message: &str) -> RpcError {
    RpcError::new(codes::NOT_APPROVED, message)
}

/// Why a waiting change was withdrawn: nothing was changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Withdrawal {
    /// Its caller stopped waiting (it hung up, or gave up): nobody to answer.
    CallerGone,
    /// The Agent panel's agent stopped, or its turn ended.
    AgentStopped,
    /// The vault was closed (or another opened).
    VaultClosed,
    /// The app is quitting.
    Quit,
}

impl Withdrawal {
    /// What the caller is told.
    fn answer(self) -> &'static str {
        match self {
            Withdrawal::CallerGone | Withdrawal::AgentStopped => {
                "The change was withdrawn before the user answered; nothing was changed"
            }
            Withdrawal::VaultClosed => {
                "The vault was closed before the user answered; nothing was changed"
            }
            Withdrawal::Quit => "The editor quit before the user answered; nothing was changed",
        }
    }

    /// What the status bar says.
    fn status(self, note: &Path) -> String {
        let note = note.display();
        match self {
            Withdrawal::CallerGone => {
                format!("A change to {note} was withdrawn: its caller stopped waiting")
            }
            Withdrawal::AgentStopped => {
                format!("A change to {note} was withdrawn: the agent stopped")
            }
            Withdrawal::VaultClosed | Withdrawal::Quit => {
                format!("A change to {note} was withdrawn: its vault closed")
            }
        }
    }
}

/// Why a change can't be worked out now.
#[derive(Debug, Clone)]
struct PlanError {
    /// In plain words.
    message: String,
    /// When it is the user's settings that refuse it: the answer a request refused like it
    /// gets, and the reason logged.
    refusal: Option<Refusal>,
}

#[derive(Debug, Clone)]
enum Refusal {
    Api(RpcError, RefusalReason),
    Panel(AgentFsError),
}

impl PlanError {
    fn stale(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            refusal: None,
        }
    }

    fn from_rpc(e: RpcError) -> Self {
        let refusal = refusal_reason(&e)
            .filter(|r| is_settings_refusal(*r))
            .map(|r| Refusal::Api(e.clone(), r));
        Self {
            message: e.message,
            refusal,
        }
    }

    fn from_fs(e: AgentFsError) -> Self {
        let settings = doc_kernel::activity::fs_refusal_reason(&e).is_some_and(is_settings_refusal);
        Self {
            message: e.to_string(),
            refusal: settings.then_some(Refusal::Panel(e)),
        }
    }
}

/// A refusal the user's access settings make (not one about the path itself).
fn is_settings_refusal(reason: RefusalReason) -> bool {
    matches!(
        reason,
        RefusalReason::AccessOff
            | RefusalReason::ReadOnly
            | RefusalReason::NoFoldersAllowed
            | RefusalReason::OutsideAllowedFolders
            | RefusalReason::LinksOutsideAllowedFolders
    )
}

/// How a proposal ended.
#[derive(Debug, Clone)]
enum Outcome {
    Applied,
    Rejected,
    Expired,
    Withdrawn(Withdrawal),
    /// The access settings no longer allow it.
    Refused(Refusal),
}

impl AppState {
    /// Whether the open vault asks before each agent change.
    pub fn asks_before_changes(&self) -> bool {
        self.kernel.asks_before_changes()
    }

    /// Turn "Ask before each change" on or off for the open vault (saved with the access
    /// settings). Turning it off leaves the changes already waiting as they are.
    pub fn set_asks_before_changes(&mut self, ask: bool) {
        let Some(root) = self.kernel.vault_root().map(Path::to_path_buf) else {
            return;
        };
        self.kernel.config.set_asks_before_changes_for(&root, ask);
        if self.persist_agent_access(&root) {
            self.set_status(if ask {
                "Agents' changes now wait for you to apply them"
            } else {
                "Agents' changes are made without asking (you can still review them)"
            });
        }
    }

    /// The time an API create or capture is dated: the proposal's, when applying one.
    pub(crate) fn api_now(&self) -> NaiveDateTime {
        self.api_time
            .unwrap_or_else(|| chrono::Local::now().naive_local())
    }

    /// Whether an API call should wait for the user: it is a write the access settings would
    /// let through, and the vault asks (before each change, or once the caller's session read
    /// web content) or the write would change a file that gives instructions to agents.
    pub(crate) fn api_call_needs_approval(&self, call: &doc_api::Call) -> bool {
        if !method(&call.method).is_some_and(|m| m.kind == MethodKind::Write)
            || self.kernel.check_agent_op(AgentOp::Write).is_err()
        {
            return false;
        }
        self.session_asks(exposure_key(call)) || self.api_call_touches_agent_instructions(call)
    }

    /// Whether an API write would change a file that gives instructions to agents (worked out
    /// without making it; a write that would fail or change nothing doesn't).
    fn api_call_touches_agent_instructions(&self, call: &doc_api::Call) -> bool {
        let when = chrono::Local::now().naive_local();
        self.api_plan(&call.method, &call.params, when)
            .is_ok_and(|plan| {
                !plan.is_no_op()
                    && self.api_change_touches_agent_instructions(
                        &call.method,
                        &call.params,
                        &plan,
                        when,
                    )
            })
    }

    /// Whether API write `name` (with `params`), planned as `plan`, changes a file that gives
    /// instructions to agents: a path the plan reaches (by name or through a symlink), or the
    /// path as the caller named it, before symlinks were followed (`skills/x/SKILL.md` through
    /// a symlinked `skills` folder).
    fn api_change_touches_agent_instructions(
        &self,
        name: &str,
        params: &Value,
        plan: &PlannedChange,
        when: NaiveDateTime,
    ) -> bool {
        let top = self.kernel.top_links();
        self.kernel.plan_touches_agent_instructions(plan)
            || self
                .api_requested_paths(name, params, when)
                .iter()
                .any(|p| self.kernel.writes_agent_instructions_with(p, &top))
    }

    /// The vault paths an API write names, as the caller wrote them (`.md` added): the note
    /// it changes, the note it creates, a rename's new name, the capture note.
    fn api_requested_paths(&self, name: &str, params: &Value, when: NaiveDateTime) -> Vec<PathBuf> {
        let get = |key: &str| params.get(key).and_then(Value::as_str).map(str::trim);
        let md = |p: PathBuf| {
            let p = PathBuf::from(normalize_slash_path(&p));
            if doc_storage::is_markdown_path(&p) {
                p
            } else {
                let mut s = p.into_os_string();
                s.push(".md");
                PathBuf::from(s)
            }
        };
        let mut out = Vec::new();
        if let Some(note) = get("note") {
            let note = note.trim_start_matches("[[").trim_end_matches("]]");
            let note = note.split(['|', '#']).next().unwrap_or("");
            out.push(md(PathBuf::from(note)));
        }
        match name {
            "note.create" => {
                if let Some(n) = get("name") {
                    out.push(md(PathBuf::from(get("folder").unwrap_or("")).join(n)));
                }
            }
            "note.rename" => {
                if let (Some(to), Some(from)) = (get("to"), out.first().cloned()) {
                    let to = Path::new(to);
                    let bare = to.parent().is_none_or(|p| p.as_os_str().is_empty());
                    out.push(md(match from.parent() {
                        Some(folder) if bare => folder.join(to),
                        _ => to.to_path_buf(),
                    }));
                }
            }
            "capture" => out.extend(self.kernel.capture_note_path(when).ok()),
            _ => {}
        }
        out
    }

    /// Whether the change `origin` asks for, planned as `plan`, changes a file that gives
    /// instructions to agents.
    fn origin_touches_agent_instructions(
        &self,
        origin: &ProposalOrigin,
        plan: &PlannedChange,
        when: NaiveDateTime,
    ) -> bool {
        match origin {
            ProposalOrigin::Api { method, params, .. } => {
                self.api_change_touches_agent_instructions(method, params, plan, when)
            }
            ProposalOrigin::Panel { path, .. } => {
                self.kernel.plan_touches_agent_instructions(plan)
                    || self
                        .kernel
                        .agent_rel_paths(path)
                        .is_ok_and(|(asked, _)| self.kernel.writes_agent_instructions(&asked))
            }
        }
    }

    /// Why a new change from `source` (an API `client`, or the panel's agent) can't wait for
    /// the user: too many are waiting from it already, or its text is too large to show.
    fn proposal_limit(&self, asker: Asker<'_>, plan: &PlannedChange) -> Option<&'static str> {
        if let PlannedChange::Write { before, after, .. } = plan
            && (after.len() > MAX_PROPOSED_BYTES
                || before
                    .as_ref()
                    .is_some_and(|b| b.len() > MAX_PROPOSED_BYTES))
        {
            return Some(TOO_LARGE_TO_REVIEW);
        }
        let items = &self.proposals.items;
        let waiting = |asker: Asker<'_>| items.iter().filter(|p| p.asker() == asker).count();
        let crowded = match asker {
            Asker::Panel => waiting(Asker::Panel) >= MAX_WAITING_PANEL,
            // A token the app made has its own few, whatever its caller calls itself, and
            // takes none of the terminals' tools'.
            Asker::Token(_) => waiting(asker) >= MAX_WAITING_PER_CLIENT,
            Asker::Client(_) => {
                let terminals = items
                    .iter()
                    .filter(|p| matches!(p.asker(), Asker::Client(_)))
                    .count();
                terminals >= MAX_WAITING_API || waiting(asker) >= MAX_WAITING_PER_CLIENT
            }
        };
        crowded.then_some(TOO_MANY_WAITING)
    }

    /// Hold an API write for the user. One that would fail, or change nothing, is answered
    /// at once instead (as it would be anyway); so is one over the limits, with
    /// [`codes::NOT_APPROVED`]. Returns the call when it wasn't held and is still to answer.
    /// Public for snapshot scenes; the app calls it from [`Self::poll_api`].
    pub fn propose_api_call(&mut self, call: doc_api::Call) -> Option<doc_api::Call> {
        let asked_at = chrono::Local::now().naive_local();
        let plan = match self.api_plan(&call.method, &call.params, asked_at) {
            Ok(plan) if !plan.is_no_op() => plan,
            _ => return Some(call),
        };
        let asker = match call.scope_id() {
            Some(id) => Asker::Token(id),
            None => Asker::Client(call.client.as_deref()),
        };
        if let Some(why) = self.proposal_limit(asker, &plan) {
            call.reply(Err(not_approved_error(why)));
            return None;
        }
        call.hold();
        let source = crate::state::api::api_source(&call);
        let request = call.method.clone();
        let origin = ProposalOrigin::Api {
            method: call.method.clone(),
            params: call.params.clone(),
            client: call.client.clone(),
            scope: call.scope_id(),
            call: Some(call),
        };
        self.add_proposal(source, origin, request, plan, asked_at);
        None
    }

    /// Hold an editor API write (`params` as JSON) for the user as if a client named `doc`
    /// had asked for it, with nobody waiting for the answer: for snapshot scenes. Returns
    /// whether it is held.
    pub fn propose_api_change_for_scene(&mut self, method: &str, params: &str) -> bool {
        let Ok(params) = serde_json::from_str(params) else {
            return false;
        };
        let (mut call, _answer) = doc_api::Call::for_test(method, params);
        call.client = Some("doc".into());
        let held = self.propose_api_call(call).is_none();
        held && !self.proposals.is_empty()
    }

    /// Hold the panel agent's write for the user, when the vault asks or the write would
    /// change a file that gives instructions to agents. Returns `false` when it shouldn't wait
    /// (nothing asks, or it would be refused or fail, or change nothing): the caller answers
    /// it as usual. One over the limits is answered here, [`codes::NOT_APPROVED`].
    pub(crate) fn propose_panel_write(
        &mut self,
        request_id: &acp::RequestId,
        path: &Path,
        content: &str,
    ) -> bool {
        let Ok(rel) = self.panel_write_target(path) else {
            return false;
        };
        let instructions = || {
            self.kernel.writes_agent_instructions(&rel)
                || self
                    .kernel
                    .agent_rel_paths(path)
                    .is_ok_and(|(asked, _)| self.kernel.writes_agent_instructions(&asked))
        };
        if !self.session_asks(ExposureKey::Panel) && !instructions() {
            return false;
        }
        // Any text file, as the write itself reads it (not only notes); one that can't be
        // read as text isn't proposed: the write is refused as usual.
        let Ok(base) = self.kernel.file_text_now(&rel) else {
            return false;
        };
        if base.as_deref() == Some(content) {
            return false;
        }
        let plan = PlannedChange::Write {
            rel_path: rel,
            before: base.clone(),
            after: content.to_owned(),
        };
        if let Some(why) = self.proposal_limit(Asker::Panel, &plan) {
            let err = acp::Error::new(codes::NOT_APPROVED as i32, why);
            self.respond_agent_write(request_id.clone(), Err(err));
            return true;
        }
        let origin = ProposalOrigin::Panel {
            request_id: request_id.clone(),
            path: path.to_path_buf(),
            content: content.to_owned(),
            base,
        };
        let source = self.panel_agent_source();
        let asked_at = chrono::Local::now().naive_local();
        self.add_proposal(source, origin, "write".into(), plan, asked_at);
        // The card is in the conversation, which the access settings would hide.
        self.agent.settings_open = false;
        true
    }

    fn add_proposal(
        &mut self,
        source: ActivitySource,
        origin: ProposalOrigin,
        request: String,
        plan: PlannedChange,
        asked_at: NaiveDateTime,
    ) {
        // Named as the log will name it: an agent's name is cleaned and cut there, so the
        // card, the review window and the log entries all say the same.
        let source = source.cleaned();
        self.proposals.next_id += 1;
        let id = self.proposals.next_id;
        let now = Instant::now();
        let deadline = now + self.proposals.timeout;
        let (diff, items) = plan_diff(&plan);
        let note = plan.note().to_path_buf();
        let because_web = ExposureKey::of(&source).is_some_and(|k| self.asks_because_web(k));
        let because_instructions = self.origin_touches_agent_instructions(&origin, &plan, asked_at);
        let mut proposal = Proposal {
            id,
            source: source.clone(),
            origin,
            request,
            shown: plan,
            revision: 0,
            changed_at: None,
            diff,
            items,
            stale: None,
            because_web,
            because_instructions,
            asked_at,
            deadline,
            checked_at: now,
            stamp: None,
        };
        proposal.stamp = Some(self.proposal_stamp(&proposal));
        self.proposals.items.push(proposal);
        if self.proposals.selected.is_none() {
            self.proposals.selected = Some(id);
        }
        self.schedule_proposal_wake();
        self.set_status(format!(
            "{} wants to change {}: review it",
            asker_label(&source),
            note.display()
        ));
    }

    /// The vault path a panel agent's write would go to, if the settings let it write there.
    fn panel_write_target(&self, path: &Path) -> Result<PathBuf, AgentFsError> {
        self.kernel
            .check_agent_op(AgentOp::Write)
            .map_err(AgentFsError::Refused)?;
        let rel = self.kernel.agent_rel_path(path)?;
        self.kernel.check_agent_write(&rel)?;
        Ok(rel)
    }

    /// What an API write would do now (the access level checked too).
    fn api_plan(
        &self,
        name: &str,
        params: &Value,
        when: NaiveDateTime,
    ) -> Result<PlannedChange, PlanError> {
        self.kernel
            .check_agent_op(AgentOp::Write)
            .map_err(|e| PlanError::from_rpc(refusal(e)))?;
        let get = |key: &str| params.get(key).and_then(Value::as_str);
        let need =
            |key: &str| get(key).ok_or_else(|| PlanError::stale(format!("\"{key}\" is needed")));
        let k = &self.kernel;
        let plan = match name {
            "note.create" => k.preview_create(
                need("name")?,
                get("folder"),
                get("template"),
                get("content"),
                when,
            ),
            "note.append" => k.preview_append(
                need("note")?,
                need("text")?,
                get("heading"),
                get("base_hash"),
            ),
            "note.edit" => {
                k.preview_edit(need("note")?, need("old")?, need("new")?, get("base_hash"))
            }
            "note.write" => k.preview_write(need("note")?, need("content")?, get("base_hash")),
            "note.rename" => k.preview_rename(need("note")?, need("to")?),
            "capture" => k.preview_capture(need("text")?, when),
            other => return Err(PlanError::stale(format!("{other} can't wait for approval"))),
        };
        plan.map_err(|e| PlanError::from_rpc(api_error(e)))
    }

    /// What a proposal would do now: worked out again against the file as it is, and the
    /// access settings as they are.
    fn proposal_plan(&self, p: &Proposal) -> Result<PlannedChange, PlanError> {
        match &p.origin {
            ProposalOrigin::Api { method, params, .. } => self.api_plan(method, params, p.asked_at),
            ProposalOrigin::Panel {
                path,
                content,
                base,
                ..
            } => {
                let rel = self.panel_write_target(path).map_err(PlanError::from_fs)?;
                let current = self
                    .kernel
                    .file_text_now(&rel)
                    .map_err(PlanError::from_fs)?;
                let after = match (base, &current) {
                    (_, Some(now)) if now == content => content.clone(),
                    (None, Some(_)) => {
                        return Err(PlanError::stale("a file was created there since"));
                    }
                    (Some(_), None) => return Err(PlanError::stale("the file is gone")),
                    (None, None) => content.clone(),
                    (Some(base), Some(now)) => md_diff::rebase(base, content, now)
                        .map_err(|e| PlanError::stale(format!("the file changed since: {e}")))?,
                };
                Ok(PlannedChange::Write {
                    rel_path: rel,
                    before: current,
                    after,
                })
            }
        }
    }

    /// What `p` depends on now.
    fn proposal_stamp(&self, p: &Proposal) -> ProposalStamp {
        let k = &self.kernel;
        let notes = match &p.shown {
            PlannedChange::Write { rel_path, .. } => vec![k.text_stamp(rel_path)],
            PlannedChange::Rename { from, to, .. } => vec![k.text_stamp(from), k.text_stamp(to)],
        };
        ProposalStamp {
            notes,
            index: (k.index.properties_generation(), k.index.links_generation()),
            access: (
                k.api_access(),
                k.agent_writes_limited(),
                k.agent_write_folder_names(),
                k.asks_before_changes(),
            ),
        }
    }

    /// Wake when the first waiting change expires, and each minute meanwhile (their cards
    /// count the minutes down).
    fn schedule_proposal_wake(&mut self) {
        let now = Instant::now();
        let mut next = self.proposals.items.iter().map(|p| p.deadline).min();
        if next.is_some() {
            let minute = now + Duration::from_secs(60);
            next = next.map(|d| d.min(minute));
        }
        // A change worked out anew: its Apply comes back once it settled.
        if let Some(settled) = self
            .proposals
            .items
            .iter()
            .filter_map(|p| p.changed_at.map(|at| at + SETTLE))
            .filter(|at| *at > now)
            .min()
        {
            next = Some(next.map_or(settled, |n| n.min(settled)));
        }
        // With nothing waiting, the earlier wake is replaced by one too far off to matter
        // (each kind keeps only its latest), so a resolved deadline doesn't wake the app.
        let next = next.unwrap_or(now + Duration::from_secs(24 * 60 * 60));
        self.schedule_wake(WakeKind::Proposal, next);
    }

    /// Bring the waiting changes up to date: expire the overdue, drop the withdrawn, refuse
    /// those the settings no longer allow, and work the others out again when what they
    /// depend on changed (looked at every [`REFRESH_EVERY`]). Returns whether anything shown
    /// changed.
    pub fn poll_proposals(&mut self) -> bool {
        self.update_proposals(false)
    }

    /// [`Self::poll_proposals`], each one looked at now (`force`) or when due.
    fn update_proposals(&mut self, force: bool) -> bool {
        if self.proposals.items.is_empty() {
            return false;
        }
        let now = Instant::now();
        let mut changed = false;
        let mut i = 0;
        while i < self.proposals.items.len() {
            let p = &self.proposals.items[i];
            let withdrawn =
                matches!(&p.origin, ProposalOrigin::Api { call: Some(c), .. } if c.is_cancelled());
            if withdrawn {
                let p = self.proposals.items.remove(i);
                self.finish_proposal(p, Outcome::Withdrawn(Withdrawal::CallerGone));
                changed = true;
                continue;
            }
            if now >= p.deadline {
                let p = self.proposals.items.remove(i);
                self.finish_proposal(p, Outcome::Expired);
                changed = true;
                continue;
            }
            if force || now.duration_since(p.checked_at) >= REFRESH_EVERY {
                match self.refresh_proposal(i, force) {
                    Refreshed::Same => {}
                    Refreshed::Changed => changed = true,
                    Refreshed::Refused(why) => {
                        let p = self.proposals.items.remove(i);
                        self.finish_proposal(p, Outcome::Refused(why));
                        changed = true;
                        continue;
                    }
                }
            }
            i += 1;
        }
        self.schedule_proposal_wake();
        changed
    }

    /// Work every waiting change out again now: for snapshot scenes.
    pub fn poll_proposals_now_for_scene(&mut self) {
        self.update_proposals(true);
    }

    /// The access settings changed: the waiting changes they no longer allow are refused now,
    /// the others worked out again.
    pub(crate) fn access_changed_for_proposals(&mut self) {
        self.update_proposals(true);
    }

    /// Work proposal `i` out again, if what it depends on changed (or with `force`).
    fn refresh_proposal(&mut self, i: usize, force: bool) -> Refreshed {
        let stamp = self.proposal_stamp(&self.proposals.items[i]);
        let now = Instant::now();
        let p = &mut self.proposals.items[i];
        p.checked_at = now;
        if !force && p.stamp.as_ref() == Some(&stamp) {
            return Refreshed::Same;
        }
        let plan = self.proposal_plan(&self.proposals.items[i]);
        // Once it touched agent instructions it stays marked (it may wait only for that).
        let instructions = plan.as_ref().is_ok_and(|plan| {
            let p = &self.proposals.items[i];
            self.origin_touches_agent_instructions(&p.origin, plan, p.asked_at)
        });
        let p = &mut self.proposals.items[i];
        p.stamp = Some(stamp);
        p.because_instructions |= instructions;
        match plan {
            Ok(plan) => {
                let changed = plan != p.shown || p.stale.is_some();
                if plan != p.shown {
                    let id = p.id;
                    p.set_shown(plan, now);
                    self.review.rename_links_expanded.remove(&id);
                }
                p.stale = None;
                if changed {
                    Refreshed::Changed
                } else {
                    Refreshed::Same
                }
            }
            Err(PlanError {
                refusal: Some(why), ..
            }) => Refreshed::Refused(why),
            Err(PlanError { message, .. }) => {
                let changed = p.stale.as_deref() != Some(message.as_str());
                p.stale = Some(message);
                if changed {
                    Refreshed::Changed
                } else {
                    Refreshed::Same
                }
            }
        }
    }

    /// Apply as the user pressed it on the card: the press names the `revision` it saw, and
    /// is ignored when it came right after another change was answered (a double click) or
    /// while the change shown has just been worked out anew. See [`Self::apply_proposal`].
    pub fn press_apply(&mut self, id: u64, revision: u64) {
        let now = Instant::now();
        if self.proposals.just_answered(now) {
            return;
        }
        let Some(p) = self.proposals.get(id) else {
            return;
        };
        if p.revision != revision || p.settling(now) {
            self.set_status("The change was worked out again: check it, then apply it");
            return;
        }
        if !self.proposal_seen_whole(id) {
            self.set_status("Show all of the change before applying it");
            return;
        }
        self.apply_proposal(id);
    }

    /// The rows of waiting change `p` the review window draws now: at most
    /// [`MAX_DRAWN_ROWS`] from the page it is on.
    pub(crate) fn proposal_drawn_rows(&self, p: &Proposal) -> std::ops::Range<usize> {
        let total = p.items.len();
        // Clamped as `review_page` clamps it, so a shorter revision still draws a full page.
        let first = self
            .review
            .proposal_first_row
            .min(total.saturating_sub(MAX_DRAWN_ROWS));
        first..(first + MAX_DRAWN_ROWS).min(total)
    }

    /// Remember the rows of the selected waiting change the review window draws now, for
    /// the revision shown. A new revision starts over: rows seen of an earlier one don't
    /// count.
    pub(crate) fn note_proposal_rows_drawn(&mut self) {
        let Some(p) = self
            .proposals
            .selected
            .filter(|_| self.review.show_proposal)
            .and_then(|id| self.proposals.get(id))
        else {
            return;
        };
        let (id, revision, drawn) = (p.id, p.revision, self.proposal_drawn_rows(p));
        let entry = self
            .review
            .proposal_rows_seen
            .entry(id)
            .or_insert((revision, drawn.clone()));
        if entry.0 != revision || drawn.start > entry.1.end || drawn.end < entry.1.start {
            *entry = (revision, drawn);
        } else {
            entry.1 = entry.1.start.min(drawn.start)..entry.1.end.max(drawn.end);
        }
    }

    /// The rows of waiting change `p` the user has seen in the review window: those drawn
    /// now (when `drawn_now`, and only if the window shows `p`) and those drawn earlier for
    /// the same revision.
    pub(crate) fn proposal_rows_seen(
        &self,
        p: &Proposal,
        drawn_now: bool,
    ) -> std::ops::Range<usize> {
        // Only the change the window shows is drawn there: a card's change isn't, whatever
        // page the window is on.
        let shown_in_window = self.review.show_proposal && self.proposals.selected == Some(p.id);
        let now = if drawn_now && shown_in_window {
            self.proposal_drawn_rows(p)
        } else {
            0..0
        };
        let Some((revision, seen)) = self.review.proposal_rows_seen.get(&p.id) else {
            return now;
        };
        if *revision != p.revision {
            now
        } else if now.is_empty() {
            seen.clone()
        } else if now.start > seen.end || now.end < seen.start {
            now
        } else {
            seen.start.min(now.start)..seen.end.max(now.end)
        }
    }

    /// Whether all of waiting change `p` is seen when rows `rows` of it are: every row, and
    /// every long line shown in full (or, for a rename, every linking note listed). Apply is
    /// offered, and taken, only then.
    pub(crate) fn proposal_rows_whole(&self, p: &Proposal, rows: std::ops::Range<usize>) -> bool {
        match &p.shown {
            PlannedChange::Rename { links_in, .. } => {
                self.review.rename_links_expanded.contains(&p.id)
                    || rename_hidden_count(links_in, MAX_RENAME_LINKS_SHOWN) == 0
            }
            PlannedChange::Write { .. } => {
                let diff_id = format!("proposal:{}", p.id);
                rows.start == 0
                    && rows.end >= p.items.len()
                    && p.items.iter().all(|item| match item {
                        DisplayItem::Line(r) => {
                            r.text.chars().count() <= MAX_LINE_CHARS
                                || self
                                    .review
                                    .full_lines
                                    .contains(&diff_line_key(&diff_id, r.old_no, r.new_no))
                        }
                        _ => true,
                    })
            }
        }
    }

    /// Whether the user can have seen all of waiting change `id` where Apply is offered: on
    /// its card (a change of at most [`CARD_DIFF_ROWS`] rows), or in the review window,
    /// across every page drawn of it. [`Self::press_apply`] refuses otherwise, so a press
    /// can't apply rows that were never on screen.
    pub(crate) fn proposal_seen_whole(&self, id: u64) -> bool {
        let Some(p) = self.proposals.get(id) else {
            return false;
        };
        let card = p.items.len() <= CARD_DIFF_ROWS && self.proposal_rows_whole(p, 0..p.items.len());
        let in_window = self.review_window_showing();
        card || self.proposal_rows_whole(p, self.proposal_rows_seen(p, in_window))
    }

    /// Reject as the user pressed it on the card (ignored right after another change was
    /// answered: a double click).
    pub fn press_reject(&mut self, id: u64) {
        if self.proposals.just_answered(Instant::now()) {
            return;
        }
        self.reject_proposal(id);
    }

    /// Apply a waiting change, if it still is what was shown: the settings are checked again,
    /// and a change that no longer fits the note, or that turned out different from what was
    /// shown, isn't applied (the card shows why, or the new change). One its caller gave up
    /// on is withdrawn instead, and one the settings no longer allow is refused.
    pub fn apply_proposal(&mut self, id: u64) {
        let Some(i) = self.proposals.items.iter().position(|p| p.id == id) else {
            return;
        };
        let cancelled = matches!(
            &self.proposals.items[i].origin,
            ProposalOrigin::Api { call: Some(c), .. } if c.is_cancelled()
        );
        if cancelled {
            let p = self.proposals.items.remove(i);
            self.finish_proposal(p, Outcome::Withdrawn(Withdrawal::CallerGone));
            return;
        }
        match self.proposal_plan(&self.proposals.items[i]) {
            Err(PlanError {
                refusal: Some(why), ..
            }) => {
                let p = self.proposals.items.remove(i);
                self.finish_proposal(p, Outcome::Refused(why));
            }
            Err(PlanError { message, .. }) => {
                self.set_status(format!("This change can't be applied now: {message}"));
                self.proposals.items[i].stale = Some(message);
            }
            Ok(plan) if plan != self.proposals.items[i].shown => {
                self.review.rename_links_expanded.remove(&id);
                let p = &mut self.proposals.items[i];
                p.set_shown(plan, Instant::now());
                p.stale = None;
                self.schedule_proposal_wake();
                self.set_status("The note changed since: check the change again, then apply it");
            }
            Ok(_) => {
                if let PlannedChange::Rename { links_in, .. } = &self.proposals.items[i].shown
                    && !self.review.rename_links_expanded.contains(&id)
                    && crate::state::review::rename_hidden_count(
                        links_in,
                        crate::state::review::MAX_RENAME_LINKS_SHOWN,
                    ) > 0
                {
                    self.set_status("Show all linking notes before applying this rename");
                    return;
                }
                let p = self.proposals.items.remove(i);
                self.finish_proposal(p, Outcome::Applied);
            }
        }
    }

    /// Reject a waiting change: nothing is changed, and the agent is told the user rejected
    /// it.
    pub fn reject_proposal(&mut self, id: u64) {
        let Some(i) = self.proposals.items.iter().position(|p| p.id == id) else {
            return;
        };
        let p = self.proposals.items.remove(i);
        self.finish_proposal(p, Outcome::Rejected);
    }

    /// Withdraw the panel agent's waiting changes (it stopped, or its turn ended), telling
    /// it why.
    pub(crate) fn withdraw_panel_proposals(&mut self) {
        let (panel, rest): (Vec<Proposal>, Vec<Proposal>) =
            std::mem::take(&mut self.proposals.items)
                .into_iter()
                .partition(Proposal::is_panel);
        self.proposals.items = rest;
        for p in panel {
            self.finish_proposal(p, Outcome::Withdrawn(Withdrawal::AgentStopped));
        }
    }

    /// Withdraw the waiting changes whose token was taken back (the panel agent's editor
    /// tools, when its session ended): nobody may answer them now.
    pub(crate) fn withdraw_revoked_proposals(&mut self) {
        let (revoked, rest): (Vec<Proposal>, Vec<Proposal>) =
            std::mem::take(&mut self.proposals.items)
                .into_iter()
                .partition(|p| {
                    matches!(&p.origin, ProposalOrigin::Api { call: Some(c), .. }
                        if self.api_call_revoked(c))
                });
        self.proposals.items = rest;
        for p in revoked {
            self.finish_proposal(p, Outcome::Withdrawn(Withdrawal::AgentStopped));
        }
    }

    /// Withdraw every waiting change, answering each caller and logging each in the vault
    /// they were asked in: call before that vault closes (or the app quits).
    pub(crate) fn withdraw_all_proposals(&mut self, why: Withdrawal) {
        for p in std::mem::take(&mut self.proposals.items) {
            self.finish_proposal(p, Outcome::Withdrawn(why));
        }
        self.proposals.selected = None;
        self.proposals.last_answered = None;
    }

    /// The log's entry for a proposal's outcome.
    fn proposal_entry(
        &self,
        p: &Proposal,
        action: ActivityAction,
        source: ActivitySource,
    ) -> ActivityEntry {
        let mut entry = match &p.shown {
            PlannedChange::Write {
                rel_path,
                before,
                after,
            } => {
                let mut e = ActivityEntry::change(
                    self.activity_now(),
                    source,
                    action,
                    rel_path,
                    before.as_deref(),
                    Some(after),
                );
                // The exact counts the card showed.
                (e.added, e.removed) = p.diff.stats();
                e
            }
            PlannedChange::Rename { from, to, .. } => {
                let mut e = ActivityEntry::renamed(self.activity_now(), source, from, to);
                e.action = action;
                e
            }
        };
        entry.attempted = Some(p.request.clone());
        entry.agent_instructions = p.because_instructions;
        entry.cleaned()
    }

    /// Answer a proposal's request as `outcome` says, and log it. An applied change is
    /// logged as approved once it was made (after the agent's own entry for it).
    fn finish_proposal(&mut self, p: Proposal, outcome: Outcome) {
        // Approved after its token was taken back: it isn't made, as if its caller had gone.
        let outcome = match (&outcome, &p.origin) {
            (Outcome::Applied, ProposalOrigin::Api { call: Some(c), .. })
                if self.api_call_revoked(c) =>
            {
                Outcome::Withdrawn(Withdrawal::CallerGone)
            }
            _ => outcome,
        };
        let id = p.id;
        self.review.proposal_rows_seen.remove(&id);
        let note = p.shown.note().to_path_buf();
        let user = ActivitySource::User;
        let logged = match &outcome {
            Outcome::Applied | Outcome::Refused(_) => None,
            Outcome::Rejected => Some(self.proposal_entry(&p, ActivityAction::Rejected, user)),
            Outcome::Expired => {
                Some(self.proposal_entry(&p, ActivityAction::Expired, p.source.clone()))
            }
            Outcome::Withdrawn(_) => {
                Some(self.proposal_entry(&p, ActivityAction::Withdrawn, p.source.clone()))
            }
        };
        if let Some(entry) = logged {
            self.log_activity(entry);
        }
        let approved = self.proposal_entry(&p, ActivityAction::Approved, ActivitySource::User);
        let after = match &p.shown {
            PlannedChange::Write { after, .. } => Some(after.clone()),
            PlannedChange::Rename { .. } => None,
        };
        let asked_at = p.asked_at;
        let because_web = p.because_web;
        let source = p.source.clone();
        let answered = match p.origin {
            ProposalOrigin::Api {
                call,
                method,
                params,
                client: _,
                scope: _,
            } => {
                let result = match &outcome {
                    Outcome::Applied => {
                        self.api_time = Some(asked_at);
                        self.applying_after_web = because_web;
                        let result = self.api_call_from(source.clone(), &method, &params);
                        self.applying_after_web = false;
                        self.api_time = None;
                        Some(result)
                    }
                    Outcome::Rejected => Some(Err(rejected_error())),
                    Outcome::Expired => Some(Err(not_approved_error(NOT_APPROVED_IN_TIME))),
                    // Its caller stopped waiting: nothing to answer.
                    Outcome::Withdrawn(Withdrawal::CallerGone) => None,
                    Outcome::Withdrawn(why) => Some(Err(not_approved_error(why.answer()))),
                    Outcome::Refused(why) => {
                        let err = match why {
                            Refusal::Api(err, reason) => {
                                self.log_api_refusal(
                                    source.clone(),
                                    &method,
                                    &params,
                                    err,
                                    *reason,
                                );
                                err.clone()
                            }
                            Refusal::Panel(e) => RpcError::new(codes::FORBIDDEN, e.to_string()),
                        };
                        Some(Err(err))
                    }
                };
                let ok = result.as_ref().map(Result::is_ok);
                if let Some(Ok(_)) = &result {
                    self.log_activity(approved);
                }
                if let Some(e) = result.as_ref().and_then(|r| r.as_ref().err())
                    && matches!(outcome, Outcome::Applied)
                {
                    self.set_status(format!("Not applied: {}", e.message));
                }
                self.flush_activity();
                if let (Some(call), Some(result)) = (call, result) {
                    call.reply(result);
                }
                ok
            }
            ProposalOrigin::Panel {
                request_id, path, ..
            } => {
                let result = match &outcome {
                    Outcome::Applied => {
                        self.applying_after_web = because_web;
                        let result = self.agent_write_file(&path, after.as_deref().unwrap_or(""));
                        self.applying_after_web = false;
                        if let Err(e) = &result {
                            self.set_status(format!("Not applied: {}", e.message));
                        }
                        result
                    }
                    Outcome::Rejected => Err(acp::Error::new(codes::FORBIDDEN as i32, REJECTED)),
                    Outcome::Expired => Err(acp::Error::new(
                        codes::NOT_APPROVED as i32,
                        NOT_APPROVED_IN_TIME,
                    )),
                    Outcome::Withdrawn(why) => {
                        Err(acp::Error::new(codes::NOT_APPROVED as i32, why.answer()))
                    }
                    Outcome::Refused(why) => {
                        let e = match why {
                            Refusal::Panel(e) => e.clone(),
                            Refusal::Api(err, _) => AgentFsError::Io(err.message.clone()),
                        };
                        Err(self.panel_write_failed(&path, e))
                    }
                };
                let ok = result.is_ok();
                if ok {
                    self.log_activity(approved);
                }
                self.flush_activity();
                self.respond_agent_write(request_id, result);
                Some(ok)
            }
        };
        let done = match (&outcome, answered) {
            (Outcome::Applied, Some(true)) => format!("Applied the change to {}", note.display()),
            (Outcome::Applied, _) => format!("Not applied: the change to {}", note.display()),
            (Outcome::Rejected, _) => format!("Rejected the change to {}", note.display()),
            (Outcome::Expired, _) => {
                format!("A change to {} expired: it waited too long", note.display())
            }
            (Outcome::Withdrawn(why), _) => why.status(&note),
            (Outcome::Refused(_), _) => format!(
                "A change to {} was refused: your access settings no longer allow it",
                note.display()
            ),
        };
        // A failed apply already said why.
        if !matches!((&outcome, answered), (Outcome::Applied, Some(false))) {
            self.set_status(done.clone());
        }
        // The next change isn't put under the pointer (a double click would answer it too):
        // the window says what was done, and how many are left.
        self.review.rename_links_expanded.remove(&id);
        if self.proposals.selected == Some(id) {
            self.proposals.selected = None;
        }
        self.proposals.last_answered = Some((done, Instant::now()));
        self.schedule_proposal_wake();
    }

    /// Open the review window on the changes waiting (the status bar's chip).
    pub fn review_waiting_changes(&mut self) {
        if self
            .proposals
            .selected
            .is_none_or(|id| self.proposals.get(id).is_none())
        {
            self.proposals.selected = self.proposals.items.first().map(|p| p.id);
            self.review.proposal_first_row = 0;
        }
        self.review.show_proposal = self.proposals.selected.is_some();
        self.note_proposal_rows_drawn();
        self.sync_review_window();
        self.open_window(WindowContent::AgentReview);
    }

    /// Show proposal `id` in the review window.
    pub fn select_proposal(&mut self, id: u64) {
        if self.proposals.selected != Some(id) {
            self.review.proposal_first_row = 0;
        }
        self.proposals.selected = Some(id);
        self.review.show_proposal = true;
        self.note_proposal_rows_drawn();
    }

    /// Show the next change waiting (after one was answered).
    pub fn select_next_proposal(&mut self) {
        if let Some(id) = self.proposals.items.first().map(|p| p.id) {
            self.select_proposal(id);
        }
    }

    /// Whether the review window is open.
    pub fn review_window_showing(&self) -> bool {
        self.windows
            .registry
            .entries()
            .iter()
            .any(|e| e.content == WindowContent::AgentReview)
    }
}

/// What working a proposal out again found.
enum Refreshed {
    Same,
    Changed,
    Refused(Refusal),
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_api::Client;
    use doc_kernel::ActivityEntry;
    use doc_storage::config::{ApiAccess, AppConfig, WriteScope};
    use std::sync::atomic::{AtomicBool, Ordering};

    fn asking_vault(files: &[(&str, &str)]) -> (tempfile::TempDir, tempfile::TempDir, AppState) {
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
        s.open_vault_path(dir.path().to_path_buf());
        s.set_api_access(ApiAccess::ReadWrite);
        s.set_asks_before_changes(true);
        assert!(s.asks_before_changes());
        let logs = tempfile::tempdir().unwrap();
        s.kernel.activity.set_dir(Some(logs.path().to_path_buf()));
        (dir, logs, s)
    }

    /// Run `client` on a thread against the state's server, answering on this one as the app
    /// does each frame, and calling `frame` after each.
    fn drive<T: Send + 'static>(
        s: &mut AppState,
        client: impl FnOnce(Client) -> T + Send + 'static,
        mut frame: impl FnMut(&mut AppState),
    ) -> T {
        let (endpoint, token) = s.api_endpoint().unwrap();
        let handle = std::thread::spawn(move || {
            client(Client::connect_as(&endpoint, &token, Some("doc")).unwrap())
        });
        let deadline = Instant::now() + Duration::from_secs(30);
        while !handle.is_finished() {
            s.poll_api();
            frame(s);
            assert!(Instant::now() < deadline, "the client didn't finish");
            std::thread::sleep(Duration::from_millis(2));
        }
        handle.join().unwrap()
    }

    fn logged(s: &AppState) -> Vec<ActivityEntry> {
        let file = s.kernel.activity.file().expect("the log has a file");
        doc_kernel::activity::parse_log(&file.read_current().unwrap()).entries
    }

    fn actions(s: &AppState) -> Vec<ActivityAction> {
        logged(s).iter().map(|e| e.action).collect()
    }

    /// A note's text as the editor has it (its open buffer, else on disk).
    fn text_of(s: &AppState, rel: &str) -> String {
        s.kernel.api_read(Path::new(rel)).unwrap()
    }

    /// The user changes a note: in its open buffer, or on disk.
    fn user_sets(s: &mut AppState, dir: &Path, rel: &str, text: &str) {
        match s.kernel.buffers.position_by_path(Path::new(rel)) {
            Some(idx) => {
                s.kernel.replace_buffer_content(idx, text.to_owned());
                s.sync_buffer_view(idx);
            }
            None => {
                std::fs::write(dir.join(rel), text).unwrap();
                s.poll_note_updates(true);
            }
        }
    }

    fn append(c: &mut Client) -> Result<Value, doc_api::RpcError> {
        c.call("note.append", json!({"note": "Plan", "text": "- ship it"}))
    }

    #[test]
    fn an_api_write_waits_for_apply_and_other_clients_keep_working() {
        let (_dir, _logs, mut s) = asking_vault(&[("Plan.md", "# Plan\n")]);
        let (endpoint, token) = s.api_endpoint().unwrap();
        let read_done = Arc::new(AtomicBool::new(false));
        let done = read_done.clone();
        let mut applied = false;
        let result = drive(
            &mut s,
            move |mut c| {
                // Another client reads while this one's write waits.
                std::thread::spawn(move || {
                    let mut other = Client::connect(&endpoint, &token).unwrap();
                    std::thread::sleep(Duration::from_millis(100));
                    other.call("note.read", json!({"note": "Plan"})).unwrap();
                    done.store(true, Ordering::SeqCst);
                });
                append(&mut c)
            },
            |s| {
                if !applied && s.proposals.len() == 1 && read_done.load(Ordering::SeqCst) {
                    assert_eq!(
                        text_of(&s, "Plan.md"),
                        "# Plan\n",
                        "nothing is written before Apply"
                    );
                    let p = &s.proposals.items[0];
                    assert_eq!(p.request, "note.append");
                    assert_eq!(p.diff.stats(), (1, 0));
                    applied = true;
                    let id = p.id;
                    s.apply_proposal(id);
                }
            },
        );
        result.unwrap();
        assert!(applied);
        assert!(s.proposals.is_empty());
        assert!(text_of(&s, "Plan.md").contains("- ship it"));
        let log = actions(&s);
        assert!(log.contains(&ActivityAction::Approved), "{log:?}");
        assert!(log.contains(&ActivityAction::Appended), "{log:?}");
        let approved = logged(&s)
            .into_iter()
            .find(|e| e.action == ActivityAction::Approved)
            .unwrap();
        assert_eq!(approved.source, ActivitySource::User);
        assert_eq!(approved.note, "Plan.md");
    }

    #[test]
    fn a_rejected_api_write_changes_nothing_and_says_so() {
        let (_dir, _logs, mut s) = asking_vault(&[("Plan.md", "# Plan\n")]);
        let err = drive(
            &mut s,
            |mut c| append(&mut c).unwrap_err(),
            |s| {
                if let Some(id) = s.proposals.items.first().map(|p| p.id) {
                    s.reject_proposal(id);
                }
            },
        );
        assert_eq!(err.code, codes::FORBIDDEN);
        assert_eq!(err.message, REJECTED);
        assert_eq!(text_of(&s, "Plan.md"), "# Plan\n");
        assert_eq!(actions(&s), vec![ActivityAction::Rejected]);
    }

    #[test]
    fn a_change_not_answered_in_time_expires() {
        let (_dir, _logs, mut s) = asking_vault(&[("Plan.md", "# Plan\n")]);
        s.proposals.timeout = Duration::from_millis(200);
        let err = drive(&mut s, |mut c| append(&mut c).unwrap_err(), |_| {});
        assert_eq!(err.code, codes::NOT_APPROVED);
        assert!(s.proposals.is_empty());
        assert_eq!(text_of(&s, "Plan.md"), "# Plan\n");
        let entry = logged(&s).pop().unwrap();
        assert_eq!(entry.action, ActivityAction::Expired);
        assert_eq!(entry.source, ActivitySource::api(Some("doc")));
    }

    #[test]
    fn a_cancelled_call_withdraws_its_change() {
        let (_dir, _logs, mut s) = asking_vault(&[("Plan.md", "# Plan\n")]);
        let err = drive(
            &mut s,
            |mut c| append(&mut c).unwrap_err(),
            |s| {
                if let Some(Proposal {
                    origin: ProposalOrigin::Api { call: Some(c), .. },
                    ..
                }) = s.proposals.items.first()
                {
                    // As the connection does when its client hangs up.
                    c.cancel();
                }
            },
        );
        assert_eq!(err.code, codes::UNAVAILABLE);
        assert!(s.proposals.is_empty());
        assert_eq!(text_of(&s, "Plan.md"), "# Plan\n");
        assert_eq!(actions(&s), vec![ActivityAction::Withdrawn]);
        assert!(
            s.status_message
                .as_ref()
                .is_some_and(|(m, _)| m.contains("withdrawn"))
        );
    }

    #[test]
    fn narrowed_access_refuses_the_changes_waiting() {
        let (_dir, _logs, mut s) = asking_vault(&[("Plan.md", "# Plan\n")]);
        let err = drive(
            &mut s,
            |mut c| append(&mut c).unwrap_err(),
            |s| {
                if !s.proposals.is_empty() {
                    // Agents may now change notes only in folders (none listed).
                    s.set_agent_write_scope(WriteScope::OnlyFolders);
                    assert!(s.proposals.is_empty(), "refused at once");
                }
            },
        );
        assert_eq!(err.code, codes::FORBIDDEN);
        assert_ne!(err.message, REJECTED);
        assert_eq!(text_of(&s, "Plan.md"), "# Plan\n");
        assert_eq!(actions(&s), vec![ActivityAction::Refused]);
    }

    #[test]
    fn read_only_refuses_the_panel_agents_waiting_write_for_good() {
        let (_dir, _logs, mut s) = asking_vault(&[("Plan.md", "a\n")]);
        panel_write(&mut s, 3, "Plan.md", "b\n");
        assert_eq!(s.proposals.len(), 1);
        s.set_api_access(ApiAccess::ReadOnly);
        assert!(s.proposals.is_empty());
        let (_, result) = s.agent.answered_writes.pop().unwrap();
        assert_eq!(
            result.unwrap_err().code,
            acp::ErrorCode::from(codes::FORBIDDEN as i32)
        );
        // Read and write again: nothing comes back to life.
        s.set_api_access(ApiAccess::ReadWrite);
        assert!(s.proposals.is_empty());
        assert_eq!(text_of(&s, "Plan.md"), "a\n");
        assert_eq!(actions(&s), vec![ActivityAction::Refused]);
    }

    #[test]
    fn a_note_changed_since_shows_the_new_change_before_applying() {
        let (dir, _logs, mut s) = asking_vault(&[("Plan.md", "# Plan\n")]);
        assert!(s.open_note(Path::new("Plan.md"), None));
        let mut step = 0;
        drive(
            &mut s,
            |mut c| append(&mut c).unwrap(),
            |s| {
                let Some(id) = s.proposals.items.first().map(|p| p.id) else {
                    return;
                };
                match step {
                    0 => {
                        let idx = s
                            .kernel
                            .buffers
                            .position_by_path(Path::new("Plan.md"))
                            .unwrap();
                        s.kernel
                            .replace_buffer_content(idx, "# Plan\nmine\n".to_owned());
                        s.sync_buffer_view(idx);
                        s.apply_proposal(id);
                        // Not applied: the change now shown is against the new text.
                        let p = s.proposals.get(id).expect("still waiting");
                        let PlannedChange::Write { before, .. } = &p.shown else {
                            panic!("a write")
                        };
                        assert_eq!(before.as_deref(), Some("# Plan\nmine\n"));
                        step = 1;
                    }
                    _ => s.apply_proposal(id),
                }
            },
        );
        let idx = s
            .kernel
            .buffers
            .position_by_path(Path::new("Plan.md"))
            .unwrap();
        let text = s.kernel.buffers.buffers[idx].content.clone();
        assert!(
            text.starts_with("# Plan\nmine\n") && text.contains("- ship it"),
            "{text}"
        );
        drop(dir);
    }

    #[test]
    fn a_rename_is_a_proposal_naming_the_notes_whose_links_change() {
        let (dir, _logs, mut s) =
            asking_vault(&[("Plan.md", "# Plan\n"), ("Roadmap.md", "See [[Plan]]\n")]);
        drive(
            &mut s,
            |mut c| {
                c.call("note.rename", json!({"note": "Plan", "to": "Done"}))
                    .unwrap()
            },
            |s| {
                if let Some(p) = s.proposals.items.first() {
                    let PlannedChange::Rename { from, to, links_in } = &p.shown else {
                        panic!("a rename")
                    };
                    assert_eq!(from, Path::new("Plan.md"));
                    assert_eq!(to, Path::new("Done.md"));
                    assert_eq!(links_in, &vec![PathBuf::from("Roadmap.md")]);
                    assert!(dir.path().join("Plan.md").exists(), "not moved yet");
                    let id = p.id;
                    s.apply_proposal(id);
                }
            },
        );
        assert!(dir.path().join("Done.md").exists());
        assert!(text_of(&s, "Roadmap.md").contains("[[Done]]"));
        let approved = logged(&s)
            .into_iter()
            .find(|e| e.action == ActivityAction::Approved)
            .unwrap();
        assert_eq!(approved.from.as_deref(), Some("Plan.md"));
        assert_eq!(approved.note, "Done.md");
    }

    #[test]
    fn a_new_note_is_proposed_all_added_and_dated_when_asked() {
        let (_dir, _logs, mut s) = asking_vault(&[]);
        drive(
            &mut s,
            |mut c| {
                c.call(
                    "note.create",
                    json!({"name": "Idea", "content": "one\ntwo\n"}),
                )
                .unwrap()
            },
            |s| {
                if let Some(p) = s.proposals.items.first() {
                    assert_eq!(p.diff.stats(), (2, 0));
                    let id = p.id;
                    s.apply_proposal(id);
                }
            },
        );
        assert_eq!(text_of(&s, "Idea.md"), "one\ntwo\n");
    }

    #[test]
    fn reads_and_refused_writes_dont_wait_and_vault_info_says_it_asks() {
        let (_dir, _logs, mut s) = asking_vault(&[("Plan.md", "# Plan\n")]);
        let (info, missing) = drive(
            &mut s,
            |mut c| {
                let info = c.call("vault.info", json!({})).unwrap();
                let missing = c
                    .call("note.append", json!({"note": "Nope", "text": "x"}))
                    .unwrap_err();
                (info, missing)
            },
            |s| assert!(s.proposals.is_empty()),
        );
        assert_eq!(info["ask_before_changes"], json!(true));
        assert_eq!(missing.code, codes::NOT_FOUND);
    }

    fn panel_write(s: &mut AppState, id: i64, rel: &str, content: &str) {
        let path = s.kernel.vault_root().unwrap().join(rel);
        let req = acp::WriteTextFileRequest::new("session", path, content);
        s.answer_agent_request(
            acp::RequestId::Number(id),
            acp::AgentRequest::WriteTextFileRequest(req),
        );
    }

    #[test]
    fn the_panel_agents_write_is_held_until_applied() {
        let (dir, _logs, mut s) = asking_vault(&[("Plan.md", "a\nb\nc\n")]);
        panel_write(&mut s, 7, "Plan.md", "a\nB\nc\n");
        assert_eq!(s.proposals.panel().count(), 1);
        assert!(s.agent.answered_writes.is_empty(), "not answered yet");
        assert_eq!(text_of(&s, "Plan.md"), "a\nb\nc\n");
        // The user types elsewhere meanwhile: the agent's change is carried over.
        user_sets(&mut s, dir.path(), "Plan.md", "a\nb\nc\nmine\n");
        let id = s.proposals.items[0].id;
        s.apply_proposal(id);
        // Shown again against the new text, then applied.
        s.apply_proposal(id);
        assert_eq!(s.agent.answered_writes.len(), 1);
        let (rid, result) = &s.agent.answered_writes[0];
        assert_eq!(rid, &acp::RequestId::Number(7));
        assert!(result.is_ok());
        assert_eq!(text_of(&s, "Plan.md"), "a\nB\nc\nmine\n");
        assert!(s.agent.changes.get(Path::new("Plan.md")).is_some());
    }

    #[test]
    fn a_rejected_or_stale_panel_write_is_answered_with_an_error() {
        let (dir, _logs, mut s) = asking_vault(&[("Plan.md", "a\nb\nc\n")]);
        panel_write(&mut s, 1, "Plan.md", "a\nB\nc\n");
        let id = s.proposals.items[0].id;
        s.reject_proposal(id);
        let (_, result) = s.agent.answered_writes.pop().unwrap();
        let err = result.unwrap_err();
        assert_eq!(err.message, REJECTED);

        // Changed since where the agent changed it: only Reject is offered.
        panel_write(&mut s, 2, "Plan.md", "a\nB\nc\n");
        user_sets(&mut s, dir.path(), "Plan.md", "a\nX\nc\n");
        let id = s.proposals.items[0].id;
        s.apply_proposal(id);
        assert!(s.proposals.get(id).unwrap().stale.is_some());
        assert!(s.agent.answered_writes.is_empty());
        assert_eq!(text_of(&s, "Plan.md"), "a\nX\nc\n");

        // Stopping the agent withdraws what it asked for.
        s.agent_stop();
        assert!(s.proposals.is_empty());
        assert!(s.agent.answered_writes.pop().unwrap().1.is_err());
        assert_eq!(
            actions(&s),
            vec![ActivityAction::Rejected, ActivityAction::Withdrawn]
        );
    }

    #[test]
    fn without_asking_writes_go_through_at_once() {
        let (_dir, _logs, mut s) = asking_vault(&[("Plan.md", "a\n")]);
        s.set_asks_before_changes(false);
        panel_write(&mut s, 1, "Plan.md", "b\n");
        assert!(s.proposals.is_empty());
        assert!(s.agent.answered_writes[0].1.is_ok());
        assert_eq!(text_of(&s, "Plan.md"), "b\n");
        assert_eq!(waiting_label(1), "1 change waiting for you");
        assert_eq!(waiting_label(3), "3 changes waiting for you");
    }

    /// A held API call as the server would hand it over, from client `doc`, with the
    /// receiver its answer goes to.
    fn api_call(
        method: &str,
        params: Value,
    ) -> (
        doc_api::Call,
        std::sync::mpsc::Receiver<Result<Value, RpcError>>,
    ) {
        let (mut call, answer) = doc_api::Call::for_test(method, params);
        call.client = Some("doc".into());
        (call, answer)
    }

    #[test]
    fn the_panel_agents_write_to_a_file_that_isnt_a_note_shows_what_it_replaces() {
        let (dir, _logs, mut s) =
            asking_vault(&[("notes.txt", "one\ntwo\n"), ("data.json", "{}\n")]);
        panel_write(&mut s, 1, "notes.txt", "one\nTWO\n");
        let p = &s.proposals.items[0];
        let PlannedChange::Write { before, .. } = &p.shown else {
            panic!("a write");
        };
        assert_eq!(
            before.as_deref(),
            Some("one\ntwo\n"),
            "not shown as a new file"
        );
        assert_eq!(p.diff.stats(), (1, 1));
        let id = p.id;
        s.apply_proposal(id);
        assert!(s.agent.answered_writes[0].1.is_ok());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("notes.txt")).unwrap(),
            "one\nTWO\n"
        );
        // Changed on disk meanwhile, where the agent changed it: only Reject.
        panel_write(&mut s, 2, "data.json", "{\"a\": 1}\n");
        std::fs::write(dir.path().join("data.json"), "{\"b\": 2}\n").unwrap();
        let id = s.proposals.items[0].id;
        s.apply_proposal(id);
        assert!(s.proposals.get(id).unwrap().stale.is_some());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("data.json")).unwrap(),
            "{\"b\": 2}\n"
        );
    }

    #[test]
    fn apply_after_the_caller_gave_up_withdraws_instead() {
        let (_dir, _logs, mut s) = asking_vault(&[("Plan.md", "# Plan\n")]);
        let (call, answer) = api_call("note.append", json!({"note": "Plan", "text": "x"}));
        assert!(s.propose_api_call(call).is_none());
        let id = s.proposals.items[0].id;
        if let ProposalOrigin::Api { call: Some(c), .. } = &s.proposals.items[0].origin {
            c.cancel();
        }
        // Pressed before the next poll saw it.
        s.apply_proposal(id);
        assert!(s.proposals.is_empty());
        assert_eq!(text_of(&s, "Plan.md"), "# Plan\n");
        assert_eq!(actions(&s), vec![ActivityAction::Withdrawn]);
        assert!(answer.try_recv().is_err(), "nobody to answer");
    }

    /// Changes asked with a token the app made are counted by the token, whatever names its
    /// caller gives itself, and take none of the room the terminals' tools have.
    #[test]
    fn a_made_tokens_waiting_changes_are_counted_by_the_token() {
        let (_dir, _logs, mut s) = asking_vault(&[("Plan.md", "# Plan\n")]);
        let mut answers = Vec::new();
        for n in 0..=MAX_WAITING_PER_CLIENT {
            let (mut call, answer) = doc_api::Call::for_test_scoped(
                "note.append",
                json!({"note": "Plan", "text": format!("{n}")}),
                "Agent panel via MCP",
                7,
            );
            call.client = Some(format!("name {n}"));
            assert!(s.propose_api_call(call).is_none());
            answers.push(answer);
        }
        assert_eq!(s.proposals.len(), MAX_WAITING_PER_CLIENT);
        let err = answers.pop().unwrap().try_recv().unwrap().unwrap_err();
        assert_eq!(err.code, codes::NOT_APPROVED);
        assert_eq!(err.message, TOO_MANY_WAITING);
        assert!(
            answers.iter().all(|a| a.try_recv().is_err()),
            "the others wait"
        );

        // A terminal's tool still has its room, as does another token.
        let (call, terminal) = api_call("note.append", json!({"note": "Plan", "text": "t"}));
        assert!(s.propose_api_call(call).is_none());
        assert!(terminal.try_recv().is_err(), "held");
        let (call, other) = doc_api::Call::for_test_scoped(
            "note.append",
            json!({"note": "Plan", "text": "o"}),
            "Agent panel via MCP",
            8,
        );
        assert!(s.propose_api_call(call).is_none());
        assert!(other.try_recv().is_err(), "held");
        assert_eq!(s.proposals.len(), MAX_WAITING_PER_CLIENT + 2);
    }

    #[test]
    fn waiting_changes_are_capped_per_source_and_by_size() {
        let (_dir, _logs, mut s) = asking_vault(&[("Plan.md", "# Plan\n")]);
        let mut answers = Vec::new();
        for n in 0..=MAX_WAITING_PER_CLIENT {
            let (call, answer) = api_call(
                "note.append",
                json!({"note": "Plan", "text": format!("{n}")}),
            );
            assert!(s.propose_api_call(call).is_none());
            answers.push(answer);
        }
        assert_eq!(s.proposals.len(), MAX_WAITING_PER_CLIENT);
        let err = answers.pop().unwrap().try_recv().unwrap().unwrap_err();
        assert_eq!(err.code, codes::NOT_APPROVED);
        assert_eq!(err.message, TOO_MANY_WAITING);

        for n in 0..=MAX_WAITING_PANEL {
            panel_write(&mut s, n as i64, &format!("p{n}.md"), "x\n");
        }
        assert_eq!(s.proposals.panel().count(), MAX_WAITING_PANEL);
        let (_, refused) = s.agent.answered_writes.pop().unwrap();
        assert_eq!(refused.unwrap_err().message, TOO_MANY_WAITING);

        s.withdraw_panel_proposals();
        s.agent.answered_writes.clear();
        panel_write(&mut s, 99, "Big.md", &"x".repeat(MAX_PROPOSED_BYTES + 1));
        assert_eq!(s.proposals.panel().count(), 0);
        let (_, refused) = s.agent.answered_writes.pop().unwrap();
        assert_eq!(refused.unwrap_err().message, TOO_LARGE_TO_REVIEW);
    }

    #[test]
    fn closing_the_vault_answers_and_logs_the_waiting_changes_in_that_vault() {
        let (_dir, logs, mut s) = asking_vault(&[("Plan.md", "# Plan\n")]);
        let (call, answer) = api_call("note.append", json!({"note": "Plan", "text": "x"}));
        assert!(s.propose_api_call(call).is_none());
        panel_write(&mut s, 5, "Plan.md", "changed\n");
        let log_before = logged(&s).len();
        assert_eq!(log_before, 0);
        let file = s.kernel.activity.file().unwrap().clone();
        s.close_vault();
        assert!(s.proposals.is_empty());
        let err = answer.try_recv().unwrap().unwrap_err();
        assert_eq!(err.code, codes::NOT_APPROVED);
        assert!(err.message.contains("vault was closed"), "{}", err.message);
        let (_, panel) = s.agent.answered_writes.pop().unwrap();
        assert!(panel.unwrap_err().message.contains("vault was closed"));
        let entries = doc_kernel::activity::parse_log(&file.read_current().unwrap()).entries;
        let got: Vec<_> = entries.iter().map(|e| e.action).collect();
        assert_eq!(
            got,
            vec![ActivityAction::Withdrawn, ActivityAction::Withdrawn]
        );
        drop(logs);
    }

    #[test]
    fn quitting_answers_the_waiting_changes() {
        let (_dir, _logs, mut s) = asking_vault(&[("Plan.md", "# Plan\n")]);
        let (call, answer) = api_call("note.append", json!({"note": "Plan", "text": "x"}));
        assert!(s.propose_api_call(call).is_none());
        assert!(s.quit_requested(true));
        assert!(s.proposals.is_empty());
        let err = answer.try_recv().unwrap().unwrap_err();
        assert!(err.message.contains("quit"), "{}", err.message);
        assert_eq!(actions(&s), vec![ActivityAction::Withdrawn]);
    }

    #[test]
    fn approved_is_logged_once_the_change_is_made_and_not_when_it_fails() {
        let (_dir, _logs, mut s) = asking_vault(&[("Plan.md", "a\n")]);
        panel_write(&mut s, 1, "Plan.md", "b\n");
        let id = s.proposals.items[0].id;
        s.apply_proposal(id);
        assert_eq!(
            actions(&s),
            vec![ActivityAction::Edited, ActivityAction::Approved]
        );
        // The note's file changed under unsaved edits: the write can't be made.
        assert!(s.open_note(Path::new("Plan.md"), None));
        panel_write(&mut s, 2, "Plan.md", "c\n");
        let idx = s
            .kernel
            .buffers
            .position_by_path(Path::new("Plan.md"))
            .unwrap();
        s.kernel.buffers.buffers[idx].conflict_on_disk = true;
        let id = s.proposals.items[0].id;
        s.apply_proposal(id);
        assert!(s.agent.answered_writes.pop().unwrap().1.is_err());
        let log = actions(&s);
        assert_eq!(
            log.iter()
                .filter(|a| **a == ActivityAction::Approved)
                .count(),
            1,
            "{log:?}"
        );
    }

    #[test]
    fn apply_pressed_on_what_was_shown_before_a_refresh_is_not_applied() {
        let (dir, _logs, mut s) = asking_vault(&[("Plan.md", "a\nb\nc\n")]);
        panel_write(&mut s, 1, "Plan.md", "a\nB\nc\n");
        let (id, seen) = (s.proposals.items[0].id, s.proposals.items[0].revision);
        // The user types elsewhere; the poll works the change out again.
        user_sets(&mut s, dir.path(), "Plan.md", "a\nb\nc\nmine\n");
        s.access_changed_for_proposals();
        let p = s.proposals.get(id).unwrap();
        assert!(p.revision > seen);
        assert!(p.settling(Instant::now()));
        // The click was on the old card.
        s.press_apply(id, seen);
        assert!(s.proposals.get(id).is_some(), "not applied");
        // On the new card, but before it settled.
        let now_seen = s.proposals.get(id).unwrap().revision;
        s.press_apply(id, now_seen);
        assert!(s.proposals.get(id).is_some(), "not yet");
        s.proposals.items[0].changed_at = Some(Instant::now() - SETTLE * 2);
        s.press_apply(id, now_seen);
        assert!(s.proposals.is_empty());
        assert_eq!(text_of(&s, "Plan.md"), "a\nB\nc\nmine\n");
    }

    #[test]
    fn apply_waits_until_every_page_of_a_long_change_was_seen() {
        let old: String = (0..900).map(|i| format!("line {i}\n")).collect();
        let new: String = (0..900).map(|i| format!("LINE {i}\n")).collect();
        let (_dir, _logs, mut s) = asking_vault(&[("Long.md", &old)]);
        panel_write(&mut s, 1, "Long.md", &new);
        let id = s.proposals.items[0].id;
        let total = s.proposals.get(id).unwrap().items.len();
        assert!(total > 2 * MAX_DRAWN_ROWS, "{total} rows");
        s.review_waiting_changes();
        assert!(s.review_window_showing());
        let revision = s.proposals.get(id).unwrap().revision;
        s.proposals.items[0].changed_at = None;
        // Only the first page was drawn: Apply is refused, in the state as in the window.
        assert!(!s.proposal_seen_whole(id));
        s.press_apply(id, revision);
        assert!(
            s.proposals.get(id).is_some(),
            "not applied with later pages unseen"
        );
        // Paging forward to the end, then back, covers every row.
        let mut guard = 0;
        while s.review.proposal_first_row + MAX_DRAWN_ROWS < total {
            s.review_page(true);
            guard += 1;
            assert!(guard < 10);
        }
        s.review_page(false);
        assert!(s.proposal_seen_whole(id));
        let p = s.proposals.get(id).unwrap();
        assert_eq!(s.proposal_rows_seen(p, true), 0..total);
        // A new revision starts over.
        s.review
            .proposal_rows_seen
            .insert(id, (revision + 1, 0..total));
        assert!(!s.proposal_seen_whole(id));
        s.review.proposal_rows_seen.insert(id, (revision, 0..total));
        s.proposals.last_answered = None;
        s.press_apply(id, revision);
        assert!(s.proposals.is_empty(), "applied once every page was seen");
    }

    #[test]
    fn a_short_change_is_seen_whole_on_its_card() {
        let (_dir, _logs, mut s) = asking_vault(&[("Plan.md", "a\nb\n")]);
        panel_write(&mut s, 1, "Plan.md", "a\nB\n");
        let id = s.proposals.items[0].id;
        assert!(!s.review_window_showing());
        assert!(s.proposal_seen_whole(id));
    }

    #[test]
    fn pages_seen_of_one_change_never_count_for_another() {
        let long: String = (0..900).map(|i| format!("line {i}\n")).collect();
        let longer: String = (0..900).map(|i| format!("LINE {i}\n")).collect();
        let (_dir, _logs, mut s) =
            asking_vault(&[("Long.md", &long), ("Short.md", "a\n"), ("Mid.md", "m\n")]);
        panel_write(&mut s, 1, "Long.md", &longer);
        panel_write(&mut s, 2, "Short.md", "A\n");
        let mid: String = (0..100).map(|i| format!("mid {i}\n")).collect();
        panel_write(&mut s, 3, "Mid.md", &mid);
        let (long_id, short_id, mid_id) = (
            s.proposals.items[0].id,
            s.proposals.items[1].id,
            s.proposals.items[2].id,
        );
        s.review_waiting_changes();
        assert_eq!(s.proposals.selected, Some(long_id));
        for _ in 0..3 {
            s.review_page(true);
        }
        assert!(s.review.proposal_first_row > 0);
        // The short change's card shows all of it, whatever page the window is on.
        let short = s.proposals.get(short_id).unwrap();
        assert_eq!(s.proposal_rows_seen(short, true), 0..0);
        assert!(s.proposal_seen_whole(short_id));
        // A change of 41 to 400 rows: too long for its card, whole on the window's first page.
        let mid_len = s.proposals.get(mid_id).unwrap().items.len();
        assert!(
            mid_len > CARD_DIFF_ROWS && mid_len <= MAX_DRAWN_ROWS,
            "{mid_len}"
        );
        assert!(!s.proposal_seen_whole(mid_id), "not seen yet");
        s.select_proposal(mid_id);
        assert_eq!(s.review.proposal_first_row, 0);
        assert!(s.proposal_seen_whole(mid_id));
        // Back to the long one: its pages seen are kept for its revision.
        s.select_proposal(long_id);
        assert!(
            !s.proposal_seen_whole(long_id),
            "the last page wasn't reached"
        );
        // Answering a change forgets its pages.
        s.reject_proposal(long_id);
        assert!(!s.review.proposal_rows_seen.contains_key(&long_id));
    }

    #[test]
    fn a_double_click_on_apply_doesnt_answer_the_next_change() {
        let (_dir, _logs, mut s) = asking_vault(&[("A.md", "a\n"), ("B.md", "b\n")]);
        panel_write(&mut s, 1, "A.md", "A\n");
        panel_write(&mut s, 2, "B.md", "B\n");
        let (first, second) = (s.proposals.items[0].id, s.proposals.items[1].id);
        s.select_proposal(first);
        s.press_apply(first, 0);
        assert_eq!(s.proposals.len(), 1);
        // Not put under the pointer.
        assert_eq!(s.proposals.selected, None);
        // The second click of the double click.
        s.press_apply(second, 0);
        s.press_reject(second);
        assert_eq!(s.proposals.len(), 1, "the next change still waits");
        s.proposals.last_answered = None;
        s.select_next_proposal();
        assert_eq!(s.proposals.selected, Some(second));
    }

    #[test]
    fn waiting_changes_are_worked_out_again_only_when_their_note_changes() {
        let (dir, _logs, mut s) = asking_vault(&[("Plan.md", "a\n")]);
        panel_write(&mut s, 1, "Plan.md", "a\nb\n");
        let stamp = s.proposals.items[0].stamp.clone();
        s.proposals.items[0].checked_at = Instant::now() - REFRESH_EVERY * 2;
        assert!(!s.poll_proposals());
        assert_eq!(s.proposals.items[0].stamp, stamp, "nothing to work out");
        user_sets(&mut s, dir.path(), "Plan.md", "z\na\n");
        s.proposals.items[0].checked_at = Instant::now() - REFRESH_EVERY * 2;
        assert!(s.poll_proposals());
        let PlannedChange::Write { after, .. } = &s.proposals.items[0].shown else {
            panic!();
        };
        assert_eq!(after, "z\na\nb\n");
    }

    #[test]
    fn refresh_proposal_clears_rename_links_expanded_when_links_change() {
        let mut files: Vec<(String, String)> = vec![("Plan.md".into(), "# Plan\n".into())];
        for i in 1..=55 {
            files.push((format!("N{i:02}.md"), "See [[Plan]].\n".into()));
        }
        let refs: Vec<(&str, &str)> = files
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let (dir, _logs, mut s) = asking_vault(&refs);
        assert!(s.propose_api_change_for_scene("note.rename", r#"{"note": "Plan", "to": "Done"}"#));
        let id = s.proposals.items[0].id;
        // Expand all 55 linking notes.
        s.review_toggle_rename_links(id);
        assert!(s.review.rename_links_expanded.contains(&id));

        // While the proposal waits, a new note linking to Plan.md appears and is indexed.
        let new_note = "Also [[Plan]].\n";
        std::fs::write(dir.path().join("N56.md"), new_note).unwrap();
        s.kernel
            .index
            .upsert_note(PathBuf::from("N56.md"), new_note);
        s.proposals.items[0].checked_at = Instant::now() - REFRESH_EVERY * 2;
        assert!(s.poll_proposals());

        // The refresh updated the plan and must clear expansion so Apply waits until re-expanded.
        assert!(!s.review.rename_links_expanded.contains(&id));
        match &s.proposals.items[0].shown {
            PlannedChange::Rename { links_in, .. } => assert_eq!(links_in.len(), 56),
            other => panic!("expected rename proposal, got {other:?}"),
        }
        s.apply_proposal(id);
        assert!(
            s.proposals.get(id).is_some(),
            "apply_proposal must refuse until the refreshed rename links are re-expanded"
        );
    }
}
