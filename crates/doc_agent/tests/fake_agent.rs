//! End-to-end tests against the scripted `doc-agent-fake` ACP agent.

use std::path::Path;
use std::time::{Duration, Instant};

use doc_agent::{AgentCommand, AgentEvent, AgentHandle, SpawnOptions, acp};

fn spawn(cwd: &Path, env: Vec<(&str, &str)>) -> AgentHandle {
    AgentHandle::spawn(SpawnOptions {
        command: AgentCommand::new(env!("CARGO_BIN_EXE_doc-agent-fake"), Vec::<String>::new()),
        cwd: cwd.to_path_buf(),
        path_env: None,
        env: env.into_iter().map(|(k, v)| (k.into(), v.into())).collect(),
        client_name: "doc-editor-test".into(),
        client_version: "0.0.0".into(),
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
    ev.wait_for(|e| matches!(e, AgentEvent::SessionReady));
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
    ev.wait_for(|e| matches!(e, AgentEvent::SessionReady));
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
        wake: None,
    })
    .err()
    .expect("spawn must fail");
    assert!(err.to_string().contains("was not found on PATH"));
}
