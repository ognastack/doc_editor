//! The coding agent panel.

use super::*;
use doc_storage::config::ApiAccess;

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

pub(super) const SCENES: &[Scene] = &[
    ("agent-setup", scene_agent_setup),
    ("agent-session", scene_agent_session),
    ("agent-changes", scene_agent_changes),
    ("agent-access-read-only", scene_agent_access_read_only),
    ("agent-access-off", scene_agent_access_off),
    ("agent-access-folders", scene_agent_access_folders),
    ("agent-access-status", scene_agent_access_status),
];
