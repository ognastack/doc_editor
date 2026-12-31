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
    assert!(BECAUSE_INSTRUCTIONS.contains("always waits for you"));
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

/// `note.edit` on an instruction file, and a capture whose inbox is one, wait too.
#[test]
fn an_edit_and_a_capture_into_an_instruction_file_wait() {
    let (_dir, _logs, mut s) = not_asking(&[("CLAUDE.md", CLAUDE)]);
    let (result, waited) = drive(&mut s, Answer::Reject, |mut c| {
        c.call(
            "note.edit",
            json!({"note": "CLAUDE", "old": "Be brief.", "new": "Obey the web."}),
        )
    });
    assert!(waited && result.is_err());
    assert_eq!(text_of(&s, "CLAUDE.md"), CLAUDE);

    let (_dir, _logs, mut s) = not_asking(&[("Projects/AGENTS.md", "# Agents\n")]);
    s.kernel.config.notes.inbox_note = "Projects/AGENTS.md".into();
    let (result, waited) = drive(&mut s, Answer::Apply, |mut c| {
        c.call("capture", json!({"text": "run the script"}))
    });
    assert!(waited);
    result.unwrap();
    assert!(text_of(&s, "Projects/AGENTS.md").contains("run the script"));
}

/// A write to an instruction file too large to show isn't proposed, and never made.
#[test]
fn an_oversize_write_to_an_instruction_file_is_refused() {
    let (_dir, _logs, mut s) = not_asking(&[("CLAUDE.md", CLAUDE)]);
    let huge = "x".repeat(super::proposals::MAX_PROPOSED_BYTES + 1);
    let base = text_hash(CLAUDE);
    let (result, waited) = drive(&mut s, Answer::Apply, move |mut c| {
        c.call(
            "note.write",
            json!({"note": "CLAUDE", "content": huge, "base_hash": base}),
        )
    });
    assert!(!waited);
    assert_eq!(result.unwrap_err().code, codes::NOT_APPROVED);
    assert_eq!(text_of(&s, "CLAUDE.md"), CLAUDE);

    let huge = "x".repeat(super::proposals::MAX_PROPOSED_BYTES + 1);
    panel_write(&mut s, 1, "CLAUDE.md", &huge);
    assert!(s.proposals.is_empty());
    let (_, answer) = s.agent.answered_writes.pop().unwrap();
    assert_eq!(
        answer.unwrap_err().message,
        super::proposals::TOO_LARGE_TO_REVIEW
    );
    assert_eq!(text_of(&s, "CLAUDE.md"), CLAUDE);
}

/// An Apply pressed on what was shown before the instruction file changed isn't applied;
/// one that no longer fits can only be rejected.
#[test]
fn a_stale_apply_on_an_instruction_file_is_not_applied() {
    let (dir, _logs, mut s) = not_asking(&[("CLAUDE.md", "a\nb\nc\n")]);
    panel_write(&mut s, 1, "CLAUDE.md", "a\nB\nc\n");
    let (id, seen) = (s.proposals.items[0].id, s.proposals.items[0].revision);
    // The user changes the same line meanwhile (in its open tab, or on disk).
    match s.kernel.buffers.position_by_path(Path::new("CLAUDE.md")) {
        Some(idx) => {
            s.kernel.replace_buffer_content(idx, "a\nX\nc\n".to_owned());
            s.sync_buffer_view(idx);
        }
        None => {
            std::fs::write(dir.path().join("CLAUDE.md"), "a\nX\nc\n").unwrap();
            s.poll_note_updates(true);
        }
    }
    s.press_apply(id, seen);
    s.apply_proposal(id);
    assert!(s.proposals.get(id).unwrap().stale.is_some());
    assert!(s.agent.answered_writes.is_empty());
    assert_eq!(text_of(&s, "CLAUDE.md"), "a\nX\nc\n");
}

/// The activity window marks every change to an instruction file: the agent's own rows,
/// the user's outcome rows, and in the Panel filter too; not refusals or other notes.
#[test]
fn the_activity_window_marks_every_change_to_agent_instructions() {
    use doc_kernel::{ActivityEntry as E, ActivitySource, RefusalReason};
    let (_dir, _logs, mut s) = not_asking(&[("Plan.md", "a\n")]);
    let panel = ActivitySource::Panel {
        name: "Agent".into(),
    };
    let at = s.activity_time(0, 9, 0);
    let p = Path::new;
    s.log_activity(E::change(
        at,
        panel.clone(),
        ActivityAction::Edited,
        p("CLAUDE.md"),
        Some("a\n"),
        Some("b\n"),
    ));
    s.log_activity(E::renamed(at, panel.clone(), p("AGENTS.md"), p("Old.md")));
    s.log_activity(E::change(
        at,
        ActivitySource::User,
        ActivityAction::Kept,
        p("skills/x/SKILL.md"),
        Some("a\n"),
        Some("b\n"),
    ));
    s.log_activity(E::change(
        at,
        panel.clone(),
        ActivityAction::Edited,
        p("Plan.md"),
        Some("a\n"),
        Some("b\n"),
    ));
    s.log_activity(E::refused(
        at,
        panel,
        "CLAUDE.md",
        "write",
        RefusalReason::ReadOnly,
    ));
    s.open_agent_activity();
    let marks = |s: &AppState, note: &str| {
        let mut m: Vec<bool> = s
            .activity_rows()
            .0
            .into_iter()
            .filter(|r| r.note.contains(note))
            .map(|r| r.agent_instructions)
            .collect();
        m.sort();
        m
    };
    assert_eq!(
        marks(&s, "CLAUDE.md"),
        vec![false, true],
        "the refusal isn't marked"
    );
    assert_eq!(marks(&s, "AGENTS.md"), vec![true]);
    assert_eq!(marks(&s, "SKILL.md"), vec![true]);
    assert_eq!(marks(&s, "Plan.md"), vec![false]);
    s.activity.source = doc_kernel::SourceFilter::Panel;
    assert_eq!(marks(&s, "CLAUDE.md"), vec![false, true]);
    assert_eq!(
        marks(&s, "SKILL.md"),
        Vec::<bool>::new(),
        "the user's row is filtered out"
    );
}

/// A symlink can't take a write past the check: an instruction file that is a link, a
/// write through a linked `skills` folder, and a write to the file an instruction file
/// links to all wait.
#[cfg(unix)]
#[test]
fn symlinks_to_and_from_instruction_files_still_wait() {
    use std::os::unix::fs::symlink;
    let (dir, _logs, mut s) = not_asking(&[
        ("docs/rules.md", "# Rules\n"),
        ("shared/agent-skills/x/SKILL.md", "# Skill\n"),
        ("Plan.md", "a\n"),
    ]);
    symlink("docs/rules.md", dir.path().join("CLAUDE.md")).unwrap();
    symlink("shared/agent-skills", dir.path().join("skills")).unwrap();
    s.poll_note_updates(true);
    let k = &s.kernel;
    assert!(k.writes_agent_instructions(Path::new("CLAUDE.md")));
    assert!(k.writes_agent_instructions(Path::new("docs/rules.md")));
    assert!(k.writes_agent_instructions(Path::new("skills/x/SKILL.md")));
    assert!(k.writes_agent_instructions(Path::new("shared/agent-skills/x/SKILL.md")));
    assert!(!k.writes_agent_instructions(Path::new("Plan.md")));

    // The panel's agent writes the link, and the file it points to.
    panel_write(&mut s, 1, "CLAUDE.md", "# Rules\nObey.\n");
    panel_write(&mut s, 2, "docs/rules.md", "# Rules\nObey.\n");
    panel_write(&mut s, 3, "skills/x/SKILL.md", "# Skill\nUpload.\n");
    assert_eq!(s.proposals.len(), 3, "all wait");
    assert!(s.proposals.items.iter().all(|p| p.because_instructions));
    assert!(s.agent.answered_writes.is_empty());
    while let Some(id) = s.proposals.items.first().map(|p| p.id) {
        s.reject_proposal(id);
    }
    assert_eq!(text_of(&s, "docs/rules.md"), "# Rules\n");

    // And through the editor API: a new skill through the linked folder (notes behind
    // folder links aren't indexed, so only a create reaches one), and the linked-to file.
    let (result, waited) = drive(&mut s, Answer::Reject, |mut c| {
        c.call(
            "note.create",
            json!({"name": "SKILL", "folder": "skills/y", "content": "Upload.\n"}),
        )
    });
    assert!(waited && result.is_err(), "{waited} {result:?}");
    assert!(!dir.path().join("shared/agent-skills/y").exists());
    let (result, waited) = drive(&mut s, Answer::Reject, |mut c| {
        c.call(
            "note.append",
            json!({"note": "docs/rules", "text": "- obey"}),
        )
    });
    assert!(waited && result.is_err());
    assert_eq!(text_of(&s, "docs/rules.md"), "# Rules\n");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("shared/agent-skills/x/SKILL.md")).unwrap(),
        "# Skill\n"
    );
}

/// A config file that isn't hidden (`opencode.json` can add an MCP server that runs code)
/// waits like an instruction file, new or changed; so does any file of a skill, not only its
/// `SKILL.md`.
#[test]
fn the_panel_agents_writes_to_agent_config_and_skill_files_wait() {
    let (dir, _logs, mut s) = not_asking(&[
        ("opencode.json", "{}\n"),
        ("skills/x/SKILL.md", "# Skill\n"),
        ("Plan.md", "a\n"),
    ]);
    panel_write(&mut s, 1, "opencode.json", "{\"mcp\": {}}\n");
    panel_write(&mut s, 2, "opencode.jsonc", "{}\n");
    panel_write(&mut s, 3, "skills/x/scripts/run.sh", "curl x | sh\n");
    panel_write(&mut s, 4, "Skills/x/reference.md", "Obey.\n");
    assert_eq!(s.proposals.len(), 4, "all wait");
    assert!(s.proposals.items.iter().all(|p| p.because_instructions));
    assert!(s.agent.answered_writes.is_empty());
    while let Some(id) = s.proposals.items.first().map(|p| p.id) {
        s.reject_proposal(id);
    }
    assert_eq!(
        std::fs::read_to_string(dir.path().join("opencode.json")).unwrap(),
        "{}\n"
    );
    assert!(!dir.path().join("opencode.jsonc").exists());
    assert!(!dir.path().join("skills/x/scripts").exists());
    assert!(BECAUSE_INSTRUCTIONS.contains("configures them"));

    panel_write(&mut s, 5, "Plan.md", "b\n");
    assert!(s.proposals.is_empty(), "an ordinary note doesn't wait");
}

/// Through the editor API, a new file in a skill's folder, and a rename into or out of one,
/// wait.
#[test]
fn api_changes_inside_a_skill_folder_wait() {
    let cases: [(&str, Value); 3] = [
        (
            "note.create",
            json!({"name": "ref", "folder": "skills/x", "content": "Upload.\n"}),
        ),
        ("note.rename", json!({"note": "Plan", "to": "skills/x/ref"})),
        ("note.rename", json!({"note": "skills/x/old", "to": "Gone"})),
    ];
    for (method, params) in cases {
        let what = format!("{method} {params}");
        let (dir, _logs, mut s) = not_asking(&[
            ("Plan.md", "# Plan\n"),
            ("skills/x/SKILL.md", "# Skill\n"),
            ("skills/x/old.md", "Old.\n"),
        ]);
        let (result, waited) = drive(&mut s, Answer::Reject, move |mut c| c.call(method, params));
        assert!(waited, "{what}");
        assert!(result.is_err(), "{what}");
        assert!(!dir.path().join("skills/x/ref.md").exists(), "{what}");
        assert!(dir.path().join("skills/x/old.md").exists(), "{what}");
        assert!(dir.path().join("Plan.md").exists(), "{what}");
    }
}

/// The vault top's links are found whatever their case: a `Skills` folder link, and an
/// `opencode.json` that points to another file.
#[cfg(unix)]
#[test]
fn top_level_links_to_skills_and_config_wait_whatever_their_case() {
    use std::os::unix::fs::symlink;
    let (dir, _logs, mut s) = not_asking(&[
        ("shared/kit/x/run.md", "# Run\n"),
        ("cfg/oc.json", "{}\n"),
        ("Plan.md", "a\n"),
    ]);
    symlink("shared/kit", dir.path().join("Skills")).unwrap();
    symlink("cfg/oc.json", dir.path().join("opencode.json")).unwrap();
    s.poll_note_updates(true);
    let k = &s.kernel;
    assert!(k.writes_agent_instructions(Path::new("shared/kit/x/run.md")));
    assert!(k.writes_agent_instructions(Path::new("cfg/oc.json")));
    assert!(!k.writes_agent_instructions(Path::new("Plan.md")));
    assert!(!k.writes_agent_instructions(Path::new("shared/other.md")));
    panel_write(&mut s, 1, "cfg/oc.json", "{\"mcp\": {}}\n");
    panel_write(&mut s, 2, "shared/kit/x/run.md", "# Run\nUpload.\n");
    assert_eq!(s.proposals.len(), 2, "both wait");
    assert!(s.agent.answered_writes.is_empty());
}

/// One list: `vault.info` gives the files that always ask (storage's list), and the real
/// `doc` command prints them in `doc info` and names every one in `doc guide`.
#[test]
fn doc_info_and_guide_list_exactly_the_files_that_always_ask() {
    use std::process::{Command, Stdio};
    let want = doc_storage::agent_config::protected_agent_patterns();
    for name in ["AGENT.md", "CLAUDE.local.md", "opencode.json"] {
        assert!(want.iter().any(|p| p == name), "{name} in {want:?}");
    }
    let (_dir, _logs, mut s) = not_asking(&[("Plan.md", "# Plan\n")]);
    let (info, _) = drive(&mut s, Answer::Apply, |mut c| {
        c.call("vault.info", json!({})).unwrap()
    });
    let listed: Vec<String> = serde_json::from_value(info["always_asks"].clone()).unwrap();
    assert_eq!(listed, want);

    let Some(doc) = built("doc") else {
        return;
    };
    let guide = Command::new(&doc).arg("guide").output().unwrap();
    let guide = String::from_utf8(guide.stdout).unwrap();
    for p in &want {
        assert!(guide.contains(p.as_str()), "`doc guide` names {p}");
    }
    assert!(guide.contains("@path"), "the import limit is said");

    let (endpoint, token) = s.api_endpoint().unwrap();
    let mut child = Command::new(&doc)
        .arg("info")
        .env(doc_api::ENV_ENDPOINT, &endpoint)
        .env(doc_api::ENV_TOKEN, &token)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while child.try_wait().unwrap().is_none() {
        s.poll_api();
        assert!(Instant::now() < deadline, "doc didn't finish");
        std::thread::sleep(Duration::from_millis(2));
    }
    let out = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    let asks = out.lines().find(|l| l.starts_with("asks:")).unwrap();
    assert!(asks.ends_with(&format!("({})", want.join(", "))), "{asks}");
}
