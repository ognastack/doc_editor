//! Scripted ACP agent for `doc_agent`'s integration tests.
//!
//! The first text block of each prompt selects a script:
//! - `read <rel>`: `fs/read_text_file` on `<cwd>/<rel>`, then reply with what was read;
//! - `write <rel> <content…>`: announce a tool call, ask permission, then (if allowed)
//!   `fs/write_text_file`;
//! - `slow`: wait until `session/cancel` arrives, then end the turn as cancelled;
//! - `crash`: exit mid-turn with status 3;
//! - `hang`: close stdout and keep running for 30 s (a CLI stuck during exit);
//! - anything else: echo it back.
//!
//! Set `FAKE_AGENT_REQUIRE_AUTH=1` to make `session/new` fail with `auth_required` until
//! `authenticate` succeeds.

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
                    }
                    Err(e) => self.say(&format!("READ-ERROR:{e}")),
                }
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
            "crash" => {
                eprintln!("fake agent crashing on purpose");
                std::process::exit(3);
            }
            _ => self.say(&format!("ECHO:{text}")),
        }
        acp::StopReason::EndTurn
    }
}

fn main() {
    let require_auth = std::env::var_os("FAKE_AGENT_REQUIRE_AUTH").is_some();
    let mut agent = Agent {
        stdin: io::stdin().lock(),
        next_id: 1000,
        cwd: PathBuf::new(),
        session: None,
        authed: false,
        cancelled: false,
    };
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
                .agent_info(
                    acp::Implementation::new("fake-agent", "1.0").title("Fake Agent".to_string()),
                );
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
                agent.cwd = req.cwd;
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
                let stop = agent.prompt(&text);
                respond(
                    &id,
                    serde_json::to_value(acp::PromptResponse::new(stop)).unwrap(),
                );
            }
            _ => respond_error(&id, &acp::Error::method_not_found()),
        }
    }
}
