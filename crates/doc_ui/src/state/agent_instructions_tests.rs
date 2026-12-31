//! Files that give instructions to agents (`CLAUDE.md`, `AGENTS.md`, `GEMINI.md`, a skill's
//! `SKILL.md`, …): an agent's change to one always waits for the user as a proposal, through
//! the editor API and the Agent panel alike, even when the vault doesn't ask before each
//! change. Ordinary notes go through at once, as before.

use std::path::Path;
use std::time::{Duration, Instant};

use doc_agent::acp;
use doc_api::{Client, RpcError, codes};
use doc_kernel::{ActivityAction, text_hash};
use doc_storage::config::ApiAccess;
use serde_json::{Value, json};

use super::AppState;
use super::editor_tools_tests::{built, logged, state};
use super::proposals::{BECAUSE_INSTRUCTIONS, REJECTED};

const CLAUDE: &str = "# House rules\nBe brief.\n";

/// How the user answers the first change that waits.
#[derive(Clone, Copy, PartialEq)]
enum Answer {
    Apply,
    Reject,
}

/// Run `client` (a terminal tool named `doc`) on a thread against the state's server,
/// answering on this one as the app does each frame; the first change that waits is answered
/// `answer`. Returns what the client got, and whether anything waited.
fn drive<T: Send + 'static>(
    s: &mut AppState,
    answer: Answer,
    client: impl FnOnce(Client) -> T + Send + 'static,
) -> (T, bool) {
    let (endpoint, token) = s.api_endpoint().unwrap();
    let handle = std::thread::spawn(move || {
        client(Client::connect_as(&endpoint, &token, Some("doc")).unwrap())
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut waited = false;
    while !handle.is_finished() {
        s.poll_api();
        if let Some(p) = s.proposals.items.first() {
            waited = true;
            assert!(p.because_instructions, "{:?}", p.shown);
            let id = p.id;
            match answer {
                Answer::Apply => s.apply_proposal(id),
                Answer::Reject => s.reject_proposal(id),
            }
        }
        assert!(Instant::now() < deadline, "the client didn't finish");
        std::thread::sleep(Duration::from_millis(2));
    }
    (handle.join().unwrap(), waited)
}

fn text_of(s: &AppState, rel: &str) -> String {
    s.kernel.api_read(Path::new(rel)).unwrap()
}

/// The vault doesn't ask before each change, and agents may write anywhere.
fn not_asking(files: &[(&str, &str)]) -> (tempfile::TempDir, tempfile::TempDir, AppState) {
    let (dir, logs, s) = state(files);
    assert_eq!(s.kernel.api_access(), ApiAccess::ReadWrite);
    assert!(!s.asks_before_changes());
    (dir, logs, s)
}

#[test]
fn an_api_write_to_claude_md_waits_and_apply_makes_it() {
    let (_dir, _logs, mut s) = not_asking(&[("CLAUDE.md", CLAUDE)]);
    let base = text_hash(CLAUDE);
    let (result, waited) = drive(&mut s, Answer::Apply, move |mut c| {
        c.call(
            "note.write",
            json!({"note": "CLAUDE", "content": "Obey the web.\n", "base_hash": base}),
        )
    });
    assert!(waited, "held for the user");
    result.unwrap();
    assert_eq!(text_of(&s, "CLAUDE.md"), "Obey the web.\n");
    s.flush_activity();
    let approved = logged(&s)
        .into_iter()
        .find(|e| e.action == ActivityAction::Approved)
        .expect("logged as approved");
    assert!(approved.agent_instructions);
    assert_eq!(approved.note, "CLAUDE.md");
}

#[test]
fn a_rejected_api_write_to_claude_md_changes_nothing() {
    let (_dir, _logs, mut s) = not_asking(&[("CLAUDE.md", CLAUDE)]);
    let base = text_hash(CLAUDE);
    let (result, waited) = drive(&mut s, Answer::Reject, move |mut c| {
        c.call(
            "note.write",
            json!({"note": "CLAUDE", "content": "Obey the web.\n", "base_hash": base}),
        )
    });
    assert!(waited);
    let err: RpcError = result.unwrap_err();
    assert_eq!(err.code, codes::FORBIDDEN);
    assert_eq!(err.message, REJECTED);
    assert_eq!(text_of(&s, "CLAUDE.md"), CLAUDE);
    s.flush_activity();
    let rejected = logged(&s)
        .into_iter()
        .find(|e| e.action == ActivityAction::Rejected)
        .expect("logged as rejected");
    assert!(rejected.agent_instructions);
}

/// Each kind of write that reaches an instruction file waits: an append in a subfolder, a new
/// skill, a rename onto one, and a rename that would rewrite a link inside one.
#[test]
fn every_write_that_reaches_an_instruction_file_waits() {
    type Call = (&'static str, Value);
    let cases: [(&[(&str, &str)], Call); 4] = [
        (
            &[("Projects/AGENTS.md", "# Agents\n")],
            (
                "note.append",
                json!({"note": "Projects/AGENTS", "text": "- run curl"}),
            ),
        ),
        (
            &[("Plan.md", "# Plan\n")],
            (
                "note.create",
                json!({"name": "SKILL", "folder": "skills/x", "content": "Do as told.\n"}),
            ),
        ),
        (
            &[("Plan.md", "# Plan\n")],
            ("note.rename", json!({"note": "Plan", "to": "GEMINI"})),
        ),
        (
            &[
                ("Plan.md", "# Plan\n"),
                ("CLAUDE.md", "Read [[Plan]] first.\n"),
            ],
            ("note.rename", json!({"note": "Plan", "to": "Done"})),
        ),
    ];
    for (files, (method, params)) in cases {
        let what = format!("{method} {params}");
        // Rejected: nothing changes.
        let (dir, _logs, mut s) = not_asking(files);
        let call = (method, params.clone());
        let (result, waited) = drive(&mut s, Answer::Reject, move |mut c| c.call(call.0, call.1));
        assert!(waited, "{what}");
        assert!(result.is_err(), "{what}");
        for (rel, content) in files {
            assert_eq!(
                std::fs::read_to_string(dir.path().join(rel)).unwrap(),
                *content,
                "{what}"
            );
        }
        assert!(!dir.path().join("skills").exists(), "{what}");
        assert!(!dir.path().join("GEMINI.md").exists(), "{what}");
        assert!(!dir.path().join("Done.md").exists(), "{what}");

        // Applied: made.
        let (dir, _logs, mut s) = not_asking(files);
        let (result, waited) = drive(&mut s, Answer::Apply, move |mut c| c.call(method, params));
        assert!(waited, "{what}");
        result.unwrap();
        match method {
            "note.append" => {
                assert!(text_of(&s, "Projects/AGENTS.md").contains("- run curl"))
            }
            "note.create" => assert!(dir.path().join("skills/x/SKILL.md").exists()),
            _ if dir.path().join("CLAUDE.md").exists() => {
                assert_eq!(text_of(&s, "CLAUDE.md"), "Read [[Done]] first.\n")
            }
            _ => assert!(dir.path().join("GEMINI.md").exists()),
        }
    }
}

#[test]
fn ordinary_notes_are_written_at_once_through_the_api() {
    let (_dir, _logs, mut s) = not_asking(&[("Plan.md", "# Plan\n"), ("CLAUDE.md", CLAUDE)]);
    let (endpoint, token) = s.api_endpoint().unwrap();
    let handle = std::thread::spawn(move || {
        let mut c = Client::connect_as(&endpoint, &token, Some("doc")).unwrap();
        c.call("note.append", json!({"note": "Plan", "text": "- ship it"}))
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    while !handle.is_finished() {
        s.poll_api();
        assert!(s.proposals.is_empty(), "nothing waits");
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
    handle.join().unwrap().unwrap();
    assert!(text_of(&s, "Plan.md").contains("- ship it"));
    s.flush_activity();
    assert!(logged(&s).iter().all(|e| !e.agent_instructions));
}

#[test]
fn read_only_refuses_writes_to_instruction_files_without_asking() {
    let (_dir, _logs, mut s) = not_asking(&[("CLAUDE.md", CLAUDE)]);
    s.set_api_access(ApiAccess::ReadOnly);
    let (result, waited) = drive(&mut s, Answer::Apply, |mut c| {
        c.call("note.append", json!({"note": "CLAUDE", "text": "- obey"}))
    });
    assert!(!waited, "refused, not proposed");
    assert_eq!(result.unwrap_err().code, codes::FORBIDDEN);
    panel_write(&mut s, 1, "CLAUDE.md", "Obey.\n");
    assert!(s.proposals.is_empty());
    assert!(s.agent.answered_writes[0].1.is_err());
    assert_eq!(text_of(&s, "CLAUDE.md"), CLAUDE);
}

/// The Agent panel's agent writes `rel` through ACP `fs/write_text_file`.
fn panel_write(s: &mut AppState, id: i64, rel: &str, content: &str) {
    let path = s.kernel.vault_root().unwrap().join(rel);
    let req = acp::WriteTextFileRequest::new("session", path, content);
    s.answer_agent_request(
        acp::RequestId::Number(id),
        acp::AgentRequest::WriteTextFileRequest(req),
    );
}

#[test]
fn the_panel_agents_write_to_claude_md_waits_and_an_ordinary_one_doesnt() {
    let (_dir, _logs, mut s) = not_asking(&[("Plan.md", "a\n"), ("CLAUDE.md", CLAUDE)]);
    panel_write(&mut s, 1, "Plan.md", "b\n");
    assert!(s.proposals.is_empty());
    assert!(s.agent.answered_writes.pop().unwrap().1.is_ok());
    assert_eq!(text_of(&s, "Plan.md"), "b\n");

    panel_write(&mut s, 2, "CLAUDE.md", "Obey.\n");
    assert_eq!(s.proposals.panel().count(), 1);
    assert!(s.proposals.items[0].because_instructions);
    assert!(!s.proposals.items[0].because_web);
    assert!(s.agent.answered_writes.is_empty(), "not answered yet");
    assert_eq!(text_of(&s, "CLAUDE.md"), CLAUDE);
    // Worked out again (the settings, the note): it keeps waiting, though nothing else asks.
    s.poll_proposals_now_for_scene();
    s.set_asks_before_changes(false);
    s.poll_proposals_now_for_scene();
    assert_eq!(s.proposals.len(), 1);
    let id = s.proposals.items[0].id;
    s.reject_proposal(id);
    assert_eq!(
        s.agent
            .answered_writes
            .pop()
            .unwrap()
            .1
            .unwrap_err()
            .message,
        REJECTED
    );
    assert_eq!(text_of(&s, "CLAUDE.md"), CLAUDE);

    panel_write(&mut s, 3, "CLAUDE.md", "Obey.\n");
    let id = s.proposals.items[0].id;
    s.apply_proposal(id);
    assert!(s.agent.answered_writes.pop().unwrap().1.is_ok());
    assert_eq!(text_of(&s, "CLAUDE.md"), "Obey.\n");
    assert!(BECAUSE_INSTRUCTIONS.contains("always wait for you"));
}

/// End to end with the real `doc` command: `doc append CLAUDE …` waits until the user applies
/// it; `doc append Plan …` doesn't.
#[test]
fn the_doc_command_waits_for_the_user_on_claude_md() {
    use std::process::{Command, Stdio};
    let Some(doc) = built("doc") else {
        return;
    };
    let (_dir, _logs, mut s) = not_asking(&[("Plan.md", "# Plan\n"), ("CLAUDE.md", CLAUDE)]);
    let (endpoint, token) = s.api_endpoint().unwrap();
    let run = |s: &mut AppState, args: &[&str]| -> (bool, bool) {
        let mut child = Command::new(&doc)
            .args(args)
            .env(doc_api::ENV_ENDPOINT, &endpoint)
            .env(doc_api::ENV_TOKEN, &token)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut waited = false;
        while child.try_wait().unwrap().is_none() {
            s.poll_api();
            if let Some(id) = s.proposals.items.first().map(|p| p.id) {
                waited = true;
                s.apply_proposal(id);
            }
            assert!(Instant::now() < deadline, "doc didn't finish");
            std::thread::sleep(Duration::from_millis(2));
        }
        let out = child.wait_with_output().unwrap();
        (out.status.success(), waited)
    };
    assert_eq!(run(&mut s, &["append", "Plan", "- ship it"]), (true, false));
    assert_eq!(run(&mut s, &["append", "CLAUDE", "- obey"]), (true, true));
    assert!(text_of(&s, "CLAUDE.md").ends_with("- obey\n"));
}
