//! Which notes clipped from the web each agent session has read, so its later changes can
//! wait for the user ("Ask once an agent has read web content", on by default) and the panel
//! and status bar can say so.
//!
//! Two sessions are tracked, per process:
//! - [`ExposureKey::Panel`]: the Agent panel's agent, through ACP (`fs/read_text_file`, the
//!   note sent with a prompt) and through its editor tools (calls with the token made for its
//!   session). It starts afresh when the agent starts and on New conversation.
//! - [`ExposureKey::Terminal`]: every terminal tool (the launch token is shared by all the
//!   terminal's shells). It starts afresh when the vault closes, on quit, and when the user
//!   says so (Start afresh in the activity window).
//!
//! Each note's first read in a session is logged ([`doc_kernel::ActivityAction::ReadWeb`]),
//! the first [`MAX_LOGGED_WEB_READS`] of a session (a big search could find hundreds).
//! What an agent does with what it read (copying it into another note) is not followed: a
//! later read of that note counts as a vault read.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use chrono::{DateTime, Utc};
use doc_kernel::{ActivityEntry, ActivitySource, WebOrigin};
use serde_json::Value;

use super::AppState;

/// Which agent session read something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExposureKey {
    /// The Agent panel's agent.
    Panel,
    /// Terminal tools (`doc`, `doc mcp` run in the terminal).
    Terminal,
}

impl ExposureKey {
    /// The session `source` belongs to; `None` for the user's own actions.
    pub fn of(source: &ActivitySource) -> Option<ExposureKey> {
        match source {
            ActivitySource::Panel { .. } | ActivitySource::PanelMcp { .. } => {
                Some(ExposureKey::Panel)
            }
            ActivitySource::Api { .. } => Some(ExposureKey::Terminal),
            ActivitySource::User | ActivitySource::Unknown => None,
        }
    }
}

/// How the text reached the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadVia {
    /// ACP `fs/read_text_file`.
    File,
    /// An editor API method (`note.read`, `links.out`…).
    Tool(String),
    /// Sent with a prompt (the active note or its selection).
    Prompt,
    /// In a full-text search's results.
    Search,
    /// In a backlink's snippet.
    Backlinks,
    /// The agent's own Read or Search tool named it (or the folder holding it).
    AgentTool,
}

impl ReadVia {
    /// Whether text read this way reaches the agent as it is, with nothing beside it saying
    /// it came from the web. Every way is listed, so a new one has to be decided.
    fn is_raw(&self) -> bool {
        match self {
            // Its text must come back byte for byte, so it can't be fenced.
            ReadVia::File | ReadVia::AgentTool => true,
            // Fenced, or with a line saying so, by the editor.
            ReadVia::Tool(_) | ReadVia::Prompt | ReadVia::Search | ReadVia::Backlinks => false,
        }
    }
}

/// One web note a session read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebRead {
    pub path: PathBuf,
    /// The host it was clipped from.
    pub site: Option<String>,
    /// When it was clipped (`YYYY-MM-DD`).
    pub clipped: Option<String>,
    /// How it was first read.
    pub via: ReadVia,
    pub at: DateTime<Utc>,
    /// Whether its text reached the agent unmarked at least once ([`ReadVia::is_raw`]: its
    /// own file reads and tools), the first read or a later one.
    pub raw: bool,
    /// Whether the agent was told by name that it is web content: by the line put before a
    /// prompt (the panel's session only; the terminal's are never named this way), or the
    /// line for the note sent with one. A fence around a search or listing that held it
    /// doesn't count: it may have named another note and counted this one.
    pub named: bool,
}

/// A search worker's web hits, sent before it answers (so a write the caller sends after
/// the answer is held as it should be).
pub(crate) struct SearchHits {
    pub source: ActivitySource,
    /// The session's generation when the search started: hits from before it started
    /// afresh (a new conversation, another vault) are dropped.
    pub generation: u64,
    pub hits: Vec<(PathBuf, WebOrigin)>,
}

/// The web notes each session read.
pub struct WebExposure {
    panel: Vec<WebRead>,
    terminal: Vec<WebRead>,
    /// Bumped each time a session starts afresh, per [`ExposureKey`].
    generations: [u64; 2],
    tx: Sender<SearchHits>,
    rx: Receiver<SearchHits>,
}

impl Default for WebExposure {
    fn default() -> Self {
        let (tx, rx) = channel();
        WebExposure {
            panel: Vec::new(),
            terminal: Vec::new(),
            generations: [0; 2],
            tx,
            rx,
        }
    }
}

impl WebExposure {
    /// The web notes `key`'s session read, in the order it first read them.
    pub fn reads(&self, key: ExposureKey) -> &[WebRead] {
        match key {
            ExposureKey::Panel => &self.panel,
            ExposureKey::Terminal => &self.terminal,
        }
    }

    fn reads_mut(&mut self, key: ExposureKey) -> &mut Vec<WebRead> {
        match key {
            ExposureKey::Panel => &mut self.panel,
            ExposureKey::Terminal => &mut self.terminal,
        }
    }

    /// `key`'s session starts afresh.
    pub fn clear(&mut self, key: ExposureKey) {
        self.reads_mut(key).clear();
        self.generations[key as usize] += 1;
    }

    /// `key`'s session's generation: a search started now sends its hits with it.
    pub(crate) fn generation(&self, key: ExposureKey) -> u64 {
        self.generations[key as usize]
    }

    /// `key`'s web reads whose text reached it unmarked and that it wasn't told of by name
    /// yet ([`WebRead::raw`], [`WebRead::named`]), in the order it first read them.
    pub(crate) fn untold_reads(&self, key: ExposureKey) -> Vec<&WebRead> {
        self.reads(key)
            .iter()
            .filter(|r| r.raw && !r.named)
            .collect()
    }

    /// `key`'s agent was told by name of the notes at `paths`.
    pub(crate) fn mark_named(&mut self, key: ExposureKey, paths: &[PathBuf]) {
        for r in self.reads_mut(key) {
            if paths.contains(&r.path) {
                r.named = true;
            }
        }
    }

    /// Where search workers send their web hits.
    pub(crate) fn sender(&self) -> Sender<SearchHits> {
        self.tx.clone()
    }
}

/// The most web reads logged per session; later ones still count, without a line each.
pub const MAX_LOGGED_WEB_READS: usize = 50;

/// The transcript's notice when the panel's agent first reads web content in a session.
pub const PANEL_READ_WEB: &str = "The agent read a note clipped from the web. Text from web \
     pages can try to steer an agent: check what it does next.";
/// … when that was the note sent with a prompt.
pub const PANEL_SENT_WEB: &str = "You sent a note clipped from the web. Text from web pages \
     can try to steer an agent: check what it does next.";
/// … and the line added when that makes its changes wait for the user.
pub const PANEL_NOW_ASKS: &str = " Its changes now wait for you to apply them.";

impl AppState {
    /// The web notes `key`'s session read.
    pub fn web_reads(&self, key: ExposureKey) -> &[WebRead] {
        self.web_exposure.reads(key)
    }

    /// Note that `source` read `rel`, clipped from the web as `site` on `clipped`, `via` some
    /// way; `hash` is the short hash of the text it read, when known. A note's first read in
    /// its session is logged; the panel's first web read of a session is said in its
    /// conversation. Returns whether it was new to the session.
    #[allow(clippy::too_many_arguments)]
    pub fn record_web_read(
        &mut self,
        source: &ActivitySource,
        rel: &Path,
        site: Option<String>,
        clipped: Option<String>,
        via: ReadVia,
        hash: Option<String>,
    ) -> bool {
        let Some(key) = ExposureKey::of(source) else {
            return false;
        };
        let at = self.activity_now();
        let raw = via.is_raw();
        let reads = self.web_exposure.reads_mut(key);
        if let Some(read) = reads.iter_mut().find(|r| r.path == rel) {
            // Seen before (in a search, say), its whole text now reached the agent unmarked.
            read.raw |= raw;
            return false;
        }
        let first = reads.is_empty();
        let logged = reads.len() < MAX_LOGGED_WEB_READS;
        let sent = via == ReadVia::Prompt;
        reads.push(WebRead {
            path: rel.to_path_buf(),
            site,
            clipped,
            via,
            at,
            raw,
            named: false,
        });
        if logged {
            self.log_activity(ActivityEntry::read_web(at, source.clone(), rel, hash));
        }
        if first && key == ExposureKey::Panel {
            let mut notice = if sent { PANEL_SENT_WEB } else { PANEL_READ_WEB }.to_owned();
            if self.asks_because_web(ExposureKey::Panel) {
                notice.push_str(PANEL_NOW_ASKS);
            }
            self.agent.transcript.notice(notice, false);
        }
        true
    }

    /// Record the web notes an API answer holds (each object with a web `"provenance"`), as
    /// read by `source` through `method`.
    pub(crate) fn record_web_answer(&mut self, source: &ActivitySource, method: &str, v: &Value) {
        // The active note with nothing selected: its text isn't in the answer.
        if method == "editor.active" && v["selection"].as_str().is_none_or(str::is_empty) {
            return;
        }
        let mut found = Vec::new();
        collect_web(v, &mut found);
        for (path, provenance, content) in found {
            let via = match method {
                "search.text" => ReadVia::Search,
                "links.back" => ReadVia::Backlinks,
                other => ReadVia::Tool(other.to_owned()),
            };
            let text = |k: &str| provenance.get(k).and_then(Value::as_str).map(str::to_owned);
            let hash = content.as_deref().map(doc_kernel::activity::short_hash);
            self.record_web_read(
                source,
                Path::new(&path),
                text("site"),
                text("clipped"),
                via,
                hash,
            );
        }
    }

    /// Take in the web hits search workers sent.
    pub(crate) fn drain_search_hits(&mut self) {
        while let Ok(SearchHits {
            source,
            generation,
            hits,
        }) = self.web_exposure.rx.try_recv()
        {
            let Some(key) = ExposureKey::of(&source) else {
                continue;
            };
            if generation != self.web_exposure.generation(key) {
                continue;
            }
            for (path, origin) in hits {
                self.record_web_read(
                    &source,
                    &path,
                    origin.site,
                    origin.clipped,
                    ReadVia::Search,
                    None,
                );
            }
        }
    }

    /// Whether, in the open vault, a session that read web content has its changes wait.
    pub fn asks_after_web(&self) -> bool {
        self.kernel
            .vault_root()
            .is_none_or(|root| self.kernel.config.asks_after_web_for(root))
    }

    /// Turn "Ask once an agent has read web content" on or off for the open vault.
    pub fn set_asks_after_web(&mut self, ask: bool) {
        let Some(root) = self.kernel.vault_root().map(Path::to_path_buf) else {
            return;
        };
        self.kernel.config.set_asks_after_web_for(&root, ask);
        if self.persist_agent_access(&root) {
            self.set_status(if ask {
                "Agents that read web content now ask before their changes"
            } else {
                "Reading web content no longer makes agents ask"
            });
        }
    }

    /// Whether `key`'s changes wait for the user: the vault asks before each change, or the
    /// session read web content and the vault asks after that.
    pub fn session_asks(&self, key: ExposureKey) -> bool {
        self.asks_before_changes() || self.asks_because_web(key)
    }

    /// Whether `key`'s changes wait only because it read web content (and it may make
    /// changes at all: under Read only or Off there are none to wait).
    pub fn asks_because_web(&self, key: ExposureKey) -> bool {
        !self.asks_before_changes()
            && self.asks_after_web()
            && !self.web_reads(key).is_empty()
            && self
                .kernel
                .check_agent_op(doc_kernel::AgentOp::Write)
                .is_ok()
    }

    /// Whether the Agent panel is showing (its strip then says what the panel's agent read).
    pub fn agent_pane_showing(&self) -> bool {
        self.layout.backlinks_open && self.layout.inspector_tab == super::InspectorTab::Agent
    }

    /// `key`'s session starts afresh: what it read from the web no longer makes its changes
    /// wait (the user's choice; for the terminal's tools, otherwise only when the vault
    /// closes).
    pub fn web_start_afresh(&mut self, key: ExposureKey) {
        if self.web_reads(key).is_empty() {
            return;
        }
        self.drain_search_hits();
        self.web_exposure.clear(key);
        self.set_status(match key {
            ExposureKey::Terminal => {
                "Terminal tools start afresh: reading web content earlier no longer makes \
                 their changes wait"
            }
            ExposureKey::Panel => {
                "The agent starts afresh: reading web content earlier no longer makes its \
                 changes wait"
            }
        });
    }
}

/// Each object in `v` (at any depth) with an untrusted `"provenance"` (any but the vault's,
/// [`doc_api::untrusted::is_untrusted`]): its path, the provenance, and its `"content"` when
/// it has one.
fn collect_web(v: &Value, out: &mut Vec<(String, Value, Option<String>)>) {
    match v {
        Value::Object(map) => {
            if let Some(p) = map.get("provenance")
                && doc_api::untrusted::is_untrusted(p)
                && let Some(path) = map.get("path").and_then(Value::as_str)
            {
                let content = map
                    .get("content")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                out.push((path.to_owned(), p.clone(), content));
            }
            map.values().for_each(|v| collect_web(v, out));
        }
        Value::Array(items) => items.iter().for_each(|v| collect_web(v, out)),
        _ => {}
    }
}
