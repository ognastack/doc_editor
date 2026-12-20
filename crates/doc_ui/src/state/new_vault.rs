//! The "New Vault…" dialog: start a new project as a new vault folder.
//!
//! The folder is made by `doc_storage::create_vault`, which never writes into a folder that
//! exists; this module picks the location, checks the name as it is typed, keeps new vaults
//! out of other vaults, and opens the result.

use std::path::{Path, PathBuf};

use doc_storage::{StorageError, VaultTemplate, create_vault, default_vault_parent};
use rune::{TextEdit, Tx};

use super::AppState;

pub struct NewVaultDialog {
    pub name: TextEdit,
    /// The folder the vault is created in.
    pub parent: PathBuf,
    pub template: VaultTemplate,
    /// Why the last Create failed (shown until the name or location changes).
    pub error: Option<String>,
}

impl AppState {
    pub fn open_new_vault_dialog(&mut self) {
        self.close_transient_overlays();
        let mut name = TextEdit::new("");
        name.focused = true;
        self.new_vault_dialog = Some(NewVaultDialog {
            name,
            parent: self.default_new_vault_parent(),
            template: VaultTemplate::Starter,
            error: None,
        });
    }

    /// Where the last new vault went, else `Documents/Doc Editor` in the home folder.
    fn default_new_vault_parent(&self) -> PathBuf {
        if let Some(last) = &self.kernel.config.new_vault_parent
            && last.is_dir()
        {
            return last.clone();
        }
        match doc_storage::user_home_dir() {
            Some(home) => default_vault_parent(&home),
            None => std::env::current_dir().unwrap_or_default(),
        }
    }

    /// The folder Create would make, or why it can't. Checked on every frame while the
    /// dialog is open, so it only looks at the disk, never writes.
    pub fn new_vault_target(&self) -> Result<PathBuf, String> {
        let Some(dialog) = &self.new_vault_dialog else {
            return Err(String::new());
        };
        let name =
            doc_storage::validate_vault_name(&dialog.name.text).map_err(|e| e.to_string())?;
        if dialog.parent.exists() && !dialog.parent.is_dir() {
            return Err("The location is a file, not a folder".into());
        }
        let target = dialog.parent.join(name);
        if target.exists() {
            return Err(format!(
                "A folder named “{name}” already exists here. Use Open Folder as Vault… to open it."
            ));
        }
        if let Some(vault) = self.vault_containing(&dialog.parent) {
            return Err(format!(
                "That location is inside the vault “{vault}”. Choose a location outside it."
            ));
        }
        Ok(target)
    }

    /// The name of a known vault (the open one or a recent one) that `path` is inside.
    fn vault_containing(&self, path: &Path) -> Option<String> {
        let path = canonical_or_nearest(path);
        self.kernel
            .vault_root()
            .map(Path::to_path_buf)
            .into_iter()
            .chain(self.kernel.config.recent_vaults.iter().cloned())
            .filter_map(|root| std::fs::canonicalize(root).ok())
            .find(|root| path.starts_with(root))
            .map(|root| {
                root.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| root.display().to_string())
            })
    }

    pub fn set_new_vault_template(&mut self, template: VaultTemplate) {
        if let Some(dialog) = &mut self.new_vault_dialog {
            dialog.template = template;
        }
    }

    /// Pick the location with the system folder picker.
    pub fn choose_new_vault_location(&mut self, tx: &mut Tx) {
        let Some(dialog) = &self.new_vault_dialog else {
            return;
        };
        let start = Some(&dialog.parent)
            .filter(|p| p.is_dir())
            .cloned()
            .or_else(doc_storage::user_home_dir);
        let options = rune::FileDialogOptions {
            title: "Choose Where to Create the Vault".into(),
            directory: start,
            ..Default::default()
        };
        tx.open_folder(options, |s: &mut AppState, result, _| match result {
            Ok(Some(path)) => s.set_new_vault_parent(path),
            Ok(None) => {}
            Err(e) => s.set_status(format!("Folder dialog error: {e}")),
        });
    }

    pub fn set_new_vault_parent(&mut self, parent: PathBuf) {
        if let Some(dialog) = &mut self.new_vault_dialog {
            dialog.parent = parent;
            dialog.error = None;
        }
    }

    /// Create the vault and open it. On failure the dialog stays open with the reason.
    pub fn submit_new_vault_dialog(&mut self) {
        let target = match self.new_vault_target() {
            Ok(target) => target,
            Err(reason) => {
                if let Some(dialog) = &mut self.new_vault_dialog {
                    dialog.error = Some(reason);
                }
                return;
            }
        };
        let Some(dialog) = &self.new_vault_dialog else {
            return;
        };
        let (parent, template) = (dialog.parent.clone(), dialog.template);
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match create_vault(&parent, &name, template) {
            Ok(root) => {
                self.new_vault_dialog = None;
                self.kernel.config.new_vault_parent = Some(parent);
                self.persist_config();
                // Opening goes through the usual path (it asks first if an agent is running).
                self.request_open_vault(root);
                if self.kernel.is_open_vault(&target) {
                    self.set_status(format!("Created vault {name}"));
                }
            }
            Err(e) => {
                let reason = match e {
                    StorageError::AlreadyExists(_) => {
                        format!("A folder named “{name}” already exists here")
                    }
                    StorageError::PermissionDenied(_) => {
                        "You don't have permission to create a folder here".into()
                    }
                    other => format!("Could not create the vault: {other}"),
                };
                if let Some(dialog) = &mut self.new_vault_dialog {
                    dialog.error = Some(reason);
                }
            }
        }
    }
}

/// `path` with symlinks resolved, or, if it doesn't exist yet, its nearest existing
/// ancestor resolved with the rest appended.
fn canonical_or_nearest(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut current = path;
    loop {
        if let Ok(canonical) = std::fs::canonicalize(current) {
            return rest
                .iter()
                .rev()
                .fold(canonical, |acc, part| acc.join(part));
        }
        match (current.parent(), current.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_owned());
                current = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

#[cfg(test)]
mod tests {
    use doc_storage::STARTER_NOTE;
    use doc_storage::config::AppConfig;
    use tempfile::TempDir;

    use super::*;

    fn state() -> AppState {
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s
    }

    fn dialog_at(s: &mut AppState, parent: &Path, name: &str) {
        s.open_new_vault_dialog();
        s.set_new_vault_parent(parent.to_path_buf());
        s.new_vault_dialog.as_mut().unwrap().name = TextEdit::new(name);
    }

    #[test]
    fn creating_a_vault_makes_the_folder_and_opens_it() {
        let dir = TempDir::new().unwrap();
        let mut s = state();
        dialog_at(&mut s, dir.path(), "Thesis");
        s.submit_new_vault_dialog();
        let root = dir.path().join("Thesis");
        assert!(s.new_vault_dialog.is_none());
        assert!(s.kernel.is_open_vault(&root));
        assert!(root.join(STARTER_NOTE).is_file());
        assert_eq!(
            s.active_buffer().map(|b| b.id.clone()).as_deref(),
            Some("Welcome.md")
        );
        assert_eq!(
            s.kernel.config.new_vault_parent.as_deref(),
            Some(dir.path())
        );
        assert_eq!(s.kernel.config.recent_vaults.len(), 1);
    }

    #[test]
    fn the_next_vault_defaults_to_the_last_location() {
        let dir = TempDir::new().unwrap();
        let mut s = state();
        dialog_at(&mut s, dir.path(), "One");
        s.submit_new_vault_dialog();
        s.open_new_vault_dialog();
        assert_eq!(s.new_vault_dialog.as_ref().unwrap().parent, dir.path());
    }

    #[test]
    fn an_empty_vault_has_no_notes() {
        let dir = TempDir::new().unwrap();
        let mut s = state();
        dialog_at(&mut s, dir.path(), "Blank");
        s.set_new_vault_template(VaultTemplate::Empty);
        s.submit_new_vault_dialog();
        let root = dir.path().join("Blank");
        assert!(s.kernel.is_open_vault(&root));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn bad_names_and_existing_folders_keep_the_dialog_open() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir(dir.path().join("Taken")).unwrap();
        let mut s = state();
        for name in ["", "a/b", ".hidden", "Taken"] {
            dialog_at(&mut s, dir.path(), name);
            assert!(s.new_vault_target().is_err(), "{name:?} should be refused");
            s.submit_new_vault_dialog();
            let dialog = s.new_vault_dialog.as_ref().expect("dialog stays open");
            assert!(dialog.error.is_some());
        }
        assert!(s.kernel.vault_root().is_none());
        assert!(!dir.path().join("Taken").join(STARTER_NOTE).exists());
    }

    #[test]
    fn a_vault_is_not_created_inside_another_vault() {
        let dir = TempDir::new().unwrap();
        let mut s = state();
        dialog_at(&mut s, dir.path(), "Outer");
        s.submit_new_vault_dialog();
        let outer = dir.path().join("Outer");
        assert!(s.kernel.is_open_vault(&outer));

        // Inside the open vault, and inside a folder of it that doesn't exist yet.
        for parent in [outer.clone(), outer.join("Projects/New")] {
            dialog_at(&mut s, &parent, "Inner");
            let err = s.new_vault_target().unwrap_err();
            assert!(err.contains("inside the vault “Outer”"), "{err}");
        }
        // Next to it is fine.
        dialog_at(&mut s, dir.path(), "Sibling");
        assert_eq!(s.new_vault_target(), Ok(dir.path().join("Sibling")));
    }

    #[test]
    fn a_recent_vault_counts_as_a_vault_too() {
        let dir = TempDir::new().unwrap();
        let old = dir.path().join("Old");
        std::fs::create_dir(&old).unwrap();
        let mut s = state();
        s.kernel.config.recent_vaults = vec![old.clone()];
        dialog_at(&mut s, &old, "Inner");
        assert!(s.new_vault_target().is_err());
    }

    #[test]
    fn a_file_is_not_a_location() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "x").unwrap();
        let mut s = state();
        dialog_at(&mut s, &file, "Vault");
        assert!(s.new_vault_target().is_err());
    }
}
