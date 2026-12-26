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
    use doc_kernel::{ActivityAction as A, ActivityEntry as E, ActivitySource, RefusalReason};
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.windows.registry = WindowRegistry::default();
    s.set_fixed_clock(2026, 12, 26, 16, 40);
    let at = |days: i64, h: u32, m: u32| s.activity_time(days, h, m);
    let gemini = || ActivitySource::Panel {
        name: "Gemini CLI".into(),
    };
    let doc = || ActivitySource::api(Some("doc"));
    let mcp = || ActivitySource::api(Some("doc mcp"));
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
            at(2, 11, 8),
            mcp(),
            A::Edited,
            p("Design/Render.md"),
            Some("# Render\n"),
            Some("# Render\n\nWGPU.\n"),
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
            RefusalReason::ReadOnly,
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
            p("Architecture.md"),
        ),
        E::refused(
            at(0, 15, 30),
            mcp(),
            "Tasks.md",
            "note.edit",
            RefusalReason::OutsideAllowedFolders,
        ),
        E::refused(
            at(0, 15, 50),
            ActivitySource::api(Some("You")),
            "../Outside/secrets.md",
            "note.create",
            RefusalReason::OutsideVault,
        ),
        E::refused(
            at(0, 16, 1),
            ActivitySource::api(None),
            "Welcome.md",
            "note.write",
            RefusalReason::AccessOff,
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

/// The window at a narrow size: the toolbar and footer still fit (capture with
/// `--window win-1`).
pub fn scene_agent_activity_narrow(s: &mut AppState) {
    activity_scene_base(s);
    s.open_agent_activity();
    s.activity.filter = TextEdit::new("Welcome");
    if let Some(entry) = s
        .windows
        .registry
        .entries()
        .iter()
        .find(|e| e.content == WindowContent::AgentActivity)
        .map(|e| e.key.clone())
        && let Some(entry) = s.windows.registry.get_mut(&entry)
    {
        entry.placement = Some(doc_ui::windows::SavedPlacement {
            position: (80, 80),
            content_position: (80, 108),
            content_size: (440, 560),
            scale: 1.0,
            maximized: false,
            full_screen: false,
            restore: None,
            display: None,
            work_area: None,
        });
    }
}

/// The main window after refused writes: the status bar counts them beside the access
/// chip, and the Agent panel has its Activity button.
pub fn scene_agent_activity_status(s: &mut AppState) {
    agent_scene_base(s);
    s.windows.registry = WindowRegistry::default();
    let now = s.activity_now();
    for note in ["Architecture.md", "Tasks.md"] {
        s.kernel.activity.record(doc_kernel::ActivityEntry::refused(
            now,
            doc_kernel::ActivitySource::api(Some("doc")),
            note,
            "note.edit",
            doc_kernel::RefusalReason::ReadOnly,
        ));
    }
}

/// The Agent panel at its narrowest while the agent works: its header's actions (Stop,
/// Quit, Access, Activity, Log) still fit. Runs the test agent (`doc-agent-fake`, built
/// beside the app) when it is there, so the header shows a running agent; otherwise the
/// agent only looks busy.
pub fn scene_agent_header_working(s: &mut AppState) {
    agent_scene_base(s);
    s.layout.backlinks_ratio = 0.95;
    s.agent.log.push_back("agent: started".into());
    let fake = std::env::current_exe().ok().and_then(|exe| {
        let dir = exe.parent()?;
        let name = format!("doc-agent-fake{}", std::env::consts::EXE_SUFFIX);
        [dir.join(&name), dir.parent()?.join(&name)]
            .into_iter()
            .find(|p| p.is_file())
    });
    if let (Some(fake), Some(root)) = (fake, s.kernel.vault_root().map(Path::to_path_buf)) {
        s.kernel.config.agent.preset = Some(doc_ui::state::CUSTOM_PRESET.into());
        s.kernel.config.agent.custom_program = fake.to_string_lossy().into_owned();
        s.kernel.config.set_agent_enabled_for(&root, true);
        s.agent_start();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !s.agent_can_send() && std::time::Instant::now() < deadline {
            s.poll_agent();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        s.agent.input = TextEdit::new("slow");
        s.agent_send();
        s.poll_agent();
    }
    s.agent.status = doc_ui::AgentStatus::Working;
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
    ("agent-activity-narrow", scene_agent_activity_narrow),
    ("agent-header-working", scene_agent_header_working),
];
