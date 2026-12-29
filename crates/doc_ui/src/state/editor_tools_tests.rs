//! The Agent panel's agent with the editor's own tools (`doc mcp`, given in `session/new`):
//! the token made for its session, what it may do with it, how its calls are logged, and
//! that the token is taken back and never shown.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use doc_api::{Client, codes};
use doc_kernel::{ActivityAction, ActivitySource, RefusalReason};
use doc_storage::config::{ApiAccess, AppConfig, WriteScope};
use serde_json::{Value, json};

use super::AppState;
use super::agent::{AgentStatus, CUSTOM_PRESET, EDITOR_TOOLS_MISSING, EDITOR_TOOLS_TURNED_OFF};

/// A state with a vault of `files`, read and write for agents, logging to its own folder.
pub(super) fn state(files: &[(&str, &str)]) -> (tempfile::TempDir, tempfile::TempDir, AppState) {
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
    let logs = tempfile::tempdir().unwrap();
    s.kernel.activity.set_dir(Some(logs.path().to_path_buf()));
    (dir, logs, s)
}

/// A binary the workspace builds, in the profile folder above the test binary
/// (`target/<profile>/<name>`): `cargo test --workspace` builds it from this checkout before
/// any test runs. The test binary sits in `<profile>/deps/`, or deeper under
/// `<profile>/build/<crate>/<hash>/` with newer cargo, so every folder above it is tried.
/// Missing, the test that needs it is skipped, except in CI (`CI` set), where that is a
/// failure.
pub(super) fn built(name: &str) -> Option<PathBuf> {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    let exe = std::env::current_exe().ok()?;
    let mut tried = Vec::new();
    for dir in exe.ancestors().skip(1) {
        let bin = dir.join(&file);
        if bin.is_file() {
            return Some(bin);
        }
        tried.push(bin);
        if dir.file_name().is_some_and(|n| n == "target") {
            break;
        }
    }
    assert!(
        std::env::var_os("CI").is_none(),
        "{file} is missing (tried {tried:?}): CI runs `cargo test --workspace`, which builds it"
    );
    None
}

/// The editor's tools for a session starting now, as `agent_start` makes them: the server's
/// endpoint and the token in them.
pub(super) fn tools(s: &mut AppState) -> (String, String) {
    s.agent.doc_command = Some(PathBuf::from("/opt/doc-editor/doc"));
    let specs = s.agent_editor_tools();
    assert_eq!(specs.len(), 1);
    let env = &specs[0].env;
    assert_eq!(env[0].0, doc_api::ENV_ENDPOINT);
    assert_eq!(env[1].0, doc_api::ENV_TOKEN);
    (env[0].1.clone(), env[1].1.clone())
}

/// Run `client` on a thread with the scoped token, answering on this one as the app does.
pub(super) fn with_scoped_client<T: Send + 'static>(
    s: &mut AppState,
    (endpoint, token): &(String, String),
    client: impl FnOnce(Client) -> T + Send + 'static,
) -> T {
    let (endpoint, token) = (endpoint.clone(), token.clone());
    let handle = std::thread::spawn(move || {
        client(Client::connect_as(&endpoint, &token, Some("doc mcp")).unwrap())
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    while !handle.is_finished() {
        s.poll_api();
        assert!(Instant::now() < deadline, "the client didn't finish");
        std::thread::sleep(Duration::from_millis(2));
    }
    handle.join().unwrap()
}

pub(super) fn logged(s: &AppState) -> Vec<doc_kernel::ActivityEntry> {
    let file = s.kernel.activity.file().expect("the log has a file");
    doc_kernel::activity::parse_log(&file.read_current().unwrap()).entries
}

fn log_text(s: &AppState) -> String {
    let file = s.kernel.activity.file().expect("the log has a file");
    file.read_current().unwrap()
}

/// The panel's agent as its tool calls are logged (a long name cut short, as the log does).
pub(super) fn panel_tools(s: &AppState) -> ActivitySource {
    use doc_kernel::activity::{MAX_NAME, clean_untrusted};
    match s.panel_agent_source() {
        ActivitySource::Panel { name } => ActivitySource::PanelMcp {
            name: clean_untrusted(&name, MAX_NAME),
        },
        other => panic!("{other:?}"),
    }
}

/// Off, access Off, or no `doc` beside the app: no editor tools, no token; the missing
/// command is said once. Otherwise one server with a token made for the session, which isn't
/// the terminal's, and which goes when the session ends.
#[test]
fn editor_tools_are_given_only_when_they_can_be_used() {
    let (_dir, _logs, mut s) = state(&[("A.md", "a\n")]);
    s.agent.doc_command = Some(PathBuf::from("/opt/doc-editor/doc"));

    s.agent_set_editor_tools(false);
    assert!(s.agent_editor_tools().is_empty());
    s.agent_set_editor_tools(true);
    s.set_api_access(ApiAccess::Off);
    assert!(s.agent_editor_tools().is_empty());
    assert!(s.agent.editor_tools_token.is_none());
    assert!(s.api.is_none(), "no server started for nothing");
    s.set_api_access(ApiAccess::ReadOnly);

    s.agent.doc_command = None;
    assert!(s.agent_editor_tools().is_empty());
    assert!(s.agent_editor_tools().is_empty());
    let notices = s
        .agent
        .transcript
        .items
        .iter()
        .filter(|i| format!("{i:?}").contains(EDITOR_TOOLS_MISSING))
        .count();
    assert_eq!(notices, 1, "said once");

    s.agent.doc_command = Some(PathBuf::from("/opt/doc-editor/doc"));
    let specs = s.agent_editor_tools();
    assert_eq!(specs.len(), 1);
    let spec = &specs[0];
    assert_eq!(spec.name, "doc-editor");
    assert_eq!(spec.command, Path::new("/opt/doc-editor/doc"));
    assert_eq!(spec.args, vec!["mcp"]);
    let (launch_endpoint, launch_token) = s.api_endpoint().unwrap();
    let names: Vec<&str> = spec.env.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(names, [doc_api::ENV_ENDPOINT, doc_api::ENV_TOKEN]);
    assert_eq!(spec.env[0].1, launch_endpoint);
    let token = spec.env[1].1.clone();
    assert_ne!(token, launch_token, "never the terminal's token");
    assert_eq!(
        s.agent.editor_tools_token.as_ref().map(|t| t.token()),
        Some(token.as_str())
    );
    assert!(!format!("{spec:?}").contains(&token));

    s.end_agent_editor_tools();
    assert!(s.agent.editor_tools_token.is_none());
    let err = Client::connect(&launch_endpoint, &token).err().unwrap();
    assert_eq!(err.code, codes::UNAUTHORIZED);
    // The terminal's token is untouched.
    let ok = with_scoped_client(&mut s, &(launch_endpoint, launch_token), |mut c| {
        c.call("vault.info", json!({}))
    });
    assert!(ok.is_ok());
}

/// Calls with the session's token pass the same checks as any API caller (the access level,
/// the allowed folders, Ask before each change) and are logged as the panel's agent via MCP,
/// never as a terminal tool, whatever name the client gives itself.
#[test]
fn the_tools_token_follows_the_vaults_settings_and_is_logged_as_the_panel_agent() {
    let (dir, _logs, mut s) = state(&[("Plan.md", "# Plan\n"), ("Research/R.md", "r\n")]);
    let scoped = tools(&mut s);
    let me = panel_tools(&s);

    // Read and write.
    let (read, wrote) = with_scoped_client(&mut s, &scoped, |mut c| {
        let read = c.call("note.read", json!({"note": "Plan"})).unwrap();
        let wrote = c.call(
            "note.append",
            json!({"note": "Plan", "text": "- from the agent"}),
        );
        (read, wrote)
    });
    assert_eq!(read["content"], "# Plan\n");
    wrote.unwrap();
    assert_eq!(
        s.kernel.api_read(Path::new("Plan.md")).unwrap(),
        "# Plan\n- from the agent\n"
    );
    let entries = logged(&s);
    let last = entries.last().unwrap();
    assert_eq!(
        (last.source.clone(), last.action),
        (me.clone(), ActivityAction::Appended)
    );
    assert_eq!(
        crate::state::activity::source_label(&last.source),
        format!(
            "Agent panel ({}) via MCP",
            match &me {
                ActivitySource::PanelMcp { name } => name.clone(),
                _ => unreachable!(),
            }
        )
    );

    // Read only: reads still work, every write is refused, and the refusal is the panel's.
    s.set_api_access(ApiAccess::ReadOnly);
    let writes: Vec<(&str, Value)> = vec![
        ("note.append", json!({"note": "Plan", "text": "x"})),
        (
            "note.edit",
            json!({"note": "Plan", "old": "Plan", "new": "P"}),
        ),
        (
            "note.write",
            json!({"note": "Plan", "content": "x", "base_hash": "0"}),
        ),
        ("note.create", json!({"name": "New"})),
        ("note.rename", json!({"note": "Plan", "to": "Plan 2"})),
        ("capture", json!({"text": "x"})),
    ];
    let answers = with_scoped_client(&mut s, &scoped, move |mut c| {
        let read = c.call("search.titles", json!({"query": "Plan"}));
        let refused: Vec<_> = writes
            .into_iter()
            .map(|(m, p)| (m, c.call(m, p).unwrap_err()))
            .collect();
        (read, refused)
    });
    assert!(answers.0.is_ok());
    for (m, e) in &answers.1 {
        assert_eq!(e.code, codes::FORBIDDEN, "{m}: {e:?}");
    }
    let refusal = logged(&s)
        .into_iter()
        .rev()
        .find(|e| e.action == ActivityAction::Refused)
        .unwrap();
    assert_eq!(refusal.source, me);
    assert_eq!(refusal.reason, Some(RefusalReason::ReadOnly));
    assert!(!dir.path().join("New.md").exists());

    // Writes limited to a folder: outside it, refused.
    s.set_api_access(ApiAccess::ReadWrite);
    s.set_agent_write_scope(WriteScope::OnlyFolders);
    s.agent_add_write_folder("Research");
    let (outside, inside) = with_scoped_client(&mut s, &scoped, |mut c| {
        (
            c.call("note.append", json!({"note": "Plan", "text": "y"})),
            c.call("note.append", json!({"note": "Research/R", "text": "y"})),
        )
    });
    assert_eq!(outside.unwrap_err().code, codes::FORBIDDEN);
    inside.unwrap();

    // Off: everything is refused, reads too.
    s.set_api_access(ApiAccess::Off);
    let err = with_scoped_client(&mut s, &scoped, |mut c| {
        c.call("note.read", json!({"note": "Plan"})).unwrap_err()
    });
    assert_eq!(err.code, codes::FORBIDDEN);

    // Nothing logged names the token.
    assert!(!log_text(&s).contains(&scoped.1));
}

/// With Ask before each change, the tools' write waits for the user like any other, asked by
/// the panel's agent; ending the session withdraws it, and nothing is changed.
#[test]
fn a_waiting_change_of_the_tools_is_the_panel_agents_and_goes_with_the_session() {
    let (_dir, _logs, mut s) = state(&[("Plan.md", "# Plan\n")]);
    s.set_asks_before_changes(true);
    let scoped = tools(&mut s);
    let me = panel_tools(&s);
    let (endpoint, token) = scoped.clone();
    let client = std::thread::spawn(move || {
        Client::connect_as(&endpoint, &token, Some("doc mcp"))
            .unwrap()
            .call("note.append", json!({"note": "Plan", "text": "- later"}))
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while s.proposals.items.is_empty() {
        s.poll_api();
        assert!(Instant::now() < deadline, "the change never waited");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(s.proposals.items[0].source, me);
    assert_eq!(
        crate::state::proposals::asker_label(&s.proposals.items[0].source),
        crate::state::activity::source_label(&me)
    );

    s.end_agent_editor_tools();
    assert!(s.proposals.items.is_empty(), "withdrawn with the session");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !client.is_finished() {
        s.poll_api();
        assert!(Instant::now() < deadline, "the caller was never answered");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(client.join().unwrap().is_err());
    assert_eq!(s.kernel.api_read(Path::new("Plan.md")).unwrap(), "# Plan\n");
    let withdrawn = logged(&s)
        .into_iter()
        .find(|e| e.action == ActivityAction::Withdrawn)
        .unwrap();
    assert_eq!(withdrawn.source, me);
}

/// End to end: the panel starts the (fake) agent with the real `doc mcp` as its editor tools;
/// the agent starts it as `session/new` says and calls a read tool and a write tool through
/// the guarded API, logged as the panel's agent. Read only refuses the write. Stopping the
/// agent takes the token back, and the token never shows in the panel or the log.
#[test]
fn the_panel_agent_uses_the_editor_tools_end_to_end() {
    let (Some(fake), Some(doc)) = (built("doc-agent-fake"), built("doc")) else {
        eprintln!("skipped: build doc-agent-fake and doc first (cargo build --workspace)");
        return;
    };
    let (_dir, _logs, mut s) = state(&[("Plan.md", "# Plan\n")]);
    let record = tempfile::tempdir().unwrap();
    let record = record.path().join("servers.json");
    s.kernel.config.agent.preset = Some(CUSTOM_PRESET.into());
    s.kernel.config.agent.custom_program = fake.to_string_lossy().into_owned();
    s.kernel.config.agent.custom_args =
        vec!["--record".into(), record.to_string_lossy().into_owned()];
    s.agent_set_enabled_for_vault(true);
    s.agent.doc_command = Some(doc.clone());
    s.agent.include_note = false;
    s.agent.include_selection = false;
    s.agent_start();
    let pump = |s: &mut AppState, what: &str, done: &dyn Fn(&AppState) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done(s) {
            s.poll_agent();
            s.poll_api();
            assert!(
                Instant::now() < deadline,
                "{what}: {:#?}",
                s.agent.transcript.items
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    pump(&mut s, "never ready", &|s| {
        s.agent.status == AgentStatus::Ready
    });
    assert!(s.agent.editor_tools, "the chip's state");

    // What the agent was given.
    let token = s
        .agent
        .editor_tools_token
        .as_ref()
        .unwrap()
        .token()
        .to_owned();
    let (endpoint, launch) = s.api_endpoint().unwrap();
    let servers: Value = serde_json::from_str(&std::fs::read_to_string(&record).unwrap()).unwrap();
    assert_eq!(
        servers,
        json!([{
            "name": "doc-editor",
            "command": doc,
            "args": ["mcp"],
            "env": [
                {"name": doc_api::ENV_ENDPOINT, "value": endpoint},
                {"name": doc_api::ENV_TOKEN, "value": token},
            ],
        }])
    );
    assert_ne!(token, launch);

    let say = |s: &mut AppState, text: &str| -> String {
        s.agent.input.replace_text(text);
        s.agent_send();
        assert_eq!(s.agent.status, AgentStatus::Working);
        pump(s, text, &|s| s.agent.status == AgentStatus::Ready);
        match s.agent.transcript.items.last() {
            Some(doc_agent::TranscriptItem::Agent { text }) => text.clone(),
            other => panic!("{other:?}"),
        }
    };
    let read = say(&mut s, r#"mcp-call note_read {"note":"Plan"}"#);
    assert!(read.starts_with("MCP-RESULT:"), "{read}");
    assert!(read.contains(r#""isError":false"#), "{read}");
    assert!(read.contains("# Plan"), "{read}");
    let wrote = say(
        &mut s,
        r#"mcp-call note_append {"note":"Plan","text":"- via the editor tools"}"#,
    );
    assert!(wrote.contains(r#""isError":false"#), "{wrote}");
    assert_eq!(
        s.kernel.api_read(Path::new("Plan.md")).unwrap(),
        "# Plan\n- via the editor tools\n"
    );
    let me = panel_tools(&s);
    let entries = logged(&s);
    assert_eq!(entries.last().map(|e| &e.source), Some(&me));
    assert!(
        s.agent.changes.get(Path::new("Plan.md")).is_some(),
        "listed for review"
    );

    s.set_api_access(ApiAccess::ReadOnly);
    let refused = say(
        &mut s,
        r#"mcp-call note_append {"note":"Plan","text":"- no"}"#,
    );
    assert!(refused.contains(r#""isError":true"#), "{refused}");
    assert!(
        refused.contains("Refused by the user's settings"),
        "{refused}"
    );
    let last = logged(&s).pop().unwrap();
    assert_eq!((last.source, last.action), (me, ActivityAction::Refused));

    // The agent repeating its tools' variables shows nothing of the token.
    let leaked = say(&mut s, "mcp-leak");
    assert!(!leaked.contains(&token), "{leaked}");
    pump(&mut s, "no log line", &|s| {
        s.agent.log.iter().any(|l| l.starts_with("starting tools"))
    });

    s.agent_stop();
    assert!(!s.agent.editor_tools);
    let err = Client::connect(&endpoint, &token).err().unwrap();
    assert_eq!(err.code, codes::UNAUTHORIZED);

    let shown = format!("{:?}{:?}", s.agent.transcript.items, s.agent.log);
    assert!(!shown.contains(&token), "{shown}");
    assert!(!log_text(&s).contains(&token));
}

/// The agent exiting, or the vault closing, takes the token back too.
#[test]
fn the_token_goes_when_the_vault_closes() {
    let (_dir, _logs, mut s) = state(&[("A.md", "a\n")]);
    let (endpoint, token) = tools(&mut s);
    let other = tempfile::tempdir().unwrap();
    s.open_vault_path(other.path().to_path_buf());
    assert!(s.agent.editor_tools_token.is_none());
    assert!(Client::connect(&endpoint, &token).is_err());
}

/// A session's tools made again (a session started twice) take back the earlier token: one
/// session, one token.
#[test]
fn making_the_tools_again_takes_back_the_earlier_token() {
    let (_dir, _logs, mut s) = state(&[("A.md", "a\n")]);
    let (endpoint, first) = tools(&mut s);
    let (_, second) = tools(&mut s);
    assert_ne!(first, second);
    let err = Client::connect(&endpoint, &first).err().unwrap();
    assert_eq!(err.code, codes::UNAUTHORIZED);
    let ok = with_scoped_client(&mut s, &(endpoint, second), |mut c| {
        c.call("vault.info", json!({}))
    });
    assert!(ok.is_ok());
}

/// Turning the setting off while a session has the tools ends them at once: the token is
/// taken back, the chip goes, and the panel says so.
#[test]
fn turning_the_tools_off_ends_them_for_the_running_session() {
    let (_dir, _logs, mut s) = state(&[("A.md", "a\n")]);
    let (endpoint, token) = tools(&mut s);
    s.agent.editor_tools = true;
    s.agent_set_editor_tools(false);
    assert!(!s.agent.editor_tools, "the chip goes");
    assert!(s.agent.editor_tools_token.is_none());
    let err = Client::connect(&endpoint, &token).err().unwrap();
    assert_eq!(err.code, codes::UNAUTHORIZED);
    let said = |s: &AppState| {
        s.agent
            .transcript
            .items
            .iter()
            .filter(|i| format!("{i:?}").contains(EDITOR_TOOLS_TURNED_OFF))
            .count()
    };
    assert_eq!(said(&s), 1);
    // Off again, or back on: nothing more to end.
    s.agent_set_editor_tools(false);
    s.agent_set_editor_tools(true);
    assert_eq!(said(&s), 1);
}

/// The panel's transcript never shows the token, even said over several chunks and in
/// capitals.
#[test]
fn the_transcript_never_shows_the_token() {
    let (_dir, _logs, mut s) = state(&[("A.md", "a\n")]);
    let (_, token) = tools(&mut s);
    let upper = token.to_uppercase();
    let (a, rest) = upper.split_at(10);
    let (b, c) = rest.split_at(rest.len() / 2);
    for part in ["It is ", a, b, c] {
        s.agent
            .transcript
            .apply_update(doc_agent::acp::SessionUpdate::AgentMessageChunk(
                doc_agent::acp::ContentChunk::new(doc_agent::acp::ContentBlock::Text(
                    doc_agent::acp::TextContent::new(part),
                )),
            ));
    }
    let shown = format!("{:?}", s.agent.transcript.items);
    assert!(!shown.to_lowercase().contains(&token), "{shown}");
    assert!(shown.contains("It is [redacted]"), "{shown}");
}

/// Plausible parameters for `m`: each required one filled in, and for the writes, what makes
/// them a change that could be made (so that, asked first, it waits for the user).
fn params_for(m: &doc_api::MethodSpec, hash: &str) -> Value {
    let mut params = serde_json::Map::new();
    for p in m.params.iter().filter(|p| p.required) {
        let value = match p.kind {
            doc_api::ParamKind::Integer => json!(1),
            doc_api::ParamKind::Text => json!("x"),
            doc_api::ParamKind::String => json!("Plan"),
        };
        params.insert(p.name.to_owned(), value);
    }
    let extra = match m.name {
        "note.create" => json!({"name": "New"}),
        "note.edit" => json!({"old": "Plan", "new": "P"}),
        "note.write" => json!({"content": "x", "base_hash": hash}),
        "note.rename" => json!({"to": "Plan 2"}),
        _ => json!({}),
    };
    for (k, v) in extra.as_object().unwrap() {
        params.insert(k.clone(), v.clone());
    }
    Value::Object(params)
}

/// Every method of the API, called with the session's token: Off refuses them all, read only
/// every write (and no read), and with Ask before each change, only the writes wait for the
/// user.
#[test]
fn every_method_with_the_tools_token_follows_the_access_setting() {
    let (_dir, _logs, mut s) = state(&[("Plan.md", "# Plan\n")]);
    let scoped = tools(&mut s);
    let hash = with_scoped_client(&mut s, &scoped, |mut c| {
        c.call("note.read", json!({"note": "Plan"})).unwrap()["hash"].clone()
    });
    let hash = hash.as_str().unwrap().to_owned();
    let call = |s: &mut AppState, m: &doc_api::MethodSpec| {
        let params = params_for(m, &hash);
        let name = m.name;
        with_scoped_client(s, &scoped, move |mut c| c.call(name, params))
    };

    s.set_api_access(ApiAccess::Off);
    for m in doc_api::METHODS {
        let err = call(&mut s, m).unwrap_err();
        assert_eq!(err.code, codes::FORBIDDEN, "{}: {err:?}", m.name);
    }

    s.set_api_access(ApiAccess::ReadOnly);
    for m in doc_api::METHODS {
        let answer = call(&mut s, m);
        if m.writes() {
            assert_eq!(answer.unwrap_err().code, codes::FORBIDDEN, "{}", m.name);
        } else {
            assert!(
                !matches!(&answer, Err(e) if e.code == codes::FORBIDDEN),
                "{}: {answer:?}",
                m.name
            );
        }
    }

    s.set_api_access(ApiAccess::ReadWrite);
    s.set_asks_before_changes(true);
    for m in doc_api::METHODS {
        let params = params_for(m, &hash);
        let (endpoint, token) = scoped.clone();
        let name = m.name;
        let client = std::thread::spawn(move || {
            Client::connect_as(&endpoint, &token, Some("doc mcp"))
                .unwrap()
                .call(name, params)
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut proposed = false;
        while !client.is_finished() {
            s.poll_api();
            if let Some(p) = s.proposals.items.first() {
                assert_eq!(p.request, m.name);
                let id = p.id;
                s.reject_proposal(id);
                proposed = true;
            }
            assert!(Instant::now() < deadline, "{}: never answered", m.name);
            std::thread::sleep(Duration::from_millis(2));
        }
        let answer = client.join().unwrap();
        assert_eq!(proposed, m.writes(), "{}: {answer:?}", m.name);
        if m.writes() {
            let err = answer.unwrap_err();
            assert_eq!(err.message, super::proposals::REJECTED, "{}", m.name);
        }
    }
    assert_eq!(s.kernel.api_read(Path::new("Plan.md")).unwrap(), "# Plan\n");
}
