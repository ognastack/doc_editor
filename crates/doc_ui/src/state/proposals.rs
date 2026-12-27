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
//! (or gives up) meanwhile withdraws it.
//!
//! What the user saw is what is applied: each proposal is worked out again against the note
//! as it is now (and against the access settings now) while it waits, and once more on
//! Apply. A write whose note changed since is carried over to the new text where it still
//! fits; where it doesn't, the proposal says so and offers only Reject. An Apply that finds
//! the change different from what was shown shows the new one instead, to be applied again.
//!
//! Each proposal's outcome — applied, rejected, expired, withdrawn — goes to the activity
//! log.
//!
//! Honest limit: like the access settings, this covers what agents do through the editor;
//! an agent's own file tools and shell commands are not asked about.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::NaiveDateTime;
use doc_agent::acp;
use doc_api::{MethodKind, RpcError, codes, method};
use doc_kernel::{ActivityAction, ActivityEntry, ActivitySource, AgentOp, PlannedChange};
use doc_markdown::diff::{self as md_diff, CONTEXT, DisplayItem, LineDiff};
use serde_json::{Value, json};

use super::{AppState, WakeKind};
use crate::windows::WindowContent;

/// How long a change waits for the user before it expires.
pub const ASK_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// How often a waiting change is worked out again against the note as it is now.
const REFRESH_EVERY: Duration = Duration::from_millis(500);

/// What a rejected change is answered.
pub const REJECTED: &str = "The user rejected this change";
/// What an expired change is answered.
pub const NOT_APPROVED_IN_TIME: &str =
    "The user didn't approve this change in time; nothing was changed";

/// Who asked for the change, and how to answer them.
pub enum ProposalOrigin {
    /// An editor API call, held.
    Api {
        call: Option<doc_api::Call>,
        method: String,
        params: Value,
        client: Option<String>,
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

/// A change waiting for the user.
pub struct Proposal {
    pub id: u64,
    pub source: ActivitySource,
    pub origin: ProposalOrigin,
    /// What the request was (`note.append`, `write`), for the card.
    pub request: String,
    /// The change as the user sees it now.
    pub shown: PlannedChange,
    /// A write's diff, computed when `shown` changes.
    pub diff: Arc<LineDiff>,
    pub items: Arc<Vec<DisplayItem>>,
    /// Why it no longer applies (only Reject is offered), if it doesn't.
    pub stale: Option<String>,
    /// When it was asked for (dates in templates and captures are of this time).
    pub asked_at: NaiveDateTime,
    pub deadline: Instant,
    checked_at: Instant,
}

impl Proposal {
    /// `true` for a proposal from the Agent panel's agent.
    pub fn is_panel(&self) -> bool {
        matches!(self.origin, ProposalOrigin::Panel { .. })
    }

    fn set_shown(&mut self, shown: PlannedChange) {
        let (diff, items) = plan_diff(&shown);
        self.shown = shown;
        self.diff = diff;
        self.items = items;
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
}

impl Default for Proposals {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            next_id: 0,
            timeout: ASK_TIMEOUT,
            selected: None,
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
}

/// How the status bar counts the changes waiting: "1 change waiting for you".
pub fn waiting_label(n: usize) -> String {
    match n {
        1 => "1 change waiting for you".to_owned(),
        n => format!("{n} changes waiting for you"),
    }
}

/// What a rejected API call is answered.
fn rejected_error() -> RpcError {
    RpcError::new(codes::FORBIDDEN, REJECTED).with_data(json!({ "refusal": "rejected" }))
}

fn not_approved_error() -> RpcError {
    RpcError::new(codes::NOT_APPROVED, NOT_APPROVED_IN_TIME)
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

    /// Whether an API call should wait for the user: the vault asks, it is a write, and
    /// the access settings would let it through.
    pub(crate) fn api_call_needs_approval(&self, call: &doc_api::Call) -> bool {
        self.asks_before_changes()
            && method(&call.method).is_some_and(|m| m.kind == MethodKind::Write)
            && self.kernel.check_agent_op(AgentOp::Write).is_ok()
    }

    /// Hold an API write for the user. One that would fail, or change nothing, is answered
    /// at once instead (as it would be anyway). Returns the call when it wasn't held. Public
    /// for snapshot scenes; the app calls it from [`Self::poll_api`].
    pub fn propose_api_call(&mut self, call: doc_api::Call) -> Option<doc_api::Call> {
        let asked_at = chrono::Local::now().naive_local();
        let plan = match self.api_plan(&call.method, &call.params, asked_at) {
            Ok(plan) if !plan.is_no_op() => plan,
            _ => return Some(call),
        };
        call.hold();
        let source = ActivitySource::api(call.client.as_deref());
        let origin = ProposalOrigin::Api {
            method: call.method.clone(),
            params: call.params.clone(),
            client: call.client.clone(),
            call: Some(call),
        };
        let request = match &origin {
            ProposalOrigin::Api { method, .. } => method.clone(),
            ProposalOrigin::Panel { .. } => String::new(),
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
        self.propose_api_call(call).is_none()
    }

    /// Hold the panel agent's write for the user. Returns `false` when it shouldn't wait (it
    /// would be refused or change nothing): the caller answers it as usual.
    pub(crate) fn propose_panel_write(
        &mut self,
        request_id: &acp::RequestId,
        path: &Path,
        content: &str,
    ) -> bool {
        if !self.asks_before_changes() {
            return false;
        }
        let Ok(rel) = self.panel_write_target(path) else {
            return false;
        };
        let base = self.kernel.api_read(&rel).ok();
        if base.as_deref() == Some(content) {
            return false;
        }
        let plan = PlannedChange::Write {
            rel_path: rel,
            before: base.clone(),
            after: content.to_owned(),
        };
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
        self.proposals.next_id += 1;
        let id = self.proposals.next_id;
        let now = Instant::now();
        let deadline = now + self.proposals.timeout;
        let (diff, items) = plan_diff(&plan);
        let note = plan.note().to_path_buf();
        self.proposals.items.push(Proposal {
            id,
            source: source.clone(),
            origin,
            request,
            shown: plan,
            diff,
            items,
            stale: None,
            asked_at,
            deadline,
            checked_at: now,
        });
        if self.proposals.selected.is_none() {
            self.proposals.selected = Some(id);
        }
        self.schedule_wake(WakeKind::Proposal, deadline);
        self.set_status(format!(
            "{} wants to change {}: review it",
            crate::state::activity::source_label(&source),
            note.display()
        ));
    }

    /// The vault path a panel agent's write would go to, if the settings let it write there.
    fn panel_write_target(&self, path: &Path) -> Result<PathBuf, String> {
        self.kernel
            .check_agent_op(AgentOp::Write)
            .map_err(|e| e.to_string())?;
        let rel = self
            .kernel
            .agent_rel_path(path)
            .map_err(|e| e.to_string())?;
        self.kernel
            .check_agent_write(&rel)
            .map_err(|e| e.to_string())?;
        Ok(rel)
    }

    /// What an API write would do now (the access level checked too).
    fn api_plan(
        &self,
        name: &str,
        params: &Value,
        when: NaiveDateTime,
    ) -> Result<PlannedChange, String> {
        self.kernel
            .check_agent_op(AgentOp::Write)
            .map_err(|e| e.to_string())?;
        let get = |key: &str| params.get(key).and_then(Value::as_str);
        let need = |key: &str| get(key).ok_or_else(|| format!("\"{key}\" is needed"));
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
            other => return Err(format!("{other} can't wait for approval")),
        };
        plan.map_err(|e| e.to_string())
    }

    /// What a proposal would do now: worked out again against the note as it is, and the
    /// access settings as they are.
    fn proposal_plan(&self, p: &Proposal) -> Result<PlannedChange, String> {
        match &p.origin {
            ProposalOrigin::Api { method, params, .. } => self.api_plan(method, params, p.asked_at),
            ProposalOrigin::Panel {
                path,
                content,
                base,
                ..
            } => {
                let rel = self.panel_write_target(path)?;
                let current = self.kernel.api_read(&rel).ok();
                let after = match (base, &current) {
                    (_, Some(now)) if now == content => content.clone(),
                    (None, Some(_)) => {
                        return Err("a note was created there since".to_owned());
                    }
                    (Some(_), None) => return Err("the note is gone".to_owned()),
                    (None, None) => content.clone(),
                    (Some(base), Some(now)) => md_diff::rebase(base, content, now)
                        .map_err(|e| format!("the note changed since: {e}"))?,
                };
                Ok(PlannedChange::Write {
                    rel_path: rel,
                    before: current,
                    after,
                })
            }
        }
    }

    /// Bring the waiting changes up to date: expire the overdue, drop the withdrawn, and work
    /// the others out again against the notes now (at most every [`REFRESH_EVERY`]). Returns
    /// whether anything shown changed.
    pub fn poll_proposals(&mut self) -> bool {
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
                self.finish_proposal(p, Outcome::Withdrawn);
                changed = true;
                continue;
            }
            if now >= p.deadline {
                let p = self.proposals.items.remove(i);
                self.finish_proposal(p, Outcome::Expired);
                changed = true;
                continue;
            }
            if now.duration_since(p.checked_at) >= REFRESH_EVERY {
                changed |= self.refresh_proposal(i);
            }
            i += 1;
        }
        if let Some(next) = self.proposals.items.iter().map(|p| p.deadline).min() {
            self.schedule_wake(WakeKind::Proposal, next);
        }
        changed
    }

    /// Work proposal `i` out again. Returns whether what it shows changed.
    fn refresh_proposal(&mut self, i: usize) -> bool {
        let plan = self.proposal_plan(&self.proposals.items[i]);
        let p = &mut self.proposals.items[i];
        p.checked_at = Instant::now();
        match plan {
            Ok(plan) => {
                let changed = plan != p.shown || p.stale.is_some();
                if plan != p.shown {
                    p.set_shown(plan);
                }
                p.stale = None;
                changed
            }
            Err(why) => {
                let changed = p.stale.as_deref() != Some(why.as_str());
                p.stale = Some(why);
                changed
            }
        }
    }

    /// Apply a waiting change, if it still is what was shown: the settings are checked again,
    /// and a change that no longer fits the note, or that turned out different from what was
    /// shown, isn't applied (the card shows why, or the new change).
    pub fn apply_proposal(&mut self, id: u64) {
        let Some(i) = self.proposals.items.iter().position(|p| p.id == id) else {
            return;
        };
        match self.proposal_plan(&self.proposals.items[i]) {
            Err(why) => {
                self.proposals.items[i].stale = Some(why.clone());
                self.set_status(format!("This change can't be applied now: {why}"));
            }
            Ok(plan) if plan != self.proposals.items[i].shown => {
                let p = &mut self.proposals.items[i];
                p.set_shown(plan);
                p.stale = None;
                self.set_status("The note changed since: check the change again, then apply it");
            }
            Ok(_) => {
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
            self.finish_proposal(p, Outcome::Withdrawn);
        }
    }

    /// Withdraw every waiting change (the vault is closing).
    pub(crate) fn withdraw_all_proposals(&mut self) {
        for p in std::mem::take(&mut self.proposals.items) {
            self.finish_proposal(p, Outcome::Withdrawn);
        }
        self.proposals.selected = None;
    }

    /// Answer a proposal's request as `outcome` says, and log it.
    fn finish_proposal(&mut self, p: Proposal, outcome: Outcome) {
        let id = p.id;
        let note = p.shown.note().to_path_buf();
        let (action, source) = match outcome {
            Outcome::Applied => (ActivityAction::Approved, ActivitySource::User),
            Outcome::Rejected => (ActivityAction::Rejected, ActivitySource::User),
            Outcome::Expired => (ActivityAction::Expired, p.source.clone()),
            Outcome::Withdrawn => (ActivityAction::Withdrawn, p.source.clone()),
        };
        let mut entry = match &p.shown {
            PlannedChange::Write { before, after, .. } => ActivityEntry::change(
                self.activity_now(),
                source,
                action,
                &note,
                before.as_deref(),
                Some(after),
            ),
            PlannedChange::Rename { from, to, .. } => {
                let mut e = ActivityEntry::renamed(self.activity_now(), source, from, to);
                e.action = action;
                e
            }
        };
        entry.attempted = Some(p.request.clone());
        self.log_activity(entry.cleaned());
        let after = match &p.shown {
            PlannedChange::Write { after, .. } => Some(after.clone()),
            PlannedChange::Rename { .. } => None,
        };
        let asked_at = p.asked_at;
        match p.origin {
            ProposalOrigin::Api {
                call,
                method,
                params,
                client,
            } => {
                let Some(call) = call else { return };
                match outcome {
                    Outcome::Applied => {
                        self.api_time = Some(asked_at);
                        let result = self.api_call_as(client.as_deref(), &method, &params);
                        self.api_time = None;
                        self.flush_activity();
                        match &result {
                            Ok(_) => {
                                self.set_status(format!("Applied the change to {}", note.display()))
                            }
                            Err(e) => self.set_status(format!("Not applied: {}", e.message)),
                        }
                        call.reply(result);
                    }
                    Outcome::Rejected => {
                        self.flush_activity();
                        call.reply(Err(rejected_error()));
                        self.set_status(format!("Rejected the change to {}", note.display()));
                    }
                    Outcome::Expired => {
                        self.flush_activity();
                        call.reply(Err(not_approved_error()));
                        self.set_status(format!(
                            "A change to {} expired: it waited too long",
                            note.display()
                        ));
                    }
                    // Its caller stopped waiting: nothing to answer.
                    Outcome::Withdrawn => {
                        self.flush_activity();
                        drop(call);
                        self.set_status(format!(
                            "A change to {} was withdrawn: its caller stopped waiting",
                            note.display()
                        ));
                    }
                }
            }
            ProposalOrigin::Panel {
                request_id, path, ..
            } => {
                let result = match outcome {
                    Outcome::Applied => {
                        let result = self.agent_write_file(&path, after.as_deref().unwrap_or(""));
                        match &result {
                            Ok(()) => {
                                self.set_status(format!("Applied the change to {}", note.display()))
                            }
                            Err(e) => self.set_status(format!("Not applied: {}", e.message)),
                        }
                        result
                    }
                    Outcome::Rejected => {
                        self.set_status(format!("Rejected the change to {}", note.display()));
                        Err(acp::Error::new(codes::FORBIDDEN as i32, REJECTED))
                    }
                    Outcome::Expired => Err(acp::Error::new(
                        codes::NOT_APPROVED as i32,
                        NOT_APPROVED_IN_TIME,
                    )),
                    Outcome::Withdrawn => Err(acp::Error::new(
                        codes::NOT_APPROVED as i32,
                        "The change was withdrawn before the user answered",
                    )),
                };
                self.flush_activity();
                self.respond_agent_write(request_id, result);
            }
        }
        if self.proposals.selected == Some(id) {
            self.proposals.selected = self.proposals.items.first().map(|p| p.id);
        }
    }

    /// Open the review window on the changes waiting (the status bar's chip).
    pub fn review_waiting_changes(&mut self) {
        if self
            .proposals
            .selected
            .is_none_or(|id| self.proposals.get(id).is_none())
        {
            self.proposals.selected = self.proposals.items.first().map(|p| p.id);
        }
        self.review.show_proposal = self.proposals.selected.is_some();
        self.sync_review_window();
        self.open_window(WindowContent::AgentReview);
    }

    /// Show proposal `id` in the review window.
    pub fn select_proposal(&mut self, id: u64) {
        self.proposals.selected = Some(id);
        self.review.show_proposal = true;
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

/// How a proposal ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Applied,
    Rejected,
    Expired,
    Withdrawn,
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
    fn apply_checks_the_folders_again() {
        let (_dir, _logs, mut s) = asking_vault(&[("Plan.md", "# Plan\n")]);
        let mut step = 0;
        let err = drive(
            &mut s,
            |mut c| append(&mut c).unwrap_err(),
            |s| {
                let Some(id) = s.proposals.items.first().map(|p| p.id) else {
                    return;
                };
                match step {
                    0 => {
                        // Agents may now change notes only in folders (none listed).
                        s.set_agent_write_scope(WriteScope::OnlyFolders);
                        s.apply_proposal(id);
                        let p = s.proposals.get(id).expect("still waiting");
                        assert!(p.stale.is_some(), "only Reject is offered");
                        assert_eq!(text_of(&s, "Plan.md"), "# Plan\n");
                        step = 1;
                    }
                    _ => s.reject_proposal(id),
                }
            },
        );
        assert_eq!(err.message, REJECTED);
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
}
