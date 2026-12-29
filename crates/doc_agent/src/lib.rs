//! Agent Client Protocol (ACP) client for Doc Editor.
//!
//! Runs the user's own coding agent CLI (Antigravity `agy acp`, Gemini CLI `gemini --acp`,
//! Claude Code through `claude-agent-acp`, or any ACP agent) as a child process and speaks
//! JSON-RPC over its stdio. The agent keeps its own login and billing; the editor only hosts
//! the conversation and serves file reads/writes so edits land in open buffers with undo,
//! a reviewable change log, and no conflicts with unsaved typing.
//!
//! This crate is UI- and kernel-agnostic:
//! - [`AgentHandle`] owns the process and two threads (a reader, and a driver that performs
//!   `initialize` / `session/new` / `session/prompt` so the UI thread never blocks).
//! - Everything the agent sends arrives as [`AgentEvent`]s; the host answers agent requests
//!   (`fs/read_text_file`, `fs/write_text_file`, `session/request_permission`) through the
//!   `respond_*` helpers on the handle.
//! - [`Transcript`] and [`ChangeLog`] are plain data models the UI renders.

pub mod changes;
pub mod command;
mod connection;
mod redact;
pub mod transcript;

/// The ACP v1 protocol types, re-exported so hosts need no direct schema dependency.
pub use agent_client_protocol_schema::v1 as acp;

pub use changes::{AgentChange, ChangeLog, LineStats, line_stats};
pub use command::{
    AgentCommand, AgentPreset, AgentRequirement, PRESETS, WithoutProjectSettings, find_program,
    login_shell_path, preset_by_id, without_project_settings,
};
pub use connection::{
    AgentEvent, AgentHandle, AuthMethodInfo, McpServerSpec, STRIPPED_ENV, SpawnOptions,
};
pub use redact::REDACTED;
pub use transcript::{PermissionChoice, PlanItem, ToolDiff, Transcript, TranscriptItem, file_uri};
