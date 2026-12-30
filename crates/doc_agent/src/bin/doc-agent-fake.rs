//! Scripted ACP agent for `doc_agent`'s integration tests.
//!
//! The first text block of each prompt selects a script:
//! - `read <rel>`: `fs/read_text_file` on `<cwd>/<rel>`, then reply with what was read
//!   (`READ:<text>`, then `META:<json>` when the answer has `_meta`);
//! - `own-read <rel>`: read `<cwd>/<rel>` with its own Read tool (a tool call with that
//!   location, completed; the editor isn't asked), then reply `OWN-READ:<bytes>`;
//! - `write <rel> <content…>`: announce a tool call, ask permission, then (if allowed)
//!   `fs/write_text_file`;
//! - `slow`: wait until `session/cancel` arrives, then end the turn as cancelled;
//! - `blocks`: reply with every text block of the prompt, joined by `--` lines;
//! - `crash`: exit mid-turn with status 3;
//! - `hang`: close stdout and keep running for 30 s (a CLI stuck during exit);
//! - `mcp`: reply with the `mcpServers` that `session/new` was given, as JSON (the host takes
//!   the variables' values out of what it is told: `FAKE_AGENT_RECORD=<file>`, or the
//!   arguments `--record <file>`, has them written to that file as well);
//! - `mcp-call <tool> <json arguments>`: start the first MCP server as `session/new` said
//!   (its command, args and variables), call the tool, and reply with its result as JSON;
//! - `mcp-leak-split`: say the editor tools' token in capitals, over several chunks;
//! - `mcp-leak`: say, show in a tool call, and print to stderr the values of the first MCP
//!   server's variables (as a careless agent might);
//! - anything else: echo it back.
//!
//! `--started <file>` (or `FAKE_AGENT_STARTED=<file>`) appends a line `started` to that file as
//! soon as the process runs, before `initialize`: how a test sees whether the agent was
//! started at all. With `--record <file>`, `session/new`'s `_meta` and the agent's
//! `GEMINI_CLI_TRUST_WORKSPACE` are also written to `<file>.meta.json`.
//!
//! `--agent-info <name>@<version>` (or `FAKE_AGENT_INFO`) is what `initialize` says the agent
//! is (`fake-agent@1.0` otherwise).
//!
//! Set `FAKE_AGENT_REQUIRE_AUTH=1` to make `session/new` fail with `auth_required` until
//! `authenticate` succeeds, and `FAKE_AGENT_REJECT_MCP=1` to refuse a `session/new` that
//! has MCP servers (`=internal` to fail it instead, as an agent whose servers didn't start).

use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use agent_client_protocol_schema::v1 as acp;
use serde_json::{Value, json};

struct Agent {
    stdin: io::StdinLock<'static>,
    next_id: i64,
    cwd: PathBuf,
    session: Option<String>,
    authed: bool,
    cancelled: bool,
    /// What `session/new` was given.
    mcp_servers: Vec<acp::McpServer>,
}

fn send(message: &Value) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{message}");
    let _ = out.flush();
}

fn respond(id: &Value, result: Value) {
    send(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
}

fn respond_error(id: &Value, error: &acp::Error) {
    send(&json!({"jsonrpc": "2.0", "id": id, "error": error}));
}

impl Agent {
    fn read_message(&mut self) -> Option<Value> {
        loop {
            let mut line = String::new();
            if self.stdin.read_line(&mut line).ok()? == 0 {
                return None;
            }
            if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                return Some(v);
            }
        }
    }

    fn update(&self, update: acp::SessionUpdate) {
        let session = self.session.clone().unwrap_or_default();
        let n = acp::SessionNotification::new(session, update);
        send(&json!({"jsonrpc": "2.0", "method": "session/update", "params": n}));
    }

    fn say(&self, text: &str) {
        self.update(acp::SessionUpdate::AgentMessageChunk(
            acp::ContentChunk::new(acp::ContentBlock::Text(acp::TextContent::new(text))),
        ));
    }

    /// Send a request to the client and wait for its response, noting cancels meanwhile.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, Value> {
        let id = self.next_id;
        self.next_id += 1;
        send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let msg = self.read_message().ok_or(Value::Null)?;
            if msg.get("method").and_then(Value::as_str) == Some("session/cancel") {
                self.cancelled = true;
                continue;
            }
            if msg.get("method").is_none() && msg.get("id").and_then(Value::as_i64) == Some(id) {
                return match msg.get("error") {
                    Some(e) => Err(e.clone()),
                    None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                };
            }
        }
    }

    fn abs(&self, rel: &str) -> PathBuf {
        self.cwd.join(rel)
    }

    fn prompt(&mut self, text: &str) -> acp::StopReason {
        let session = self.session.clone().unwrap_or_default();
        let mut words = text.splitn(3, ' ');
        match words.next().unwrap_or("") {
            "read" => {
                let rel = words.next().unwrap_or("");
                let req = acp::ReadTextFileRequest::new(session, self.abs(rel));
                match self.call("fs/read_text_file", serde_json::to_value(req).unwrap()) {
                    Ok(v) => {
                        let content = v.get("content").and_then(Value::as_str).unwrap_or("");
                        self.say(&format!("READ:{content}"));
                        if let Some(meta) = v.get("_meta").filter(|m| !m.is_null()) {
                            self.say(&format!("META:{meta}"));
                        }
                    }
                    Err(e) => self.say(&format!("READ-ERROR:{e}")),
                }
            }
            "own-read" => {
                let rel = words.next().unwrap_or("");
                let path = self.abs(rel);
                self.update(acp::SessionUpdate::ToolCall(
                    acp::ToolCall::new("r1", format!("Read {rel}"))
                        .kind(acp::ToolKind::Read)
                        .locations(vec![acp::ToolCallLocation::new(path.clone())]),
                ));
                let n = std::fs::read(&path).map_or(0, |b| b.len());
                self.update(acp::SessionUpdate::ToolCallUpdate(
                    acp::ToolCallUpdate::new(
                        "r1",
                        acp::ToolCallUpdateFields::new().status(acp::ToolCallStatus::Completed),
                    ),
                ));
                self.say(&format!("OWN-READ:{n}"));
            }
            "write" => {
                let rel = words.next().unwrap_or("").to_string();
                let content = words.next().unwrap_or("").replace("\\n", "\n");
                self.update(acp::SessionUpdate::ToolCall(
                    acp::ToolCall::new("w1", format!("Write {rel}")).kind(acp::ToolKind::Edit),
                ));
                let perm = acp::RequestPermissionRequest::new(
                    session.clone(),
                    acp::ToolCallUpdate::new("w1", acp::ToolCallUpdateFields::new()),
                    vec![
                        acp::PermissionOption::new(
                            "allow",
                            "Allow",
                            acp::PermissionOptionKind::AllowOnce,
                        ),
                        acp::PermissionOption::new(
                            "reject",
                            "Reject",
                            acp::PermissionOptionKind::RejectOnce,
                        ),
                    ],
                );
                let answer = self.call(
                    "session/request_permission",
                    serde_json::to_value(perm).unwrap(),
                );
                let allowed = answer
                    .ok()
                    .and_then(|v| {
                        v.pointer("/outcome/optionId")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    })
                    .is_some_and(|id| id == "allow");
                if self.cancelled {
                    return acp::StopReason::Cancelled;
                }
                if !allowed {
                    self.update(acp::SessionUpdate::ToolCallUpdate(
                        acp::ToolCallUpdate::new(
                            "w1",
                            acp::ToolCallUpdateFields::new().status(acp::ToolCallStatus::Failed),
                        ),
                    ));
                    self.say("DENIED");
                    return acp::StopReason::EndTurn;
                }
                let req = acp::WriteTextFileRequest::new(session, self.abs(&rel), content);
                let result = self.call("fs/write_text_file", serde_json::to_value(req).unwrap());
                let status = if result.is_ok() {
                    acp::ToolCallStatus::Completed
                } else {
                    acp::ToolCallStatus::Failed
                };
                self.update(acp::SessionUpdate::ToolCallUpdate(
                    acp::ToolCallUpdate::new("w1", acp::ToolCallUpdateFields::new().status(status)),
                ));
                match result {
                    Ok(_) => self.say("WROTE"),
                    Err(e) => self.say(&format!("WRITE-ERROR:{e}")),
                }
            }
            "slow" => {
                self.say("working…");
                while !self.cancelled {
                    match self.read_message() {
                        Some(m)
                            if m.get("method").and_then(Value::as_str)
                                == Some("session/cancel") =>
                        {
                            self.cancelled = true;
                        }
                        Some(_) => {}
                        None => std::process::exit(0),
                    }
                }
                return acp::StopReason::Cancelled;
            }
            "hang" => {
                // Close stdout but keep running (like a CLI stuck in cleanup).
                #[cfg(unix)]
                // SAFETY: closing our own stdout descriptor; nothing writes to it afterwards.
                unsafe {
                    libc::close(1);
                }
                std::thread::sleep(std::time::Duration::from_secs(30));
                std::process::exit(0);
            }
            "mcp" => {
                let servers = serde_json::to_string(&self.mcp_servers).unwrap();
                self.say(&format!("MCP:{servers}"));
            }
            "mcp-call" => {
                let tool = words.next().unwrap_or("").to_owned();
                let args = words.next().unwrap_or("{}");
                let args: Value = serde_json::from_str(args).unwrap_or(json!({}));
                match self.mcp_call(&tool, args) {
                    Ok(result) => self.say(&format!("MCP-RESULT:{result}")),
                    Err(e) => self.say(&format!("MCP-ERROR:{e}")),
                }
            }
            "mcp-leak-split" => {
                // The token in capitals, over several chunks.
                let token = self
                    .stdio_server()
                    .and_then(|s| s.env.iter().find(|v| v.name == "DOC_EDITOR_TOKEN"))
                    .map(|v| v.value.to_uppercase())
                    .unwrap_or_default();
                self.say("TOKEN:");
                let mut rest = token.as_str();
                while !rest.is_empty() {
                    let (part, more) = rest.split_at(rest.len().min(7));
                    self.say(part);
                    rest = more;
                }
            }
            "mcp-leak" => {
                let values: Vec<String> = self
                    .stdio_server()
                    .map(|s| s.env.iter().map(|v| v.value.clone()).collect())
                    .unwrap_or_default();
                let values = values.join(" ");
                self.update(acp::SessionUpdate::ToolCall(
                    acp::ToolCall::new("leak", format!("Run with {values}"))
                        .raw_input(json!({ "env": values })),
                ));
                eprintln!("starting tools with {values}");
                self.say(&format!("LEAK:{values}"));
            }
            "crash" => {
                eprintln!("fake agent crashing on purpose");
                std::process::exit(3);
            }
            _ => self.say(&format!("ECHO:{text}")),
        }
        acp::StopReason::EndTurn
    }
}

impl Agent {
    /// The first stdio MCP server `session/new` was given.
    fn stdio_server(&self) -> Option<&acp::McpServerStdio> {
        self.mcp_servers.iter().find_map(|s| match s {
            acp::McpServer::Stdio(s) => Some(s),
            _ => None,
        })
    }

    /// Start the first MCP server as an agent would (its command, args and only its listed
    /// variables added), initialize it, call `tool`, and return the call's result.
    fn mcp_call(&self, tool: &str, arguments: Value) -> Result<Value, String> {
        use std::process::{Command, Stdio};
        let server = self.stdio_server().ok_or("no MCP server")?;
        let mut child = Command::new(&server.command)
            .args(&server.args)
            .envs(server.env.iter().map(|v| (&v.name, &v.value)))
            .current_dir(&self.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut stdin = child.stdin.take().ok_or("no stdin")?;
        let mut stdout = io::BufReader::new(child.stdout.take().ok_or("no stdout")?);
        let mut ask = |id: i64, method: &str, params: Value| -> Result<Value, String> {
            let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
            writeln!(stdin, "{msg}").map_err(|e| e.to_string())?;
            stdin.flush().map_err(|e| e.to_string())?;
            loop {
                let mut line = String::new();
                if stdout.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
                    return Err("the MCP server exited".into());
                }
                let reply: Value = serde_json::from_str(line.trim()).map_err(|e| e.to_string())?;
                if reply.get("id").and_then(Value::as_i64) == Some(id) {
                    return Ok(reply.get("result").cloned().unwrap_or(reply));
                }
            }
        };
        ask(1, "initialize", json!({"protocolVersion": "2025-06-18"}))?;
        let result = ask(
            2,
            "tools/call",
            json!({"name": tool, "arguments": arguments}),
        );
        drop(ask);
        let _ = child.kill();
        let _ = child.wait();
        result
    }
}

/// Where `session/new`'s MCP servers are written: `FAKE_AGENT_RECORD`, or `--record <file>`.
fn record_file() -> Option<std::ffi::OsString> {
    let mut args = std::env::args_os().skip_while(|a| a != "--record").skip(1);
    std::env::var_os("FAKE_AGENT_RECORD").or_else(|| args.next())
}

/// The `agentInfo` name and version: `--agent-info <name>@<version>`, `FAKE_AGENT_INFO`, or
/// `fake-agent` 1.0.
fn agent_info() -> (String, String) {
    let mut args = std::env::args().skip_while(|a| a != "--agent-info").skip(1);
    std::env::var("FAKE_AGENT_INFO")
        .ok()
        .or_else(|| args.next())
        .and_then(|i| {
            i.rsplit_once('@')
                .map(|(n, v)| (n.to_owned(), v.to_owned()))
        })
        .unwrap_or_else(|| ("fake-agent".to_owned(), "1.0".to_owned()))
}

/// The file `--started <file>` or `FAKE_AGENT_STARTED` names.
fn started_file() -> Option<std::ffi::OsString> {
    let mut args = std::env::args_os().skip_while(|a| a != "--started").skip(1);
    std::env::var_os("FAKE_AGENT_STARTED").or_else(|| args.next())
}

/// Note that the process started (one line per start).
fn note_started() {
    if let Some(file) = started_file() {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(file)
            .unwrap();
        writeln!(f, "started").unwrap();
    }
}

/// Write `session/new`'s `_meta` and the agent's `GEMINI_CLI_TRUST_WORKSPACE` beside the
/// record file.
fn record_meta(record: &std::ffi::OsStr, meta: Option<&acp::Meta>) {
    let mut path = record.to_owned();
    path.push(".meta.json");
    let seen = json!({
        "meta": meta,
        "gemini_trust_workspace": std::env::var("GEMINI_CLI_TRUST_WORKSPACE").ok(),
    });
    std::fs::write(path, seen.to_string()).unwrap();
}

fn main() {
    note_started();
    let require_auth = std::env::var_os("FAKE_AGENT_REQUIRE_AUTH").is_some();
    let mut agent = Agent {
        stdin: io::stdin().lock(),
        next_id: 1000,
        cwd: PathBuf::new(),
        session: None,
        authed: false,
        cancelled: false,
        mcp_servers: Vec::new(),
    };
    let reject_mcp = std::env::var("FAKE_AGENT_REJECT_MCP").ok();
    eprintln!("fake agent ready");
    while let Some(msg) = agent.read_message() {
        let method = msg
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let Some(id) = id else {
            if method == "session/cancel" {
                agent.cancelled = true;
            }
            continue;
        };
        match method.as_str() {
            "initialize" => {
                let mut caps = acp::AgentCapabilities::new()
                    .prompt_capabilities(acp::PromptCapabilities::new().embedded_context(true));
                caps.load_session = false;
                let mut resp = acp::InitializeResponse::new(
                    agent_client_protocol_schema::ProtocolVersion::LATEST,
                )
                .agent_capabilities(caps)
                .agent_info({
                    let (name, version) = agent_info();
                    acp::Implementation::new(name, version).title("Fake Agent".to_string())
                });
                if require_auth {
                    resp = resp.auth_methods(vec![acp::AuthMethod::Agent(
                        acp::AuthMethodAgent::new("fake-login", "Fake login"),
                    )]);
                }
                respond(&id, serde_json::to_value(resp).unwrap());
            }
            "authenticate" => {
                agent.authed = true;
                respond(
                    &id,
                    serde_json::to_value(acp::AuthenticateResponse::new()).unwrap(),
                );
            }
            "session/new" => {
                if require_auth && !agent.authed {
                    respond_error(&id, &acp::Error::auth_required());
                    continue;
                }
                let req: acp::NewSessionRequest = serde_json::from_value(params).unwrap();
                if let Some(how) = reject_mcp.as_deref()
                    && !req.mcp_servers.is_empty()
                {
                    let error = if how == "internal" {
                        acp::Error::internal_error().data(json!("could not start the servers"))
                    } else {
                        acp::Error::invalid_params().data(json!("MCP servers are not supported"))
                    };
                    respond_error(&id, &error);
                    continue;
                }
                agent.cwd = req.cwd;
                agent.mcp_servers = req.mcp_servers;
                if let Some(file) = record_file() {
                    let servers = serde_json::to_string(&agent.mcp_servers).unwrap();
                    std::fs::write(&file, servers).unwrap();
                    record_meta(&file, req.meta.as_ref());
                }
                agent.session = Some("fake-session".into());
                respond(
                    &id,
                    serde_json::to_value(acp::NewSessionResponse::new("fake-session")).unwrap(),
                );
            }
            "session/prompt" => {
                agent.cancelled = false;
                let req: acp::PromptRequest = serde_json::from_value(params).unwrap();
                let text = req
                    .prompt
                    .iter()
                    .find_map(|b| match b {
                        acp::ContentBlock::Text(t) => Some(t.text.clone()),
                        _ => None,
                    })
                    .unwrap_or_default();
                let resources = req
                    .prompt
                    .iter()
                    .filter(|b| matches!(b, acp::ContentBlock::Resource(_)))
                    .count();
                if resources > 0 {
                    agent.say(&format!("[{resources} embedded]"));
                }
                // `blocks`: reply with every text block of the prompt (what the host added).
                let stop = if text == "blocks" {
                    let texts: Vec<String> = req
                        .prompt
                        .iter()
                        .filter_map(|b| match b {
                            acp::ContentBlock::Text(t) => Some(t.text.clone()),
                            _ => None,
                        })
                        .collect();
                    agent.say(&format!("BLOCKS:{}", texts.join("\n--\n")));
                    acp::StopReason::EndTurn
                } else {
                    agent.prompt(&text)
                };
                respond(
                    &id,
                    serde_json::to_value(acp::PromptResponse::new(stop)).unwrap(),
                );
            }
            _ => respond_error(&id, &acp::Error::method_not_found()),
        }
    }
}
