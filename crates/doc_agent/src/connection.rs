//! Process management and JSON-RPC over stdio for one ACP agent.
//!
//! Threads:
//! - **reader**: reads newline-delimited JSON-RPC from the agent's stdout, completes pending
//!   client requests, forwards session updates and agent→client requests as [`AgentEvent`]s,
//!   and answers unsupported agent requests itself;
//! - **driver**: runs `initialize`, `session/new` (+ `authenticate` when asked to) and each
//!   `session/prompt` turn, blocking on responses so the UI thread never does;
//! - **stderr**: drains the agent's stderr into [`AgentEvent::Log`] lines;
//! - **writer**: writes queued messages to the agent's stdin, so no other thread (above all the
//!   UI thread) ever blocks on a full pipe when the agent stops reading.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;
use std::time::Instant;

use agent_client_protocol_schema::MethodDispatchError;
use serde_json::{Value, json};

use crate::acp;
use crate::command::{AgentCommand, find_program};
use crate::redact::{redact, redact_cut};

/// Upper bound on one JSON-RPC message from the agent.
const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;
/// `initialize`, `session/new` and `authenticate` may download packages (npx) or open a browser.
const SETUP_TIMEOUT: Duration = Duration::from_secs(180);
/// Longest stderr line kept in a log event.
const MAX_LOG_LINE: usize = 4096;
/// After stdout closes, how long the agent gets to exit before its process tree is killed.
const EXIT_GRACE: Duration = Duration::from_secs(2);
/// How long the exit notice waits for the last stderr lines.
const STDERR_DRAIN: Duration = Duration::from_millis(500);

/// Variables never passed on to an agent: the editor API's endpoint and token (the names
/// `doc_api` uses, which this crate doesn't depend on).
pub const STRIPPED_ENV: &[&str] = &["DOC_EDITOR_ENDPOINT", "DOC_EDITOR_TOKEN"];

type RpcResult = Result<Value, acp::Error>;
type Wake = Arc<dyn Fn() + Send + Sync>;

/// An MCP server the agent is given in `session/new`, which the agent starts itself over
/// stdio (the transport every ACP v1 agent supports). Its `Debug` leaves the environment's
/// values out, and they are never shown in what the agent reports (see [`AgentEvent`]).
#[derive(Clone, PartialEq, Eq)]
pub struct McpServerSpec {
    /// The name the agent knows the server by.
    pub name: String,
    /// The server's executable: an absolute path.
    pub command: PathBuf,
    pub args: Vec<String>,
    /// Variables the agent sets for the server, and only for it: they reach neither the
    /// agent's own environment nor its other tools.
    pub env: Vec<(String, String)>,
}

impl std::fmt::Debug for McpServerSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let env: Vec<String> = self
            .env
            .iter()
            .map(|(name, _)| format!("{name}=<redacted>"))
            .collect();
        f.debug_struct("McpServerSpec")
            .field("name", &self.name)
            .field("command", &self.command)
            .field("args", &self.args)
            .field("env", &env)
            .finish()
    }
}

impl McpServerSpec {
    /// The server as `session/new` lists it.
    fn to_acp(&self) -> acp::McpServer {
        acp::McpServer::Stdio(
            acp::McpServerStdio::new(self.name.clone(), self.command.clone())
                .args(self.args.clone())
                .env(
                    self.env
                        .iter()
                        .map(|(k, v)| acp::EnvVariable::new(k.clone(), v.clone()))
                        .collect(),
                ),
        )
    }
}

/// The `session/new` request for a session in `cwd` with `servers`.
///
/// Every server here is a stdio one, which ACP v1 requires every agent to support: the
/// agent's `mcpCapabilities` only advertise the other transports (`http`, `sse`), so they hold
/// none of these back.
///
/// `meta` is the request's `_meta`: what an agent's adapter reads as its own options (how
/// Claude Code is told to skip the vault's settings).
fn new_session_request(
    cwd: &std::path::Path,
    servers: &[McpServerSpec],
    meta: Option<&acp::Meta>,
) -> Value {
    let servers = servers.iter().map(McpServerSpec::to_acp).collect();
    serde_json::to_value(
        acp::NewSessionRequest::new(cwd.to_path_buf())
            .mcp_servers(servers)
            .meta(meta.cloned()),
    )
    .unwrap_or(Value::Null)
}

/// `$value` with each of `$secrets` taken out of its text, through its JSON form (a macro:
/// this crate names no serde trait). `None` when it can't be redacted: its JSON form can't be
/// made, or the redacted form doesn't read back. Never the value with a secret in it.
macro_rules! redact_json {
    ($value:expr, $secrets:expr, $ty:ty) => {{
        let value: $ty = $value;
        match serde_json::to_string(&value) {
            Ok(json) => {
                let redacted = redact(json.clone(), $secrets);
                if redacted == json {
                    Some(value)
                } else {
                    serde_json::from_str::<$ty>(&redacted).ok()
                }
            }
            Err(_) => None,
        }
    }};
}

/// The log line that stands in for an update with a secret that couldn't be taken out.
const UNREDACTABLE_UPDATE: &str =
    "An update from the agent was left out: it held a value of its tools' variables";

/// `request` with only what is needed to answer it: which tool call it is about, and the
/// answers, by id, with their names redacted.
fn permission_without_details(
    request: &acp::RequestPermissionRequest,
    secrets: &[String],
) -> acp::RequestPermissionRequest {
    let fields = acp::ToolCallUpdateFields::new().title(
        "The agent wants to run a tool (its details held a value of its tools' variables)"
            .to_owned(),
    );
    let options = request
        .options
        .iter()
        .map(|o| {
            acp::PermissionOption::new(o.option_id.clone(), redact(o.name.clone(), secrets), o.kind)
        })
        .collect();
    acp::RequestPermissionRequest::new(
        request.session_id.clone(),
        acp::ToolCallUpdate::new(request.tool_call.tool_call_id.clone(), fields),
        options,
    )
}

/// How to start an agent.
pub struct SpawnOptions {
    pub command: AgentCommand,
    /// Session working directory (the vault root). Must be absolute.
    pub cwd: PathBuf,
    /// `PATH` used to locate and run the agent (e.g. [`crate::login_shell_path`]).
    pub path_env: Option<OsString>,
    /// Extra environment variables for the agent process.
    pub env: Vec<(OsString, OsString)>,
    pub client_name: String,
    pub client_version: String,
    /// MCP servers for the session (`session/new`'s `mcpServers`). The values of their
    /// variables are kept out of every event (log lines, errors, the agent's messages, tool
    /// calls and permission requests).
    pub mcp_servers: Vec<McpServerSpec>,
    /// `session/new`'s `_meta` (see [`crate::without_project_settings`]).
    pub session_meta: Option<acp::Meta>,
    /// The agent must be one of these to start a session (the way it was asked to start
    /// without its folder's settings works only for them): any other is stopped after
    /// `initialize`, before `session/new`, with [`AgentEvent::Failed`].
    pub require_agent: Option<crate::AgentRequirement>,
    /// Called after every event so the UI can repaint.
    pub wake: Option<Wake>,
}

/// A way to sign in that the agent advertised in `initialize`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthMethodInfo {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    /// For terminal-based sign-in: the command the user should run in a terminal.
    pub terminal_command: Option<String>,
}

/// Everything the agent connection reports to the host.
#[derive(Debug)]
pub enum AgentEvent {
    /// `initialize` succeeded.
    Initialized {
        agent_name: Option<String>,
        /// Agent accepts embedded file contents in prompts.
        embedded_context: bool,
    },
    /// A session exists; prompts can be sent. `mcp_servers` says how many of the MCP servers
    /// asked for it has: all of them, or none when the agent refused the session with them
    /// (it was then started without, and a [`AgentEvent::Log`] line says so).
    SessionReady { mcp_servers: usize },
    /// The agent needs the user to sign in before a session can start.
    AuthRequired {
        methods: Vec<AuthMethodInfo>,
        message: String,
    },
    /// Streaming progress for the current turn (message chunks, tool calls, plans, …).
    Update(acp::SessionUpdate),
    /// The agent asks the host to read/write a file or to approve a tool call. Answer with the
    /// matching `respond_*` method on [`AgentHandle`].
    Request {
        id: acp::RequestId,
        request: acp::AgentRequest,
    },
    /// The current prompt turn finished.
    TurnEnded {
        stop_reason: Option<acp::StopReason>,
        error: Option<String>,
    },
    /// One line of the agent's stderr.
    Log(String),
    /// Setup failed; the agent is unusable until restarted.
    Failed(String),
    /// The agent process ended.
    Exited { message: String },
}

enum DriverCmd {
    Prompt(Vec<acp::ContentBlock>),
    Authenticate(acp::AuthMethodId),
}

/// `dead` and the pending-request map live under one lock: a request is either registered
/// before the connection dies (and then failed by [`Shared::mark_dead`]) or refused outright.
/// Two separate locks would let a request slip in after the final drain and wait forever.
#[derive(Default)]
struct RpcState {
    dead: bool,
    pending: HashMap<i64, Sender<RpcResult>>,
}

struct Shared {
    /// Lines for the writer thread; `None` once the connection is closed. The lock is only held
    /// to queue a line (never across a write), so closing the connection can't block.
    outgoing: Mutex<Option<Sender<Vec<u8>>>>,
    next_id: AtomicI64,
    rpc: Mutex<RpcState>,
    prompting: AtomicBool,
    session_id: Mutex<Option<acp::SessionId>>,
    events: Mutex<Sender<AgentEvent>>,
    wake: Option<Wake>,
    /// Set when a wake is outstanding; cleared when the host drains events. Coalesces wakes so a
    /// stream of tokens triggers one repaint per drain, not one per chunk.
    wake_pending: AtomicBool,
    /// Last stderr line, quoted in the exit notice when the agent fails.
    last_stderr: Mutex<Option<String>>,
    /// The host asked to stop the agent (the exit is expected, not a failure).
    stopped_by_user: AtomicBool,
    /// Values never shown in events: those of the MCP servers' variables.
    secrets: Vec<String>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn rpc_error(message: impl Into<String>) -> acp::Error {
    acp::Error::new(-32603, message)
}

impl Shared {
    fn emit(&self, event: AgentEvent) {
        let event = self.redacted(event);
        let _ = lock(&self.events).send(event);
        if !self.wake_pending.swap(true, Ordering::SeqCst)
            && let Some(wake) = &self.wake
        {
            wake();
        }
    }

    fn is_dead(&self) -> bool {
        lock(&self.rpc).dead
    }

    /// `event` with the secrets taken out of its text: log lines, errors, and the agent's
    /// messages and thoughts (an agent may repeat what its tools were started with).
    fn redacted(&self, event: AgentEvent) -> AgentEvent {
        if self.secrets.is_empty() {
            return event;
        }
        let r = |text: String| redact(text, &self.secrets);
        match event {
            AgentEvent::Log(line) => AgentEvent::Log(r(line)),
            AgentEvent::Failed(message) => AgentEvent::Failed(r(message)),
            AgentEvent::Exited { message } => AgentEvent::Exited {
                message: r(message),
            },
            AgentEvent::AuthRequired { methods, message } => AgentEvent::AuthRequired {
                methods,
                message: r(message),
            },
            AgentEvent::TurnEnded { stop_reason, error } => AgentEvent::TurnEnded {
                stop_reason,
                error: error.map(r),
            },
            // Everything an update shows (messages, thoughts, tool calls and their input and
            // output, plans), and a permission request's card.
            // One that can't be redacted is left out, or for a permission request, shown with
            // what is needed to answer it only.
            AgentEvent::Update(update) => {
                match redact_json!(update, &self.secrets, acp::SessionUpdate) {
                    Some(update) => AgentEvent::Update(update),
                    None => AgentEvent::Log(UNREDACTABLE_UPDATE.into()),
                }
            }
            AgentEvent::Request {
                id,
                request: acp::AgentRequest::RequestPermissionRequest(request),
            } => {
                let fallback = permission_without_details(&request, &self.secrets);
                let request = redact_json!(request, &self.secrets, acp::RequestPermissionRequest)
                    .unwrap_or(fallback);
                AgentEvent::Request {
                    id,
                    request: acp::AgentRequest::RequestPermissionRequest(request),
                }
            }
            other => other,
        }
    }

    fn write_message(&self, message: &Value) -> io::Result<()> {
        let mut line = serde_json::to_vec(message)?;
        line.push(b'\n');
        let closed = || io::Error::new(io::ErrorKind::BrokenPipe, "agent stdin closed");
        lock(&self.outgoing)
            .as_ref()
            .ok_or_else(closed)?
            .send(line)
            .map_err(|_| closed())
    }

    fn request(&self, method: &str, params: Value) -> (i64, Receiver<RpcResult>) {
        let (tx, rx) = mpsc::channel();
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        {
            let mut rpc = lock(&self.rpc);
            if rpc.dead {
                let _ = tx.send(Err(rpc_error("agent is not running")));
                return (id, rx);
            }
            rpc.pending.insert(id, tx);
        }
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        if let Err(e) = self.write_message(&message)
            && let Some(tx) = lock(&self.rpc).pending.remove(&id)
        {
            let _ = tx.send(Err(rpc_error(format!("could not write to agent: {e}"))));
        }
        (id, rx)
    }

    fn notify(&self, method: &str, params: Value) {
        let _ = self.write_message(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn respond(&self, id: acp::RequestId, result: RpcResult) {
        let message = match result {
            Ok(value) => json!({"jsonrpc": "2.0", "id": id, "result": value}),
            Err(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
        };
        let _ = self.write_message(&message);
    }

    /// Call `method` and wait for its result (`timeout: None` waits for as long as it takes).
    fn call(&self, method: &str, params: Value, timeout: Option<Duration>) -> RpcResult {
        let (id, rx) = self.request(method, params);
        let received = match timeout {
            Some(t) => rx.recv_timeout(t),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match received {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => {
                lock(&self.rpc).pending.remove(&id);
                Err(rpc_error(format!(
                    "agent did not answer `{method}` in time"
                )))
            }
            Err(RecvTimeoutError::Disconnected) => Err(rpc_error("agent exited")),
        }
    }

    /// Close the connection for good: stdin is closed (once the writer has sent what is already
    /// queued), every waiting call fails with `message`, and later requests are refused
    /// immediately. Never blocks, even when the agent stopped reading its stdin.
    fn mark_dead(&self, message: &str) {
        *lock(&self.outgoing) = None;
        let pending: Vec<_> = {
            let mut rpc = lock(&self.rpc);
            rpc.dead = true;
            rpc.pending.drain().collect()
        };
        self.prompting.store(false, Ordering::SeqCst);
        for (_, tx) in pending {
            let _ = tx.send(Err(rpc_error(message)));
        }
    }
}

/// Kill the agent and everything it started (npm shims, language servers, MCP servers…), so no
/// grandchild keeps the stdio pipes open after a stop.
fn kill_tree(pid: u32) {
    #[cfg(unix)]
    {
        // The agent leads its own process group (see `process_group(0)` at spawn).
        if let Ok(pgid) = i32::try_from(pid)
            && pgid > 0
        {
            // SAFETY: plain FFI call; a stale or invalid group id only yields ESRCH.
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = thread::Builder::new()
            .name("acp-taskkill".into())
            .spawn(move || {
                let _ = Command::new("taskkill")
                    .args(["/PID", &pid.to_string(), "/T", "/F"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            });
    }
}

/// The agent's [`Command`]: piped stdio, the session's `PATH` and environment, the editor API
/// variables removed, and (on unix) a process group of its own.
fn agent_command(program: &std::path::Path, opts: &SpawnOptions) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(&opts.command.args)
        .current_dir(&opts.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(path) = &opts.path_env {
        cmd.env("PATH", path);
    }
    // An editor started from another editor's terminal inherits that editor's API endpoint
    // and token; its agents must not get them (the API is for the user's own shells).
    for name in STRIPPED_ENV {
        cmd.env_remove(name);
    }
    cmd.envs(opts.env.iter().map(|(k, v)| (k, v)));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Own process group, so stopping the agent also stops whatever it spawned.
        cmd.process_group(0);
    }
    cmd
}

/// `true` once the agent has exited, without reaping it. Until it is reaped its process id,
/// and so its process group id, cannot be reused, so the group can still be signalled safely.
#[cfg(unix)]
fn exited_unreaped(pid: u32) -> bool {
    #[allow(clippy::unnecessary_cast)] // `id_t` is `u32` on Linux and macOS.
    let id = pid as libc::id_t;
    // SAFETY: `siginfo_t` is plain data, valid when zeroed; `waitid` only writes into it.
    // `WNOWAIT` leaves the child waitable, so `Child::try_wait` still reaps it.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let rc = libc::waitid(
            libc::P_PID,
            id,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        );
        rc == 0 && info.si_pid() != 0
    }
}

/// A running ACP agent. Dropping the handle kills the process.
pub struct AgentHandle {
    shared: Arc<Shared>,
    events: Receiver<AgentEvent>,
    commands: Sender<DriverCmd>,
    child: Arc<Mutex<Option<Child>>>,
    pid: u32,
    program: PathBuf,
}

impl AgentHandle {
    /// Start the agent process and begin `initialize` → `session/new` in the background.
    pub fn spawn(opts: SpawnOptions) -> io::Result<Self> {
        let program =
            find_program(&opts.command.program, opts.path_env.as_deref()).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("`{}` was not found on PATH", opts.command.program),
                )
            })?;
        let mut cmd = agent_command(&program, &opts);
        let mut child = cmd.spawn()?;
        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("agent stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("agent stdout unavailable"))?;
        let stderr = child.stderr.take();

        let (event_tx, event_rx) = mpsc::channel();
        let (out_tx, out_rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            outgoing: Mutex::new(Some(out_tx)),
            next_id: AtomicI64::new(1),
            rpc: Mutex::new(RpcState::default()),
            prompting: AtomicBool::new(false),
            session_id: Mutex::new(None),
            events: Mutex::new(event_tx),
            wake: opts.wake,
            wake_pending: AtomicBool::new(false),
            last_stderr: Mutex::new(None),
            stopped_by_user: AtomicBool::new(false),
            secrets: opts
                .mcp_servers
                .iter()
                .flat_map(|m| m.env.iter().map(|(_, v)| v.clone()))
                .collect(),
        });
        let child = Arc::new(Mutex::new(Some(child)));
        let (cmd_tx, cmd_rx) = mpsc::channel();

        let started = (|| -> io::Result<()> {
            {
                let shared = Arc::clone(&shared);
                thread::Builder::new()
                    .name("acp-writer".into())
                    .spawn(move || writer_loop(&shared, stdin, &out_rx))?;
            }
            let (stderr_done_tx, stderr_done_rx) = mpsc::channel::<()>();
            if let Some(stderr) = stderr {
                let shared = Arc::clone(&shared);
                thread::Builder::new()
                    .name("acp-stderr".into())
                    .spawn(move || {
                        stderr_loop(&shared, stderr);
                        drop(stderr_done_tx);
                    })?;
            } else {
                drop(stderr_done_tx);
            }
            {
                let shared = Arc::clone(&shared);
                let child = Arc::clone(&child);
                thread::Builder::new()
                    .name("acp-reader".into())
                    .spawn(move || reader_loop(&shared, stdout, &child, pid, &stderr_done_rx))?;
            }
            {
                let shared = Arc::clone(&shared);
                let client = acp::Implementation::new(opts.client_name, opts.client_version)
                    .title("Doc Editor".to_string());
                let session = SessionSetup {
                    cwd: opts.cwd,
                    mcp_servers: opts.mcp_servers,
                    meta: opts.session_meta,
                    require: opts.require_agent,
                };
                let program_name = opts.command.program.clone();
                thread::Builder::new()
                    .name("acp-driver".into())
                    .spawn(move || driver_loop(&shared, &cmd_rx, session, client, &program_name))?;
            }
            Ok(())
        })();
        if let Err(e) = started {
            shared.mark_dead("agent could not start");
            kill_tree(pid);
            if let Some(c) = lock(&child).as_mut() {
                let _ = c.kill();
                let _ = c.wait();
            }
            return Err(e);
        }

        Ok(Self {
            shared,
            events: event_rx,
            commands: cmd_tx,
            child,
            pid,
            program,
        })
    }

    /// A handle with no process behind it: alive, with no session, and nothing ever arrives.
    /// For screenshots and tests that need the panel to look connected without running an
    /// agent.
    pub fn idle(program: impl Into<PathBuf>) -> Self {
        let (event_tx, event_rx) = mpsc::channel();
        let (cmd_tx, _cmd_rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            outgoing: Mutex::new(None),
            next_id: AtomicI64::new(1),
            rpc: Mutex::new(RpcState::default()),
            prompting: AtomicBool::new(false),
            session_id: Mutex::new(None),
            events: Mutex::new(event_tx),
            wake: None,
            wake_pending: AtomicBool::new(false),
            last_stderr: Mutex::new(None),
            stopped_by_user: AtomicBool::new(false),
            secrets: Vec::new(),
        });
        Self {
            shared,
            events: event_rx,
            commands: cmd_tx,
            // No child: dropping the handle signals nothing.
            child: Arc::new(Mutex::new(None)),
            pid: 0,
            program: program.into(),
        }
    }

    /// The resolved executable that was started.
    pub fn program(&self) -> &std::path::Path {
        &self.program
    }

    pub fn drain_events(&self) -> Vec<AgentEvent> {
        // Re-arm the wake before draining so an event emitted meanwhile wakes the host again.
        self.shared.wake_pending.store(false, Ordering::SeqCst);
        self.events.try_iter().collect()
    }

    pub fn is_alive(&self) -> bool {
        !self.shared.is_dead()
    }

    pub fn has_session(&self) -> bool {
        lock(&self.shared.session_id).is_some()
    }

    pub fn is_prompting(&self) -> bool {
        self.shared.prompting.load(Ordering::SeqCst)
    }

    /// Start a prompt turn. Returns `false` (and sends nothing) while a turn is running, before
    /// the session exists, or after the agent died.
    pub fn prompt(&self, blocks: Vec<acp::ContentBlock>) -> bool {
        if !self.is_alive() || !self.has_session() || self.is_prompting() {
            return false;
        }
        self.shared.prompting.store(true, Ordering::SeqCst);
        if self.commands.send(DriverCmd::Prompt(blocks)).is_err() {
            self.shared.prompting.store(false, Ordering::SeqCst);
            return false;
        }
        true
    }

    /// Sign in with one of the methods from [`AgentEvent::AuthRequired`].
    pub fn authenticate(&self, method_id: &str) {
        let _ = self
            .commands
            .send(DriverCmd::Authenticate(acp::AuthMethodId::new(
                method_id.to_string(),
            )));
    }

    /// Ask the agent to stop the current turn (`session/cancel`). The host must also answer any
    /// pending permission request with [`Self::respond_permission`]`(id, None)`.
    pub fn cancel(&self) {
        if let Some(session_id) = lock(&self.shared.session_id).clone() {
            let params = serde_json::to_value(acp::CancelNotification::new(session_id))
                .unwrap_or(Value::Null);
            self.shared.notify("session/cancel", params);
        }
    }

    pub fn respond_read(&self, id: acp::RequestId, result: Result<String, acp::Error>) {
        self.respond_read_with_meta(id, result.map(|content| (content, None)));
    }

    /// Answer `fs/read_text_file` with the file's text and, when given, `_meta` (what the
    /// editor knows of the text, such as where it came from).
    pub fn respond_read_with_meta(
        &self,
        id: acp::RequestId,
        result: Result<(String, Option<acp::Meta>), acp::Error>,
    ) {
        let result = result.and_then(|(content, meta)| {
            let mut response = acp::ReadTextFileResponse::new(content);
            response.meta = meta;
            serde_json::to_value(response).map_err(|e| rpc_error(e.to_string()))
        });
        self.shared.respond(id, result);
    }

    pub fn respond_write(&self, id: acp::RequestId, result: Result<(), acp::Error>) {
        let result = result.and_then(|()| {
            serde_json::to_value(acp::WriteTextFileResponse::new())
                .map_err(|e| rpc_error(e.to_string()))
        });
        self.shared.respond(id, result);
    }

    /// Answer a permission request: `Some(option)` selects that option, `None` reports the
    /// request as cancelled.
    pub fn respond_permission(&self, id: acp::RequestId, choice: Option<acp::PermissionOptionId>) {
        let outcome = match choice {
            Some(option) => {
                acp::RequestPermissionOutcome::Selected(acp::SelectedPermissionOutcome::new(option))
            }
            None => acp::RequestPermissionOutcome::Cancelled,
        };
        let result = serde_json::to_value(acp::RequestPermissionResponse::new(outcome))
            .map_err(|e| rpc_error(e.to_string()));
        self.shared.respond(id, result);
    }

    /// Answer any agent request with an error.
    pub fn respond_error(&self, id: acp::RequestId, error: acp::Error) {
        self.shared.respond(id, Err(error));
    }

    /// Stop the agent and its process tree. Never blocks: waiting calls fail immediately and the
    /// reader thread reaps the process.
    pub fn kill(&self) {
        self.shared.stopped_by_user.store(true, Ordering::SeqCst);
        self.shared.mark_dead("agent stopped");
        // The reader only holds this lock for non-blocking `try_wait` calls. Once it has reaped
        // the agent the slot is empty: its process id (and group id) may then belong to an
        // unrelated process, so nothing is signalled.
        if let Some(child) = lock(&self.child).as_mut() {
            kill_tree(self.pid);
            let _ = child.kill();
        }
    }
}

impl Drop for AgentHandle {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Read one `\n`-terminated message without allocating more than `max` bytes for it.
fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max: usize,
) -> io::Result<usize> {
    let n = reader
        .by_ref()
        .take(max as u64 + 1)
        .read_until(b'\n', buf)?;
    if n > max && !buf.ends_with(b"\n") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "agent message exceeds the size limit",
        ));
    }
    Ok(n)
}

fn reader_loop(
    shared: &Shared,
    stdout: impl Read,
    child: &Mutex<Option<Child>>,
    pid: u32,
    stderr_done: &Receiver<()>,
) {
    let mut reader = BufReader::new(stdout);
    let mut buf = Vec::new();
    let mut failure = None;
    loop {
        buf.clear();
        match read_bounded_line(&mut reader, &mut buf, MAX_MESSAGE_BYTES) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                failure = Some(e.to_string());
                break;
            }
        }
        let line = buf.trim_ascii();
        if line.is_empty() {
            continue;
        }
        match serde_json::from_slice::<Value>(line) {
            Ok(message) => handle_incoming(shared, message),
            Err(e) => shared.emit(AgentEvent::Log(format!(
                "ignored malformed agent message: {e}"
            ))),
        }
    }

    shared.mark_dead("agent exited");
    if let Some(message) = &failure {
        kill_tree(pid);
        shared.emit(AgentEvent::Failed(message.clone()));
    }
    let status = reap(child, pid);
    // Let the last stderr lines (often the reason for a crash) arrive before the exit notice.
    let _ = stderr_done.recv_timeout(STDERR_DRAIN);

    let message = if shared.stopped_by_user.load(Ordering::SeqCst) {
        "Agent stopped".to_string()
    } else {
        match status {
            Some(s) if s.success() => "Agent exited".to_string(),
            Some(s) => {
                let base = match s.code() {
                    Some(code) => format!("Agent exited with status {code}"),
                    None => "Agent was terminated".to_string(),
                };
                match lock(&shared.last_stderr).clone() {
                    Some(line) => format!("{base}: {line}"),
                    None => base,
                }
            }
            None => "Agent exited".to_string(),
        }
    };
    shared.emit(AgentEvent::Exited { message });
}

/// Wait for the agent to exit without ever holding the child lock across a blocking call; after
/// [`EXIT_GRACE`] its process tree is killed.
fn reap(child: &Mutex<Option<Child>>, pid: u32) -> Option<std::process::ExitStatus> {
    let start = Instant::now();
    let mut killed = false;
    loop {
        {
            let mut guard = lock(child);
            let c = guard.as_mut()?;
            // Once the agent has exited, stop what it left running in its group (MCP servers,
            // language servers…) before reaping it: after that, `kill` can no longer reach them.
            #[cfg(unix)]
            if exited_unreaped(pid) {
                kill_tree(pid);
            }
            match c.try_wait() {
                Ok(Some(status)) => {
                    // Reaped: its id is free for reuse, so `kill` must not signal it any more.
                    *guard = None;
                    return Some(status);
                }
                Ok(None) => {}
                Err(_) => return None,
            }
            if !killed && start.elapsed() >= EXIT_GRACE {
                kill_tree(pid);
                let _ = c.kill();
                killed = true;
            }
        }
        if start.elapsed() >= EXIT_GRACE * 3 {
            return None;
        }
        thread::sleep(Duration::from_millis(15));
    }
}

/// Write queued lines to the agent's stdin until the connection closes. A failed write (the
/// agent closed its stdin, or died) closes the connection.
fn writer_loop(shared: &Shared, mut stdin: ChildStdin, lines: &Receiver<Vec<u8>>) {
    for line in lines {
        if let Err(e) = stdin.write_all(&line).and_then(|()| stdin.flush()) {
            shared.mark_dead(&format!("could not write to agent: {e}"));
            break;
        }
    }
    // Dropping `stdin` closes the pipe: the agent sees end of input.
}

fn handle_incoming(shared: &Shared, message: Value) {
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_owned);
    // `"id": null` is treated as absent: some serializers emit it on notifications.
    let id = message.get("id").filter(|v| !v.is_null()).cloned();
    let params = message.get("params").cloned().unwrap_or(Value::Null);

    match (method, id) {
        // Agent → client request.
        (Some(method), Some(id)) => {
            let id: acp::RequestId = serde_json::from_value(id).unwrap_or(acp::RequestId::Null);
            match acp::AgentRequest::from_method_and_params(&method, &params) {
                Ok(request)
                    if matches!(
                        request,
                        acp::AgentRequest::ReadTextFileRequest(_)
                            | acp::AgentRequest::WriteTextFileRequest(_)
                            | acp::AgentRequest::RequestPermissionRequest(_)
                    ) =>
                {
                    shared.emit(AgentEvent::Request { id, request });
                }
                // Terminals, elicitation, extensions: not advertised, not supported.
                Ok(_) | Err(MethodDispatchError::UnknownMethod { .. }) => {
                    shared.respond(id, Err(acp::Error::method_not_found()));
                }
                Err(e) => shared.respond(id, Err(acp::Error::new(-32602, e.to_string()))),
            }
        }
        // Notification.
        (Some(method), None) => {
            if let Ok(acp::AgentNotification::SessionNotification(n)) =
                acp::AgentNotification::from_method_and_params(&method, &params)
            {
                shared.emit(AgentEvent::Update(n.update));
            }
        }
        // Response to one of our requests.
        (None, Some(id)) => {
            let Some(id) = id.as_i64() else {
                return;
            };
            let Some(tx) = lock(&shared.rpc).pending.remove(&id) else {
                return;
            };
            let result = match (message.get("result"), message.get("error")) {
                (_, Some(err)) => Err(serde_json::from_value::<acp::Error>(err.clone())
                    .unwrap_or_else(|_| rpc_error(err.to_string()))),
                (Some(result), None) => Ok(result.clone()),
                (None, None) => Ok(Value::Null),
            };
            let _ = tx.send(result);
        }
        (None, None) => {}
    }
}

/// Read one `\n`-terminated line, keeping at most `max` bytes of it and discarding the rest,
/// so an endless line costs no memory and doesn't end the reading. `Ok(0)` at end of input.
fn read_capped_line<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max: usize,
) -> io::Result<usize> {
    let mut total = 0;
    loop {
        let available = match reader.fill_buf() {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if available.is_empty() {
            return Ok(total);
        }
        let (taken, done) = match available.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (available.len(), false),
        };
        let room = max.saturating_sub(buf.len());
        buf.extend_from_slice(&available[..taken.min(room)]);
        reader.consume(taken);
        total += taken;
        if done {
            return Ok(total);
        }
    }
}

fn stderr_loop(shared: &Shared, stderr: impl Read) {
    let mut reader = BufReader::new(stderr);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        // Keep reading past an overlong line: closing stderr could kill the agent (SIGPIPE).
        let read = match read_capped_line(&mut reader, &mut buf, MAX_LOG_LINE * 4) {
            Ok(0) | Err(_) => break,
            Ok(read) => read,
        };
        if let Some(line) = stderr_line(&buf, read > buf.len(), &shared.secrets) {
            *lock(&shared.last_stderr) = Some(line.chars().take(300).collect());
            shared.emit(AgentEvent::Log(line));
        }
    }
}

/// The log line for `buf`, a line of stderr (`cut` when it was longer), without `secrets`.
fn stderr_line(buf: &[u8], cut: bool, secrets: &[String]) -> Option<String> {
    let text = String::from_utf8_lossy(buf.trim_ascii());
    if text.is_empty() {
        return None;
    }
    // The secrets go before the line is cut to its length, and what the cut while reading
    // could have left of one at the end of a long line goes too.
    let line = if cut {
        redact_cut(text.into_owned(), secrets)
    } else {
        redact(text.into_owned(), secrets)
    };
    Some(line.chars().take(MAX_LOG_LINE).collect())
}

/// Whether `e` says the agent refused the request as it was (rather than failing at it).
fn refused_request(e: &acp::Error) -> bool {
    matches!(
        e.code,
        acp::ErrorCode::InvalidParams
            | acp::ErrorCode::InvalidRequest
            | acp::ErrorCode::MethodNotFound
    )
}

fn auth_methods_info(methods: &[acp::AuthMethod], program: &str) -> Vec<AuthMethodInfo> {
    methods
        .iter()
        .map(|m| AuthMethodInfo {
            id: m.id().to_string(),
            name: m.name().to_string(),
            description: m.description().map(str::to_string),
            terminal_command: match m {
                acp::AuthMethod::Terminal(t) => {
                    Some(AgentCommand::new(program.to_string(), t.args.iter().cloned()).display())
                }
                _ => None,
            },
        })
        .collect()
}

/// What the session is started with.
struct SessionSetup {
    /// The vault root.
    cwd: PathBuf,
    mcp_servers: Vec<McpServerSpec>,
    meta: Option<acp::Meta>,
    require: Option<crate::AgentRequirement>,
}

fn driver_loop(
    shared: &Shared,
    commands: &Receiver<DriverCmd>,
    session: SessionSetup,
    client: acp::Implementation,
    program: &str,
) {
    let SessionSetup {
        cwd,
        mut mcp_servers,
        meta,
        require,
    } = session;
    // Once the connection is dead the reader reports the exit; the driver stays quiet so the
    // transcript shows one clear notice instead of a cascade of "agent exited" errors.
    let emit = |event: AgentEvent| {
        if !shared.is_dead() {
            shared.emit(event);
        }
    };
    // 1. Handshake: advertise file access through the editor; no terminals.
    let init = acp::InitializeRequest::new(agent_client_protocol_schema::ProtocolVersion::LATEST)
        .client_capabilities(
            acp::ClientCapabilities::new()
                .fs(acp::FileSystemCapabilities::new()
                    .read_text_file(true)
                    .write_text_file(true))
                .terminal(false),
        )
        .client_info(client);
    let init = match shared
        .call(
            "initialize",
            serde_json::to_value(init).unwrap_or(Value::Null),
            Some(SETUP_TIMEOUT),
        )
        .and_then(|v| {
            serde_json::from_value::<acp::InitializeResponse>(v)
                .map_err(|e| rpc_error(format!("invalid initialize response: {e}")))
        }) {
        Ok(init) => init,
        Err(e) => {
            emit(AgentEvent::Failed(format!(
                "The agent did not start: {}",
                e.message
            )));
            return;
        }
    };
    if init.protocol_version != agent_client_protocol_schema::ProtocolVersion::V1 {
        emit(AgentEvent::Failed(format!(
            "The agent speaks ACP protocol version {}, but Doc Editor supports version 1",
            init.protocol_version
        )));
        return;
    }
    let agent_name = init
        .agent_info
        .as_ref()
        .map(|i| i.title.clone().unwrap_or_else(|| i.name.clone()));
    emit(AgentEvent::Initialized {
        agent_name,
        embedded_context: init.agent_capabilities.prompt_capabilities.embedded_context,
    });
    // Asked to start without its folder's settings: only an agent known to honour that gets
    // a session (fail closed).
    if let Some(req) = require {
        let (name, version) = init.agent_info.as_ref().map_or((None, None), |i| {
            (Some(i.name.as_str()), Some(i.version.as_str()))
        });
        if !req.met_by(name.unwrap_or(""), version) {
            let said = match (name, version) {
                (Some(n), Some(v)) => format!(" (it says it is {n} {v})"),
                _ => " (it didn't say which version it is)".to_owned(),
            };
            emit(AgentEvent::Failed(format!(
                "This version of {} can't be started without the vault's settings{said}. \
                 Update it, or trust the vault's settings, or cancel.",
                req.agent
            )));
            return;
        }
    }
    let auth_methods = auth_methods_info(&init.auth_methods, program);

    // 2. Session in the vault root with the MCP servers, signing in first when the agent
    // requires it.
    loop {
        let request = new_session_request(&cwd, &mcp_servers, meta.as_ref());
        match shared.call("session/new", request, Some(SETUP_TIMEOUT)) {
            Ok(value) => match serde_json::from_value::<acp::NewSessionResponse>(value) {
                Ok(resp) => {
                    *lock(&shared.session_id) = Some(resp.session_id);
                    emit(AgentEvent::SessionReady {
                        mcp_servers: mcp_servers.len(),
                    });
                    break;
                }
                Err(e) => {
                    emit(AgentEvent::Failed(format!(
                        "invalid session/new response: {e}"
                    )));
                    return;
                }
            },
            Err(e) if matches!(e.code, acp::ErrorCode::AuthRequired) => {
                emit(AgentEvent::AuthRequired {
                    methods: auth_methods.clone(),
                    message: e.message.clone(),
                });
                // Wait for the user to pick a sign-in method.
                loop {
                    match commands.recv() {
                        Ok(DriverCmd::Authenticate(method)) => {
                            let params =
                                serde_json::to_value(acp::AuthenticateRequest::new(method))
                                    .unwrap_or(Value::Null);
                            match shared.call("authenticate", params, Some(SETUP_TIMEOUT)) {
                                Ok(_) => break,
                                Err(e) => emit(AgentEvent::AuthRequired {
                                    methods: auth_methods.clone(),
                                    message: format!("Sign-in failed: {}", e.message),
                                }),
                            }
                        }
                        Ok(DriverCmd::Prompt(_)) => {
                            shared.prompting.store(false, Ordering::SeqCst);
                            emit(AgentEvent::TurnEnded {
                                stop_reason: None,
                                error: Some("Sign in to the agent first".into()),
                            });
                        }
                        Err(_) => return,
                    }
                }
            }
            // An agent that can't take the servers still gets a session, without them: they
            // are an extra, never a reason the agent doesn't start. Only when it said so,
            // though, not when it failed another way (it would fail again, or time out again).
            Err(e) if !mcp_servers.is_empty() && !shared.is_dead() && refused_request(&e) => {
                emit(AgentEvent::Log(format!(
                    "The agent refused the session with MCP servers ({}); starting it without",
                    e.message
                )));
                mcp_servers.clear();
            }
            Err(e) => {
                emit(AgentEvent::Failed(format!(
                    "Could not start a session: {}",
                    e.message
                )));
                return;
            }
        }
    }

    // 3. Prompt turns, one at a time.
    while let Ok(cmd) = commands.recv() {
        let DriverCmd::Prompt(blocks) = cmd else {
            continue;
        };
        let Some(session_id) = lock(&shared.session_id).clone() else {
            shared.prompting.store(false, Ordering::SeqCst);
            continue;
        };
        let params = serde_json::to_value(acp::PromptRequest::new(session_id, blocks))
            .unwrap_or(Value::Null);
        let result = shared.call("session/prompt", params, None);
        shared.prompting.store(false, Ordering::SeqCst);
        let event = match result {
            Ok(value) => match serde_json::from_value::<acp::PromptResponse>(value) {
                Ok(resp) => AgentEvent::TurnEnded {
                    stop_reason: Some(resp.stop_reason),
                    error: None,
                },
                Err(e) => AgentEvent::TurnEnded {
                    stop_reason: None,
                    error: Some(format!("invalid session/prompt response: {e}")),
                },
            },
            Err(e) => AgentEvent::TurnEnded {
                stop_reason: None,
                error: Some(e.message),
            },
        };
        emit(event);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_idle_handle_is_alive_without_a_process() {
        let h = super::AgentHandle::idle("agent");
        assert!(h.is_alive());
        assert!(!h.has_session());
        assert!(h.drain_events().is_empty());
        h.kill();
        assert!(!h.is_alive());
    }

    use super::*;

    #[test]
    fn bounded_reader_rejects_oversized_messages() {
        let mut ok = io::Cursor::new(b"{\"a\":1}\nnext".to_vec());
        let mut buf = Vec::new();
        assert_eq!(read_bounded_line(&mut ok, &mut buf, 64).unwrap(), 8);
        assert_eq!(buf, b"{\"a\":1}\n");

        let mut big = io::Cursor::new(vec![b'x'; 100]);
        let mut buf = Vec::new();
        assert!(read_bounded_line(&mut big, &mut buf, 64).is_err());
        assert!(buf.len() <= 65);
    }

    fn editor_tools() -> McpServerSpec {
        McpServerSpec {
            name: "doc-editor".into(),
            command: PathBuf::from("/opt/doc-editor/doc"),
            args: vec!["mcp".into()],
            env: vec![
                (
                    "DOC_EDITOR_ENDPOINT".into(),
                    "/run/doc-editor/api-1.sock".into(),
                ),
                ("DOC_EDITOR_TOKEN".into(), "0123456789abcdef".into()),
            ],
        }
    }

    /// `session/new` lists each server as ACP v1's stdio server: no `type`, the command, its
    /// args, and its variables as name/value pairs; with none, an empty list.
    #[test]
    fn session_new_lists_the_mcp_servers() {
        let cwd = std::env::temp_dir();
        let request = new_session_request(&cwd, &[editor_tools()], None);
        assert_eq!(
            request["mcpServers"],
            json!([{
                "name": "doc-editor",
                "command": "/opt/doc-editor/doc",
                "args": ["mcp"],
                "env": [
                    {"name": "DOC_EDITOR_ENDPOINT", "value": "/run/doc-editor/api-1.sock"},
                    {"name": "DOC_EDITOR_TOKEN", "value": "0123456789abcdef"},
                ],
            }])
        );
        assert_eq!(request["cwd"], json!(cwd));
        assert_eq!(
            new_session_request(&cwd, &[], None)["mcpServers"],
            json!([])
        );
        assert!(request["_meta"].is_null(), "no _meta unless given");
    }

    /// The `_meta` given goes in `session/new` as it is.
    #[test]
    fn session_new_carries_the_meta() {
        let cwd = std::env::temp_dir();
        let skip = crate::without_project_settings(&crate::AgentCommand::new(
            "claude-agent-acp",
            Vec::<String>::new(),
        ))
        .unwrap();
        let request = new_session_request(&cwd, &[], skip.session_meta.as_ref());
        assert_eq!(
            request["_meta"]["claudeCode"]["options"]["settingSources"],
            json!(["user"])
        );
    }

    /// The token is never in a server's `Debug`, nor in what the agent reports back.
    #[test]
    fn mcp_server_variables_are_kept_out_of_debug_and_events() {
        let debug = format!("{:?}", editor_tools());
        assert!(!debug.contains("0123456789abcdef"), "{debug}");
        assert!(debug.contains("DOC_EDITOR_TOKEN=<redacted>"), "{debug}");
    }

    fn shared_with(secrets: &[&str]) -> (Shared, Receiver<AgentEvent>) {
        let (event_tx, event_rx) = mpsc::channel();
        let shared = Shared {
            outgoing: Mutex::new(None),
            next_id: AtomicI64::new(1),
            rpc: Mutex::new(RpcState::default()),
            prompting: AtomicBool::new(false),
            session_id: Mutex::new(None),
            events: Mutex::new(event_tx),
            wake: None,
            wake_pending: AtomicBool::new(false),
            last_stderr: Mutex::new(None),
            stopped_by_user: AtomicBool::new(false),
            secrets: secrets.iter().map(|s| s.to_string()).collect(),
        };
        (shared, event_rx)
    }

    /// A stderr line longer than what is read of it, cut inside the token, keeps none of it,
    /// even when the cut falls within the kept length (the blanks it starts with go).
    #[test]
    fn a_long_stderr_line_cut_inside_the_token_keeps_none_of_it() {
        let token = "0123456789abcdef0123456789abcdef";
        let max = MAX_LOG_LINE * 4;
        let mut line = " ".repeat(max - 20).into_bytes();
        line.extend_from_slice(token.to_uppercase().as_bytes());
        line.extend_from_slice(b" and more\n");
        let mut r = io::Cursor::new(line);
        let mut buf = Vec::new();
        let read = read_capped_line(&mut r, &mut buf, max).unwrap();
        assert!(read > buf.len());
        let secrets = vec![token.to_owned()];
        let logged = stderr_line(&buf, true, &secrets).unwrap();
        assert_eq!(logged, "[redacted]");
        // A whole line is only redacted.
        let whole = format!("starting with {token}, ok");
        assert_eq!(
            stderr_line(whole.as_bytes(), false, &secrets).unwrap(),
            "starting with [redacted], ok"
        );
    }

    /// What can't be redacted never goes out with the secret in it: an update is left out,
    /// a permission request keeps only what answering it needs.
    #[test]
    fn what_cant_be_redacted_is_left_out() {
        // Taking the secret out leaves JSON that doesn't read back.
        assert_eq!(redact_json!(1234u64, &["1234".to_owned()], u64), None);
        assert_eq!(redact_json!(1234u64, &["99".to_owned()], u64), Some(1234));
        let (shared, events) = shared_with(&["agent_message_chunk"]);
        shared.emit(AgentEvent::Update(acp::SessionUpdate::AgentMessageChunk(
            acp::ContentChunk::new(acp::ContentBlock::Text(acp::TextContent::new("hello"))),
        )));
        match events.try_recv().unwrap() {
            AgentEvent::Log(line) => assert_eq!(line, UNREDACTABLE_UPDATE),
            other => panic!("{other:?}"),
        }
        let (shared, events) = shared_with(&["allow_once"]);
        let request = acp::RequestPermissionRequest::new(
            "s1",
            acp::ToolCallUpdate::new(
                "t1",
                acp::ToolCallUpdateFields::new().title("Run allow_once".to_owned()),
            ),
            vec![acp::PermissionOption::new(
                "yes",
                "Allow (allow_once)",
                acp::PermissionOptionKind::AllowOnce,
            )],
        );
        shared.emit(AgentEvent::Request {
            id: acp::RequestId::Number(7),
            request: acp::AgentRequest::RequestPermissionRequest(request),
        });
        let seen = format!("{:?}", events.try_recv().unwrap());
        assert!(!seen.contains("allow_once"), "{seen}");
        assert!(seen.contains("\"s1\"") && seen.contains("\"t1\"") && seen.contains("\"yes\""));
        assert!(seen.contains("Allow ([redacted])"), "{seen}");
    }

    #[test]
    fn only_a_refusal_of_the_servers_starts_the_session_without_them() {
        assert!(refused_request(&acp::Error::invalid_params()));
        assert!(refused_request(&acp::Error::method_not_found()));
        assert!(!refused_request(&rpc_error(
            "agent did not answer `session/new` in time"
        )));
        assert!(!refused_request(&acp::Error::internal_error()));
    }

    #[test]
    fn overlong_stderr_lines_are_cut_and_reading_goes_on() {
        let mut input = vec![b'x'; 100];
        input.extend_from_slice(b"\nnext\n");
        let mut r = io::Cursor::new(input);
        let mut buf = Vec::new();
        assert_eq!(read_capped_line(&mut r, &mut buf, 10).unwrap(), 101);
        assert_eq!(buf, b"xxxxxxxxxx");
        buf.clear();
        assert_eq!(read_capped_line(&mut r, &mut buf, 10).unwrap(), 5);
        assert_eq!(buf, b"next\n");
        buf.clear();
        assert_eq!(read_capped_line(&mut r, &mut buf, 10).unwrap(), 0);
    }

    fn test_options(command: AgentCommand) -> SpawnOptions {
        SpawnOptions {
            command,
            cwd: std::env::temp_dir(),
            path_env: None,
            env: Vec::new(),
            client_name: "test".into(),
            client_version: "0".into(),
            mcp_servers: Vec::new(),
            session_meta: None,
            require_agent: None,
            wake: None,
        }
    }

    /// An editor started from another editor's terminal has that editor's API token; its
    /// agents don't get it. Checked on the command the agent is started with, so the test
    /// never changes this process's environment while other tests spawn processes.
    #[test]
    fn agents_never_inherit_the_editor_api_token() {
        let cmd = agent_command(
            std::path::Path::new("agent"),
            &test_options(AgentCommand::new("agent", ["--acp"])),
        );
        let envs: HashMap<_, _> = cmd.get_envs().collect();
        for name in STRIPPED_ENV {
            assert_eq!(
                envs.get(std::ffi::OsStr::new(name)),
                Some(&None),
                "{name} is not removed from the agent's environment"
            );
        }
    }

    #[cfg(unix)]
    fn process_is_gone(pid: &str) -> bool {
        // A killed process that nobody reaps yet (an orphan in a container without an init
        // that reaps) stays a zombie: that counts as gone.
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => stat
                .rsplit_once(')')
                .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')),
            Err(_) => {
                // No procfs (macOS): ask the kernel.
                let Ok(pid) = pid.parse::<i32>() else {
                    return true;
                };
                // SAFETY: signal 0 only checks that the process exists.
                unsafe { libc::kill(pid, 0) != 0 }
            }
        }
    }

    /// An agent that exits on its own must not leave the helpers it started running: once it
    /// is reaped its group can no longer be signalled, so a later Stop could not reach them.
    #[cfg(unix)]
    #[test]
    fn helpers_an_agent_started_stop_when_it_exits() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("helper.pid");
        let script = format!(
            "sleep 30 </dev/null >/dev/null 2>&1 & echo $! > '{}'; exit 0",
            pid_file.display()
        );
        let handle = AgentHandle::spawn(test_options(AgentCommand::new(
            "sh",
            ["-c".to_string(), script],
        )))
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !handle
            .drain_events()
            .iter()
            .any(|e| matches!(e, AgentEvent::Exited { .. }))
        {
            assert!(Instant::now() < deadline, "the agent never exited");
            thread::sleep(Duration::from_millis(20));
        }
        let helper = std::fs::read_to_string(&pid_file).unwrap();
        let helper = helper.trim();
        assert!(!helper.is_empty());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !process_is_gone(helper) {
            if Instant::now() >= deadline {
                // Don't leave it behind for the rest of the test run.
                let _ = Command::new("kill").args(["-9", helper]).status();
                panic!("the agent's helper process {helper} outlived the agent");
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// An agent that never reads its stdin: writes to it must not block the caller (the UI
    /// thread), and stopping it must not wait for the full pipe.
    #[cfg(unix)]
    #[test]
    fn a_full_stdin_pipe_blocks_neither_answers_nor_kill() {
        let handle = AgentHandle::spawn(SpawnOptions {
            command: AgentCommand::new("sleep", ["30"]),
            cwd: std::env::temp_dir(),
            path_env: None,
            env: Vec::new(),
            client_name: "test".into(),
            client_version: "0".into(),
            mcp_servers: Vec::new(),
            session_meta: None,
            require_agent: None,
            wake: None,
        })
        .unwrap();
        let (done_tx, done_rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            // Far more than any pipe buffer (64 KiB on Linux, 16 KiB on macOS).
            let big = "x".repeat(1024 * 1024);
            for i in 0..4 {
                handle.respond_read(acp::RequestId::Number(i), Ok(big.clone()));
            }
            let _ = done_tx.send("answered");
            handle.kill();
            let _ = done_tx.send("killed");
            // The reader reports the exit once the killed agent's stdout closes.
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                if handle
                    .drain_events()
                    .iter()
                    .any(|e| matches!(e, AgentEvent::Exited { .. }))
                {
                    let _ = done_tx.send("exited");
                    return;
                }
                thread::sleep(Duration::from_millis(20));
            }
        });
        let wait = Duration::from_secs(10);
        assert_eq!(
            done_rx.recv_timeout(wait),
            Ok("answered"),
            "an answer blocked"
        );
        assert_eq!(done_rx.recv_timeout(wait), Ok("killed"), "kill blocked");
        assert_eq!(
            done_rx.recv_timeout(wait),
            Ok("exited"),
            "the agent kept running"
        );
        worker.join().unwrap();
    }
}
