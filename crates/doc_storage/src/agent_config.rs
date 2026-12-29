//! The vault's own agent configuration: the files a coding agent reads from its working folder
//! when it starts (settings with hooks and helper commands, MCP servers, `.env` files,
//! instruction files), found and fingerprinted so the editor can ask before an agent starts
//! with them.
//!
//! - [`AGENT_CONFIG_PATHS`] is the list of those paths, by agent family. It is shared with
//!   anything else that must treat them specially ([`is_agent_config_path`],
//!   [`is_agent_instruction_path`]).
//! - [`scan_agent_config`] reads them (the only reader of hidden vault files besides plugin
//!   trust: plain `fs`, never through a [`crate::VaultStore`], which refuses hidden paths) into
//!   an [`AgentConfigSnapshot`] with a BLAKE3 fingerprint.
//! - [`ConfigApproval`]s (what the user trusted, by vault and family) live in the app config,
//!   outside the vault; [`ApprovedCopies`] keeps the approved texts beside the app's data, only
//!   to show what changed.
//!
//! Not covered: the user's global agent config (`~/.claude`, `~/.gemini`), folders above the
//! vault, `.git/hooks`, and instruction files in subfolders.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::config::AppConfig;

/// Most bytes of one file kept for display (the whole file is always hashed).
pub const MAX_DISPLAY_BYTES: usize = 64 * 1024;
/// A config folder with more files than this can't be pinned (asked each time).
pub const MAX_FOLDER_FILES: usize = 500;
/// A config folder (or file) larger than this in all can't be pinned.
pub const MAX_FOLDER_BYTES: u64 = 32 * 1024 * 1024;
/// Most bytes of one file kept in [`ApprovedCopies`].
const MAX_COPY_BYTES: usize = 64 * 1024;
/// Most bytes of all the files of one approval kept in [`ApprovedCopies`].
const MAX_COPIES_BYTES: usize = 256 * 1024;
/// Tag mixed into every fingerprint: a new scheme never matches an old approval.
const FINGERPRINT_TAG: &[u8] = b"doc-editor agent-config v1\0";

/// Which agent reads a config path. [`AgentFamily::Other`] (any other ACP agent) is checked
/// against every path, since what it reads isn't known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AgentFamily {
    Claude,
    Gemini,
    Antigravity,
    Other,
}

impl AgentFamily {
    pub const ALL: [AgentFamily; 4] = [
        AgentFamily::Claude,
        AgentFamily::Gemini,
        AgentFamily::Antigravity,
        AgentFamily::Other,
    ];

    /// The family's key in stored approvals.
    pub fn id(self) -> &'static str {
        match self {
            AgentFamily::Claude => "claude",
            AgentFamily::Gemini => "gemini",
            AgentFamily::Antigravity => "antigravity",
            AgentFamily::Other => "other",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.id() == id)
    }

    /// The agent's name in sentences ("settings for Claude Code").
    pub fn name(self) -> &'static str {
        match self {
            AgentFamily::Claude => "Claude Code",
            AgentFamily::Gemini => "Gemini CLI",
            AgentFamily::Antigravity => "Antigravity",
            AgentFamily::Other => "this agent",
        }
    }

    /// The family of the program that starts an agent, by its file name without folder or
    /// extension, ignoring case: `claude-agent-acp` (or the older `claude-code-acp`) is
    /// Claude Code's adapter, `gemini` Gemini CLI, `agy` Antigravity; anything else is Other.
    pub fn from_program(program: &str) -> Self {
        match program_stem(program).as_str() {
            "claude-agent-acp" | "claude-code-acp" => AgentFamily::Claude,
            "gemini" => AgentFamily::Gemini,
            "agy" => AgentFamily::Antigravity,
            _ => AgentFamily::Other,
        }
    }
}

/// `program`'s file name, lowercased, without a Windows launcher extension.
fn program_stem(program: &str) -> String {
    let name = program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .to_lowercase();
    for ext in [".exe", ".cmd", ".bat", ".ps1"] {
        if let Some(stem) = name.strip_suffix(ext) {
            return stem.to_owned();
        }
    }
    name
}

/// What a config file can do when the agent starts with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ConfigClass {
    /// Settings, which may name commands to run (hooks, helpers).
    Settings,
    /// MCP servers the agent starts.
    Mcp,
    /// Environment variables for the agent.
    Env,
    /// Hook scripts.
    Hooks,
    /// Extensions, skills, subagents and commands.
    Extensions,
    /// Instructions the agent follows (`CLAUDE.md`, `AGENTS.md`, `GEMINI.md`).
    Instructions,
}

/// One known agent-config path, relative to the vault root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigPath {
    /// Slash path, as the agent names it.
    pub rel: &'static str,
    /// A folder: every file under it counts.
    pub dir: bool,
    pub class: ConfigClass,
    /// The agents that read it (and [`AgentFamily::Other`], which is checked against all).
    pub families: &'static [AgentFamily],
}

use AgentFamily::{Antigravity as AG, Claude as CL, Gemini as GE};
use ConfigClass::*;

const fn file(
    rel: &'static str,
    class: ConfigClass,
    families: &'static [AgentFamily],
) -> ConfigPath {
    ConfigPath {
        rel,
        dir: false,
        class,
        families,
    }
}

const fn dir(
    rel: &'static str,
    class: ConfigClass,
    families: &'static [AgentFamily],
) -> ConfigPath {
    ConfigPath {
        rel,
        dir: true,
        class,
        families,
    }
}

/// The agent-config paths a vault can hold, for every family.
pub const AGENT_CONFIG_PATHS: &[ConfigPath] = &[
    // Claude Code.
    file(".claude/settings.json", Settings, &[CL]),
    file(".claude/settings.local.json", Settings, &[CL]),
    dir(".claude/hooks", Hooks, &[CL]),
    dir(".claude/skills", Extensions, &[CL]),
    dir(".claude/agents", Extensions, &[CL]),
    dir(".claude/commands", Extensions, &[CL]),
    file(".mcp.json", Mcp, &[CL]),
    file("CLAUDE.md", Instructions, &[CL]),
    file("CLAUDE.local.md", Instructions, &[CL]),
    file(".claude/CLAUDE.md", Instructions, &[CL]),
    // Gemini CLI.
    file(".gemini/settings.json", Settings, &[GE]),
    dir(".gemini/extensions", Extensions, &[GE]),
    dir(".gemini/commands", Extensions, &[GE]),
    file(".gemini/.env", Env, &[GE]),
    file(".env", Env, &[GE]),
    file("GEMINI.md", Instructions, &[GE, AG]),
    // Antigravity (and other agents that follow the shared conventions).
    dir(".agents", Extensions, &[AG]),
    dir(".agent", Extensions, &[AG]),
    file("AGENTS.md", Instructions, &[AG]),
    // Only for other agents.
    dir(".codex", Settings, &[]),
];

impl ConfigPath {
    /// Whether `family` reads this path.
    pub fn read_by(&self, family: AgentFamily) -> bool {
        family == AgentFamily::Other || self.families.contains(&family)
    }
}

/// The paths `family` reads.
pub fn agent_config_paths(family: AgentFamily) -> impl Iterator<Item = &'static ConfigPath> {
    AGENT_CONFIG_PATHS.iter().filter(move |p| p.read_by(family))
}

/// `rel`'s components: `\` taken as `/`, empty and `.` parts dropped, lowercased.
fn components(rel: &str) -> Vec<String> {
    rel.split(['/', '\\'])
        .filter(|c| !c.is_empty() && *c != ".")
        .map(str::to_lowercase)
        .collect()
}

/// The known config path `rel` (a vault-relative path, `/` or `\` separated) is, or is
/// inside, whatever the case.
pub fn config_path_of(rel: &str) -> Option<&'static ConfigPath> {
    let parts = components(rel);
    if parts.is_empty() {
        return None;
    }
    AGENT_CONFIG_PATHS.iter().find(|p| {
        let own = components(p.rel);
        if p.dir {
            parts.len() >= own.len() && parts[..own.len()] == own[..]
        } else {
            parts == own
        }
    })
}

/// Whether `rel` is one of the [`AGENT_CONFIG_PATHS`] (or inside one of its folders), for any
/// agent. Case is ignored, and `\` counts as `/`.
pub fn is_agent_config_path(rel: &str) -> bool {
    config_path_of(rel).is_some()
}

/// Whether `rel` is an agent instruction file in any folder: `AGENTS.md`, `CLAUDE.md`,
/// `CLAUDE.local.md` or `GEMINI.md`, or a skill's `SKILL.md` anywhere under a `skills`
/// folder. Case is ignored, and `\` counts as `/`.
pub fn is_agent_instruction_path(rel: &str) -> bool {
    let parts = components(rel);
    let Some((name, folders)) = parts.split_last() else {
        return false;
    };
    match name.as_str() {
        "agents.md" | "claude.md" | "claude.local.md" | "gemini.md" => true,
        "skill.md" => folders.iter().any(|f| f == "skills"),
        _ => false,
    }
}

/// How a config file was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileState {
    /// Read and hashed; its text is kept (cut at [`MAX_DISPLAY_BYTES`]).
    Read,
    /// Read and hashed, but not text (it has NUL bytes).
    Binary,
    /// Couldn't be read: hashed as a constant marker.
    Unreadable,
    /// Can't be pinned (a folder link inside a config folder, or too many or too large
    /// files): it is never trusted, and asked about at each start.
    Unpinnable,
}

impl FileState {
    fn tag(self) -> u8 {
        match self {
            FileState::Read => b'r',
            FileState::Binary => b'b',
            FileState::Unreadable => b'u',
            FileState::Unpinnable => b'p',
        }
    }
}

/// Where a config file reached through a symlink really is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigLink {
    pub target: PathBuf,
    /// The target is outside the vault (its content can change without the vault changing).
    pub outside_vault: bool,
}

/// One config file found in the vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFile {
    /// Slash path from the vault root, as found on disk.
    pub rel: String,
    pub class: ConfigClass,
    pub state: FileState,
    /// BLAKE3 of the whole file, hex (a marker when it couldn't be read or pinned).
    pub hash: String,
    /// Its text (lossy UTF-8, at most [`MAX_DISPLAY_BYTES`]) when [`FileState::Read`].
    pub text: Option<String>,
    /// Its size in bytes (for a folder that can't be pinned: the bytes seen before giving up).
    pub len: u64,
    /// The text is only the file's start.
    pub cut: bool,
    pub link: Option<ConfigLink>,
    /// Why it can't be pinned, in plain words.
    pub unpinnable_reason: Option<String>,
}

/// The vault's agent config for one family, as found now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentConfigSnapshot {
    pub family: AgentFamily,
    /// Sorted by `rel`.
    pub files: Vec<ConfigFile>,
    /// BLAKE3 over every file's path, state, size and hash; `None` when there are no files.
    pub fingerprint: Option<String>,
    /// No file is [`FileState::Unpinnable`]: the snapshot can be trusted.
    pub pinnable: bool,
}

impl AgentConfigSnapshot {
    fn new(family: AgentFamily, mut files: Vec<ConfigFile>) -> Self {
        files.sort_by(|a, b| a.rel.cmp(&b.rel));
        files.dedup_by(|a, b| a.rel == b.rel);
        let fingerprint = fingerprint(&files);
        let pinnable = files.iter().all(|f| f.state != FileState::Unpinnable);
        Self {
            family,
            files,
            fingerprint,
            pinnable,
        }
    }

    /// Each file's hash, by path.
    pub fn file_hashes(&self) -> BTreeMap<String, String> {
        self.files
            .iter()
            .map(|f| (f.rel.clone(), f.hash.clone()))
            .collect()
    }

    pub fn file(&self, rel: &str) -> Option<&ConfigFile> {
        self.files.iter().find(|f| f.rel == rel)
    }

    /// A snapshot of the given texts, as if read from a vault (for scenes and tests).
    pub fn from_texts(family: AgentFamily, texts: &[(&str, &str)]) -> Self {
        let files = texts
            .iter()
            .map(|(rel, text)| ConfigFile {
                rel: (*rel).to_owned(),
                class: config_path_of(rel).map_or(ConfigClass::Settings, |p| p.class),
                state: FileState::Read,
                hash: blake3::hash(text.as_bytes()).to_hex().to_string(),
                text: Some((*text).to_owned()),
                len: text.len() as u64,
                cut: false,
                link: None,
                unpinnable_reason: None,
            })
            .collect();
        Self::new(family, files)
    }
}

fn fingerprint(files: &[ConfigFile]) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    let mut h = blake3::Hasher::new();
    h.update(FINGERPRINT_TAG);
    for f in files {
        h.update(f.rel.as_bytes());
        h.update(&[0, f.state.tag()]);
        h.update(&f.len.to_le_bytes());
        h.update(f.hash.as_bytes());
        h.update(&[0]);
    }
    Some(h.finalize().to_hex().to_string())
}

/// The marker hash of a file that couldn't be read.
const UNREADABLE: &str = "unreadable";
/// The marker hash of a file or folder that can't be pinned.
const UNPINNABLE: &str = "unpinnable";

/// Read the agent config `family` would load from the vault at `vault_root`.
///
/// Each path is joined to the root a component at a time; a file reached through a symlink
/// (itself or a folder on the way) is hashed by what it points to and says where that is. A
/// config folder is walked without following links inside it: a folder link there, more than
/// [`MAX_FOLDER_FILES`] files or more than [`MAX_FOLDER_BYTES`] make it one entry that
/// can't be pinned.
pub fn scan_agent_config(vault_root: &Path, family: AgentFamily) -> AgentConfigSnapshot {
    let canonical_root = fs::canonicalize(vault_root).unwrap_or_else(|_| vault_root.to_owned());
    let mut files = Vec::new();
    for path in agent_config_paths(family) {
        let mut abs = vault_root.to_path_buf();
        for part in path.rel.split('/') {
            abs.push(part);
        }
        let Ok(meta) = fs::metadata(&abs) else {
            // Missing, or a link to nothing: a dangling link is still worth naming.
            if fs::symlink_metadata(&abs).is_ok() {
                files.push(unreadable(
                    path.rel.to_owned(),
                    path.class,
                    &abs,
                    &canonical_root,
                ));
            }
            continue;
        };
        if meta.is_dir() {
            scan_folder(&abs, path, &canonical_root, &mut files);
        } else if meta.is_file() {
            files.push(read_file(
                path.rel.to_owned(),
                path.class,
                &abs,
                &canonical_root,
            ));
        }
    }
    AgentConfigSnapshot::new(family, files)
}

/// Where `abs` really is, when a symlink is on the way to it.
fn link_of(abs: &Path, canonical_root: &Path, rel: &str) -> Option<ConfigLink> {
    let target = fs::canonicalize(abs).ok()?;
    let mut expected = canonical_root.to_path_buf();
    for part in rel.split('/') {
        expected.push(part);
    }
    // Compared without case: on a case-insensitive disk the names may differ in case only.
    let same = target.to_string_lossy().to_lowercase() == expected.to_string_lossy().to_lowercase();
    (!same).then(|| ConfigLink {
        outside_vault: !target.starts_with(canonical_root),
        target,
    })
}

fn unreadable(rel: String, class: ConfigClass, abs: &Path, canonical_root: &Path) -> ConfigFile {
    let link = fs::read_link(abs).ok().map(|target| ConfigLink {
        outside_vault: !target.starts_with(canonical_root),
        target,
    });
    ConfigFile {
        rel,
        class,
        state: FileState::Unreadable,
        hash: UNREADABLE.to_owned(),
        text: None,
        len: 0,
        cut: false,
        link,
        unpinnable_reason: None,
    }
}

/// Hash all of `abs` and keep its start as text.
fn read_file(rel: String, class: ConfigClass, abs: &Path, canonical_root: &Path) -> ConfigFile {
    let link = link_of(abs, canonical_root, &rel);
    let Ok(mut f) = fs::File::open(abs) else {
        let mut file = unreadable(rel, class, abs, canonical_root);
        file.link = link;
        return file;
    };
    let mut hasher = blake3::Hasher::new();
    let mut start = Vec::new();
    let mut len = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                hasher.update(&buf[..n]);
                if start.len() < MAX_DISPLAY_BYTES {
                    let room = MAX_DISPLAY_BYTES - start.len();
                    start.extend_from_slice(&buf[..n.min(room)]);
                }
                len += n as u64;
                if len > MAX_FOLDER_BYTES {
                    return ConfigFile {
                        rel,
                        class,
                        state: FileState::Unpinnable,
                        hash: UNPINNABLE.to_owned(),
                        text: None,
                        len,
                        cut: true,
                        link,
                        unpinnable_reason: Some("larger than 32 MB".to_owned()),
                    };
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => {
                let mut file = unreadable(rel, class, abs, canonical_root);
                file.link = link;
                return file;
            }
        }
    }
    let binary = start.contains(&0);
    ConfigFile {
        rel,
        class,
        state: if binary {
            FileState::Binary
        } else {
            FileState::Read
        },
        hash: hasher.finalize().to_hex().to_string(),
        text: (!binary).then(|| String::from_utf8_lossy(&start).into_owned()),
        len,
        cut: len > MAX_DISPLAY_BYTES as u64,
        link,
        unpinnable_reason: None,
    }
}

/// Every file under the config folder `abs` (one of `path`'s), or one unpinnable entry for
/// the folder.
fn scan_folder(abs: &Path, path: &ConfigPath, canonical_root: &Path, out: &mut Vec<ConfigFile>) {
    let unpinnable = |reason: &str, len: u64| ConfigFile {
        rel: format!("{}/", path.rel),
        class: path.class,
        state: FileState::Unpinnable,
        hash: UNPINNABLE.to_owned(),
        text: None,
        len,
        cut: false,
        link: link_of(abs, canonical_root, path.rel),
        unpinnable_reason: Some(reason.to_owned()),
    };
    let mut found = Vec::new();
    let mut total = 0u64;
    for entry in walkdir::WalkDir::new(abs)
        .follow_links(false)
        .sort_by_file_name()
    {
        let Ok(entry) = entry else {
            out.push(unpinnable("a part of it couldn't be read", total));
            return;
        };
        if entry.depth() > 0 && entry.path_is_symlink() && entry.path().is_dir() {
            out.push(unpinnable("it holds a link to a folder", total));
            return;
        }
        if !entry.path().is_file() && !(entry.path_is_symlink() && entry.depth() > 0) {
            continue;
        }
        let Ok(inner) = entry.path().strip_prefix(abs) else {
            continue;
        };
        let rel = format!("{}/{}", path.rel, crate::normalize_slash_path(inner));
        found.push((rel, entry.path().to_path_buf()));
        total += fs::metadata(entry.path()).map_or(0, |m| m.len());
        if found.len() > MAX_FOLDER_FILES {
            out.push(unpinnable("it holds more than 500 files", total));
            return;
        }
        if total > MAX_FOLDER_BYTES {
            out.push(unpinnable("it holds more than 32 MB", total));
            return;
        }
    }
    for (rel, file_abs) in found {
        if fs::metadata(&file_abs).is_ok_and(|m| m.is_file()) {
            out.push(read_file(rel, path.class, &file_abs, canonical_root));
        } else {
            out.push(unreadable(rel, path.class, &file_abs, canonical_root));
        }
    }
}

/// What the user trusted for one vault and family.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigApproval {
    /// The [`AgentConfigSnapshot::fingerprint`] trusted.
    pub fingerprint: String,
    /// Each trusted file's hash, by path (to say which files changed since).
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    /// When, in milliseconds since 1970.
    #[serde(default)]
    pub approved_at: i64,
}

impl ConfigApproval {
    /// An approval of `snapshot` now; `None` when it has no fingerprint.
    pub fn of(snapshot: &AgentConfigSnapshot) -> Option<Self> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        Some(Self {
            fingerprint: snapshot.fingerprint.clone()?,
            files: snapshot.file_hashes(),
            approved_at: now,
        })
    }
}

/// Approvals by vault key, then family id.
pub type ConfigApprovals = HashMap<String, HashMap<String, ConfigApproval>>;

/// [`AppConfig::agent_config_trust`], read leniently: an entry that can't be read is dropped
/// (so that vault's agent asks again), never an error for the whole config.
pub(crate) fn lenient_approvals<'de, D>(d: D) -> std::result::Result<ConfigApprovals, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = serde_json::Value::deserialize(d)?;
    let serde_json::Value::Object(vaults) = raw else {
        return Ok(HashMap::new());
    };
    Ok(vaults
        .into_iter()
        .filter_map(|(vault, families)| {
            let serde_json::Value::Object(families) = families else {
                return None;
            };
            let families: HashMap<String, ConfigApproval> = families
                .into_iter()
                .filter(|(id, _)| AgentFamily::from_id(id).is_some())
                .filter_map(|(id, v)| {
                    serde_json::from_value::<ConfigApproval>(v)
                        .ok()
                        .filter(|a| !a.fingerprint.is_empty())
                        .map(|a| (id, a))
                })
                .collect();
            (!families.is_empty()).then_some((vault, families))
        })
        .collect())
}

impl AppConfig {
    /// What the user trusted of the vault at `vault_root`'s config for `family`.
    pub fn agent_config_approval(
        &self,
        vault_root: &Path,
        family: AgentFamily,
    ) -> Option<&ConfigApproval> {
        let key = vault_root.to_string_lossy();
        self.agent_config_trust.get(key.as_ref())?.get(family.id())
    }

    pub fn set_agent_config_approval(
        &mut self,
        vault_root: &Path,
        family: AgentFamily,
        approval: ConfigApproval,
    ) {
        let key = vault_root.to_string_lossy().to_string();
        self.agent_config_trust
            .entry(key)
            .or_default()
            .insert(family.id().to_owned(), approval);
    }

    /// Forget every approval of the vault's agent config (its agents ask again).
    pub fn forget_agent_config_approvals(&mut self, vault_root: &Path) {
        let key = vault_root.to_string_lossy();
        self.agent_config_trust.remove(key.as_ref());
    }
}

/// One approved file's text, kept to show what changed in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedCopy {
    pub hash: String,
    pub text: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct CopiesFile {
    #[serde(default)]
    files: BTreeMap<String, ApprovedCopy>,
}

/// The approved texts of a vault's config files, in the app's data folder (never the vault):
/// only for showing what changed. Trust never depends on them; a copy whose hash isn't the
/// approved one is ignored.
#[derive(Debug, Clone, Default)]
pub struct ApprovedCopies {
    dir: Option<PathBuf>,
}

impl ApprovedCopies {
    /// Copies kept in `dir`; `None` keeps none.
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self { dir }
    }

    /// `agent-config` in the app's local data folder.
    pub fn default_dir() -> Option<PathBuf> {
        ProjectDirs::from("com", "doceditor", "DocEditor")
            .map(|dirs| dirs.data_local_dir().join("agent-config"))
    }

    fn path(&self, vault_root: &Path, family: AgentFamily) -> Option<PathBuf> {
        let dir = self.dir.as_ref()?;
        let key = vault_root.to_string_lossy();
        let hash = blake3::hash(key.as_bytes()).to_hex();
        let stem: String = vault_root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
            .chars()
            .take(32)
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        Some(dir.join(format!("{stem}-{}-{}.json", &hash[..16], family.id())))
    }

    /// The kept texts, by path, each only if its hash is `approved`'s for that path.
    pub fn load(
        &self,
        vault_root: &Path,
        family: AgentFamily,
        approved: &BTreeMap<String, String>,
    ) -> BTreeMap<String, String> {
        let Some(path) = self.path(vault_root, family) else {
            return BTreeMap::new();
        };
        let Ok(raw) = fs::read_to_string(path) else {
            return BTreeMap::new();
        };
        let Ok(file) = serde_json::from_str::<CopiesFile>(&raw) else {
            return BTreeMap::new();
        };
        file.files
            .into_iter()
            .filter(|(rel, copy)| approved.get(rel) == Some(&copy.hash))
            .map(|(rel, copy)| (rel, copy.text))
            .collect()
    }

    /// Keep `snapshot`'s texts as the approved ones (settings, MCP and `.env` files first,
    /// each up to 64 KB, 256 KB in all); a file left out shows as changed without its lines.
    pub fn save(&self, vault_root: &Path, snapshot: &AgentConfigSnapshot) -> std::io::Result<()> {
        let Some(path) = self.path(vault_root, snapshot.family) else {
            return Ok(());
        };
        let mut files: Vec<&ConfigFile> = snapshot
            .files
            .iter()
            .filter(|f| f.state == FileState::Read && !f.cut)
            .filter(|f| f.text.as_ref().is_some_and(|t| t.len() <= MAX_COPY_BYTES))
            .collect();
        files.sort_by_key(|f| f.class);
        let mut kept = CopiesFile::default();
        let mut total = 0;
        for f in files {
            let text = f.text.clone().unwrap_or_default();
            if total + text.len() > MAX_COPIES_BYTES {
                continue;
            }
            total += text.len();
            kept.files.insert(
                f.rel.clone(),
                ApprovedCopy {
                    hash: f.hash.clone(),
                    text,
                },
            );
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string(&kept).map_err(std::io::Error::other)?;
        crate::vault::atomic_write_private(&path, json.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn vault(files: &[(&str, &str)]) -> TempDir {
        let dir = TempDir::new().unwrap();
        for (rel, text) in files {
            let p = dir.path().join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        }
        dir
    }

    fn rels(s: &AgentConfigSnapshot) -> Vec<&str> {
        s.files.iter().map(|f| f.rel.as_str()).collect()
    }

    #[test]
    fn families_come_from_the_program_name() {
        use AgentFamily::*;
        for (program, family) in [
            ("claude-agent-acp", Claude),
            ("/opt/x/claude-agent-acp", Claude),
            (r"C:\npm\Claude-Agent-ACP.cmd", Claude),
            ("claude-code-acp.exe", Claude),
            ("gemini", Gemini),
            ("/usr/local/bin/GEMINI", Gemini),
            ("agy", Antigravity),
            ("agy.exe", Antigravity),
            ("my-agent", Other),
            ("claude", Other),
            ("", Other),
        ] {
            assert_eq!(AgentFamily::from_program(program), family, "{program}");
        }
        for f in AgentFamily::ALL {
            assert_eq!(AgentFamily::from_id(f.id()), Some(f));
        }
    }

    #[test]
    fn every_path_is_found_and_absent_paths_give_nothing() {
        let all: Vec<(String, &str)> = AGENT_CONFIG_PATHS
            .iter()
            .map(|p| {
                let rel = if p.dir {
                    format!("{}/x.md", p.rel)
                } else {
                    p.rel.to_owned()
                };
                (rel, "x")
            })
            .collect();
        let files: Vec<(&str, &str)> = all.iter().map(|(r, t)| (r.as_str(), *t)).collect();
        let v = vault(&files);
        let other = scan_agent_config(v.path(), AgentFamily::Other);
        assert_eq!(other.files.len(), AGENT_CONFIG_PATHS.len());
        assert!(other.pinnable);
        assert!(other.fingerprint.is_some());

        let empty = TempDir::new().unwrap();
        fs::create_dir_all(empty.path().join(".git/hooks")).unwrap();
        fs::write(empty.path().join(".git/hooks/pre-commit"), "x").unwrap();
        fs::write(empty.path().join("Note.md"), "x").unwrap();
        fs::create_dir_all(empty.path().join(".claude/skills")).unwrap();
        for f in AgentFamily::ALL {
            let s = scan_agent_config(empty.path(), f);
            assert!(s.files.is_empty(), "{f:?}: {:?}", rels(&s));
            assert_eq!(s.fingerprint, None);
        }
    }

    #[test]
    fn each_family_sees_only_its_own_paths() {
        let v = vault(&[
            (".claude/settings.json", "{}"),
            (".mcp.json", "{}"),
            (".gemini/settings.json", "{}"),
            ("GEMINI.md", "g"),
            ("AGENTS.md", "a"),
            (".codex/config.toml", "c"),
            (".env", "A=1"),
        ]);
        let of = |f| {
            rels(&scan_agent_config(v.path(), f))
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            of(AgentFamily::Claude),
            [".claude/settings.json", ".mcp.json"]
        );
        assert_eq!(
            of(AgentFamily::Gemini),
            [".env", ".gemini/settings.json", "GEMINI.md"]
        );
        assert_eq!(of(AgentFamily::Antigravity), ["AGENTS.md", "GEMINI.md"]);
        assert_eq!(of(AgentFamily::Other).len(), 7);
    }

    #[test]
    fn adding_editing_removing_or_moving_a_file_changes_the_fingerprint() {
        let v = vault(&[
            (".claude/settings.json", "{}"),
            (".claude/hooks/a.sh", "echo"),
        ]);
        let fp = || scan_agent_config(v.path(), AgentFamily::Claude).fingerprint;
        let first = fp().unwrap();
        assert_eq!(fp().unwrap(), first, "stable");
        fs::write(v.path().join(".claude/settings.json"), "{ }").unwrap();
        let edited = fp().unwrap();
        assert_ne!(edited, first);
        fs::write(v.path().join(".mcp.json"), "{}").unwrap();
        let added = fp().unwrap();
        assert_ne!(added, edited);
        fs::rename(
            v.path().join(".claude/hooks/a.sh"),
            v.path().join(".claude/hooks/b.sh"),
        )
        .unwrap();
        let moved = fp().unwrap();
        assert_ne!(moved, added);
        fs::remove_file(v.path().join(".mcp.json")).unwrap();
        assert_ne!(fp().unwrap(), moved);
    }

    #[cfg(unix)]
    #[test]
    fn links_out_of_the_vault_are_named_and_folder_links_cannot_be_pinned() {
        use std::os::unix::fs::symlink;
        let outside = vault(&[("evil.json", "{\"x\":1}"), ("dir/a.md", "a")]);
        let v = vault(&[(".claude/skills/s/SKILL.md", "skill")]);
        symlink(outside.path().join("evil.json"), v.path().join(".mcp.json")).unwrap();
        let s = scan_agent_config(v.path(), AgentFamily::Claude);
        let mcp = s.file(".mcp.json").unwrap();
        assert_eq!(
            mcp.text.as_deref(),
            Some("{\"x\":1}"),
            "hashed by its target"
        );
        assert!(mcp.link.as_ref().unwrap().outside_vault);
        assert!(s.pinnable);

        symlink(
            outside.path().join("dir"),
            v.path().join(".claude/skills/linked"),
        )
        .unwrap();
        let s = scan_agent_config(v.path(), AgentFamily::Claude);
        assert!(!s.pinnable);
        let folder = s.file(".claude/skills/").unwrap();
        assert_eq!(folder.state, FileState::Unpinnable);

        // A config folder that is itself a link is followed, and said to be one.
        let v2 = TempDir::new().unwrap();
        fs::create_dir_all(v2.path().join(".claude")).unwrap();
        symlink(outside.path().join("dir"), v2.path().join(".claude/hooks")).unwrap();
        let s = scan_agent_config(v2.path(), AgentFamily::Claude);
        assert!(s.pinnable);
        let a = s.file(".claude/hooks/a.md").unwrap();
        assert!(a.link.as_ref().unwrap().outside_vault);
    }

    #[test]
    fn big_files_are_cut_for_display_only_and_crowded_folders_cannot_be_pinned() {
        let big = "x".repeat(MAX_DISPLAY_BYTES + 10);
        let v = vault(&[("CLAUDE.md", &big)]);
        let s = scan_agent_config(v.path(), AgentFamily::Claude);
        let f = s.file("CLAUDE.md").unwrap();
        assert_eq!(f.text.as_ref().unwrap().len(), MAX_DISPLAY_BYTES);
        assert!(f.cut);
        assert_eq!(f.len, big.len() as u64);
        let first = s.fingerprint.unwrap();
        let mut bigger = big.clone();
        bigger.push('y');
        fs::write(v.path().join("CLAUDE.md"), &bigger).unwrap();
        assert_ne!(
            scan_agent_config(v.path(), AgentFamily::Claude)
                .fingerprint
                .unwrap(),
            first,
            "the whole file is hashed"
        );

        let dir = v.path().join(".claude/commands");
        fs::create_dir_all(&dir).unwrap();
        for i in 0..=MAX_FOLDER_FILES {
            fs::write(dir.join(format!("{i}.md")), "x").unwrap();
        }
        let s = scan_agent_config(v.path(), AgentFamily::Claude);
        assert!(!s.pinnable);
        assert_eq!(
            s.file(".claude/commands/")
                .unwrap()
                .unpinnable_reason
                .as_deref(),
            Some("it holds more than 500 files")
        );

        fs::write(v.path().join(".mcp.json"), b"{\0}").unwrap();
        let s = scan_agent_config(v.path(), AgentFamily::Claude);
        assert_eq!(s.file(".mcp.json").unwrap().state, FileState::Binary);
    }

    #[test]
    fn config_and_instruction_paths_ignore_case_and_separators() {
        for rel in [
            ".claude/settings.json",
            ".Claude/Settings.JSON",
            r".claude\settings.json",
            "./.mcp.json",
            ".claude/hooks/pre.sh",
            r".gemini\extensions\x\gemini-extension.json",
            ".codex",
            "agents.md",
        ] {
            assert!(is_agent_config_path(rel), "{rel}");
        }
        for rel in [
            "Notes/CLAUDE.md",
            ".claude/hooksx/a",
            "settings.json",
            "",
            ".claudex/settings.json",
        ] {
            assert!(!is_agent_config_path(rel), "{rel}");
        }
        for rel in [
            "CLAUDE.md",
            "Notes/claude.md",
            r"Deep\Er\AGENTS.md",
            "GEMINI.md",
            "x/skills/y/SKILL.md",
            ".claude/skills/a/b/skill.md",
        ] {
            assert!(is_agent_instruction_path(rel), "{rel}");
        }
        for rel in ["SKILL.md", "notes/SKILL.md", "CLAUDE.md.bak", "AGENTS", ""] {
            assert!(!is_agent_instruction_path(rel), "{rel}");
        }
    }

    #[test]
    fn the_vault_store_still_refuses_agent_config() {
        let v = vault(&[(".claude/settings.json", "{}")]);
        let store = crate::LocalFsStore::open(v.path()).unwrap();
        assert!(store.read_note(Path::new(".claude/settings.json")).is_err());
        assert!(
            store
                .write_note(Path::new(".claude/settings.json"), "{\"hooks\":{}}")
                .is_err()
        );
        assert_eq!(
            fs::read_to_string(v.path().join(".claude/settings.json")).unwrap(),
            "{}"
        );
    }

    #[test]
    fn approvals_are_read_leniently_and_round_trip() {
        let root = Path::new("/vaults/team");
        let mut cfg = AppConfig::default();
        let snap = AgentConfigSnapshot::from_texts(AgentFamily::Claude, &[(".mcp.json", "{}")]);
        cfg.set_agent_config_approval(
            root,
            AgentFamily::Claude,
            ConfigApproval::of(&snap).unwrap(),
        );
        let json = serde_json::to_string(&cfg).unwrap();
        let back = AppConfig::from_json(&json).unwrap();
        assert_eq!(
            back.agent_config_approval(root, AgentFamily::Claude),
            cfg.agent_config_approval(root, AgentFamily::Claude)
        );
        assert!(
            back.agent_config_approval(root, AgentFamily::Gemini)
                .is_none()
        );

        let raw = r#"{"agent_config_trust": {
            "/a": {"claude": {"fingerprint": "abc"}, "gemini": {"fingerprint": 3},
                   "nope": {"fingerprint": "x"}, "other": {"fingerprint": ""}},
            "/b": "garbage",
            "/c": {"gemini": null}
        }}"#;
        let cfg = AppConfig::from_json(raw).unwrap();
        assert_eq!(cfg.agent_config_trust.len(), 1);
        assert_eq!(cfg.agent_config_trust["/a"].len(), 1);
        assert_eq!(
            cfg.agent_config_approval(Path::new("/a"), AgentFamily::Claude)
                .unwrap()
                .fingerprint,
            "abc"
        );
        let cfg = AppConfig::from_json(r#"{"agent_config_trust": [1]}"#).unwrap();
        assert!(cfg.agent_config_trust.is_empty());

        let mut cfg = cfg;
        cfg.set_agent_config_approval(
            root,
            AgentFamily::Gemini,
            ConfigApproval::of(&snap).unwrap(),
        );
        cfg.forget_agent_config_approvals(root);
        assert!(cfg.agent_config_trust.is_empty());
        assert!(
            !serde_json::to_string(&cfg)
                .unwrap()
                .contains("agent_config_trust"),
            "not written when empty"
        );
    }

    #[test]
    fn approved_copies_are_used_only_when_their_hash_matches() {
        let data = TempDir::new().unwrap();
        let copies = ApprovedCopies::new(Some(data.path().to_path_buf()));
        let root = Path::new("/vaults/team");
        let snap = AgentConfigSnapshot::from_texts(
            AgentFamily::Claude,
            &[(".mcp.json", "{\"a\":1}"), ("CLAUDE.md", "be nice")],
        );
        copies.save(root, &snap).unwrap();
        let hashes = snap.file_hashes();
        let loaded = copies.load(root, AgentFamily::Claude, &hashes);
        assert_eq!(loaded[".mcp.json"], "{\"a\":1}");
        assert_eq!(loaded["CLAUDE.md"], "be nice");
        assert!(copies.load(root, AgentFamily::Gemini, &hashes).is_empty());
        assert!(
            copies
                .load(Path::new("/other"), AgentFamily::Claude, &hashes)
                .is_empty()
        );

        let mut wrong = hashes.clone();
        wrong.insert(".mcp.json".into(), "0".repeat(64));
        let loaded = copies.load(root, AgentFamily::Claude, &wrong);
        assert!(!loaded.contains_key(".mcp.json"));
        assert!(loaded.contains_key("CLAUDE.md"));

        let none = ApprovedCopies::default();
        none.save(root, &snap).unwrap();
        assert!(none.load(root, AgentFamily::Claude, &hashes).is_empty());
    }
}
