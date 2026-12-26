//! The coding agent panel.

use super::*;
use doc_storage::config::{ApiAccess, WriteScope};

fn agent_scene_base(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = false;
    s.layout.backlinks_open = true;
    s.layout.backlinks_ratio = 0.64;
    s.layout.inspector_tab = InspectorTab::Agent;
    s.open_note(Path::new("Welcome.md"), None);
}

pub fn scene_agent_setup(s: &mut AppState) {
    agent_scene_base(s);
    s.kernel.config.agent.preset = Some("gemini".into());
    s.agent.detected = vec![None, Some("/usr/local/bin/gemini".into()), None];
}

/// The status bar's chip for files agents changed, with the agent panel closed.
pub fn scene_agent_changes(s: &mut AppState) {
    agent_scene_base(s);
    s.layout.backlinks_open = false;
    s.agent.changes.record(
        Path::new("Welcome.md"),
        Some("a\n".into()),
        "a\nb\nc\nd\n".into(),
    );
    s.agent.changes.record(
        Path::new("Research/Pricing.md"),
        None,
        "# Pricing\n\n- see [[Competitors]]\n".into(),
    );
}

pub fn scene_agent_session(s: &mut AppState) {
    use doc_agent::acp;
    agent_scene_base(s);
    s.agent.agent_name = Some("Gemini CLI".into());
    s.agent.status = doc_ui::AgentStatus::Working;
    let chunk = |t: &str| {
        acp::SessionUpdate::AgentMessageChunk(acp::ContentChunk::new(acp::ContentBlock::Text(
            acp::TextContent::new(t),
        )))
    };
    let tr = &mut s.agent.transcript;
    tr.notice("Gemini CLI is ready", false);
    tr.push_user(
        "Summarize this note and add a short TODO section at the end",
        vec!["Welcome.md".into()],
    );
    tr.apply_update(acp::SessionUpdate::Plan(acp::Plan::new(vec![
        acp::PlanEntry::new(
            "Read Welcome.md",
            acp::PlanEntryPriority::Medium,
            acp::PlanEntryStatus::Completed,
        ),
        acp::PlanEntry::new(
            "Draft the TODO section",
            acp::PlanEntryPriority::Medium,
            acp::PlanEntryStatus::InProgress,
        ),
    ])));
    tr.apply_update(chunk(
        "**Summary:** the note introduces the vault, its *wikilinks*, and the plugin system.\n\nI'll append a `## TODO` section with three items.",
    ));
    let root = s.kernel.agent_vault_root().unwrap_or_default();
    tr.apply_update(acp::SessionUpdate::ToolCall(
        acp::ToolCall::new("t1", "Edit Welcome.md")
            .kind(acp::ToolKind::Edit)
            .status(acp::ToolCallStatus::Completed)
            .content(vec![acp::ToolCallContent::Diff(
                acp::Diff::new(root.join("Welcome.md"), "a\nb\nc\nd\n").old_text("a\n".to_string()),
            )]),
    ));
    let perm = acp::RequestPermissionRequest::new(
        "s",
        acp::ToolCallUpdate::new(
            "t2",
            acp::ToolCallUpdateFields::new().title("Run `git status` in the vault".to_string()),
        ),
        vec![
            acp::PermissionOption::new("once", "Allow once", acp::PermissionOptionKind::AllowOnce),
            acp::PermissionOption::new(
                "always",
                "Always allow",
                acp::PermissionOptionKind::AllowAlways,
            ),
            acp::PermissionOption::new("no", "Reject", acp::PermissionOptionKind::RejectOnce),
        ],
    );
    tr.push_permission(acp::RequestId::Number(1), &perm);
    s.agent.changes.record(
        Path::new("Welcome.md"),
        Some("a\n".into()),
        "a\nb\nc\nd\n".into(),
    );
    s.agent
        .changes
        .record(Path::new("Ideas/Roadmap.md"), None, "x\ny\n".into());
}

/// The access settings, open in the agent panel, at `access`.
fn access_scene_base(s: &mut AppState, access: ApiAccess) {
    agent_scene_base(s);
    s.set_api_access(access);
    s.status_message = None;
    s.open_agent_settings();
}

/// The default for every vault: agents and terminal tools can read.
pub fn scene_agent_access_read_only(s: &mut AppState) {
    access_scene_base(s, ApiAccess::ReadOnly);
}

pub fn scene_agent_access_off(s: &mut AppState) {
    access_scene_base(s, ApiAccess::Off);
}

/// Read and write, limited to two folders, with a folder typed that isn't in the vault.
pub fn scene_agent_access_folders(s: &mut AppState) {
    access_scene_base(s, ApiAccess::ReadWrite);
    s.agent_add_write_folder("Research");
    s.agent_add_write_folder("Design");
    s.agent.folder_input = TextEdit::new("Drafts");
    s.agent_add_typed_folder();
}

/// The status bar's access indicator with the panel closed: read and write, in some folders.
pub fn scene_agent_access_status(s: &mut AppState) {
    agent_scene_base(s);
    s.layout.backlinks_open = false;
    s.set_api_access(ApiAccess::ReadWrite);
    s.agent_add_write_folder("Research");
    s.status_message = None;
    s.agent.changes.record(
        Path::new("Research/Pricing.md"),
        None,
        "# Pricing\n\n- see [[Competitors]]\n".into(),
    );
}

/// Read and write, anywhere in the vault: no folder list shown.
pub fn scene_agent_access_anywhere(s: &mut AppState) {
    access_scene_base(s, ApiAccess::ReadWrite);
    s.set_agent_write_scope(WriteScope::Anywhere);
    s.status_message = None;
}

/// A listed folder that was renamed outside the editor: marked "(not found)".
pub fn scene_agent_access_not_found(s: &mut AppState) {
    access_scene_base(s, ApiAccess::ReadWrite);
    s.agent_add_write_folder("Research");
    let root = s.kernel.vault_root().unwrap().to_path_buf();
    s.kernel
        .config
        .set_agent_write_folders_for(&root, vec!["Old Drafts".into(), "Research".into()]);
    s.status_message = None;
}

/// A folder inside one already allowed is refused, and isn't suggested.
pub fn scene_agent_access_nested(s: &mut AppState) {
    access_scene_base(s, ApiAccess::ReadWrite);
    s.agent_add_write_folder("Research");
    s.agent.folder_input = TextEdit::new("Research/Notes");
    // The refusal as the folder field shows it. The demo vault has no subfolder to try, so
    // the message is set here; `agent_add_write_folder`'s tests make it for real.
    s.agent.folder_error = Some("Already allowed: it's inside Research".into());
    s.status_message = None;
}

/// The setup view (no agent started yet) with writes limited to folders and none listed:
/// the vault's folders are suggested without opening Access first.
pub fn scene_agent_setup_folders(s: &mut AppState) {
    agent_scene_base(s);
    s.kernel.config.agent.preset = Some("gemini".into());
    s.agent.detected = vec![None, Some("/usr/local/bin/gemini".into()), None];
    s.set_api_access(ApiAccess::ReadWrite);
    s.set_agent_write_scope(WriteScope::OnlyFolders);
    s.status_message = None;
}

/// Under Read only, the panel agent's write is refused: the refusal it got, as its tool call
/// reports it in the conversation.
pub fn scene_agent_refused_write(s: &mut AppState) {
    use doc_agent::acp;
    agent_scene_base(s);
    s.set_api_access(ApiAccess::ReadOnly);
    s.status_message = None;
    s.agent.agent_name = Some("Gemini CLI".into());
    s.agent.status = doc_ui::AgentStatus::Ready;
    let root = s.kernel.agent_vault_root().unwrap_or_default();
    // The kernel's own answer to the agent's write request.
    let refusal = s
        .kernel
        .agent_write(&root.join("Welcome.md"), "# Welcome\n\n## TODO\n")
        .map(|_| ())
        .unwrap_err()
        .to_string();
    let chunk = |t: &str| {
        acp::SessionUpdate::AgentMessageChunk(acp::ContentChunk::new(acp::ContentBlock::Text(
            acp::TextContent::new(t),
        )))
    };
    let tr = &mut s.agent.transcript;
    tr.notice("Gemini CLI is ready", false);
    tr.push_user(
        "Add a short TODO section at the end of this note",
        vec!["Welcome.md".into()],
    );
    tr.apply_update(acp::SessionUpdate::ToolCall(
        acp::ToolCall::new("t1", "Edit Welcome.md")
            .kind(acp::ToolKind::Edit)
            .status(acp::ToolCallStatus::Failed)
            .content(vec![acp::ToolCallContent::Content(acp::Content::new(
                acp::ContentBlock::Text(acp::TextContent::new(refusal)),
            ))]),
    ));
    tr.apply_update(chunk(
        "I couldn't edit **Welcome.md**: this vault is read only for agents. You can allow writing in the Agent panel's **Access** settings, and I'll try again.",
    ));
}

/// A day of agent activity in the demo vault: the Agent panel's agent and terminal tools,
/// refusals, a rename, a note that is gone, and the user's revert and Keep all.
fn activity_scene_base(s: &mut AppState) {
    use doc_kernel::{ActivityAction as A, ActivityEntry as E, ActivitySource};
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.windows.registry = WindowRegistry::default();
    let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 26)
        .unwrap()
        .and_hms_opt(16, 40, 0)
        .unwrap();
    s.clock_override = Some(now);
    let at = |days: i64, h: u32, m: u32| {
        use chrono::TimeZone;
        let day = now.date() - chrono::Duration::days(days);
        chrono::Utc.from_utc_datetime(&day.and_hms_opt(h, m, 0).unwrap())
    };
    let gemini = || ActivitySource::Panel {
        name: "Gemini CLI".into(),
    };
    let doc = || ActivitySource::Api {
        client: Some("doc".into()),
    };
    let mcp = || ActivitySource::Api {
        client: Some("doc mcp".into()),
    };
    let p = Path::new;
    let welcome = "# Welcome\n\nStart here.\n";
    let welcome_todo = "# Welcome\n\nStart here.\n\n## TODO\n- Read the guide\n- Try the graph\n";
    let entries = vec![
        E::change(
            at(2, 11, 5),
            doc(),
            A::Created,
            p("Research/Pricing.md"),
            None,
            Some("# Pricing\n\n- $8 a month\n"),
        ),
        E::change(
            at(2, 11, 6),
            doc(),
            A::Appended,
            p("Tasks.md"),
            Some("# Tasks\n"),
            Some("# Tasks\n- [ ] Pricing page\n"),
        ),
        E::change(
            at(1, 9, 12),
            gemini(),
            A::Edited,
            p("Welcome.md"),
            Some(welcome),
            Some(welcome_todo),
        ),
        E::refused(
            at(1, 9, 14),
            gemini(),
            "Architecture.md",
            "write",
            "read only",
        ),
        E::change(
            at(1, 9, 20),
            ActivitySource::User,
            A::Reverted,
            p("Research/Pricing.md"),
            Some("# Pricing\n\n- $8 a month\n"),
            None,
        ),
        E::renamed(
            at(0, 14, 2),
            mcp(),
            p("Design/Render.md"),
            p("Design/Renderer.md"),
        ),
        {
            let mut e = E::change(
                at(0, 14, 2),
                mcp(),
                A::LinksUpdated,
                p("Architecture.md"),
                Some("[[Render]]\n"),
                Some("[[Renderer]]\n"),
            );
            e.from = Some("Design/Render.md".into());
            e.to = Some("Design/Renderer.md".into());
            e
        },
        E::refused(
            at(0, 15, 30),
            mcp(),
            "Tasks.md",
            "note.edit",
            "outside allowed folders",
        ),
        E::change(
            at(0, 15, 31),
            mcp(),
            A::Edited,
            p("Design/Renderer.md"),
            Some("# Renderer\n"),
            Some("# Renderer\n\nGPU first.\n"),
        ),
        E::refused(
            at(0, 16, 1),
            ActivitySource::Api { client: None },
            "Welcome",
            "note.write",
            "access is off",
        ),
        E::change(
            at(0, 16, 20),
            doc(),
            A::Captured,
            p("Inbox.md"),
            Some("# Inbox\n"),
            Some("# Inbox\n- 16:20 Call the printer\n"),
        ),
        E::change(
            at(0, 16, 35),
            ActivitySource::User,
            A::Kept,
            p("Welcome.md"),
            Some(welcome),
            Some(welcome_todo),
        ),
    ];
    for e in entries {
        s.kernel.activity.record(e);
    }
    s.open_note(Path::new("Welcome.md"), None);
}

/// The Agent Activity window with a mix of changes and refusals (capture with
/// `--window win-1`).
pub fn scene_agent_activity(s: &mut AppState) {
    activity_scene_base(s);
    s.open_agent_activity();
}

/// The window filtered: terminal tools' refusals only.
pub fn scene_agent_activity_filtered(s: &mut AppState) {
    activity_scene_base(s);
    s.open_agent_activity();
    s.activity.source = doc_kernel::SourceFilter::Terminal;
    s.activity.refusals_only = true;
}

/// The window asking before it clears the log.
pub fn scene_agent_activity_clear(s: &mut AppState) {
    activity_scene_base(s);
    s.open_agent_activity();
    s.activity.confirm_clear = true;
}

/// The window for a vault where no agent did anything yet.
pub fn scene_agent_activity_empty(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.windows.registry = WindowRegistry::default();
    s.open_note(Path::new("Welcome.md"), None);
    s.open_agent_activity();
}

/// The main window after refused writes: the status bar counts them beside the access
/// chip, and the Agent panel has its Activity button.
pub fn scene_agent_activity_status(s: &mut AppState) {
    agent_scene_base(s);
    s.windows.registry = WindowRegistry::default();
    let now = chrono::Utc::now();
    for note in ["Architecture.md", "Tasks.md"] {
        s.kernel.activity.record(doc_kernel::ActivityEntry::refused(
            now,
            doc_kernel::ActivitySource::Api {
                client: Some("doc".into()),
            },
            note,
            "note.edit",
            "read only",
        ));
    }
}

pub(super) const SCENES: &[Scene] = &[
    ("agent-setup", scene_agent_setup),
    ("agent-session", scene_agent_session),
    ("agent-changes", scene_agent_changes),
    ("agent-access-read-only", scene_agent_access_read_only),
    ("agent-access-off", scene_agent_access_off),
    ("agent-access-folders", scene_agent_access_folders),
    ("agent-access-status", scene_agent_access_status),
    ("agent-access-anywhere", scene_agent_access_anywhere),
    ("agent-access-not-found", scene_agent_access_not_found),
    ("agent-access-nested", scene_agent_access_nested),
    ("agent-setup-folders", scene_agent_setup_folders),
    ("agent-refused-write", scene_agent_refused_write),
    ("agent-activity", scene_agent_activity),
    ("agent-activity-filtered", scene_agent_activity_filtered),
    ("agent-activity-clear", scene_agent_activity_clear),
    ("agent-activity-empty", scene_agent_activity_empty),
    ("agent-activity-status", scene_agent_activity_status),
];
