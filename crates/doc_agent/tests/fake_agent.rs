//! End-to-end tests against the scripted `doc-agent-fake` ACP agent.

use std::path::Path;
use std::time::{Duration, Instant};

use doc_agent::{AgentCommand, AgentEvent, AgentHandle, McpServerSpec, SpawnOptions, acp};

fn spawn(cwd: &Path, env: Vec<(&str, &str)>) -> AgentHandle {
    spawn_with_mcp(cwd, env, Vec::new())
}

fn spawn_with_mcp(cwd: &Path, env: Vec<(&str, &str)>, mcp: Vec<McpServerSpec>) -> AgentHandle {
    AgentHandle::spawn(SpawnOptions {
        command: AgentCommand::new(env!("CARGO_BIN_EXE_doc-agent-fake"), Vec::<String>::new()),
        cwd: cwd.to_path_buf(),
        path_env: None,
        env: env.into_iter().map(|(k, v)| (k.into(), v.into())).collect(),
        client_name: "doc-editor-test".into(),
        client_version: "0.0.0".into(),
        mcp_servers: mcp,
        session_meta: None,
        require_agent: None,
        wake: None,
    })
    .expect("spawn fake agent")
}

/// Event reader that keeps events it has not consumed yet (a drained batch can hold several).
struct Events<'a> {
    h: &'a AgentHandle,
    queue: std::collections::VecDeque<AgentEvent>,
    seen: Vec<String>,
}

impl<'a> Events<'a> {
    fn new(h: &'a AgentHandle) -> Self {
        Self {
            h,
            queue: Default::default(),
            seen: Vec::new(),
        }
    }

    /// Next event matching `pred` (earlier non-matching events are recorded in `seen`).
    fn wait_for(&mut self, mut pred: impl FnMut(&AgentEvent) -> bool) -> AgentEvent {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            while let Some(ev) = self.queue.pop_front() {
                if pred(&ev) {
                    return ev;
                }
                self.seen.push(format!("{ev:?}"));
            }
            assert!(
                Instant::now() < deadline,
                "timed out; events seen: {:#?}",
                self.seen
            );
            self.queue.extend(self.h.drain_events());
            if self.queue.is_empty() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

fn ready<'a>(h: &'a AgentHandle) -> Events<'a> {
    let mut ev = Events::new(h);
    match ev.wait_for(|e| matches!(e, AgentEvent::Initialized { .. })) {
        AgentEvent::Initialized {
            agent_name,
            embedded_context,
        } => {
            assert_eq!(agent_name.as_deref(), Some("Fake Agent"));
            assert!(embedded_context);
        }
        _ => unreachable!(),
    }
    ev.wait_for(|e| matches!(e, AgentEvent::SessionReady { .. }));
    ev
}

fn text(t: &str) -> Vec<acp::ContentBlock> {
    vec![acp::ContentBlock::Text(acp::TextContent::new(t))]
}

fn is_chunk(e: &AgentEvent, expected: &str) -> bool {
    matches!(e, AgentEvent::Update(acp::SessionUpdate::AgentMessageChunk(c))
        if matches!(&c.content, acp::ContentBlock::Text(t) if t.text == expected))
}

#[test]
fn read_requests_are_answered_by_the_host() {
    let dir = tempfile::TempDir::new().unwrap();
    let h = spawn(dir.path(), vec![]);
    let mut ev = ready(&h);
    assert!(h.prompt(text("read Note.md")));
    assert!(!h.prompt(text("second")), "one turn at a time");

    let AgentEvent::Request { id, request } =
        ev.wait_for(|e| matches!(e, AgentEvent::Request { .. }))
    else {
        unreachable!()
    };
    let acp::AgentRequest::ReadTextFileRequest(req) = request else {
        panic!("expected a read request");
    };
    assert_eq!(req.path, dir.path().join("Note.md"));
    h.respond_read(id, Ok("hello from the editor".into()));

    ev.wait_for(|e| is_chunk(e, "READ:hello from the editor"));
    match ev.wait_for(|e| matches!(e, AgentEvent::TurnEnded { .. })) {
        AgentEvent::TurnEnded { stop_reason, error } => {
            assert_eq!(stop_reason, Some(acp::StopReason::EndTurn));
            assert!(error.is_none());
        }
        _ => unreachable!(),
    }
    assert!(!h.is_prompting());
}

#[test]
fn writes_wait_for_permission_and_honour_rejection() {
    let dir = tempfile::TempDir::new().unwrap();
    let h = spawn(dir.path(), vec![]);
    let mut ev = ready(&h);

    // Allowed: permission → write request with the content
    assert!(h.prompt(text("write Plan.md line one\\nline two")));
    let AgentEvent::Request { id, request } =
        ev.wait_for(|e| matches!(e, AgentEvent::Request { .. }))
    else {
        unreachable!()
    };
    let acp::AgentRequest::RequestPermissionRequest(perm) = request else {
        panic!("expected a permission request");
    };
    assert_eq!(perm.options.len(), 2);
    h.respond_permission(id, Some(perm.options[0].option_id.clone()));
    let AgentEvent::Request { id, request } =
        ev.wait_for(|e| matches!(e, AgentEvent::Request { .. }))
    else {
        unreachable!()
    };
    let acp::AgentRequest::WriteTextFileRequest(write) = request else {
        panic!("expected a write request");
    };
    assert_eq!(write.path, dir.path().join("Plan.md"));
    assert_eq!(write.content, "line one\nline two");
    h.respond_write(id, Ok(()));
    ev.wait_for(|e| is_chunk(e, "WROTE"));
    ev.wait_for(|e| matches!(e, AgentEvent::TurnEnded { .. }));

    // Rejected: no write request follows
    assert!(h.prompt(text("write Plan.md nope")));
    let AgentEvent::Request { id, request } =
        ev.wait_for(|e| matches!(e, AgentEvent::Request { .. }))
    else {
        unreachable!()
    };
    let acp::AgentRequest::RequestPermissionRequest(perm) = request else {
        panic!("expected a permission request");
    };
    h.respond_permission(id, Some(perm.options[1].option_id.clone()));
    ev.wait_for(|e| {
        assert!(
            !matches!(e, AgentEvent::Request { .. }),
            "no write after rejection"
        );
        is_chunk(e, "DENIED")
    });
}

#[test]
fn cancel_ends_the_turn_as_cancelled() {
    let dir = tempfile::TempDir::new().unwrap();
    let h = spawn(dir.path(), vec![]);
    let mut ev = ready(&h);
    assert!(h.prompt(text("slow")));
    ev.wait_for(|e| is_chunk(e, "working…"));
    h.cancel();
    match ev.wait_for(|e| matches!(e, AgentEvent::TurnEnded { .. })) {
        AgentEvent::TurnEnded { stop_reason, .. } => {
            assert_eq!(stop_reason, Some(acp::StopReason::Cancelled));
        }
        _ => unreachable!(),
    }
}

#[test]
fn a_crash_mid_turn_reports_one_exit_with_the_reason() {
    let dir = tempfile::TempDir::new().unwrap();
    let h = spawn(dir.path(), vec![]);
    let mut ev = ready(&h);
    assert!(h.prompt(text("crash")));
    match ev.wait_for(|e| matches!(e, AgentEvent::Exited { .. } | AgentEvent::TurnEnded { .. })) {
        AgentEvent::Exited { message } => {
            assert!(message.contains("status 3"), "{message}");
            assert!(
                message.contains("crashing on purpose"),
                "stderr reason quoted: {message}"
            );
        }
        other => panic!("a dead agent must not also report a failed turn: {other:?}"),
    }
    assert!(
        ev.seen.iter().any(|e| e.contains("crashing on purpose")),
        "stderr is captured"
    );
    assert!(!h.is_alive());
    assert!(!h.prompt(text("anything")));
}

#[test]
fn stopping_an_agent_that_hangs_after_closing_stdout_never_blocks() {
    let dir = tempfile::TempDir::new().unwrap();
    let h = spawn(dir.path(), vec![]);
    let mut ev = ready(&h);
    assert!(h.prompt(text("hang")));
    // The agent closed stdout but keeps running; the reader is now reaping it.
    std::thread::sleep(Duration::from_millis(200));
    let start = Instant::now();
    h.kill();
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "kill() must not block"
    );
    match ev.wait_for(|e| matches!(e, AgentEvent::Exited { .. })) {
        AgentEvent::Exited { message } => assert_eq!(message, "Agent stopped"),
        _ => unreachable!(),
    }
    assert!(!h.prompt(text("anything")));
}

#[test]
fn requests_after_the_agent_stops_fail_immediately() {
    let dir = tempfile::TempDir::new().unwrap();
    let h = spawn(dir.path(), vec![]);
    let _ev = ready(&h);
    h.kill();
    assert!(!h.is_alive());
    assert!(
        !h.prompt(text("hi")),
        "no turn can start on a stopped agent"
    );
}

#[test]
fn agents_requiring_sign_in_start_after_authenticate() {
    let dir = tempfile::TempDir::new().unwrap();
    let h = spawn(dir.path(), vec![("FAKE_AGENT_REQUIRE_AUTH", "1")]);
    let mut ev = Events::new(&h);
    match ev.wait_for(|e| matches!(e, AgentEvent::AuthRequired { .. })) {
        AgentEvent::AuthRequired { methods, .. } => {
            assert_eq!(methods.len(), 1);
            assert_eq!(methods[0].id, "fake-login");
        }
        _ => unreachable!(),
    }
    assert!(!h.prompt(text("too early")));
    h.authenticate("fake-login");
    ev.wait_for(|e| matches!(e, AgentEvent::SessionReady { .. }));
    assert!(h.prompt(text("hi")));
    ev.wait_for(|e| is_chunk(e, "ECHO:hi"));
}

#[test]
fn missing_programs_fail_to_spawn_with_a_clear_error() {
    let dir = tempfile::TempDir::new().unwrap();
    let err = AgentHandle::spawn(SpawnOptions {
        command: AgentCommand::new("definitely-not-an-installed-agent", Vec::<String>::new()),
        cwd: dir.path().to_path_buf(),
        path_env: None,
        env: Vec::new(),
        client_name: "t".into(),
        client_version: "0".into(),
        mcp_servers: Vec::new(),
        session_meta: None,
        require_agent: None,
        wake: None,
    })
    .err()
    .expect("spawn must fail");
    assert!(err.to_string().contains("was not found on PATH"));
}

/// The editor's own tools, as the Agent panel passes them (the token is made up).
fn editor_tools() -> McpServerSpec {
    McpServerSpec {
        name: "doc-editor".into(),
        command: "/opt/doc-editor/doc".into(),
        args: vec!["mcp".into()],
        env: vec![
            (
                "DOC_EDITOR_ENDPOINT".into(),
                "/run/doc-editor/api-test.sock".into(),
            ),
            ("DOC_EDITOR_TOKEN".into(), "f00dfeedf00dfeedf00dfeed".into()),
        ],
    }
}

/// The text of the agent's next message chunk.
fn next_chunk(ev: &mut Events<'_>) -> String {
    match ev.wait_for(|e| {
        matches!(
            e,
            AgentEvent::Update(acp::SessionUpdate::AgentMessageChunk(_))
        )
    }) {
        AgentEvent::Update(acp::SessionUpdate::AgentMessageChunk(c)) => match c.content {
            acp::ContentBlock::Text(t) => t.text,
            other => panic!("not text: {other:?}"),
        },
        _ => unreachable!(),
    }
}

/// `session/new` carries the MCP servers the host asked for, as the agent reads them: a stdio
/// server with its command, `["mcp"]` and the variables; without any, an empty list.
#[test]
fn session_new_carries_the_mcp_servers() {
    let dir = tempfile::TempDir::new().unwrap();
    let record = dir.path().join("servers.json");
    let h = spawn_with_mcp(
        dir.path(),
        vec![("FAKE_AGENT_RECORD", record.to_str().unwrap())],
        vec![editor_tools()],
    );
    let mut ev = Events::new(&h);
    match ev.wait_for(|e| matches!(e, AgentEvent::SessionReady { .. })) {
        AgentEvent::SessionReady { mcp_servers } => assert_eq!(mcp_servers, 1),
        _ => unreachable!(),
    }
    let servers: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&record).unwrap()).unwrap();
    assert_eq!(
        servers,
        serde_json::json!([{
            "name": "doc-editor",
            "command": "/opt/doc-editor/doc",
            "args": ["mcp"],
            "env": [
                {"name": "DOC_EDITOR_ENDPOINT", "value": "/run/doc-editor/api-test.sock"},
                {"name": "DOC_EDITOR_TOKEN", "value": "f00dfeedf00dfeedf00dfeed"},
            ],
        }])
    );
    // What the agent says of them back has the values taken out.
    assert!(h.prompt(text("mcp")));
    let said = next_chunk(&mut ev);
    assert!(
        said.contains(r#"{"name":"DOC_EDITOR_TOKEN","value":"[redacted]"}"#),
        "{said}"
    );

    let h = spawn(dir.path(), vec![]);
    let mut ev = Events::new(&h);
    match ev.wait_for(|e| matches!(e, AgentEvent::SessionReady { .. })) {
        AgentEvent::SessionReady { mcp_servers } => assert_eq!(mcp_servers, 0),
        _ => unreachable!(),
    }
    assert!(h.prompt(text("mcp")));
    assert_eq!(next_chunk(&mut ev), "MCP:[]");
}

/// An agent that refuses a session with MCP servers still starts, without them, and the log
/// says so (without the token).
#[test]
fn an_agent_that_refuses_mcp_servers_starts_without_them() {
    let dir = tempfile::TempDir::new().unwrap();
    let h = spawn_with_mcp(
        dir.path(),
        vec![("FAKE_AGENT_REJECT_MCP", "1")],
        vec![editor_tools()],
    );
    let mut ev = Events::new(&h);
    let note = ev.wait_for(|e| matches!(e, AgentEvent::Log(l) if l.contains("MCP servers")));
    assert!(!format!("{note:?}").contains("f00dfeed"));
    match ev.wait_for(|e| matches!(e, AgentEvent::SessionReady { .. })) {
        AgentEvent::SessionReady { mcp_servers } => assert_eq!(mcp_servers, 0),
        _ => unreachable!(),
    }
    assert!(h.prompt(text("mcp")));
    assert_eq!(next_chunk(&mut ev), "MCP:[]");
}

/// An agent that fails a session with servers some other way than refusing them doesn't get
/// one without: it would fail again (or keep the user waiting again, when it timed out).
#[test]
fn an_agent_that_fails_with_mcp_servers_is_not_retried_without_them() {
    let dir = tempfile::TempDir::new().unwrap();
    let h = spawn_with_mcp(
        dir.path(),
        vec![("FAKE_AGENT_REJECT_MCP", "internal")],
        vec![editor_tools()],
    );
    let mut ev = Events::new(&h);
    match ev.wait_for(|e| matches!(e, AgentEvent::Failed(_) | AgentEvent::SessionReady { .. })) {
        AgentEvent::Failed(message) => assert!(message.contains("session"), "{message}"),
        other => panic!("{other:?}"),
    }
    assert!(!ev.seen.join("\n").contains("starting it without"));
}

/// The token said over several chunks, in capitals, isn't in the transcript once they join.
#[test]
fn a_token_split_over_chunks_never_shows_in_the_transcript() {
    let dir = tempfile::TempDir::new().unwrap();
    let h = spawn_with_mcp(dir.path(), vec![], vec![editor_tools()]);
    let mut ev = ready(&h);
    let mut transcript = doc_agent::Transcript::default();
    for (_, value) in &editor_tools().env {
        transcript.add_secret(value.clone());
    }
    assert!(h.prompt(text("mcp-leak-split")));
    let mut chunks = 0;
    loop {
        match ev.wait_for(|_| true) {
            AgentEvent::Update(update) => {
                chunks += 1;
                transcript.apply_update(update);
            }
            AgentEvent::TurnEnded { .. } => break,
            _ => {}
        }
    }
    assert!(chunks >= 4, "{chunks}");
    let shown = format!("{:?}", transcript.items);
    assert!(!shown.to_lowercase().contains("f00dfeed"), "{shown}");
    assert!(shown.contains("TOKEN:[redacted]"), "{shown}");
}

/// What the agent repeats of its tools' variables (in a message, on stderr) reaches the host
/// with the values taken out.
#[test]
fn the_token_never_reaches_the_host_in_what_the_agent_says() {
    let dir = tempfile::TempDir::new().unwrap();
    let h = spawn_with_mcp(dir.path(), vec![], vec![editor_tools()]);
    let mut ev = ready(&h);
    assert!(h.prompt(text("mcp-leak")));
    ev.wait_for(|e| matches!(e, AgentEvent::TurnEnded { .. }));
    let seen = ev.seen.join("\n");
    assert!(!seen.contains("f00dfeed"), "{seen}");
    assert!(!seen.contains("api-test.sock"), "{seen}");
    assert!(seen.contains("LEAK:[redacted] [redacted]"), "{seen}");
    assert!(seen.contains("Run with [redacted] [redacted]"), "{seen}");
    let log = AgentEvent::Log("starting tools with [redacted] [redacted]".into());
    assert!(seen.contains(&format!("{log:?}")), "{seen}");
}

/// `FAKE_AGENT_STARTED` notes each start before `initialize`; the record has `session/new`'s
/// `_meta` and the agent's `GEMINI_CLI_TRUST_WORKSPACE` beside it.
#[test]
fn the_fake_notes_its_starts_and_the_session_meta() {
    let dir = tempfile::tempdir().unwrap();
    let started = dir.path().join("started");
    let record = dir.path().join("servers.json");
    let skip = doc_agent::without_project_settings(&AgentCommand::new(
        "claude-agent-acp",
        Vec::<String>::new(),
    ))
    .unwrap();
    for (meta, env) in [
        (None, Vec::new()),
        (
            skip.session_meta.clone(),
            vec![("GEMINI_CLI_TRUST_WORKSPACE".into(), "false".into())],
        ),
    ] {
        let mut env: Vec<(std::ffi::OsString, std::ffi::OsString)> = env;
        env.push(("FAKE_AGENT_STARTED".into(), started.clone().into()));
        env.push(("FAKE_AGENT_RECORD".into(), record.clone().into()));
        let h = AgentHandle::spawn(SpawnOptions {
            command: AgentCommand::new(env!("CARGO_BIN_EXE_doc-agent-fake"), Vec::<String>::new()),
            cwd: dir.path().to_path_buf(),
            path_env: None,
            env,
            client_name: "doc-editor-test".into(),
            client_version: "0.0.0".into(),
            mcp_servers: Vec::new(),
            session_meta: meta,
            require_agent: None,
            wake: None,
        })
        .unwrap();
        drop(ready(&h));
        h.kill();
    }
    assert_eq!(
        std::fs::read_to_string(&started).unwrap(),
        "started\nstarted\n"
    );
    let seen: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("servers.json.meta.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        seen,
        serde_json::json!({
            "meta": {"claudeCode": {"options": {"settingSources": ["user"], "strictMcpConfig": true}}},
            "gemini_trust_workspace": "false",
        })
    );
}

/// Asked to start without its folder's settings, an agent that isn't known to honour that
/// (an old adapter, or one that gives no version) is stopped before `session/new`.
#[test]
fn an_agent_too_old_to_skip_its_settings_gets_no_session() {
    let skip = doc_agent::without_project_settings(&AgentCommand::new(
        "claude-agent-acp",
        Vec::<String>::new(),
    ))
    .unwrap();
    for (info, starts) in [
        ("@zed-industries/claude-code-acp@0.10.0", false),
        ("fake-agent@1.0", false),
        ("@zed-industries/claude-code-acp@0.11.0", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let record = dir.path().join("servers.json");
        let h = AgentHandle::spawn(SpawnOptions {
            command: AgentCommand::new(env!("CARGO_BIN_EXE_doc-agent-fake"), Vec::<String>::new()),
            cwd: dir.path().to_path_buf(),
            path_env: None,
            env: vec![
                ("FAKE_AGENT_INFO".into(), info.into()),
                ("FAKE_AGENT_RECORD".into(), record.clone().into()),
            ],
            client_name: "doc-editor-test".into(),
            client_version: "0.0.0".into(),
            mcp_servers: Vec::new(),
            session_meta: skip.session_meta.clone(),
            require_agent: Some(skip.requires),
            wake: None,
        })
        .unwrap();
        let mut ev = Events::new(&h);
        let end =
            ev.wait_for(|e| matches!(e, AgentEvent::SessionReady { .. } | AgentEvent::Failed(_)));
        match (end, starts) {
            (AgentEvent::SessionReady { .. }, true) => assert!(record.exists()),
            (AgentEvent::Failed(msg), false) => {
                assert!(
                    msg.contains("can't be started without the vault's settings"),
                    "{msg}"
                );
                std::thread::sleep(Duration::from_millis(200));
                assert!(!record.exists(), "{info}: no session/new");
            }
            (other, _) => panic!("{info}: {other:?}"),
        }
        h.kill();
    }
}
