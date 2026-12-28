use crate::ui::UiNode;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Lightweight snapshot of the active note passed to plugin invocations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteSnapshot {
    pub rel_path: String,
    pub title: String,
    pub content: String,
    pub cursor_byte: usize,
    pub dirty: bool,
    pub backlink_count: usize,
    pub outgoing_link_count: usize,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub frontmatter: BTreeMap<String, serde_json::Value>,
}

/// Output returned by a plugin's fenced code-block renderer (` ```<lang> `).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BlockRenderOutput {
    Markdown {
        content: String,
    },
    Ui {
        node: UiNode,
    },
    Svg {
        svg: String,
        caption: Option<String>,
    },
}

/// Side-effect actions a plugin can request in its return payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "effect", rename_all = "snake_case")]
pub enum PluginEffect {
    OpenNote {
        rel_path: String,
        #[serde(default)]
        line: Option<usize>,
    },
    InsertText {
        text: String,
    },
    Notify {
        message: String,
    },
    RefreshSlots,
    /// Open (or focus) a window showing one of this plugin's `window` slots.
    OpenWindow {
        slot_id: String,
    },
}

/// Lifecycle events broadcast from `doc_kernel` to subscribed plugins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum PluginEvent {
    VaultOpened {
        vault_name: String,
        note_count: usize,
    },
    NoteOpened {
        rel_path: String,
        title: String,
    },
    NoteChanged {
        rel_path: String,
        word_count: usize,
        char_count: usize,
    },
    NoteSaved {
        rel_path: String,
    },
    NoteDeleted {
        rel_path: String,
    },
    ActiveNoteChanged {
        rel_path: Option<String>,
    },
    /// The theme the app draws changed: [`crate::ThemeTokens`] has a new `revision`.
    ThemeChanged {
        revision: u64,
        dark: bool,
    },
}

/// Host -> Guest RPC envelope passed into Wasm `doc_handle(ptr, len)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum PluginRequest {
    Init {
        vault_name: Option<String>,
    },
    ExecuteCommand {
        command_id: String,
        active_note: Option<NoteSnapshot>,
    },
    RenderBlock {
        lang: String,
        info: String,
        body: String,
        note_path: String,
        active_note: Option<NoteSnapshot>,
    },
    TransformMarkdown {
        note_path: String,
        content: String,
    },
    RenderSlot {
        slot_id: String,
        active_note: Option<NoteSnapshot>,
        vault_note_count: usize,
    },
    UiAction {
        slot_id: String,
        action_id: String,
        #[serde(default)]
        payload: Option<String>,
        active_note: Option<NoteSnapshot>,
    },
    OnEvent {
        event: PluginEvent,
    },
}

/// Guest -> Host return envelope from Wasm `doc_handle(ptr, len)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PluginResponse {
    Ok,
    CommandResult {
        #[serde(default)]
        message: Option<String>,
        #[serde(default)]
        effects: Vec<PluginEffect>,
    },
    BlockOutput {
        output: BlockRenderOutput,
    },
    TransformedMarkdown {
        content: String,
    },
    SlotContent {
        #[serde(default)]
        node: Option<UiNode>,
    },
    Error {
        message: String,
    },
}

/// Guest -> Host synchronous capability-checked call via Wasm import `doc_host::host_call`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
pub enum HostRequest {
    ListNotes,
    ReadNote {
        rel_path: String,
    },
    WriteNote {
        rel_path: String,
        content: String,
    },
    CreateNote {
        rel_path: String,
        initial_content: String,
    },
    GetActiveNote,
    InsertEditorText {
        text: String,
    },
    ShowToast {
        message: String,
    },
    KvGet {
        key: String,
    },
    KvSet {
        key: String,
        value: serde_json::Value,
    },
    /// The design values of the theme the app draws ([`crate::ThemeTokens`]). `schema` asks
    /// for a schema (by default, the host's own); read-only, and allowed while rendering.
    GetThemeTokens {
        #[serde(default)]
        schema: Option<u32>,
    },
}

/// Host -> Guest response for `doc_host::host_call`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum HostResponse {
    Ack,
    Notes { paths: Vec<String> },
    NoteContent { rel_path: String, content: String },
    ActiveNote { note: Option<NoteSnapshot> },
    KvValue { value: Option<serde_json::Value> },
    ThemeTokens { tokens: crate::ThemeTokens },
    Error { message: String },
}
