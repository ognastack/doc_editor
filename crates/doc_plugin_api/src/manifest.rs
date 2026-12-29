use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Capability {
    #[serde(rename = "vault:read")]
    VaultRead,
    #[serde(rename = "vault:write")]
    VaultWrite,
    #[serde(rename = "editor:read")]
    EditorRead,
    #[serde(rename = "editor:write")]
    EditorWrite,
    #[serde(rename = "commands:register")]
    CommandsRegister,
    #[serde(rename = "markdown:block")]
    MarkdownBlock,
    #[serde(rename = "markdown:transform")]
    MarkdownTransform,
    #[serde(rename = "ui:slot")]
    UiSlot,
    #[serde(rename = "storage:kv")]
    StorageKv,
}

impl Capability {
    pub fn as_str(self) -> &'static str {
        match self {
            Capability::VaultRead => "vault:read",
            Capability::VaultWrite => "vault:write",
            Capability::EditorRead => "editor:read",
            Capability::EditorWrite => "editor:write",
            Capability::CommandsRegister => "commands:register",
            Capability::MarkdownBlock => "markdown:block",
            Capability::MarkdownTransform => "markdown:transform",
            Capability::UiSlot => "ui:slot",
            Capability::StorageKv => "storage:kv",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotLocation {
    SidebarTab,
    InspectorTab,
    StatusBarLeft,
    StatusBarRight,
    /// A separate window, opened with [`crate::PluginEffect::OpenWindow`].
    Window,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginEventKind {
    VaultOpened,
    NoteOpened,
    NoteChanged,
    NoteSaved,
    NoteDeleted,
    ActiveNoteChanged,
    /// The theme the app draws changed (another theme, the mode, a choice, an edited file).
    ThemeChanged,
    /// An event this host doesn't know (a newer plugin's): read without error, and never sent.
    /// Lets an older app load a plugin whose manifest lists an event added later.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginCommandContribution {
    pub id: String,
    pub title: String,
    #[serde(default = "default_plugin_category")]
    pub category: String,
    #[serde(default)]
    pub shortcut: String,
}

fn default_plugin_category() -> String {
    "Plugin".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginSlotContribution {
    pub id: String,
    pub location: SlotLocation,
    pub title: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginContributions {
    #[serde(default)]
    pub commands: Vec<PluginCommandContribution>,
    #[serde(default)]
    pub markdown_blocks: Vec<String>,
    #[serde(default)]
    pub ui_slots: Vec<PluginSlotContribution>,
    #[serde(default)]
    pub events: Vec<PluginEventKind>,
    /// Theme files the plugin ships.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub themes: Vec<crate::PluginThemeContribution>,
}

/// Metadata manifest (`plugin.json`) shipped alongside a plugin's `.wasm` binary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default = "default_api_version")]
    pub api_version: u32,
    #[serde(default = "default_entry")]
    pub entry: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub capabilities: Vec<Capability>,
    #[serde(default)]
    pub contributes: PluginContributions,
}

fn default_api_version() -> u32 {
    crate::API_VERSION
}

fn default_entry() -> String {
    "plugin.wasm".to_string()
}

impl PluginManifest {
    pub fn has_capability(&self, cap: Capability) -> bool {
        self.capabilities.contains(&cap)
    }

    pub fn capability_set(&self) -> HashSet<Capability> {
        self.capabilities.iter().copied().collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginStatus {
    Active,
    Disabled,
    /// Discovered inside a vault that the user has not explicitly trusted yet (Restricted Mode).
    PendingTrust,
    Faulted(String),
}

/// Summary descriptor surfaced to the Plugin Manager UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginInfo {
    pub manifest: PluginManifest,
    pub source_label: String,
    pub status: PluginStatus,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_round_trip_json() {
        let raw = r#"{
            "id": "reading-stats",
            "name": "Reading Stats",
            "version": "0.1.0",
            "api_version": 1,
            "entry": "plugin.wasm",
            "description": "Word counts and callouts",
            "capabilities": ["editor:read", "markdown:block", "ui:slot", "commands:register"],
            "contributes": {
                "commands": [
                    { "id": "reading-stats.insert", "title": "Insert Summary", "category": "Stats" }
                ],
                "markdown_blocks": ["callout", "doc-stats"],
                "ui_slots": [
                    { "id": "stats-panel", "location": "inspector_tab", "title": "Stats" }
                ],
                "events": ["note_opened", "note_changed"]
            }
        }"#;

        let manifest: PluginManifest = serde_json::from_str(raw).unwrap();
        assert_eq!(manifest.id, "reading-stats");
        assert!(manifest.has_capability(Capability::MarkdownBlock));
        assert!(!manifest.has_capability(Capability::VaultWrite));
        assert_eq!(manifest.contributes.markdown_blocks.len(), 2);
        assert_eq!(
            manifest.contributes.ui_slots[0].location,
            SlotLocation::InspectorTab
        );
        assert!(manifest.contributes.themes.is_empty());
    }

    #[test]
    fn a_manifest_lists_its_themes_and_the_theme_event() {
        let raw = r#"{
            "id": "dusk", "name": "Dusk Themes", "version": "1.0.0",
            "contributes": {
                "events": ["theme_changed"],
                "themes": [{ "id": "dusk", "path": "themes/dusk.toml" }]
            }
        }"#;
        let manifest: PluginManifest = serde_json::from_str(raw).unwrap();
        assert_eq!(manifest.contributes.events, [PluginEventKind::ThemeChanged]);
        assert_eq!(manifest.contributes.themes[0].path, "themes/dusk.toml");
    }

    #[test]
    fn an_event_from_a_newer_app_is_read_as_unknown() {
        let raw = r#"{
            "id": "x", "name": "X", "version": "1.0.0",
            "contributes": { "events": ["note_saved", "something_new"] }
        }"#;
        let manifest: PluginManifest = serde_json::from_str(raw).unwrap();
        assert_eq!(
            manifest.contributes.events,
            [PluginEventKind::NoteSaved, PluginEventKind::Unknown]
        );
    }
}
