//! What agents may change in the open vault: the editor API's access level, and the folders
//! agents (API callers and the agent panel's agent alike) may write in.
//!
//! Both are the user's settings, kept in the app config outside the vault, so an agent that can
//! write notes can't widen its own access. Reads are not limited by folder.
//!
//! Folder matching is by whole path components on the path a write really reaches: the kernel
//! resolves `..`, `./`, symlinks and (on disks that ignore case) the on-disk spelling first, and
//! the configured folders are resolved the same way, so `Research2/` is never inside `Research/`
//! and a symlink inside an allowed folder that points elsewhere grants nothing.

use std::fmt;
use std::path::{Component, Path, PathBuf};

use doc_storage::config::ApiAccess;
use doc_storage::{normalize_slash_path, should_ignore_entry};

use crate::agent_fs::AgentFsError;
use crate::workspace::WorkspaceKernel;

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
/// vault's top (an empty list already means "anywhere").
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

/// Whether a write to vault path `rel` is allowed when agents may write only in `folders`
/// (none: anywhere). `rel` must be inside one of them: below it by whole components, so
/// `Research2/a.md` is not in `Research`. A `rel` that names no plain vault path (`..`, an
/// absolute path) is never allowed when there are folders.
pub fn write_allowed(rel: &Path, folders: &[PathBuf]) -> bool {
    if folders.is_empty() {
        return true;
    }
    let Some(rel) = plain_components(rel) else {
        return false;
    };
    folders.iter().any(|folder| {
        plain_components(folder).is_some_and(|f| {
            !f.is_empty() && rel.len() > f.len() && rel.iter().zip(&f).all(|(a, b)| a == b)
        })
    })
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

impl WorkspaceKernel {
    /// What the editor API may do in the open vault (read only when no vault is open, though
    /// nothing can be read then either).
    pub fn api_access(&self) -> ApiAccess {
        self.vault_root()
            .map(|root| self.config.api_access_for(root))
            .unwrap_or_default()
    }

    /// The open vault's allowed folders as the user entered them.
    pub fn agent_write_folder_names(&self) -> Vec<String> {
        self.vault_root()
            .map(|root| self.config.agent_write_folders_for(root).to_vec())
            .unwrap_or_default()
    }

    /// The open vault's allowed folders where they really are: each resolved like a path an
    /// agent sends (symlinks followed, on-disk case), so it compares with the paths writes
    /// resolve to. One that can't be resolved inside the vault (it climbs out, is hidden, or
    /// is a link that leaves the vault) is left out: it allows nothing, while the list as a
    /// whole still limits writes.
    pub fn agent_write_folders(&self) -> Vec<PathBuf> {
        let Some(root) = self.agent_vault_root() else {
            return Vec::new();
        };
        self.agent_write_folder_names()
            .iter()
            .filter_map(|name| normalize_folder(name).ok())
            .filter_map(|folder| self.agent_rel_path(&root.join(folder)).ok())
            .collect()
    }

    /// Whether agents may write vault path `rel`: anywhere when the vault has no allowed
    /// folders, else only inside one. `rel` should be the path the write really reaches (from
    /// [`Self::agent_rel_path`]); its spelling is matched to the indexed note's.
    pub fn check_agent_write(&self, rel: &Path) -> Result<(), AgentFsError> {
        let names = self.agent_write_folder_names();
        if names.is_empty() {
            return Ok(());
        }
        let folders = self.agent_write_folders();
        let rel = self.canonical_note_path(rel);
        // (Folders listed but none of them in the vault: nowhere, never "anywhere".)
        if !folders.is_empty() && write_allowed(&rel, &folders) {
            return Ok(());
        }
        Err(AgentFsError::NotAllowed {
            path: rel,
            folders: names,
        })
    }
}

/// The refusal's text, for agents: what happened, and that only the user can change it.
pub(crate) fn not_allowed_message(path: &Path, folders: &[String]) -> String {
    let list = folders
        .iter()
        .map(|f| f.trim_matches('/'))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Agents can only change notes in these folders of this vault: {list}. {} is outside \
         them. The user can change this in the Agent panel's settings.",
        normalize_slash_path(path)
    )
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
        // No folders: anywhere. A folder that is no plain path allows nothing.
        assert!(write_allowed(&p("Anything/x.md"), &[]));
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
}
