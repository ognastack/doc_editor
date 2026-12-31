//! What agents may do in the open vault, decided in one place for every way an agent reaches
//! it: the agent panel's agent (its file requests) and terminal tools (the `doc` command and
//! its MCP server, through the editor API).
//!
//! - The access level ([`ApiAccess`]): off, read only, or read and write. [`check_agent_access`]
//!   is the policy, for both paths.
//! - Where writes may go ([`WriteScope`]): anywhere in the vault, or only inside the allowed
//!   folders (with none listed, nowhere). Reads are not limited by folder.
//!
//! These settings cover only changes made through the editor. An agent that runs its own
//! commands or file tools (a shell, its own edit tool) isn't limited by them: the agent's own
//! permission settings govern that. Plugins the user installed aren't limited by them either.
//! The settings are kept in the app config, outside the vault, so writing notes can't change
//! them, though a program with full access to the user's computer could edit that file.
//!
//! Folder matching is by whole path components on the path a write really reaches: the kernel
//! resolves `..`, `./`, symlinks and (on disks that ignore case) the on-disk spelling first, and
//! the configured folders are resolved the same way, so `Research2/` is never inside `Research/`
//! and a symlink inside an allowed folder that points elsewhere grants nothing.

use std::fmt;
use std::path::{Component, Path, PathBuf};

use doc_storage::agent_config::steers_agents;
use doc_storage::config::{ApiAccess, WriteScope};
use doc_storage::{normalize_slash_path, should_ignore_entry};

use crate::agent_fs::AgentFsError;
use crate::workspace::WorkspaceKernel;

/// What an agent asks to do, as far as the access level is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentOp {
    /// Read notes or what the user is looking at.
    Read,
    /// Create, change, rename or add to notes.
    Write,
    /// Change only what the user sees (show a note, move the cursor), never a file.
    Ui,
}

/// Why the access level refuses a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessRefusal {
    /// Access is off: every request is refused.
    Off,
    /// Read only: changes are refused.
    ReadOnly,
}

impl fmt::Display for AccessRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            AccessRefusal::Off => {
                "Agents can't use this vault: access is off. You can change this in the Agent \
                 panel's Access settings."
            }
            AccessRefusal::ReadOnly => {
                "Agents can only read this vault. You can allow writing in the Agent panel's \
                 Access settings."
            }
        })
    }
}

impl std::error::Error for AccessRefusal {}

/// Whether `access` lets an agent do `op`. Off refuses everything (what the vault holds and
/// what the user has open are the user's too). Read only allows reads and `Ui` requests:
/// showing a note changes no file.
pub fn check_agent_access(access: ApiAccess, op: AgentOp) -> Result<(), AccessRefusal> {
    match (access, op) {
        (ApiAccess::Off, _) => Err(AccessRefusal::Off),
        (ApiAccess::ReadOnly, AgentOp::Write) => Err(AccessRefusal::ReadOnly),
        _ => Ok(()),
    }
}

/// Why a folder can't be in the allowed list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderError {
    Empty,
    /// It climbs out of the vault (`..`) or is an absolute path.
    OutsideVault,
    /// A hidden or ignored folder (`.git`, `.doc-editor`, …), which agents can never reach.
    Hidden,
}

impl fmt::Display for FolderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FolderError::Empty => write!(f, "Enter a folder in this vault"),
            FolderError::OutsideVault => write!(f, "The folder must be inside this vault"),
            FolderError::Hidden => write!(f, "Hidden folders can't be allowed"),
        }
    }
}

impl std::error::Error for FolderError {}

/// A folder as the user typed it, as a vault-relative path: `/` or `\` separated, leading and
/// trailing slashes and `./` dropped. Refuses `..`, absolute paths, hidden folders and the
/// vault's top (choose "Anywhere in this vault" for that).
pub fn normalize_folder(input: &str) -> Result<PathBuf, FolderError> {
    let unified = input.trim().replace('\\', "/");
    if unified.starts_with('/') || Path::new(input.trim()).is_absolute() {
        return Err(FolderError::OutsideVault);
    }
    let mut clean = PathBuf::new();
    for part in unified.split('/').map(str::trim) {
        match part {
            "" | "." => {}
            ".." => return Err(FolderError::OutsideVault),
            name if should_ignore_entry(name) => return Err(FolderError::Hidden),
            name => clean.push(name),
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(FolderError::Empty);
    }
    Ok(clean)
}

/// Whether vault path `rel` is inside one of `folders`: below it by whole components, so
/// `Research2/a.md` is not in `Research`. No folders: nowhere. A `rel` that names no plain
/// vault path (`..`, an absolute path) is in none.
pub fn write_allowed(rel: &Path, folders: &[PathBuf]) -> bool {
    let Some(rel) = plain_components(rel) else {
        return false;
    };
    folders.iter().any(|folder| {
        plain_components(folder).is_some_and(|f| {
            !f.is_empty() && rel.len() > f.len() && rel.iter().zip(&f).all(|(a, b)| a == b)
        })
    })
}

/// Whether listed folder `child` (`/`-separated, as stored) is `parent` or inside it, by whole
/// components.
pub fn folder_within(child: &str, parent: &str) -> bool {
    let parts = |s: &str| {
        s.split('/')
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let (c, p) = (parts(child), parts(parent));
    !p.is_empty() && c.len() >= p.len() && c.iter().zip(&p).all(|(a, b)| a == b)
}

/// The allowed folders after folder `from` was renamed or moved to `to` in the editor: an
/// entry that is `from` or inside it moves with it. Sorted, without duplicates.
pub fn folders_after_rename(folders: &[String], from: &str, to: &str) -> Vec<String> {
    let from = from.trim_matches('/');
    let to = to.trim_matches('/');
    let mut out: Vec<String> = folders
        .iter()
        .map(|f| {
            if folder_within(f, from) {
                let rest = f.trim_matches('/')[from.len()..].trim_start_matches('/');
                if rest.is_empty() {
                    to.to_owned()
                } else {
                    format!("{to}/{rest}")
                }
            } else {
                f.clone()
            }
        })
        .collect();
    out.sort_by_key(|f| f.to_lowercase());
    out.dedup();
    out
}

/// The allowed folders after folder `removed` went to the Trash: it and every entry inside it
/// are dropped.
pub fn folders_after_removal(folders: &[String], removed: &str) -> Vec<String> {
    let removed = removed.trim_matches('/');
    folders
        .iter()
        .filter(|f| !folder_within(f, removed))
        .cloned()
        .collect()
}

/// Whether vault path `rel` is a file that steers agents by its name: `AGENTS.md`,
/// `AGENT.md`, `CLAUDE.md`, `CLAUDE.local.md` or `GEMINI.md` in any folder, any file of a
/// skill (`skills/<name>/…`, `SKILL.md` and the scripts and references beside it), or a file
/// that configures agents (`opencode.json`, …), compared loosely (case and the spellings a
/// disk takes for the same name). The lists are storage's
/// ([`doc_storage::agent_config::steers_agents`]), shared with the agent config trust step. A
/// link to such a file is checked by [`WorkspaceKernel::writes_agent_instructions`].
///
/// An agent that changes one of these can steer every later agent session (a page clipped
/// from the web could ask it to plant instructions there, or an MCP server that runs code),
/// so agent changes to them always wait for the user, even when the vault doesn't ask before
/// each change. Files that `CLAUDE.md` or `GEMINI.md` import with an `@path` line aren't
/// covered.
pub fn is_agent_instruction_file(rel: &Path) -> bool {
    steers_agents(&rel.to_string_lossy())
}

/// The path's names, `./` dropped; `None` if it has `..`, a root or a drive.
fn plain_components(p: &Path) -> Option<Vec<&std::ffi::OsStr>> {
    let mut out = Vec::new();
    for c in p.components() {
        match c {
            Component::Normal(name) => out.push(name),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

/// Where the symlinks at the vault's top that steer agents point, worked out once for all the
/// paths of one change.
#[derive(Debug, Default)]
pub struct TopLinks {
    /// The vault paths that top-level instruction or config symlinks point to (a folder's
    /// counts for everything in it).
    files: Vec<PathBuf>,
    /// The vault folders that top-level `skills` symlinks (any case) point to.
    skills: Vec<PathBuf>,
}

/// Whether `abs` is a symlink itself (its target not followed).
fn is_symlink(abs: &Path) -> bool {
    std::fs::symlink_metadata(abs).is_ok_and(|m| m.file_type().is_symlink())
}

impl WorkspaceKernel {
    /// Whether a write to vault path `rel` (as asked, or as resolved) would change a file
    /// that steers agents: by its own name ([`is_agent_instruction_file`]), by where it
    /// really points (a symlink named `notes.md` to `CLAUDE.md`, or a path through a
    /// symlinked `skills` folder), or because such a file is a symlink to it (a `CLAUDE.md` or
    /// `opencode.json` at the vault's top, or an instruction file beside the path, that
    /// points to `docs/rules.md`; a skill's file in the folder a top-level `skills` symlink,
    /// whatever its case, points to).
    ///
    /// Honest limit: other symlinks elsewhere in the vault that point to `rel` (an
    /// instruction file in an unrelated folder, a nested `Projects/skills` link) aren't looked
    /// for (that would mean walking the vault on each write).
    pub fn writes_agent_instructions(&self, rel: &Path) -> bool {
        self.writes_agent_instructions_with(rel, &self.top_links())
    }

    /// [`Self::writes_agent_instructions`], with the vault top's links already looked up.
    pub fn writes_agent_instructions_with(&self, rel: &Path, top: &TopLinks) -> bool {
        if is_agent_instruction_file(rel) {
            return true;
        }
        let Some(resolved) = self.resolved_vault_path(rel) else {
            return false;
        };
        if is_agent_instruction_file(&resolved) || top.files.iter().any(|t| resolved.starts_with(t))
        {
            return true;
        }
        // A skill's file inside the folder a top-level `skills` symlink points to.
        let in_linked_skills = top.skills.iter().any(|f| {
            resolved
                .strip_prefix(f)
                .is_ok_and(|inner| is_agent_instruction_file(&Path::new("skills").join(inner)))
        });
        if in_linked_skills {
            return true;
        }
        // An instruction file beside the path (as asked, or as resolved) that links to it.
        let mut folders: Vec<&Path> = Vec::new();
        for folder in [rel.parent(), resolved.parent()].into_iter().flatten() {
            if !folder.as_os_str().is_empty() && !folders.contains(&folder) {
                folders.push(folder);
            }
        }
        let Some(root) = self.store.as_ref().and_then(|s| s.root_path()) else {
            return false;
        };
        folders.into_iter().any(|folder| {
            doc_storage::agent_config::AGENT_INSTRUCTION_NAMES
                .iter()
                .map(|name| folder.join(name))
                .filter(|link| is_agent_instruction_file(link) && *link != resolved)
                .filter(|link| is_symlink(&root.join(link)))
                .any(|link| self.resolved_vault_path(&link).as_ref() == Some(&resolved))
        })
    }

    /// Where the vault top's symlinks that steer agents point: its instruction and config
    /// files, and its `skills` folders, in any case. One look at the top folder.
    pub fn top_links(&self) -> TopLinks {
        let mut top = TopLinks::default();
        let Some(root) = self.store.as_ref().and_then(|s| s.root_path()) else {
            return top;
        };
        let Ok(entries) = std::fs::read_dir(root) else {
            return top;
        };
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_symlink()) {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let skills = doc_storage::agent_config::is_skills_folder_name(&name);
            if !skills && !is_agent_instruction_file(Path::new(name.as_ref())) {
                continue;
            }
            let link = Path::new(name.as_ref());
            if let Some(target) = self.resolved_vault_path(link)
                && target != link
            {
                if skills {
                    top.skills.push(target);
                } else {
                    top.files.push(target);
                }
            }
        }
        top
    }

    /// Where vault path `rel` really points, symlinks followed, as a vault path; `None` when
    /// it doesn't resolve inside the vault.
    fn resolved_vault_path(&self, rel: &Path) -> Option<PathBuf> {
        let store = self.store.as_ref()?;
        let root = store.root_path()?;
        let abs = store.resolve_safe(rel).ok()?;
        let inside = abs.strip_prefix(root).ok()?;
        doc_storage::vault::normalize_safe_rel_path(inside).ok()
    }

    /// What agents may do in the open vault (read only when no vault is open, though nothing
    /// can be read then either).
    pub fn api_access(&self) -> ApiAccess {
        self.vault_root()
            .map(|root| self.config.api_access_for(root))
            .unwrap_or_default()
    }

    /// Whether each agent change in the open vault waits for the user to apply or reject it
    /// ("Ask before each change"). Off when no vault is open.
    pub fn asks_before_changes(&self) -> bool {
        self.vault_root()
            .is_some_and(|root| self.config.asks_before_changes_for(root))
    }

    /// Whether the open vault's access level lets an agent do `op` (see
    /// [`check_agent_access`]): the one check for the agent panel's agent and the editor API.
    pub fn check_agent_op(&self, op: AgentOp) -> Result<(), AccessRefusal> {
        check_agent_access(self.api_access(), op)
    }

    /// Whether agents may write anywhere in the open vault or only in its allowed folders.
    pub fn agent_write_scope(&self) -> WriteScope {
        self.vault_root()
            .map(|root| self.config.agent_write_scope_for(root))
            .unwrap_or_default()
    }

    /// Whether writes are limited to the allowed folders (perhaps to none of them).
    pub fn agent_writes_limited(&self) -> bool {
        self.agent_write_scope() == WriteScope::OnlyFolders
    }

    /// The open vault's allowed folders as the user entered them.
    pub fn agent_write_folder_names(&self) -> Vec<String> {
        self.vault_root()
            .map(|root| self.config.agent_write_folders_for(root).to_vec())
            .unwrap_or_default()
    }

    /// Whether listed folder `name` is a folder of the open vault now (it may have been
    /// renamed or deleted outside the editor).
    pub fn agent_write_folder_exists(&self, name: &str) -> bool {
        let (Some(root), Ok(folder)) = (self.agent_vault_root(), normalize_folder(name)) else {
            return false;
        };
        let path = root.join(&folder);
        path.is_dir() && self.agent_rel_path(&path).is_ok()
    }

    /// The open vault's allowed folders where they really are: each resolved like a path an
    /// agent sends (symlinks followed, on-disk case), so it compares with the paths writes
    /// resolve to. One that can't be resolved inside the vault (it climbs out, is hidden, or
    /// is a link that leaves the vault) is left out: it allows nothing. A folder that is a
    /// link to the vault's top resolves to no folder and allows nothing either.
    pub fn agent_write_folders(&self) -> Vec<PathBuf> {
        let Some(root) = self.agent_vault_root() else {
            return Vec::new();
        };
        self.agent_write_folder_names()
            .iter()
            .filter_map(|name| normalize_folder(name).ok())
            .filter_map(|folder| self.agent_rel_path(&root.join(folder)).ok())
            .filter(|rel| !rel.as_os_str().is_empty())
            .collect()
    }

    /// Whether agents may write vault path `rel`: anywhere unless writes are limited to the
    /// allowed folders, else only inside one (none listed: nowhere). `rel` should be the path
    /// the write really reaches (from [`Self::agent_rel_path`]). Both it and the indexed
    /// note's spelling of it must be inside: on a disk that keeps case, `drafts/plan.md` is
    /// another file than `Drafts/Plan.md`, and the write goes to `rel`.
    pub fn check_agent_write(&self, rel: &Path) -> Result<(), AgentFsError> {
        if !self.agent_writes_limited() {
            return Ok(());
        }
        let folders = self.agent_write_folders();
        let canonical = self.canonical_note_path(rel);
        let refused = if !write_allowed(rel, &folders) {
            rel.to_path_buf()
        } else if !write_allowed(&canonical, &folders) {
            canonical
        } else {
            return Ok(());
        };
        Err(AgentFsError::NotAllowed {
            path: refused,
            folders: self.agent_write_folder_names(),
        })
    }
}

/// The refusal's text, for agents: what happened, and that only the user can change it.
pub(crate) fn not_allowed_message(path: &Path, folders: &[String]) -> String {
    if folders.is_empty() {
        return format!(
            "Agents can't change notes anywhere in this vault: writes are limited to allowed \
             folders, and none is listed. {} wasn't changed. You can change this in the Agent \
             panel's Access settings.",
            normalize_slash_path(path)
        );
    }
    format!(
        "Agents can only change notes in these folders of this vault: {}. {} is outside \
         them. You can change this in the Agent panel's Access settings.",
        folder_list(folders),
        normalize_slash_path(path)
    )
}

/// The most outside notes a refused rename names.
pub(crate) const MAX_LISTED_NOTES: usize = 5;

/// The refusal of a rename whose link updates would change notes outside the allowed folders.
pub(crate) fn links_outside_message(notes: &[PathBuf], folders: &[String]) -> String {
    let mut list = notes
        .iter()
        .take(MAX_LISTED_NOTES)
        .map(|p| normalize_slash_path(p))
        .collect::<Vec<_>>()
        .join(", ");
    if notes.len() > MAX_LISTED_NOTES {
        list.push_str(&format!(" and {} more", notes.len() - MAX_LISTED_NOTES));
    }
    let allowed = if folders.is_empty() {
        "none is listed".to_owned()
    } else {
        format!("they are {}", folder_list(folders))
    };
    format!(
        "Renaming this note would rewrite links in notes outside the folders agents may change \
         ({allowed}): {list}. Nothing was changed. You can rename it in the editor, or allow \
         those folders in the Agent panel's Access settings."
    )
}

fn folder_list(folders: &[String]) -> String {
    folders
        .iter()
        .map(|f| f.trim_matches('/'))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn agent_instruction_files_are_known_in_any_folder_and_case() {
        for yes in [
            "CLAUDE.md",
            "AGENTS.md",
            "GEMINI.md",
            "CLAUDE.local.md",
            "claude.md",
            "Agents.MD",
            "Projects/AGENTS.md",
            "Projects/Deep/gemini.md",
            "skills/x/SKILL.md",
            "skills/SKILL.md",
            "Projects/Skills/writing/deep/skill.md",
            "skills/x/README.md",
            "skills/x/scripts/run.sh",
            "opencode.json",
            "opencode.jsonc",
        ] {
            assert!(is_agent_instruction_file(&p(yes)), "{yes}");
        }
        for no in [
            "MY-CLAUDE.md",
            "CLAUDE.md.bak",
            "CLAUDE.txt",
            "skills.md",
            "SKILL.md",
            "Projects/SKILL.md",
            "myskills/x/SKILL.md",
            "skills/README.md",
            "Notes/opencode.json",
            "CLAUDE/notes.md",
            "",
        ] {
            assert!(!is_agent_instruction_file(&p(no)), "{no}");
        }
    }

    #[test]
    fn folders_are_normalized_and_bad_ones_refused() {
        assert_eq!(normalize_folder("Research").unwrap(), p("Research"));
        assert_eq!(
            normalize_folder(" Research/AI/ ").unwrap(),
            p("Research/AI")
        );
        assert_eq!(
            normalize_folder("./Research//AI").unwrap(),
            p("Research/AI")
        );
        assert_eq!(normalize_folder("Research\\AI").unwrap(), p("Research/AI"));
        assert_eq!(normalize_folder(""), Err(FolderError::Empty));
        assert_eq!(normalize_folder("/"), Err(FolderError::OutsideVault));
        assert_eq!(normalize_folder("."), Err(FolderError::Empty));
        assert_eq!(normalize_folder("../Other"), Err(FolderError::OutsideVault));
        assert_eq!(
            normalize_folder("Research/../../x"),
            Err(FolderError::OutsideVault)
        );
        assert_eq!(normalize_folder("/etc"), Err(FolderError::OutsideVault));
        assert_eq!(normalize_folder(".doc-editor"), Err(FolderError::Hidden));
        assert_eq!(normalize_folder("Notes/.git"), Err(FolderError::Hidden));
    }

    #[test]
    fn writes_must_be_below_an_allowed_folder_by_whole_components() {
        let folders = [p("Research"), p("Drafts/AI")];
        assert!(write_allowed(&p("Research/a.md"), &folders));
        assert!(write_allowed(&p("Research/Deep/b.md"), &folders));
        assert!(write_allowed(&p("./Research/a.md"), &folders));
        assert!(write_allowed(&p("Drafts/AI/c.md"), &folders));
        // A sibling whose name starts the same, a parent, the folder itself.
        assert!(!write_allowed(&p("Research2/a.md"), &folders));
        assert!(!write_allowed(&p("Researcha.md"), &folders));
        assert!(!write_allowed(&p("Drafts/c.md"), &folders));
        assert!(!write_allowed(&p("Drafts/AIdeas/c.md"), &folders));
        assert!(!write_allowed(&p("Research"), &folders));
        assert!(!write_allowed(&p("a.md"), &folders));
        // `..` never gets in, even when it would land inside.
        assert!(!write_allowed(&p("Research/../Private/a.md"), &folders));
        assert!(!write_allowed(&p("Research/../Research/a.md"), &folders));
        assert!(!write_allowed(&p("/Research/a.md"), &folders));
        // Case is the disk's business: the kernel resolves the spelling before asking.
        assert!(!write_allowed(&p("research/a.md"), &folders));
        // No folders: nowhere (whether writes are limited at all is the scope's business).
        // A folder that is no plain path allows nothing.
        assert!(!write_allowed(&p("Anything/x.md"), &[]));
        assert!(!write_allowed(&p("x/a.md"), &[p("../x")]));
        assert!(!write_allowed(&p("a.md"), &[p("")]));
    }

    fn kernel_with(files: &[&str]) -> (TempDir, WorkspaceKernel) {
        let dir = TempDir::new().unwrap();
        for rel in files {
            let p = dir.path().join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x\n").unwrap();
        }
        let mut k = WorkspaceKernel::default();
        k.open_local_vault(dir.path(), None).unwrap();
        let root = k.vault_root().unwrap().to_path_buf();
        k.config.set_api_access_for(&root, ApiAccess::ReadWrite);
        (dir, k)
    }

    fn allow(k: &mut WorkspaceKernel, folders: &[&str]) {
        let root = k.vault_root().unwrap().to_path_buf();
        k.config
            .set_agent_write_folders_for(&root, folders.iter().map(|f| f.to_string()).collect());
    }

    #[test]
    fn the_vault_check_uses_the_settings_and_resolves_paths() {
        let (_d, mut k) = kernel_with(&["Research/a.md", "Research2/b.md", "Top.md"]);
        assert!(k.check_agent_write(Path::new("Top.md")).is_ok(), "no list");
        allow(&mut k, &["Research/"]);
        assert!(k.check_agent_write(Path::new("Research/a.md")).is_ok());
        assert!(k.check_agent_write(Path::new("Research/New.md")).is_ok());
        let err = k
            .check_agent_write(Path::new("Research2/b.md"))
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("only change notes in these folders of this vault: Research."),
            "{err}"
        );
        assert!(k.check_agent_write(Path::new("Top.md")).is_err());
        // A listed folder that can't be in the vault allows nothing, and still limits.
        allow(&mut k, &["../Research"]);
        assert!(k.check_agent_write(Path::new("Research/a.md")).is_err());
        assert!(k.check_agent_write(Path::new("Top.md")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_folder_grants_only_where_it_really_points() {
        let outside = TempDir::new().unwrap();
        let (dir, mut k) = kernel_with(&["Research/a.md", "Private/secret.md"]);
        std::os::unix::fs::symlink(dir.path().join("Private"), dir.path().join("Research/p"))
            .unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("Research/out")).unwrap();
        allow(&mut k, &["Research"]);
        let root = k.agent_vault_root().unwrap();
        // Through the link inside the vault: the write would land in Private/.
        let rel = k
            .agent_rel_path(&root.join("Research/p/secret.md"))
            .unwrap();
        assert_eq!(rel, p("Private/secret.md"));
        assert!(k.check_agent_write(&rel).is_err());
        assert!(
            k.agent_write(&root.join("Research/p/new.md"), "x").is_err(),
            "a note that doesn't exist yet resolves through the link too"
        );
        assert!(!dir.path().join("Private/new.md").exists());
        // A link out of the vault is refused before any folder is looked at.
        assert!(matches!(
            k.agent_write(&root.join("Research/out/x.md"), "x"),
            Err(AgentFsError::OutsideVault(_))
        ));
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
        // An allowed folder that is itself a link counts where it points.
        std::os::unix::fs::symlink(dir.path().join("Private"), dir.path().join("Shared")).unwrap();
        allow(&mut k, &["Shared"]);
        assert!(k.check_agent_write(Path::new("Private/secret.md")).is_ok());
        assert!(k.check_agent_write(Path::new("Research/a.md")).is_err());
    }

    #[test]
    fn the_access_policy_is_one_table() {
        use AgentOp::*;
        for op in [Read, Write, Ui] {
            assert_eq!(
                check_agent_access(ApiAccess::Off, op),
                Err(AccessRefusal::Off)
            );
            assert_eq!(check_agent_access(ApiAccess::ReadWrite, op), Ok(()));
        }
        assert_eq!(check_agent_access(ApiAccess::ReadOnly, Read), Ok(()));
        assert_eq!(check_agent_access(ApiAccess::ReadOnly, Ui), Ok(()));
        assert_eq!(
            check_agent_access(ApiAccess::ReadOnly, Write),
            Err(AccessRefusal::ReadOnly)
        );
        assert_eq!(
            AccessRefusal::ReadOnly.to_string(),
            "Agents can only read this vault. You can allow writing in the Agent panel's \
             Access settings."
        );
    }

    #[test]
    fn the_panel_agents_file_requests_follow_the_access_level() {
        let (dir, mut k) = kernel_with(&["Notes/a.md"]);
        let root = k.agent_vault_root().unwrap();
        let vault = k.vault_root().unwrap().to_path_buf();
        k.config.set_api_access_for(&vault, ApiAccess::ReadOnly);
        assert_eq!(
            k.agent_read(&root.join("Notes/a.md"), None, None).unwrap(),
            "x\n"
        );
        let err = k
            .agent_write(&root.join("Notes/a.md"), "agent")
            .unwrap_err();
        assert_eq!(err, AgentFsError::Refused(AccessRefusal::ReadOnly));
        assert!(k.agent_write(&root.join("New.md"), "agent").is_err());
        k.config.set_api_access_for(&vault, ApiAccess::Off);
        assert_eq!(
            k.agent_read(&root.join("Notes/a.md"), None, None),
            Err(AgentFsError::Refused(AccessRefusal::Off))
        );
        assert!(k.agent_write(&root.join("Notes/a.md"), "agent").is_err());
        assert_eq!(
            fs::read_to_string(dir.path().join("Notes/a.md")).unwrap(),
            "x\n"
        );
        assert!(!dir.path().join("New.md").exists());
        k.config.set_api_access_for(&vault, ApiAccess::ReadWrite);
        assert!(k.agent_write(&root.join("Notes/a.md"), "agent").is_ok());
    }

    #[test]
    fn only_in_folders_with_none_listed_is_nowhere() {
        let (_d, mut k) = kernel_with(&["Drafts/a.md", "Top.md"]);
        allow(&mut k, &["Drafts"]);
        assert!(k.check_agent_write(Path::new("Drafts/a.md")).is_ok());
        allow(&mut k, &[]);
        assert!(
            k.agent_writes_limited(),
            "removing the last folder never widens"
        );
        let err = k.check_agent_write(Path::new("Drafts/a.md")).unwrap_err();
        assert!(err.to_string().contains("none is listed"), "{err}");
        assert!(k.check_agent_write(Path::new("Top.md")).is_err());
        let root = k.vault_root().unwrap().to_path_buf();
        k.config
            .set_agent_write_scope_for(&root, WriteScope::Anywhere);
        assert!(k.check_agent_write(Path::new("Top.md")).is_ok());
    }

    /// Reviewer's repro: on a disk that keeps case, `drafts/plan.md` is not `Drafts/Plan.md`,
    /// though the index finds one for the other.
    #[test]
    fn a_case_variant_path_is_checked_as_written() {
        let (dir, mut k) = kernel_with(&["Drafts/Plan.md"]);
        allow(&mut k, &["Drafts"]);
        let root = k.agent_vault_root().unwrap();
        let result = k.agent_write(&root.join("drafts/plan.md"), "agent\n");
        let case_sensitive = !dir.path().join("drafts/plan.md").exists();
        if case_sensitive {
            assert!(
                matches!(result, Err(AgentFsError::NotAllowed { .. })),
                "{result:?}"
            );
            assert!(!dir.path().join("drafts").exists());
        } else {
            // One file on this disk: the write lands in Drafts/Plan.md, inside.
            result.unwrap();
            assert_eq!(
                fs::read_to_string(dir.path().join("Drafts/Plan.md")).unwrap(),
                "agent\n"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_links_to_the_vault_top_allows_nothing() {
        let (dir, mut k) = kernel_with(&["Notes/a.md", "Top.md"]);
        std::os::unix::fs::symlink(dir.path(), dir.path().join("All")).unwrap();
        allow(&mut k, &["All"]);
        assert!(k.check_agent_write(Path::new("Top.md")).is_err());
        assert!(k.check_agent_write(Path::new("Notes/a.md")).is_err());
        let root = k.agent_vault_root().unwrap();
        assert!(k.agent_write(&root.join("All/Top.md"), "x").is_err());
        assert_eq!(
            fs::read_to_string(dir.path().join("Top.md")).unwrap(),
            "x\n"
        );
    }

    #[test]
    fn listed_folders_follow_renames_and_removals() {
        let f = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            folders_after_rename(
                &f(&["Research", "Research/AI", "Drafts"]),
                "Research",
                "Work"
            ),
            f(&["Drafts", "Work", "Work/AI"])
        );
        assert_eq!(
            folders_after_rename(&f(&["Research2", "Notes"]), "Research", "Work"),
            f(&["Notes", "Research2"])
        );
        assert_eq!(
            folders_after_rename(&f(&["A/B"]), "A/B", "C/B"),
            f(&["C/B"])
        );
        assert_eq!(
            folders_after_removal(&f(&["Research", "Research/AI", "Research2"]), "Research"),
            f(&["Research2"])
        );
        assert!(folder_within("Research/AI", "Research"));
        assert!(folder_within("Research", "Research"));
        assert!(!folder_within("Research2", "Research"));
        assert!(!folder_within("Research", "Research/AI"));
    }

    #[test]
    fn a_listed_folder_can_be_missing() {
        let (dir, mut k) = kernel_with(&["Drafts/a.md"]);
        allow(&mut k, &["Drafts", "Gone"]);
        assert!(k.agent_write_folder_exists("Drafts"));
        assert!(!k.agent_write_folder_exists("Gone"));
        fs::write(dir.path().join("File"), "").unwrap();
        assert!(!k.agent_write_folder_exists("File"));
        // The user allowed that name: a note there may bring it back.
        assert!(k.check_agent_write(Path::new("Gone/x.md")).is_ok());
    }
}
