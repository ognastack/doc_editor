use crate::Result;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub fn toggle(self) -> Self {
        match self {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        }
    }

    pub fn is_dark(self) -> bool {
        matches!(self, ThemeMode::Dark)
    }
}

/// Which mode the app is in: following the system's light or dark setting, or always one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AppearanceMode {
    #[default]
    System,
    Light,
    Dark,
}

impl AppearanceMode {
    /// System, then Light, then Dark, then System again.
    pub fn cycle(self) -> Self {
        match self {
            AppearanceMode::System => AppearanceMode::Light,
            AppearanceMode::Light => AppearanceMode::Dark,
            AppearanceMode::Dark => AppearanceMode::System,
        }
    }

    /// The mode to draw in, when the system is in dark mode or not.
    pub fn resolve(self, system_dark: bool) -> ThemeMode {
        match self {
            AppearanceMode::Light => ThemeMode::Light,
            AppearanceMode::Dark => ThemeMode::Dark,
            AppearanceMode::System if system_dark => ThemeMode::Dark,
            AppearanceMode::System => ThemeMode::Light,
        }
    }
}

impl From<ThemeMode> for AppearanceMode {
    fn from(m: ThemeMode) -> Self {
        match m {
            ThemeMode::Dark => AppearanceMode::Dark,
            ThemeMode::Light => AppearanceMode::Light,
        }
    }
}

/// How tightly the UI is packed, over the theme's own choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DensityChoice {
    Compact,
    Regular,
    Comfortable,
}

/// How round corners are, over the theme's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CornerChoice {
    Sharp,
    #[default]
    Default,
    Round,
}

/// Whether panes are flat or cards, over the theme's own choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PaneChoice {
    /// As the theme has them (Classic flat, Modern cards).
    #[default]
    ThemeDefault,
    /// Edge to edge, split by rules.
    Flat,
    /// Rounded cards with gutters between them.
    Cards,
}

/// The theme a new install starts in (in the mode the system is in).
pub const FRESH_INSTALL_THEME: &str = "builtin:modern";

/// The theme a config from before themes keeps: the look it always had. Separate from
/// [`FRESH_INSTALL_THEME`], so changing what new installs get never moves anyone's app.
pub const LEGACY_THEME: &str = "builtin:classic";

fn fresh_install_theme_id() -> String {
    FRESH_INSTALL_THEME.to_owned()
}

/// Reads a value leniently: one that isn't what this version understands (a choice it
/// doesn't know, a number written as text, `null`) is the default instead of an error, so a
/// config from a newer version, or edited by hand, still loads.
fn lenient<'de, D, T>(d: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let raw = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(raw).unwrap_or_default())
}

/// [`lenient`] for the theme id, whose default is the fresh-install theme.
fn lenient_theme<'de, D>(d: D) -> std::result::Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = serde_json::Value::deserialize(d)?;
    Ok(match raw {
        serde_json::Value::String(s) if !s.trim().is_empty() => s,
        _ => fresh_install_theme_id(),
    })
}

fn is_theme_default(p: &PaneChoice) -> bool {
    *p == PaneChoice::ThemeDefault
}

/// [`AppearancePreferences::styles`], keeping only the names that are text.
fn lenient_names<'de, D>(d: D) -> std::result::Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = serde_json::Value::deserialize(d)?;
    Ok(match raw {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    })
}

/// [`AppearancePreferences::vault_themes`], dropping entries that aren't `true` or `false`
/// (the vault is asked again).
fn lenient_choices<'de, D>(d: D) -> std::result::Result<HashMap<String, bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = serde_json::Value::deserialize(d)?;
    Ok(match raw {
        serde_json::Value::Object(map) => map
            .into_iter()
            .filter_map(|(k, v)| v.as_bool().map(|b| (k, b)))
            .collect(),
        _ => HashMap::new(),
    })
}

/// [`AppConfig::appearance`]: a block that isn't an object at all is the default as a whole
/// (and [`AppConfig::from_json`] then treats the config as one from before appearance
/// settings); one with a field that can't be read loses only that field.
fn lenient_appearance<'de, D>(d: D) -> std::result::Result<AppearancePreferences, D::Error>
where
    D: serde::Deserializer<'de>,
{
    lenient(d)
}

/// The app's look: the theme, the mode, and the choices that apply over any theme. Every
/// field has a default, and every field is read leniently (a value this version doesn't
/// understand is the default), so a config from before (or after) any of them still reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppearancePreferences {
    /// The chosen theme's id: `builtin:classic`, `user:<file name>`, `vault`, …
    #[serde(default = "fresh_install_theme_id", deserialize_with = "lenient_theme")]
    pub theme: String,
    #[serde(default, deserialize_with = "lenient")]
    pub mode: AppearanceMode,
    /// The accent over the theme's: a colour (`#rrggbb`, `oklch(…)`) or the name of one of the
    /// palette's accent colours (`red`), which has a value for each mode.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient"
    )]
    pub accent: Option<String>,
    /// Unset, the theme's own.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient"
    )]
    pub density: Option<DensityChoice>,
    #[serde(default, deserialize_with = "lenient")]
    pub corners: CornerChoice,
    /// Flat or card panes; unset (the default), the theme's own.
    #[serde(
        default,
        skip_serializing_if = "is_theme_default",
        deserialize_with = "lenient"
    )]
    pub panes: PaneChoice,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient"
    )]
    pub ui_font: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient"
    )]
    pub mono_font: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient"
    )]
    pub editor_font_size: Option<f32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient"
    )]
    pub prose_width: Option<f32>,
    /// The style snippets switched on (their file names, without `.toml`), applied in order.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_names"
    )]
    pub styles: Vec<String>,
    /// Per canonical vault root: whether the vault's own theme is used (`true`) or the user
    /// said no to it (`false`). A vault with no entry hasn't been asked about.
    #[serde(
        default,
        skip_serializing_if = "HashMap::is_empty",
        deserialize_with = "lenient_choices"
    )]
    pub vault_themes: HashMap<String, bool>,
    /// Canonical vault roots whose own theme the user let the Customize editor change: it
    /// writes the vault's file, which belongs to the vault (and to whoever shares it).
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_names"
    )]
    pub vault_theme_edits: Vec<String>,
}

impl Default for AppearancePreferences {
    fn default() -> Self {
        Self {
            theme: fresh_install_theme_id(),
            mode: AppearanceMode::System,
            accent: None,
            density: None,
            corners: CornerChoice::Default,
            panes: PaneChoice::ThemeDefault,
            ui_font: None,
            mono_font: None,
            editor_font_size: None,
            prose_width: None,
            styles: Vec::new(),
            vault_themes: HashMap::new(),
            vault_theme_edits: Vec::new(),
        }
    }
}

impl AppearancePreferences {
    /// Whether the vault at `vault_root` may use its own theme: `Some(true)` allowed,
    /// `Some(false)` declined, `None` not asked yet.
    pub fn vault_theme_choice(&self, vault_root: &Path) -> Option<bool> {
        self.vault_themes
            .get(&vault_root.to_string_lossy().to_string())
            .copied()
    }

    pub fn set_vault_theme_choice(&mut self, vault_root: &Path, use_it: bool) {
        self.vault_themes
            .insert(vault_root.to_string_lossy().to_string(), use_it);
    }

    /// Whether the user let the Customize editor change the vault's own theme file.
    pub fn vault_theme_editable(&self, vault_root: &Path) -> bool {
        let key = vault_root.to_string_lossy();
        self.vault_theme_edits.iter().any(|v| *v == key)
    }

    pub fn set_vault_theme_editable(&mut self, vault_root: &Path, editable: bool) {
        let key = vault_root.to_string_lossy().to_string();
        self.vault_theme_edits.retain(|v| *v != key);
        if editable {
            self.vault_theme_edits.push(key);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ViewMode {
    Editor,
    #[default]
    Split,
    Preview,
}

impl ViewMode {
    pub fn cycle(self) -> Self {
        match self {
            ViewMode::Split => ViewMode::Preview,
            ViewMode::Preview => ViewMode::Editor,
            ViewMode::Editor => ViewMode::Split,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VaultSession {
    #[serde(default)]
    pub open_tabs: Vec<PathBuf>,
    #[serde(default)]
    pub active_tab: Option<PathBuf>,
    #[serde(default = "default_true")]
    pub sidebar_open: bool,
    #[serde(default = "default_sidebar_ratio")]
    pub sidebar_ratio: f32,
    #[serde(default = "default_split_ratio")]
    pub split_ratio: f32,
    #[serde(default)]
    pub backlinks_open: bool,
    #[serde(default = "default_backlinks_ratio")]
    pub backlinks_ratio: f32,
    /// The editor's share of the height when the terminal panel is open. (Whether it is open
    /// is not saved: opening a vault never starts a shell.)
    #[serde(default = "default_terminal_ratio")]
    pub terminal_ratio: f32,
    /// Extra windows open in this vault, saved by the UI layer as opaque JSON (storage does
    /// not know what a window is). Entries the UI cannot read are skipped when restoring.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<serde_json::Value>,
}

fn default_true() -> bool {
    true
}
fn default_sidebar_ratio() -> f32 {
    0.20
}
fn default_split_ratio() -> f32 {
    0.50
}
fn default_terminal_ratio() -> f32 {
    0.66
}
fn default_backlinks_ratio() -> f32 {
    0.78
}

impl Default for VaultSession {
    fn default() -> Self {
        Self {
            open_tabs: Vec::new(),
            active_tab: None,
            sidebar_open: true,
            sidebar_ratio: default_sidebar_ratio(),
            split_ratio: default_split_ratio(),
            backlinks_open: false,
            backlinks_ratio: default_backlinks_ratio(),
            terminal_ratio: default_terminal_ratio(),
            windows: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PluginPreferences {
    /// Plugin IDs explicitly disabled by the user.
    #[serde(default)]
    pub disabled_plugins: HashSet<String>,
    /// Canonical vault root paths whose vault-local `.doc-editor/plugins/` have been explicitly trusted.
    #[serde(default)]
    pub trusted_vaults: HashSet<String>,
    /// Content fingerprints of the vault-local plugins approved when each vault was trusted:
    /// `vault_root -> plugin_dir_name -> blake3(plugin dir contents)`. A plugin that was added
    /// or modified after trust was granted (e.g. by `git pull`) runs only after re-approval.
    #[serde(default)]
    pub trusted_plugin_fingerprints: HashMap<String, HashMap<String, String>>,
    /// Isolated JSON key-value settings per `plugin_id -> key -> value`.
    #[serde(default)]
    pub kv_store: HashMap<String, HashMap<String, serde_json::Value>>,
}

/// Where quick captures go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CaptureTarget {
    /// Appended to the inbox note (`NotePreferences::inbox_note`).
    #[default]
    Inbox,
    /// Appended to today's daily note.
    DailyNote,
}

/// Templates, the daily note and quick capture. Paths are relative to the vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotePreferences {
    /// Folder holding the vault's templates.
    #[serde(default = "default_templates_folder")]
    pub templates_folder: PathBuf,
    /// Folder daily notes go in.
    #[serde(default = "default_daily_folder")]
    pub daily_folder: PathBuf,
    /// Moment-style format of a daily note's name (`YYYY-MM-DD` gives `2026-12-20.md`).
    #[serde(default = "default_daily_format")]
    pub daily_format: String,
    /// Template a new daily note starts from, if the vault has it.
    #[serde(default = "default_daily_template")]
    pub daily_template: PathBuf,
    /// The note quick captures are added to.
    #[serde(default = "default_inbox_note")]
    pub inbox_note: PathBuf,
    #[serde(default)]
    pub capture_target: CaptureTarget,
    /// Folder web clippings are saved in.
    #[serde(default = "default_sources_folder")]
    pub sources_folder: PathBuf,
    /// Tag every clipping gets, so a table can list them (`from: #source`).
    #[serde(default = "default_sources_tag")]
    pub sources_tag: String,
}

fn default_sources_folder() -> PathBuf {
    PathBuf::from("Sources")
}
fn default_sources_tag() -> String {
    "source".into()
}

fn default_templates_folder() -> PathBuf {
    PathBuf::from("Templates")
}
fn default_daily_folder() -> PathBuf {
    PathBuf::from("Daily")
}
fn default_daily_format() -> String {
    "YYYY-MM-DD".into()
}
fn default_daily_template() -> PathBuf {
    PathBuf::from("Templates/Daily.md")
}
fn default_inbox_note() -> PathBuf {
    PathBuf::from("Inbox.md")
}

impl Default for NotePreferences {
    fn default() -> Self {
        Self {
            templates_folder: default_templates_folder(),
            daily_folder: default_daily_folder(),
            daily_format: default_daily_format(),
            daily_template: default_daily_template(),
            inbox_note: default_inbox_note(),
            capture_target: CaptureTarget::default(),
            sources_folder: default_sources_folder(),
            sources_tag: default_sources_tag(),
        }
    }
}

/// What agents may do in a vault: the agent panel's agent (its file requests) and programs
/// given the editor API (shells in the terminal panel, the `doc` command, its MCP server).
/// Agents that run their own commands or file tools aren't limited by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ApiAccess {
    /// Every request is refused.
    Off,
    /// Notes can be read (and shown to the user), not changed.
    #[default]
    ReadOnly,
    /// Notes can be read and changed (within the vault's allowed folders, if writes are
    /// limited to some).
    ReadWrite,
}

/// A vault's stored access level: one this version knows, or one it doesn't (written by a
/// newer version), kept as it was so saving the config doesn't lose it. An unknown level
/// counts as [`ApiAccess::Off`]: a setting that can't be understood never allows more.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StoredAccess {
    Known(ApiAccess),
    Unknown(serde_json::Value),
}

impl StoredAccess {
    /// The level it means here.
    pub fn level(&self) -> ApiAccess {
        match self {
            StoredAccess::Known(level) => *level,
            StoredAccess::Unknown(_) => ApiAccess::Off,
        }
    }
}

/// Where agents may change notes in a vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WriteScope {
    /// Anywhere in the vault.
    #[default]
    Anywhere,
    /// Only inside the vault's allowed folders; with none listed, nowhere.
    OnlyFolders,
}

/// Coding-agent (ACP) settings. The command lives only in this global config, never in vault
/// files, so opening a vault can never choose what program runs. For the same reason the
/// access settings below live here, out of the vault: writing notes can't change them (a
/// program with full access to the user's computer could still edit this file).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentPreferences {
    /// Built-in preset id (`antigravity`, `gemini`, `claude`) or `custom`.
    #[serde(default)]
    pub preset: Option<String>,
    /// Program for the `custom` preset.
    #[serde(default)]
    pub custom_program: String,
    #[serde(default)]
    pub custom_args: Vec<String>,
    /// Canonical vault roots where the user allowed the agent to run.
    #[serde(default)]
    pub enabled_vaults: HashSet<String>,
    /// Agent access per canonical vault root; a vault with no entry is
    /// [`ApiAccess::ReadOnly`]. A level this version doesn't know counts as off, and is kept.
    ///
    /// Keyed by the vault's path: a vault that is moved or renamed on disk starts again from
    /// the defaults (read only, anywhere), as for a vault never opened.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub api_access: HashMap<String, StoredAccess>,
    /// Per canonical vault root: the vault-relative folders (`/`-separated) agents may write
    /// in when writes are limited to folders (see [`Self::write_scope`]). Read leniently: a
    /// vault whose entry isn't a list of names keeps what can be read of it as names (which
    /// match no folder), so a damaged entry limits writes instead of failing the config.
    #[serde(
        default,
        skip_serializing_if = "HashMap::is_empty",
        deserialize_with = "deserialize_folder_map"
    )]
    pub write_folders: HashMap<String, Vec<String>>,
    /// Per canonical vault root: whether writes are limited to the allowed folders. With no
    /// entry, they are when folders are listed (configs from before this setting).
    #[serde(
        default,
        skip_serializing_if = "HashMap::is_empty",
        deserialize_with = "deserialize_scope_map"
    )]
    pub write_scope: HashMap<String, WriteScope>,
    /// Per canonical vault root: whether each change an agent asks for (through the Agent
    /// panel or the editor API) waits for the user to apply or reject it. Off unless set.
    /// A value that isn't `true` or `false` reads as `true`: a setting that can't be
    /// understood never allows more.
    #[serde(
        default,
        skip_serializing_if = "HashMap::is_empty",
        deserialize_with = "deserialize_ask_map"
    )]
    pub ask_before_changes: HashMap<String, bool>,
    /// Per canonical vault root: whether an agent session that read a note clipped from the
    /// web has its later changes wait for the user (as with [`Self::ask_before_changes`]).
    /// On unless turned off: only `false` is stored, and a value that isn't `true` or
    /// `false` reads as on.
    #[serde(
        default,
        skip_serializing_if = "HashMap::is_empty",
        deserialize_with = "deserialize_ask_after_web"
    )]
    pub ask_after_web: HashMap<String, bool>,
    /// Per canonical vault root: when the user last looked at the vault's agent activity log
    /// (milliseconds since 1970, UTC). The status bar counts refused writes newer than this.
    /// A value that isn't a number is dropped (the count starts again from all refusals).
    #[serde(
        default,
        skip_serializing_if = "HashMap::is_empty",
        deserialize_with = "deserialize_seen_map"
    )]
    pub activity_seen: HashMap<String, i64>,
    /// Whether the Agent panel's agent is given the editor's own tools (the `doc mcp` server)
    /// when its session starts. They follow the vault's access settings like any other agent
    /// request. On unless turned off; a value that isn't `true` or `false` reads as on.
    #[serde(default = "default_true", deserialize_with = "lenient_on")]
    pub editor_tools: bool,
}

impl Default for AgentPreferences {
    fn default() -> Self {
        Self {
            preset: None,
            custom_program: String::new(),
            custom_args: Vec::new(),
            enabled_vaults: HashSet::new(),
            api_access: HashMap::new(),
            write_folders: HashMap::new(),
            write_scope: HashMap::new(),
            ask_before_changes: HashMap::new(),
            ask_after_web: HashMap::new(),
            activity_seen: HashMap::new(),
            editor_tools: true,
        }
    }
}

/// Read a setting that is on by default: anything but `false` (a value this version doesn't
/// understand, `null`) reads as on.
fn lenient_on<'de, D>(d: D) -> std::result::Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = serde_json::Value::deserialize(d)?;
    Ok(raw.as_bool().unwrap_or(true))
}

/// Read [`AgentPreferences::ask_before_changes`]: a value that isn't a boolean asks.
fn deserialize_ask_map<'de, D>(d: D) -> std::result::Result<HashMap<String, bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw: HashMap<String, serde_json::Value> = HashMap::deserialize(d)?;
    Ok(raw
        .into_iter()
        .map(|(k, v)| (k, v.as_bool().unwrap_or(true)))
        .collect())
}

/// Read [`AgentPreferences::ask_after_web`]: anything but a map is no choices made (so every
/// vault asks, the default), never a config that fails to load.
fn deserialize_ask_after_web<'de, D>(d: D) -> std::result::Result<HashMap<String, bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = serde_json::Value::deserialize(d)?;
    let serde_json::Value::Object(map) = raw else {
        return Ok(HashMap::new());
    };
    Ok(map
        .into_iter()
        .map(|(k, v)| (k, v.as_bool().unwrap_or(true)))
        .collect())
}

/// Read [`AgentPreferences::activity_seen`], dropping entries that aren't numbers.
fn deserialize_seen_map<'de, D>(d: D) -> std::result::Result<HashMap<String, i64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw: HashMap<String, serde_json::Value> = HashMap::deserialize(d)?;
    Ok(raw
        .into_iter()
        .filter_map(|(k, v)| v.as_i64().map(|ms| (k, ms)))
        .collect())
}

/// Read [`AgentPreferences::write_folders`] without failing the config over one bad entry.
fn deserialize_folder_map<'de, D>(
    d: D,
) -> std::result::Result<HashMap<String, Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let as_name = |v: serde_json::Value| match v {
        serde_json::Value::String(s) => s,
        other => other.to_string(),
    };
    let raw: HashMap<String, serde_json::Value> = HashMap::deserialize(d)?;
    Ok(raw
        .into_iter()
        .map(|(k, v)| {
            let names = match v {
                serde_json::Value::Array(items) => items.into_iter().map(as_name).collect(),
                serde_json::Value::Null => vec!["null".to_owned()],
                other => vec![as_name(other)],
            };
            (k, names)
        })
        .collect())
}

/// Read [`AgentPreferences::write_scope`]; a value this version doesn't know limits writes
/// to the folders (the narrower choice).
fn deserialize_scope_map<'de, D>(d: D) -> std::result::Result<HashMap<String, WriteScope>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw: HashMap<String, serde_json::Value> = HashMap::deserialize(d)?;
    Ok(raw
        .into_iter()
        .map(|(k, v)| {
            let scope = serde_json::from_value(v).unwrap_or(WriteScope::OnlyFolders);
            (k, scope)
        })
        .collect())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppConfig {
    /// The look: theme, mode and the choices over it.
    #[serde(default, deserialize_with = "lenient_appearance")]
    pub appearance: AppearancePreferences,
    /// The light or dark mode of configs from before [`Self::appearance`]: read into it once,
    /// and never written. A value that isn't Light or Dark reads as none.
    #[serde(
        default,
        rename = "theme",
        skip_serializing,
        deserialize_with = "lenient"
    )]
    legacy_theme: Option<ThemeMode>,
    #[serde(default)]
    pub view_mode: ViewMode,
    #[serde(default)]
    pub last_vault: Option<PathBuf>,
    #[serde(default)]
    pub recent_vaults: Vec<PathBuf>,
    /// Where the last vault made with "New Vault…" went; the next one defaults there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_vault_parent: Option<PathBuf>,
    #[serde(default)]
    pub sessions: HashMap<String, VaultSession>,
    #[serde(default)]
    pub plugins: PluginPreferences,
    #[serde(default)]
    pub agent: AgentPreferences,
    #[serde(default)]
    pub notes: NotePreferences,
    /// The vaults' own agent config the user trusted, by vault, then agent family (see
    /// [`crate::agent_config`]). An entry that can't be read is dropped: that agent asks again.
    #[serde(
        default,
        skip_serializing_if = "HashMap::is_empty",
        deserialize_with = "crate::agent_config::lenient_approvals"
    )]
    pub agent_config_trust: crate::agent_config::ConfigApprovals,
    /// Set when the config file exists but could not be read (a lock, a permission or mount
    /// problem): these are defaults, and saving them would wipe the real settings.
    #[serde(skip)]
    pub(crate) save_blocked: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            appearance: AppearancePreferences::default(),
            legacy_theme: None,
            view_mode: ViewMode::Split,
            last_vault: None,
            recent_vaults: Vec::new(),
            new_vault_parent: None,
            sessions: HashMap::new(),
            plugins: PluginPreferences::default(),
            agent: AgentPreferences::default(),
            notes: NotePreferences::default(),
            agent_config_trust: HashMap::new(),
            save_blocked: false,
        }
    }
}

impl AppConfig {
    pub fn default_config_dir() -> Option<PathBuf> {
        ProjectDirs::from("com", "doceditor", "DocEditor")
            .map(|dirs| dirs.config_dir().to_path_buf())
    }

    pub fn default_config_path() -> Option<PathBuf> {
        Self::default_config_dir().map(|dir| dir.join("config.json"))
    }

    pub fn default_plugins_dir() -> Option<PathBuf> {
        Self::default_config_dir().map(|dir| dir.join("plugins"))
    }

    pub fn vault_plugins_dir(vault_root: &Path) -> PathBuf {
        vault_root.join(".doc-editor").join("plugins")
    }

    pub fn load_default() -> Self {
        let Some(path) = Self::default_config_path() else {
            return Self::default();
        };
        Self::load_or_recover(&path)
    }

    /// Load `path`; if it exists but cannot be parsed, move it aside to
    /// `<name>.corrupt-<unix-secs>` (so trusted vaults, sessions and plugin data can be recovered
    /// by hand) instead of silently overwriting it with defaults on the next save.
    ///
    /// A file that can't be *read* (locked by another program, a permission or mount problem)
    /// is not corrupt: it is left where it is, and the defaults returned are never saved over
    /// it by [`Self::save_default`].
    pub fn load_or_recover(path: &Path) -> Self {
        let mut loaded = Self::load_from(path);
        // A lock (antivirus, sync client) or a full file table is often gone a moment later.
        for _ in 0..3 {
            match &loaded {
                Err(crate::StorageError::Io(e)) if e.kind() != std::io::ErrorKind::InvalidData => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    loaded = Self::load_from(path);
                }
                _ => break,
            }
        }
        match loaded {
            Ok(cfg) => cfg,
            Err(crate::StorageError::Io(err)) if err.kind() != std::io::ErrorKind::InvalidData => {
                eprintln!(
                    "doc-editor: could not read config {} ({err}); using defaults this session \
                     and leaving the file as it is",
                    path.display()
                );
                Self {
                    save_blocked: true,
                    ..Self::for_existing_install()
                }
            }
            Err(err) => {
                let secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                // Never over an earlier backup (two failures in the same second).
                let backup = (0..100)
                    .map(|n| {
                        let mut b = path.as_os_str().to_owned();
                        b.push(format!(".corrupt-{secs}"));
                        if n > 0 {
                            b.push(format!("-{n}"));
                        }
                        PathBuf::from(b)
                    })
                    .find(|b| fs::symlink_metadata(b).is_err());
                let moved = backup.as_ref().is_some_and(|b| fs::rename(path, b).is_ok());
                let backup = backup.unwrap_or_default();
                eprintln!(
                    "doc-editor: could not load config {} ({err}); {}",
                    path.display(),
                    if moved {
                        format!("moved it to {}", PathBuf::from(&backup).display())
                    } else {
                        "using defaults".to_string()
                    }
                );
                Self::for_existing_install()
            }
        }
    }

    /// The defaults for someone whose config file is there but can't be used (unreadable, or
    /// moved aside as corrupt): they have used the app before, so they keep the look a config
    /// from before themes keeps, Classic ([`LEGACY_THEME`]) in the dark mode, not a new
    /// install's.
    pub fn for_existing_install() -> Self {
        let mut cfg = Self::default();
        cfg.appearance.theme = LEGACY_THEME.to_owned();
        cfg.appearance.mode = ThemeMode::Dark.into();
        cfg
    }

    pub fn save_default(&self) -> Result<()> {
        if self.save_blocked {
            return Err(crate::StorageError::PermissionDenied(
                "the config file could not be read at startup; not overwriting it".into(),
            ));
        }
        if let Some(path) = Self::default_config_path() {
            self.save_keeping_agent_access_to(&path)?;
        }
        Ok(())
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        Self::from_json(&raw)
    }

    /// Reads a config file's text. A config from before appearance settings (or whose
    /// appearance block isn't one at all) keeps its light or dark mode (Dark, the old default,
    /// if it had none) and the theme it had, Classic ([`LEGACY_THEME`]), written out
    /// explicitly from then on.
    pub fn from_json(raw: &str) -> Result<Self> {
        let value: serde_json::Value = serde_json::from_str(raw)?;
        let has_appearance = value.get("appearance").is_some_and(|a| a.is_object());
        let mut cfg: AppConfig = serde_json::from_value(value)?;
        if !has_appearance {
            cfg.appearance = AppearancePreferences {
                theme: LEGACY_THEME.to_owned(),
                mode: cfg.legacy_theme.unwrap_or(ThemeMode::Dark).into(),
                ..AppearancePreferences::default()
            };
        }
        cfg.legacy_theme = None;
        Ok(cfg)
    }

    /// Write only the appearance settings into the config file at `path`, keeping everything
    /// else as the file has it (another window or process may have changed it). With no file
    /// yet, the whole config is written.
    pub fn save_appearance_to(&self, path: &Path) -> Result<()> {
        if self.save_blocked {
            return Err(crate::StorageError::PermissionDenied(
                "the config file could not be read at startup; not overwriting it".into(),
            ));
        }
        match Self::load_from(path) {
            Ok(mut on_disk) if path.exists() => {
                on_disk.appearance = self.appearance.clone();
                on_disk.save_to(path)
            }
            Ok(_) => self.save_to(path),
            Err(e) => Err(e),
        }
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        // It names trusted vaults and holds plugin data: for its owner only.
        crate::vault::atomic_write_private(path, json.as_bytes())?;
        Ok(())
    }

    pub fn record_recent_vault(&mut self, vault_root: PathBuf) {
        self.last_vault = Some(vault_root.clone());
        self.recent_vaults.retain(|p| p != &vault_root);
        self.recent_vaults.insert(0, vault_root);
        self.recent_vaults.truncate(10);
    }

    /// Recent vault roots that still exist as folders, newest first.
    pub fn existing_recent_vaults(&self) -> Vec<PathBuf> {
        self.recent_vaults
            .iter()
            .filter(|p| p.is_dir())
            .cloned()
            .collect()
    }

    /// Drop a vault from the recent list (and from `last_vault`), keeping its session.
    pub fn forget_recent_vault(&mut self, vault_root: &Path) {
        self.recent_vaults.retain(|p| p != vault_root);
        if self.last_vault.as_deref() == Some(vault_root) {
            self.last_vault = None;
        }
    }

    /// Forget which vault was open last, so the next launch starts on the welcome screen.
    pub fn clear_last_vault(&mut self) {
        self.last_vault = None;
    }

    pub fn session_for(&self, vault_root: &Path) -> VaultSession {
        let key = vault_root.to_string_lossy().to_string();
        self.sessions.get(&key).cloned().unwrap_or_default()
    }

    pub fn save_session(&mut self, vault_root: &Path, session: VaultSession) {
        let key = vault_root.to_string_lossy().to_string();
        self.sessions.insert(key, session);
    }

    pub fn is_vault_trusted(&self, vault_root: &Path) -> bool {
        let key = vault_root.to_string_lossy().to_string();
        self.plugins.trusted_vaults.contains(&key)
    }

    /// Trust (or restrict) a vault's local plugins. Trusting pins the exact contents of every
    /// plugin currently in `<vault>/.doc-editor/plugins/`.
    pub fn set_vault_trusted(&mut self, vault_root: &Path, trusted: bool) {
        let key = vault_root.to_string_lossy().to_string();
        if trusted {
            let fingerprints = fingerprint_plugin_dirs(&Self::vault_plugins_dir(vault_root));
            self.plugins.trusted_vaults.insert(key.clone());
            self.plugins
                .trusted_plugin_fingerprints
                .insert(key, fingerprints);
        } else {
            self.plugins.trusted_vaults.remove(&key);
            self.plugins.trusted_plugin_fingerprints.remove(&key);
        }
    }

    /// `true` only if the vault is trusted **and** `plugin_dir` still has exactly the contents
    /// that were approved when trust was granted.
    pub fn is_vault_plugin_trusted(&self, vault_root: &Path, plugin_dir: &Path) -> bool {
        let key = vault_root.to_string_lossy().to_string();
        if !self.plugins.trusted_vaults.contains(&key) {
            return false;
        }
        let Some(name) = plugin_dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
        else {
            return false;
        };
        let Some(approved) = self
            .plugins
            .trusted_plugin_fingerprints
            .get(&key)
            .and_then(|m| m.get(&name))
        else {
            return false;
        };
        plugin_dir_fingerprint(plugin_dir).as_deref() == Some(approved.as_str())
    }

    /// `true` if the vault is trusted and holds an approval for a plugin folder of this name.
    /// Cheap (reads nothing); the loader uses it to decide whether to read a module at all.
    pub fn has_vault_plugin_approval(&self, vault_root: &Path, plugin_dir: &Path) -> bool {
        let key = vault_root.to_string_lossy().to_string();
        self.plugins.trusted_vaults.contains(&key)
            && plugin_dir.file_name().is_some_and(|name| {
                self.plugins
                    .trusted_plugin_fingerprints
                    .get(&key)
                    .is_some_and(|m| m.contains_key(name.to_string_lossy().as_ref()))
            })
    }

    /// Like [`Self::is_vault_plugin_trusted`], but `loaded` gives the bytes the caller has
    /// already read (relative slash path, bytes), and those are hashed in place of the files
    /// on disk. Trust is then checked against exactly the bytes that will run, so a file
    /// swapped between the check and the read cannot slip through.
    pub fn is_vault_plugin_trusted_with(
        &self,
        vault_root: &Path,
        plugin_dir: &Path,
        loaded: &[(&str, &[u8])],
    ) -> bool {
        if !self.has_vault_plugin_approval(vault_root, plugin_dir) {
            return false;
        }
        let key = vault_root.to_string_lossy().to_string();
        let name = plugin_dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let approved = &self.plugins.trusted_plugin_fingerprints[&key][&name];
        plugin_dir_fingerprint_with(plugin_dir, loaded).as_deref() == Some(approved.as_str())
    }

    pub fn is_agent_enabled_for(&self, vault_root: &Path) -> bool {
        let key = vault_root.to_string_lossy().to_string();
        self.agent.enabled_vaults.contains(&key)
    }

    pub fn set_agent_enabled_for(&mut self, vault_root: &Path, enabled: bool) {
        let key = vault_root.to_string_lossy().to_string();
        if enabled {
            self.agent.enabled_vaults.insert(key);
        } else {
            self.agent.enabled_vaults.remove(&key);
        }
    }

    /// What the editor API may do in the vault at `vault_root` (read only unless the user
    /// chose otherwise).
    pub fn api_access_for(&self, vault_root: &Path) -> ApiAccess {
        let key = vault_root.to_string_lossy().to_string();
        self.agent
            .api_access
            .get(&key)
            .map(StoredAccess::level)
            .unwrap_or_default()
    }

    pub fn set_api_access_for(&mut self, vault_root: &Path, access: ApiAccess) {
        let key = vault_root.to_string_lossy().to_string();
        if access == ApiAccess::default() {
            self.agent.api_access.remove(&key);
        } else {
            self.agent
                .api_access
                .insert(key, StoredAccess::Known(access));
        }
    }

    /// Whether each agent change in the vault at `vault_root` waits for the user's approval
    /// (off unless the user turned it on).
    pub fn asks_before_changes_for(&self, vault_root: &Path) -> bool {
        let key = vault_root.to_string_lossy().to_string();
        self.agent
            .ask_before_changes
            .get(&key)
            .copied()
            .unwrap_or(false)
    }

    pub fn set_asks_before_changes_for(&mut self, vault_root: &Path, ask: bool) {
        let key = vault_root.to_string_lossy().to_string();
        if ask {
            self.agent.ask_before_changes.insert(key, true);
        } else {
            self.agent.ask_before_changes.remove(&key);
        }
    }

    /// Whether, in the vault at `vault_root`, an agent session that read web content has its
    /// later changes wait for the user (on unless the user turned it off).
    pub fn asks_after_web_for(&self, vault_root: &Path) -> bool {
        let key = vault_root.to_string_lossy().to_string();
        self.agent.ask_after_web.get(&key).copied().unwrap_or(true)
    }

    pub fn set_asks_after_web_for(&mut self, vault_root: &Path, ask: bool) {
        let key = vault_root.to_string_lossy().to_string();
        if ask {
            self.agent.ask_after_web.remove(&key);
        } else {
            self.agent.ask_after_web.insert(key, false);
        }
    }

    /// When the user last looked at the agent activity log of the vault at `vault_root`
    /// (milliseconds since 1970, UTC), if ever.
    pub fn activity_seen_for(&self, vault_root: &Path) -> Option<i64> {
        let key = vault_root.to_string_lossy().to_string();
        self.agent.activity_seen.get(&key).copied()
    }

    pub fn set_activity_seen_for(&mut self, vault_root: &Path, millis: i64) {
        let key = vault_root.to_string_lossy().to_string();
        self.agent.activity_seen.insert(key, millis);
    }

    /// Whether agents may write anywhere in the vault at `vault_root` or only in its allowed
    /// folders. With no choice stored: only in them if any are listed.
    pub fn agent_write_scope_for(&self, vault_root: &Path) -> WriteScope {
        let key = vault_root.to_string_lossy().to_string();
        if let Some(scope) = self.agent.write_scope.get(&key) {
            return *scope;
        }
        match self.agent.write_folders.get(&key) {
            Some(folders) if !folders.is_empty() => WriteScope::OnlyFolders,
            _ => WriteScope::Anywhere,
        }
    }

    pub fn set_agent_write_scope_for(&mut self, vault_root: &Path, scope: WriteScope) {
        let key = vault_root.to_string_lossy().to_string();
        self.agent.write_scope.insert(key, scope);
    }

    /// The folders agents may write in, in the vault at `vault_root`, as the user entered them
    /// (vault-relative, `/`-separated). Empty: anywhere in the vault.
    pub fn agent_write_folders_for(&self, vault_root: &Path) -> &[String] {
        let key = vault_root.to_string_lossy().to_string();
        self.agent
            .write_folders
            .get(&key)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Set the vault's allowed folders. A scope the user chose is kept; with none chosen,
    /// listing folders limits writes to them (as in configs from before the choice), and
    /// emptying the list of a vault limited to folders leaves it limited (nowhere): removing
    /// the last folder never widens access.
    pub fn set_agent_write_folders_for(&mut self, vault_root: &Path, folders: Vec<String>) {
        let was_limited = self.agent_write_scope_for(vault_root) == WriteScope::OnlyFolders;
        let key = vault_root.to_string_lossy().to_string();
        if folders.is_empty() {
            self.agent.write_folders.remove(&key);
            if was_limited {
                self.agent.write_scope.insert(key, WriteScope::OnlyFolders);
            }
        } else {
            self.agent.write_folders.insert(key, folders);
        }
    }

    /// Take this vault's agent access settings (level, folders, scope) from `self` into
    /// `other`, leaving every other vault's as `other` has them.
    fn copy_agent_access_for(&self, vault_root: &Path, other: &mut AppConfig) {
        let key = vault_root.to_string_lossy().to_string();
        fn copy<V: Clone>(key: &str, from: &HashMap<String, V>, to: &mut HashMap<String, V>) {
            match from.get(key) {
                Some(v) => {
                    to.insert(key.to_owned(), v.clone());
                }
                None => {
                    to.remove(key);
                }
            }
        }
        copy(&key, &self.agent.api_access, &mut other.agent.api_access);
        copy(
            &key,
            &self.agent.write_folders,
            &mut other.agent.write_folders,
        );
        copy(&key, &self.agent.write_scope, &mut other.agent.write_scope);
        copy(
            &key,
            &self.agent.ask_before_changes,
            &mut other.agent.ask_before_changes,
        );
        copy(
            &key,
            &self.agent.ask_after_web,
            &mut other.agent.ask_after_web,
        );
    }

    /// Save a change to one vault's agent access settings: the config file is read again and
    /// only that vault's access entries are replaced, so two app processes don't undo each
    /// other's access changes. If the file can't be read as a config, the whole config is
    /// saved instead (as [`Self::save_to`]).
    pub fn save_agent_access_to(&self, path: &Path, vault_root: &Path) -> Result<()> {
        if self.save_blocked {
            return Err(crate::StorageError::PermissionDenied(
                "the config file could not be read at startup; not overwriting it".into(),
            ));
        }
        let Ok(mut on_disk) = Self::load_from(path) else {
            return self.save_to(path);
        };
        self.copy_agent_access_for(vault_root, &mut on_disk);
        let mut merged = self.clone();
        // Appearance is saved on its own (`save_appearance_to`); the file's is the latest.
        if path.exists() {
            merged.appearance = on_disk.appearance;
        }
        merged.agent.api_access = on_disk.agent.api_access;
        merged.agent.write_folders = on_disk.agent.write_folders;
        merged.agent.write_scope = on_disk.agent.write_scope;
        merged.agent.ask_before_changes = on_disk.agent.ask_before_changes;
        merged.agent.ask_after_web = on_disk.agent.ask_after_web;
        merged.agent_config_trust = on_disk.agent_config_trust;
        merged.save_to(path)
    }

    /// Save a change to which of one vault's agent settings the user trusted (`family`'s, or
    /// with `None` every agent's, as after "Stop trusting"): the config file is read again and
    /// only that entry is replaced. Every other save keeps the file's entries
    /// ([`Self::save_keeping_agent_access_to`]), so a process holding an older copy never
    /// brings back a trust the user took away. If the file can't be read as a config, the
    /// whole config is saved instead.
    pub fn save_agent_config_trust_to(
        &self,
        path: &Path,
        vault_root: &Path,
        family: Option<crate::agent_config::AgentFamily>,
    ) -> Result<()> {
        if self.save_blocked {
            return Err(crate::StorageError::PermissionDenied(
                "the config file could not be read at startup; not overwriting it".into(),
            ));
        }
        let mut on_disk = match Self::load_from(path) {
            Ok(c) if path.exists() => c,
            _ => return self.save_to(path),
        };
        let key = vault_root.to_string_lossy().into_owned();
        let mine = self.agent_config_trust.get(&key);
        match family {
            None => match mine {
                Some(m) if !m.is_empty() => {
                    on_disk.agent_config_trust.insert(key, m.clone());
                }
                _ => {
                    on_disk.agent_config_trust.remove(&key);
                }
            },
            Some(f) => {
                let entry = on_disk.agent_config_trust.entry(key.clone()).or_default();
                match mine.and_then(|m| m.get(f.id())) {
                    Some(a) => {
                        entry.insert(f.id().to_owned(), a.clone());
                    }
                    None => {
                        entry.remove(f.id());
                    }
                }
                if entry.is_empty() {
                    on_disk.agent_config_trust.remove(&key);
                }
            }
        }
        let mut merged = self.clone();
        merged.agent_config_trust = on_disk.agent_config_trust;
        merged.appearance = on_disk.appearance;
        merged.agent.api_access = on_disk.agent.api_access;
        merged.agent.write_folders = on_disk.agent.write_folders;
        merged.agent.write_scope = on_disk.agent.write_scope;
        merged.agent.ask_before_changes = on_disk.agent.ask_before_changes;
        merged.agent.ask_after_web = on_disk.agent.ask_after_web;
        merged.save_to(path)
    }

    /// Take which agent settings the user trusted from the config file at `path` (another
    /// process may have changed them). Nothing changes if the file can't be read.
    pub fn reload_agent_config_trust_from(&mut self, path: &Path) {
        if let Ok(on_disk) = Self::load_from(path)
            && path.exists()
        {
            self.agent_config_trust = on_disk.agent_config_trust;
        }
    }

    /// [`Self::save_agent_access_to`] the default config file.
    pub fn save_agent_access(&self, vault_root: &Path) -> Result<()> {
        match Self::default_config_path() {
            Some(path) => self.save_agent_access_to(&path, vault_root),
            None => Ok(()),
        }
    }

    /// Save everything but the agent access settings, the trusted agent settings and the
    /// appearance, which are taken from
    /// the file as it is (they are saved on their own, when they change, by
    /// [`Self::save_agent_access_to`] and [`Self::save_appearance_to`]), so an ordinary save
    /// never undoes another process's access or theme change.
    pub fn save_keeping_agent_access_to(&self, path: &Path) -> Result<()> {
        if self.save_blocked {
            return Err(crate::StorageError::PermissionDenied(
                "the config file could not be read at startup; not overwriting it".into(),
            ));
        }
        match Self::load_from(path) {
            Ok(on_disk) if path.exists() => {
                let mut merged = self.clone();
                // Appearance is saved on its own (`save_appearance_to`), so another window's
                // or process's theme choice in the file is kept.
                merged.appearance = on_disk.appearance;
                merged.agent.api_access = on_disk.agent.api_access;
                merged.agent.write_folders = on_disk.agent.write_folders;
                merged.agent.write_scope = on_disk.agent.write_scope;
                merged.agent.ask_before_changes = on_disk.agent.ask_before_changes;
                merged.agent.ask_after_web = on_disk.agent.ask_after_web;
                // Saved on its own too (`save_agent_config_trust_to`).
                merged.agent_config_trust = on_disk.agent_config_trust;
                merged.save_to(path)
            }
            _ => self.save_to(path),
        }
    }

    /// Replace the agent access settings with the ones in the config file at `path` (another
    /// process may have changed them), keeping this process's own entries for `keep` (vaults
    /// whose change couldn't be saved; it applies until the app quits). Nothing changes if
    /// the file can't be read.
    pub fn reload_agent_access_from(&mut self, path: &Path, keep: &[PathBuf]) {
        let Ok(mut on_disk) = Self::load_from(path) else {
            return;
        };
        for root in keep {
            self.copy_agent_access_for(root, &mut on_disk);
        }
        self.agent.api_access = on_disk.agent.api_access;
        self.agent.write_folders = on_disk.agent.write_folders;
        self.agent.write_scope = on_disk.agent.write_scope;
        self.agent.ask_before_changes = on_disk.agent.ask_before_changes;
        self.agent.ask_after_web = on_disk.agent.ask_after_web;
    }

    pub fn is_plugin_enabled(&self, plugin_id: &str) -> bool {
        !self.plugins.disabled_plugins.contains(plugin_id)
    }

    pub fn set_plugin_enabled(&mut self, plugin_id: &str, enabled: bool) {
        if enabled {
            self.plugins.disabled_plugins.remove(plugin_id);
        } else {
            self.plugins.disabled_plugins.insert(plugin_id.to_string());
        }
    }

    pub fn plugin_kv_get(&self, plugin_id: &str, key: &str) -> Option<&serde_json::Value> {
        self.plugins.kv_store.get(plugin_id)?.get(key)
    }

    pub fn plugin_kv_set(&mut self, plugin_id: &str, key: String, value: serde_json::Value) {
        self.plugins
            .kv_store
            .entry(plugin_id.to_string())
            .or_default()
            .insert(key, value);
    }
}

/// Fingerprint every plugin directory directly under `plugins_root`, keyed by directory name.
pub fn fingerprint_plugin_dirs(plugins_root: &Path) -> HashMap<String, String> {
    let Ok(entries) = fs::read_dir(plugins_root) else {
        return HashMap::new();
    };
    entries
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            plugin_dir_fingerprint(&e.path()).map(|fp| (name, fp))
        })
        .collect()
}

/// BLAKE3 over every file in a plugin directory (relative path + length + bytes, in sorted
/// order). File symlinks are hashed by the content they point to, since that is what the
/// loader reads. A folder symlink inside the plugin directory is not followed, so its contents
/// could change without changing the hash: a plugin directory containing one (or one that
/// cannot be fully read) has no fingerprint and can never be trusted. The plugin directory
/// itself may be a symlink: its contents are walked and hashed like any other.
pub fn plugin_dir_fingerprint(plugin_dir: &Path) -> Option<String> {
    plugin_dir_fingerprint_with(plugin_dir, &[])
}

/// [`plugin_dir_fingerprint`], hashing the given in-memory bytes (keyed by relative slash
/// path) in place of those files on disk. Each given file must still exist in the folder,
/// or there is no fingerprint.
pub fn plugin_dir_fingerprint_with(plugin_dir: &Path, loaded: &[(&str, &[u8])]) -> Option<String> {
    let mut overrides: HashMap<&str, &[u8]> = HashMap::new();
    for &(rel, bytes) in loaded {
        // The same file read twice must have read the same both times.
        if overrides
            .insert(rel, bytes)
            .is_some_and(|prev| prev != bytes)
        {
            return None;
        }
    }
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for entry in walkdir::WalkDir::new(plugin_dir).follow_links(false) {
        let entry = entry.ok()?;
        if entry.depth() > 0 && entry.path_is_symlink() && entry.path().is_dir() {
            return None;
        }
        if !entry.path().is_file() {
            continue;
        }
        let rel = entry.path().strip_prefix(plugin_dir).ok()?;
        files.push((crate::normalize_slash_path(rel), entry.path().to_path_buf()));
    }
    if files.is_empty() {
        return None;
    }
    files.sort();
    let mut used = 0;
    let mut hasher = blake3::Hasher::new();
    for (rel, abs) in files {
        let read;
        let bytes: &[u8] = match overrides.get(rel.as_str()) {
            Some(b) => {
                used += 1;
                b
            }
            None => {
                read = fs::read(&abs).ok()?;
                &read
            }
        };
        hasher.update(rel.as_bytes());
        hasher.update(&[0]);
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    }
    if used != overrides.len() {
        return None;
    }
    Some(hasher.finalize().to_hex().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn activity_seen_survives_a_round_trip_and_bad_entries_are_dropped() {
        let root = Path::new("/vaults/Work");
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.activity_seen_for(root), None);
        cfg.set_activity_seen_for(root, 1_767_000_000_000);
        let back: AppConfig = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(back.activity_seen_for(root), Some(1_767_000_000_000));
        let damaged: AppConfig = serde_json::from_str(
            r#"{"agent": {"activity_seen": {"/vaults/Work": "yesterday", "/vaults/Home": 5}}}"#,
        )
        .unwrap();
        assert_eq!(damaged.activity_seen_for(root), None);
        assert_eq!(
            damaged.activity_seen_for(Path::new("/vaults/Home")),
            Some(5)
        );
    }

    #[test]
    fn api_access_defaults_to_read_only_and_survives_a_round_trip() {
        let root = Path::new("/vaults/Work");
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.api_access_for(root), ApiAccess::ReadOnly);
        // A config from before the setting existed: read only too.
        let old: AppConfig =
            serde_json::from_str(r#"{"agent":{"enabled_vaults":["/vaults/Work"]}}"#).unwrap();
        assert_eq!(old.api_access_for(root), ApiAccess::ReadOnly);

        cfg.set_api_access_for(root, ApiAccess::ReadWrite);
        cfg.set_api_access_for(Path::new("/vaults/Home"), ApiAccess::Off);
        cfg.set_agent_write_folders_for(root, vec!["Drafts".into(), "Research/AI".into()]);
        let back: AppConfig = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(back.api_access_for(root), ApiAccess::ReadWrite);
        assert_eq!(
            back.api_access_for(Path::new("/vaults/Home")),
            ApiAccess::Off
        );
        assert_eq!(
            back.agent_write_folders_for(root),
            ["Drafts".to_owned(), "Research/AI".to_owned()]
        );
        assert!(
            back.agent_write_folders_for(Path::new("/vaults/Home"))
                .is_empty()
        );

        // Back to the default: no entry left behind.
        cfg.set_api_access_for(root, ApiAccess::ReadOnly);
        cfg.set_agent_write_folders_for(root, Vec::new());
        assert!(!cfg.agent.api_access.contains_key("/vaults/Work"));
        assert!(cfg.agent.write_folders.is_empty());

        // A level from a newer version is off, the rest of the config still loads, and
        // saving keeps the level as it was.
        let newer = AppConfig::from_json(
            r#"{"theme":"Light","agent":{"api_access":{"/vaults/Work":"ask_first"}}}"#,
        )
        .unwrap();
        assert_eq!(newer.appearance.mode, AppearanceMode::Light);
        assert_eq!(newer.api_access_for(root), ApiAccess::Off);
        let saved = serde_json::to_value(&newer).unwrap();
        assert_eq!(saved["agent"]["api_access"]["/vaults/Work"], "ask_first");
        let again: AppConfig = serde_json::from_value(saved).unwrap();
        assert_eq!(again.api_access_for(root), ApiAccess::Off);
        let odd: AppConfig =
            serde_json::from_str(r#"{"agent":{"api_access":{"/vaults/Work":{"level":3}}}}"#)
                .unwrap();
        assert_eq!(odd.api_access_for(root), ApiAccess::Off);
    }

    #[test]
    fn the_write_scope_follows_old_configs_and_never_widens_by_itself() {
        let root = Path::new("/vaults/Work");
        // Before the scope existed: folders listed mean only there; none, anywhere.
        let old: AppConfig =
            serde_json::from_str(r#"{"agent":{"write_folders":{"/vaults/Work":["Drafts"]}}}"#)
                .unwrap();
        assert_eq!(old.agent_write_scope_for(root), WriteScope::OnlyFolders);
        let empty: AppConfig =
            serde_json::from_str(r#"{"agent":{"write_folders":{"/vaults/Work":[]}}}"#).unwrap();
        assert_eq!(empty.agent_write_scope_for(root), WriteScope::Anywhere);
        assert_eq!(
            AppConfig::default().agent_write_scope_for(root),
            WriteScope::Anywhere
        );

        // Removing the last folder keeps writes limited: nowhere.
        let mut cfg = old.clone();
        cfg.set_agent_write_folders_for(root, Vec::new());
        assert_eq!(cfg.agent_write_scope_for(root), WriteScope::OnlyFolders);
        assert!(cfg.agent_write_folders_for(root).is_empty());
        let back: AppConfig = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(back.agent_write_scope_for(root), WriteScope::OnlyFolders);
        // Anywhere is its own choice, and keeps the list for later.
        cfg.set_agent_write_folders_for(root, vec!["Drafts".into()]);
        cfg.set_agent_write_scope_for(root, WriteScope::Anywhere);
        assert_eq!(cfg.agent_write_scope_for(root), WriteScope::Anywhere);
        assert_eq!(cfg.agent_write_folders_for(root), ["Drafts".to_owned()]);
        // A scope this version doesn't know limits writes.
        let newer: AppConfig =
            serde_json::from_str(r#"{"agent":{"write_scope":{"/vaults/Work":"ask"}}}"#).unwrap();
        assert_eq!(newer.agent_write_scope_for(root), WriteScope::OnlyFolders);
    }

    #[test]
    fn damaged_folder_lists_load_and_still_limit_writes() {
        let root = Path::new("/vaults/Work");
        let cfg = AppConfig::from_json(
            r#"{"theme":"Light","agent":{"write_folders":{
                "/vaults/Work":"Drafts","/vaults/A":[1,"Notes"],"/vaults/B":{"x":1}}}}"#,
        )
        .unwrap();
        assert_eq!(cfg.appearance.mode, AppearanceMode::Light);
        assert_eq!(cfg.agent_write_folders_for(root), ["Drafts".to_owned()]);
        assert_eq!(
            cfg.agent_write_folders_for(Path::new("/vaults/A")),
            ["1".to_owned(), "Notes".to_owned()]
        );
        let b = Path::new("/vaults/B");
        assert_eq!(cfg.agent_write_folders_for(b).len(), 1);
        assert_eq!(cfg.agent_write_scope_for(b), WriteScope::OnlyFolders);
    }

    #[test]
    fn access_saves_merge_with_the_file_so_two_processes_keep_each_others_changes() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");
        let (work, home) = (Path::new("/vaults/Work"), Path::new("/vaults/Home"));
        // Two processes start from the same file.
        AppConfig::default().save_to(&path).unwrap();
        let mut a = AppConfig::load_from(&path).unwrap();
        let mut b = AppConfig::load_from(&path).unwrap();

        a.set_api_access_for(work, ApiAccess::ReadWrite);
        a.save_agent_access_to(&path, work).unwrap();
        b.set_api_access_for(home, ApiAccess::Off);
        b.set_agent_write_folders_for(home, vec!["Drafts".into()]);
        b.save_agent_access_to(&path, home).unwrap();
        // An ordinary save from `a` (a session) keeps what's in the file: the access settings
        // and the appearance, which `b` saved on its own.
        b.appearance.theme = "user:harbour".into();
        b.save_appearance_to(&path).unwrap();
        a.view_mode = ViewMode::Editor;
        a.save_keeping_agent_access_to(&path).unwrap();

        let disk = AppConfig::load_from(&path).unwrap();
        assert_eq!(disk.view_mode, ViewMode::Editor);
        assert_eq!(disk.appearance.theme, "user:harbour", "b's theme stays");
        assert_eq!(disk.api_access_for(work), ApiAccess::ReadWrite);
        assert_eq!(disk.api_access_for(home), ApiAccess::Off);
        assert_eq!(disk.agent_write_folders_for(home), ["Drafts".to_owned()]);

        // `a` learns of `b`'s change when it reloads, except for vaults it keeps.
        a.set_api_access_for(work, ApiAccess::Off);
        a.reload_agent_access_from(&path, &[work.to_path_buf()]);
        assert_eq!(a.api_access_for(home), ApiAccess::Off);
        assert_eq!(a.api_access_for(work), ApiAccess::Off, "kept");
        a.reload_agent_access_from(&path, &[]);
        assert_eq!(a.api_access_for(work), ApiAccess::ReadWrite);
    }

    #[test]
    fn vault_trust_is_pinned_to_plugin_contents() {
        let vault = TempDir::new().unwrap();
        let plugins = AppConfig::vault_plugins_dir(vault.path());
        let a = plugins.join("a");
        fs::create_dir_all(&a).unwrap();
        fs::write(a.join("plugin.json"), "{}").unwrap();
        fs::write(a.join("plugin.wasm"), "v1").unwrap();

        let mut cfg = AppConfig::default();
        assert!(!cfg.is_vault_plugin_trusted(vault.path(), &a));
        cfg.set_vault_trusted(vault.path(), true);
        assert!(cfg.is_vault_plugin_trusted(vault.path(), &a));

        // Plugin added after trust → not trusted until re-approval
        let b = plugins.join("b");
        fs::create_dir_all(&b).unwrap();
        fs::write(b.join("plugin.json"), "{}").unwrap();
        assert!(!cfg.is_vault_plugin_trusted(vault.path(), &b));

        // Approved plugin modified after trust → no longer trusted
        fs::write(a.join("plugin.wasm"), "v2").unwrap();
        assert!(!cfg.is_vault_plugin_trusted(vault.path(), &a));

        // Re-trusting pins the new contents; restricting clears everything
        cfg.set_vault_trusted(vault.path(), true);
        assert!(cfg.is_vault_plugin_trusted(vault.path(), &a));
        assert!(cfg.is_vault_plugin_trusted(vault.path(), &b));
        cfg.set_vault_trusted(vault.path(), false);
        assert!(!cfg.is_vault_plugin_trusted(vault.path(), &a));
    }

    #[test]
    fn unreadable_config_is_left_alone_and_never_overwritten() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");
        // Reading fails with an I/O error that isn't about the content (here: a folder).
        fs::create_dir(&path).unwrap();
        let cfg = AppConfig::load_or_recover(&path);
        assert!(cfg.save_blocked);
        assert!(cfg.save_default().is_err());
        assert!(path.is_dir(), "not moved aside");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn corrupt_config_backups_never_overwrite_each_other() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, "{ one").unwrap();
        AppConfig::load_or_recover(&path);
        fs::write(&path, "{ two").unwrap();
        AppConfig::load_or_recover(&path);
        let mut kept: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| fs::read_to_string(e.unwrap().path()).unwrap())
            .collect();
        kept.sort();
        assert_eq!(kept, ["{ one", "{ two"]);
    }

    #[cfg(unix)]
    #[test]
    fn config_is_saved_for_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, "{}").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        AppConfig::default().save_to(&path).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn corrupt_config_is_moved_aside_not_lost() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, "{ truncated").unwrap();
        let cfg = AppConfig::load_or_recover(&path);
        assert_eq!(cfg, AppConfig::for_existing_install());
        assert!(!path.exists());
        let backups: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("config.json.corrupt-")
            })
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            fs::read_to_string(backups[0].path()).unwrap(),
            "{ truncated"
        );
    }

    #[test]
    fn recent_vaults_skip_missing_folders_and_can_be_forgotten() {
        let dir = TempDir::new().unwrap();
        let a = dir.path().join("vault_a");
        let b = dir.path().join("vault_b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let gone = dir.path().join("deleted_vault");

        let mut cfg = AppConfig::default();
        cfg.record_recent_vault(a.clone());
        cfg.record_recent_vault(gone.clone());
        cfg.record_recent_vault(b.clone());
        assert_eq!(cfg.existing_recent_vaults(), vec![b.clone(), a.clone()]);

        cfg.forget_recent_vault(&b);
        assert_eq!(cfg.recent_vaults, vec![gone, a.clone()]);
        assert_eq!(cfg.last_vault, None);

        cfg.record_recent_vault(a.clone());
        assert_eq!(cfg.last_vault, Some(a.clone()));
        cfg.clear_last_vault();
        assert_eq!(cfg.last_vault, None);
        assert_eq!(cfg.recent_vaults[0], a);
    }

    /// The editor's tools for the panel's agent are on by default, in a config from before
    /// the setting too; only `false` turns them off, and that is saved.
    #[test]
    fn editor_tools_are_on_unless_turned_off() {
        assert!(AppConfig::default().agent.editor_tools);
        let read = |agent: &str| -> bool {
            let cfg: AppConfig = serde_json::from_str(&format!(r#"{{"agent": {agent}}}"#)).unwrap();
            cfg.agent.editor_tools
        };
        assert!(read("{}"));
        assert!(read(r#"{"editor_tools": true}"#));
        assert!(!read(r#"{"editor_tools": false}"#));
        for odd in [r#""no""#, "0", "null", "[]"] {
            assert!(read(&format!(r#"{{"editor_tools": {odd}}}"#)), "{odd}");
        }
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");
        let mut cfg = AppConfig::default();
        cfg.agent.editor_tools = false;
        cfg.save_to(&path).unwrap();
        assert!(!AppConfig::load_from(&path).unwrap().agent.editor_tools);
    }

    #[test]
    fn asking_before_changes_is_per_vault_off_by_default_and_saved_like_access() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");
        let (a, b) = (Path::new("/v/a"), Path::new("/v/b"));
        let mut cfg = AppConfig::default();
        assert!(!cfg.asks_before_changes_for(a));
        cfg.set_asks_before_changes_for(a, true);
        assert!(cfg.asks_before_changes_for(a));
        assert!(!cfg.asks_before_changes_for(b));
        cfg.save_agent_access_to(&path, a).unwrap();
        // Another process turns it on for `b`; this one's ordinary save keeps that.
        let mut other = AppConfig::load_from(&path).unwrap();
        assert!(other.asks_before_changes_for(a));
        other.set_asks_before_changes_for(b, true);
        other.save_agent_access_to(&path, b).unwrap();
        cfg.save_keeping_agent_access_to(&path).unwrap();
        cfg.reload_agent_access_from(&path, &[]);
        assert!(cfg.asks_before_changes_for(b));
        cfg.set_asks_before_changes_for(a, false);
        assert!(!cfg.asks_before_changes_for(a));
        assert!(!cfg.agent.ask_before_changes.contains_key("/v/a"));
        // A value that can't be read asks.
        let read: AgentPreferences =
            serde_json::from_str(r#"{"ask_before_changes": {"/v/c": "yes"}}"#).unwrap();
        assert_eq!(read.ask_before_changes.get("/v/c"), Some(&true));
    }

    #[test]
    fn asking_after_web_reads_is_per_vault_on_by_default_and_saved_like_access() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");
        let (a, b) = (Path::new("/v/a"), Path::new("/v/b"));
        let mut cfg = AppConfig::default();
        assert!(cfg.asks_after_web_for(a));
        cfg.set_asks_after_web_for(a, false);
        assert!(!cfg.asks_after_web_for(a));
        assert!(cfg.asks_after_web_for(b));
        cfg.save_agent_access_to(&path, a).unwrap();
        let mut other = AppConfig::load_from(&path).unwrap();
        assert!(!other.asks_after_web_for(a));
        other.set_asks_after_web_for(b, false);
        other.save_agent_access_to(&path, b).unwrap();
        cfg.save_keeping_agent_access_to(&path).unwrap();
        cfg.reload_agent_access_from(&path, &[]);
        assert!(
            !cfg.asks_after_web_for(b),
            "the other process's choice is kept"
        );
        cfg.set_asks_after_web_for(a, true);
        assert!(
            !cfg.agent.ask_after_web.contains_key("/v/a"),
            "only off is stored"
        );
        let read: AgentPreferences =
            serde_json::from_str(r#"{"ask_after_web": {"/v/c": 0}}"#).unwrap();
        assert_eq!(
            read.ask_after_web.get("/v/c"),
            Some(&true),
            "unreadable asks"
        );
        let read: AgentPreferences =
            serde_json::from_str(r#"{"ask_after_web": ["/v/c"]}"#).unwrap();
        assert!(read.ask_after_web.is_empty(), "not a map: every vault asks");
    }

    #[test]
    fn old_configs_keep_their_mode_and_classic() {
        let light = AppConfig::from_json(r#"{"theme":"Light"}"#).unwrap();
        assert_eq!(light.appearance.mode, AppearanceMode::Light);
        assert_eq!(light.appearance.theme, LEGACY_THEME);
        let dark = AppConfig::from_json(r#"{"theme":"Dark","view_mode":"Editor"}"#).unwrap();
        assert_eq!(dark.appearance.mode, AppearanceMode::Dark);
        // A config from before themes with no mode written had the old default, Dark.
        let none = AppConfig::from_json(r#"{"view_mode":"Editor"}"#).unwrap();
        assert_eq!(none.appearance.mode, AppearanceMode::Dark);
        // New installs (no file) follow the system.
        assert_eq!(AppConfig::default().appearance.mode, AppearanceMode::System);
        let dir = TempDir::new().unwrap();
        let missing = AppConfig::load_from(&dir.path().join("config.json")).unwrap();
        assert_eq!(missing.appearance.mode, AppearanceMode::System);
        // Once written, the appearance is read as it is and the old field is gone.
        let text = serde_json::to_string(&light).unwrap();
        assert!(!text.contains("\"theme\":\"Light\""), "{text}");
        let mut sys = light.clone();
        sys.appearance.mode = AppearanceMode::System;
        let again = AppConfig::from_json(&serde_json::to_string(&sys).unwrap()).unwrap();
        assert_eq!(again.appearance.mode, AppearanceMode::System);
        // Every appearance field has a default.
        let partial = AppConfig::from_json(r##"{"appearance":{"accent":"#123456"}}"##).unwrap();
        assert_eq!(partial.appearance.mode, AppearanceMode::System);
        assert_eq!(partial.appearance.theme, FRESH_INSTALL_THEME);
        assert_eq!(partial.appearance.accent.as_deref(), Some("#123456"));
    }

    #[test]
    fn the_pane_choice_reads_leniently_and_is_written_only_when_chosen() {
        for (raw, want) in [
            (r#""flat""#, PaneChoice::Flat),
            (r#""cards""#, PaneChoice::Cards),
            (r#""theme_default""#, PaneChoice::ThemeDefault),
            (r#""bubbles""#, PaneChoice::ThemeDefault),
            ("7", PaneChoice::ThemeDefault),
            ("null", PaneChoice::ThemeDefault),
        ] {
            let cfg = AppConfig::from_json(&format!(
                r#"{{"appearance":{{"theme":"builtin:classic","panes":{raw}}}}}"#
            ))
            .unwrap();
            assert_eq!(cfg.appearance.panes, want, "{raw}");
            assert_eq!(cfg.appearance.theme, "builtin:classic", "the rest is kept");
        }
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.appearance.panes, PaneChoice::ThemeDefault);
        let text = serde_json::to_string(&cfg).unwrap();
        assert!(!text.contains("panes"), "{text}");
        cfg.appearance.panes = PaneChoice::Cards;
        let text = serde_json::to_string(&cfg).unwrap();
        assert!(text.contains(r#""panes":"cards""#), "{text}");
        assert_eq!(
            AppConfig::from_json(&text).unwrap().appearance.panes,
            PaneChoice::Cards
        );
    }

    /// The pane choice is an appearance setting: saved with the appearance only, and kept
    /// when the rest of the config is saved by another window.
    #[test]
    fn the_pane_choice_is_saved_with_the_appearance() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut other = AppConfig::default();
        other.view_mode = ViewMode::Editor;
        other.save_to(&path).unwrap();
        let mut mine = AppConfig::default();
        mine.view_mode = ViewMode::Preview;
        mine.appearance.panes = PaneChoice::Flat;
        mine.save_appearance_to(&path).unwrap();
        let disk = AppConfig::load_from(&path).unwrap();
        assert_eq!(disk.appearance.panes, PaneChoice::Flat);
        assert_eq!(
            disk.view_mode,
            ViewMode::Editor,
            "only the appearance was written"
        );
    }

    /// New installs start in Modern following the system; a config from before themes keeps
    /// Classic in its mode; a config that chose a theme keeps it.
    #[test]
    fn which_theme_each_config_starts_in() {
        assert_eq!(FRESH_INSTALL_THEME, "builtin:modern");
        assert_eq!(LEGACY_THEME, "builtin:classic");
        let dir = tempfile::tempdir().unwrap();
        let fresh = AppConfig::load_from(&dir.path().join("none.json")).unwrap();
        assert_eq!(fresh.appearance.theme, "builtin:modern");
        assert_eq!(fresh.appearance.mode, AppearanceMode::System);
        assert_eq!(AppConfig::default().appearance.theme, "builtin:modern");

        let old = AppConfig::from_json(r#"{"theme":"Light","view_mode":"Editor"}"#).unwrap();
        assert_eq!(old.appearance.theme, "builtin:classic");
        assert_eq!(old.appearance.mode, AppearanceMode::Light);
        let older = AppConfig::from_json(r#"{"view_mode":"Editor"}"#).unwrap();
        assert_eq!(older.appearance.theme, "builtin:classic");
        assert_eq!(older.appearance.mode, AppearanceMode::Dark);

        for chosen in ["builtin:classic", "builtin:modern", "user:ink"] {
            let cfg = AppConfig::from_json(&format!(
                r#"{{"appearance":{{"theme":"{chosen}","mode":"Dark"}}}}"#
            ))
            .unwrap();
            assert_eq!(cfg.appearance.theme, chosen);
            assert_eq!(cfg.appearance.mode, AppearanceMode::Dark);
        }
    }

    #[test]
    fn appearance_reads_leniently() {
        // Choices this version doesn't know, numbers as text and nulls fall back one by one,
        // and the rest of the config (and the rest of the block) is kept.
        let cfg = AppConfig::from_json(
            r##"{"view_mode":"Editor","appearance":{"theme":"user:ink","mode":"HighContrast",
                "density":"spacious","corners":"pill","editor_font_size":"16",
                "prose_width":null,"accent":7,"styles":["a",3,"b"],
                "vault_themes":{"/v/a":true,"/v/b":"yes"},"vault_theme_edits":["/v/a",4]}}"##,
        )
        .unwrap();
        assert_eq!(cfg.view_mode, ViewMode::Editor);
        let a = &cfg.appearance;
        assert_eq!(a.theme, "user:ink");
        assert_eq!(a.mode, AppearanceMode::System);
        assert_eq!(a.density, None);
        assert_eq!(a.corners, CornerChoice::Default);
        assert_eq!(a.editor_font_size, None);
        assert_eq!(a.accent, None);
        assert_eq!(a.styles, ["a", "b"]);
        assert_eq!(a.vault_theme_choice(Path::new("/v/a")), Some(true));
        assert_eq!(a.vault_theme_choice(Path::new("/v/b")), None);
        assert!(a.vault_theme_editable(Path::new("/v/a")));
        assert!(!a.vault_theme_editable(Path::new("/v/b")));

        // A block that isn't one at all reads as a config from before appearance settings:
        // the old mode (or Dark) and Classic.
        for broken in [
            r#"{"appearance":null,"theme":"Light"}"#,
            r#"{"appearance":"dark"}"#,
            r#"{"appearance":[1,2]}"#,
        ] {
            let cfg = AppConfig::from_json(broken).unwrap();
            assert_eq!(cfg.appearance.theme, LEGACY_THEME, "{broken}");
            assert_ne!(cfg.appearance.mode, AppearanceMode::System, "{broken}");
        }
        // A legacy mode this version doesn't know is none: the old default.
        let cfg = AppConfig::from_json(r#"{"theme":"Blue"}"#).unwrap();
        assert_eq!(cfg.appearance.mode, AppearanceMode::Dark);
        assert_eq!(cfg.appearance.theme, LEGACY_THEME);
        let cfg = AppConfig::from_json(r#"{"appearance":{"theme":42}}"#).unwrap();
        assert_eq!(cfg.appearance.theme, FRESH_INSTALL_THEME);
    }

    /// A config that is there but can't be used still belongs to someone who used the app:
    /// Classic in the dark mode, whether it was corrupt (moved aside) or unreadable (left).
    #[test]
    fn a_corrupt_or_unreadable_config_keeps_classic_and_dark() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, "{ not json").unwrap();
        let cfg = AppConfig::load_or_recover(&path);
        assert!(!path.exists(), "moved aside");
        assert_eq!(cfg.appearance.theme, LEGACY_THEME);
        assert_eq!(cfg.appearance.mode, AppearanceMode::Dark);
        assert!(!cfg.save_blocked);

        // A folder where the file should be can't be read as one.
        let path = dir.path().join("unreadable.json");
        fs::create_dir(&path).unwrap();
        let cfg = AppConfig::load_or_recover(&path);
        assert!(path.exists(), "left where it is");
        assert!(cfg.save_blocked);
        assert_eq!(cfg.appearance.theme, LEGACY_THEME);
        assert_eq!(cfg.appearance.mode, AppearanceMode::Dark);

        // No file at all is a new install.
        let fresh = AppConfig::load_or_recover(&dir.path().join("none.json"));
        assert_eq!(fresh.appearance.theme, FRESH_INSTALL_THEME);
    }

    #[test]
    fn a_broken_appearance_never_moves_the_config_aside() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");
        fs::write(
            &path,
            r#"{"view_mode":"Editor","appearance":{"mode":"Neon","density":"16"}}"#,
        )
        .unwrap();
        let cfg = AppConfig::load_or_recover(&path);
        assert_eq!(cfg.view_mode, ViewMode::Editor);
        assert!(path.exists(), "not moved aside");
        let siblings = fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(siblings, 1, "no backup made");
    }

    #[test]
    fn existing_configs_write_classic_out_explicitly() {
        let cfg = AppConfig::from_json(r#"{"theme":"Light"}"#).unwrap();
        let text = serde_json::to_string(&cfg).unwrap();
        assert!(
            text.contains(&format!("\"theme\":\"{LEGACY_THEME}\"")),
            "{text}"
        );
        let again = AppConfig::from_json(&text).unwrap();
        assert_eq!(again.appearance.theme, LEGACY_THEME);
        assert_eq!(again.appearance.mode, AppearanceMode::Light);
    }

    #[test]
    fn agent_access_saves_keep_the_files_appearance() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");
        let work = Path::new("/vaults/Work");
        AppConfig::default().save_to(&path).unwrap();
        let mut a = AppConfig::load_from(&path).unwrap();
        let mut b = AppConfig::load_from(&path).unwrap();
        b.appearance.theme = "user:ink".into();
        b.appearance.set_vault_theme_choice(work, true);
        b.save_appearance_to(&path).unwrap();
        a.set_api_access_for(work, ApiAccess::ReadWrite);
        a.save_agent_access_to(&path, work).unwrap();
        let disk = AppConfig::load_from(&path).unwrap();
        assert_eq!(disk.api_access_for(work), ApiAccess::ReadWrite);
        assert_eq!(disk.appearance.theme, "user:ink");
        assert_eq!(disk.appearance.vault_theme_choice(work), Some(true));
    }

    #[test]
    fn the_mode_cycles_and_resolves() {
        use AppearanceMode::*;
        assert_eq!(System.cycle(), Light);
        assert_eq!(Light.cycle(), Dark);
        assert_eq!(Dark.cycle(), System);
        assert_eq!(System.resolve(true), ThemeMode::Dark);
        assert_eq!(System.resolve(false), ThemeMode::Light);
        assert_eq!(Light.resolve(true), ThemeMode::Light);
        assert_eq!(Dark.resolve(false), ThemeMode::Dark);
    }

    #[test]
    fn appearance_saves_only_write_appearance() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");
        let mut other = AppConfig::default();
        other.view_mode = ViewMode::Editor;
        other.record_recent_vault(PathBuf::from("/v/a"));
        other.save_to(&path).unwrap();

        let mut mine = AppConfig::default();
        mine.appearance.theme = "user:harbour".into();
        mine.appearance.mode = AppearanceMode::Dark;
        mine.appearance
            .set_vault_theme_choice(Path::new("/v/a"), true);
        mine.save_appearance_to(&path).unwrap();

        let disk = AppConfig::load_from(&path).unwrap();
        assert_eq!(disk.view_mode, ViewMode::Editor, "the rest is the file's");
        assert_eq!(disk.recent_vaults, [PathBuf::from("/v/a")]);
        assert_eq!(disk.appearance, mine.appearance);
        assert_eq!(
            disk.appearance.vault_theme_choice(Path::new("/v/a")),
            Some(true)
        );
        assert_eq!(disk.appearance.vault_theme_choice(Path::new("/v/b")), None);

        // With no file yet, everything is written.
        let fresh = dir.path().join("new/config.json");
        mine.save_appearance_to(&fresh).unwrap();
        assert_eq!(
            AppConfig::load_from(&fresh).unwrap().appearance,
            mine.appearance
        );
    }

    #[test]
    fn round_trip_config_and_recent_vaults() {
        let dir = TempDir::new().unwrap();
        let cfg_path = dir.path().join("nested/config.json");

        let mut cfg = AppConfig::default();
        assert_eq!(cfg.appearance.mode, AppearanceMode::System);
        assert_eq!(cfg.view_mode, ViewMode::Split);

        cfg.appearance.mode = cfg.appearance.mode.cycle();
        cfg.view_mode = cfg.view_mode.cycle();
        cfg.record_recent_vault(PathBuf::from("/tmp/vault_a"));
        cfg.record_recent_vault(PathBuf::from("/tmp/vault_b"));
        cfg.record_recent_vault(PathBuf::from("/tmp/vault_a"));

        assert_eq!(cfg.recent_vaults.len(), 2);
        assert_eq!(cfg.recent_vaults[0], PathBuf::from("/tmp/vault_a"));

        let mut session = VaultSession::default();
        session.open_tabs.push(PathBuf::from("Welcome.md"));
        session.active_tab = Some(PathBuf::from("Welcome.md"));
        session.split_ratio = 0.45;
        cfg.save_session(Path::new("/tmp/vault_a"), session.clone());

        cfg.set_plugin_enabled("demo", false);
        assert!(!cfg.is_plugin_enabled("demo"));
        cfg.plugin_kv_set("demo", "wpm".into(), serde_json::json!(220));

        cfg.save_to(&cfg_path).unwrap();
        let loaded = AppConfig::load_from(&cfg_path).unwrap();
        assert_eq!(loaded, cfg);
        assert_eq!(loaded.session_for(Path::new("/tmp/vault_a")), session);
        assert_eq!(
            loaded.plugin_kv_get("demo", "wpm"),
            Some(&serde_json::json!(220))
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_plugin_folder_with_a_folder_symlink_cannot_be_trusted() {
        let vault = TempDir::new().unwrap();
        let plugins = AppConfig::vault_plugins_dir(vault.path());
        let p = plugins.join("p");
        fs::create_dir_all(&p).unwrap();
        fs::create_dir_all(plugins.join("mutable")).unwrap();
        fs::write(plugins.join("mutable/plugin.wasm"), "v1").unwrap();
        fs::write(p.join("plugin.json"), "{}").unwrap();
        std::os::unix::fs::symlink("../mutable", p.join("sub")).unwrap();

        let mut cfg = AppConfig::default();
        cfg.set_vault_trusted(vault.path(), true);
        assert!(!cfg.is_vault_plugin_trusted(vault.path(), &p));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_plugin_folder_can_be_trusted() {
        let vault = TempDir::new().unwrap();
        let elsewhere = TempDir::new().unwrap();
        let real = elsewhere.path().join("real");
        fs::create_dir_all(&real).unwrap();
        fs::write(real.join("plugin.json"), "{}").unwrap();
        fs::write(real.join("plugin.wasm"), "v1").unwrap();
        let plugins = AppConfig::vault_plugins_dir(vault.path());
        fs::create_dir_all(&plugins).unwrap();
        let p = plugins.join("p");
        std::os::unix::fs::symlink(&real, &p).unwrap();

        // Same hash as the real folder: the link itself is not part of the contents.
        assert!(plugin_dir_fingerprint(&p).is_some());
        assert_eq!(plugin_dir_fingerprint(&p), plugin_dir_fingerprint(&real));
        let mut cfg = AppConfig::default();
        cfg.set_vault_trusted(vault.path(), true);
        assert!(cfg.is_vault_plugin_trusted(vault.path(), &p));
        fs::write(real.join("plugin.wasm"), "v2").unwrap();
        assert!(!cfg.is_vault_plugin_trusted(vault.path(), &p));
    }

    #[test]
    fn trust_can_be_checked_against_bytes_already_read() {
        let vault = TempDir::new().unwrap();
        let plugins = AppConfig::vault_plugins_dir(vault.path());
        let a = plugins.join("a");
        fs::create_dir_all(a.join("bin")).unwrap();
        fs::write(a.join("plugin.json"), "{}").unwrap();
        fs::write(a.join("bin/plugin.wasm"), "v1").unwrap();
        let mut cfg = AppConfig::default();
        cfg.set_vault_trusted(vault.path(), true);
        assert!(cfg.has_vault_plugin_approval(vault.path(), &a));
        assert!(!cfg.has_vault_plugin_approval(vault.path(), &plugins.join("b")));

        // The approved bytes match; the hash is the same as hashing the files on disk.
        let approved: &[(&str, &[u8])] = &[("plugin.json", b"{}"), ("bin/plugin.wasm", b"v1")];
        assert_eq!(
            plugin_dir_fingerprint_with(&a, approved),
            plugin_dir_fingerprint(&a)
        );
        assert!(cfg.is_vault_plugin_trusted_with(vault.path(), &a, approved));
        // Bytes read before a swap are checked, not whatever is on disk now.
        assert!(!cfg.is_vault_plugin_trusted_with(
            vault.path(),
            &a,
            &[("bin/plugin.wasm", b"evil")]
        ));
        fs::write(a.join("bin/plugin.wasm"), "evil").unwrap();
        assert!(cfg.is_vault_plugin_trusted_with(vault.path(), &a, approved));
        // A loaded file that is no longer in the folder, or read differently twice: no.
        assert!(!cfg.is_vault_plugin_trusted_with(vault.path(), &a, &[("gone.wasm", b"v1")]));
        assert!(!cfg.is_vault_plugin_trusted_with(
            vault.path(),
            &a,
            &[("plugin.json", b"{}"), ("plugin.json", b"[]")]
        ));
    }
}
