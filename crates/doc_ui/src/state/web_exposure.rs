//! Which notes clipped from the web each agent session has read, so its later changes can
//! wait for the user ("Ask once an agent has read web content", on by default) and the panel
//! and status bar can say so.
//!
//! Two sessions are tracked, per process:
//! - [`ExposureKey::Panel`]: the Agent panel's agent, through ACP (`fs/read_text_file`, the
//!   note sent with a prompt) and through its editor tools (calls with the token made for its
//!   session). It starts afresh when the agent starts and on New conversation.
//! - [`ExposureKey::Terminal`]: every terminal tool (the launch token is shared by all the
//!   terminal's shells). It starts afresh when the vault closes, and on quit.
//!
//! Each note's first read in a session is logged ([`doc_kernel::ActivityAction::ReadWeb`]).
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
}

/// A search worker's web hits, sent before it answers (so a write the caller sends after
/// the answer is held as it should be).
pub(crate) struct SearchHits {
    pub source: ActivitySource,
    pub hits: Vec<(PathBuf, WebOrigin)>,
}

/// The web notes each session read.
pub struct WebExposure {
    panel: Vec<WebRead>,
    terminal: Vec<WebRead>,
    tx: Sender<SearchHits>,
    rx: Receiver<SearchHits>,
}

impl Default for WebExposure {
    fn default() -> Self {
        let (tx, rx) = channel();
        WebExposure {
            panel: Vec::new(),
            terminal: Vec::new(),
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
    }

    /// Where search workers send their web hits.
    pub(crate) fn sender(&self) -> Sender<SearchHits> {
        self.tx.clone()
    }
}

/// The transcript's notice when the panel's agent first reads web content in a session.
pub const PANEL_READ_WEB: &str = "The agent read a note clipped from the web. Text from web \
     pages can try to steer an agent: check what it does next.";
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
        let reads = self.web_exposure.reads_mut(key);
        if reads.iter().any(|r| r.path == rel) {
            return false;
        }
        let first = reads.is_empty();
        reads.push(WebRead {
            path: rel.to_path_buf(),
            site,
            clipped,
            via,
            at,
        });
        self.log_activity(ActivityEntry::read_web(at, source.clone(), rel, hash));
        if first && key == ExposureKey::Panel {
            let mut notice = PANEL_READ_WEB.to_owned();
            if !self.asks_before_changes() && self.asks_after_web() {
                notice.push_str(PANEL_NOW_ASKS);
            }
            self.agent.transcript.notice(notice, false);
        }
        true
    }

    /// Record the web notes an API answer holds (each object with a web `"provenance"`), as
    /// read by `source` through `method`.
    pub(crate) fn record_web_answer(&mut self, source: &ActivitySource, method: &str, v: &Value) {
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
        while let Ok(SearchHits { source, hits }) = self.web_exposure.rx.try_recv() {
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

    /// Whether `key`'s changes wait only because it read web content.
    pub fn asks_because_web(&self, key: ExposureKey) -> bool {
        !self.asks_before_changes() && self.asks_after_web() && !self.web_reads(key).is_empty()
    }
}

/// Each object in `v` (at any depth) with a web `"provenance"`: its path, the provenance, and
/// its `"content"` when it has one.
fn collect_web(v: &Value, out: &mut Vec<(String, Value, Option<String>)>) {
    match v {
        Value::Object(map) => {
            if let Some(p) = map.get("provenance")
                && p.get("kind").and_then(Value::as_str) == Some("web")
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
