//! The "New Vault…" dialog: start a new project as a new vault folder.
//!
//! The folder is made by `doc_storage::create_vault`, which never writes into a folder that
//! exists; this module picks the location, checks the name as it is typed, keeps new vaults
//! out of other vaults, and opens the result.

use std::path::{Path, PathBuf};

use doc_storage::{
    StorageError, VaultTemplate, canonical_or_nearest, create_vault, default_vault_parent,
    marked_vault_root,
};
use rune::{TextEdit, Tx};

use super::AppState;

pub struct NewVaultDialog {
    pub name: TextEdit,
    /// The folder the vault is created in.
    pub parent: PathBuf,
    /// Why `parent` can't hold a new vault, worked out when it is set (it reads the disk,
    /// so it isn't redone on every frame).
    pub location_problem: Option<String>,
    pub template: VaultTemplate,
    /// Why the last Create failed (shown until the name or location changes).
    pub error: Option<String>,
}

impl AppState {
    /// Open the dialog, or keep the one already open (with what was typed in it).
    pub fn open_new_vault_dialog(&mut self) {
        self.close_transient_overlays();
        if let Some(dialog) = &mut self.dialogs.new_vault {
            dialog.name.focused = true;
            return;
        }
        let mut name = TextEdit::new("");
        name.focused = true;
        let parent = self.default_new_vault_parent();
        let location_problem = self.new_vault_location_problem(&parent);
        self.dialogs.new_vault = Some(NewVaultDialog {
            name,
            parent,
            location_problem,
            template: VaultTemplate::Starter,
            error: None,
        });
    }

    /// Where the last new vault went, else `Documents/Doc Editor` (or `Doc Editor`) in the
    /// home folder: the first of these that can hold a new vault, so a user who once opened
    /// their Documents folder as a vault isn't offered a location inside it.
    fn default_new_vault_parent(&self) -> PathBuf {
        let home = doc_storage::user_home_dir();
        let mut candidates: Vec<PathBuf> = self
            .kernel
            .config
            .new_vault_parent
            .iter()
            .filter(|p| p.is_dir())
            .cloned()
            .collect();
        match &home {
            Some(home) => {
                candidates.push(default_vault_parent(home));
                candidates.push(home.join("Doc Editor"));
            }
            None => candidates.push(std::env::current_dir().unwrap_or_default()),
        }
        candidates
            .iter()
            .find(|p| self.new_vault_location_problem(p).is_none())
            .or(candidates.first())
            .cloned()
            .unwrap_or_default()
    }

    /// Why `parent` can't hold a new vault: it is a file, or it is inside a vault (the open
    /// one, a recent one, or any folder marked as a vault on disk).
    fn new_vault_location_problem(&self, parent: &Path) -> Option<String> {
        if parent.exists() && !parent.is_dir() {
            return Some("The location is a file, not a folder".into());
        }
        let inside = canonical_or_nearest(parent);
        let known = self
            .kernel
            .vault_root()
            .map(Path::to_path_buf)
            .into_iter()
            .chain(self.kernel.config.recent_vaults.iter().cloned())
            .filter_map(|root| std::fs::canonicalize(root).ok())
            .find(|root| inside.starts_with(root));
        let home = doc_storage::user_home_dir();
        let vault = known.or_else(|| marked_vault_root(parent, home.as_deref()))?;
        let name = vault
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| vault.display().to_string());
        Some(format!(
            "That location is inside the vault “{name}”. Choose a location outside it."
        ))
    }

    /// The folder Create would make, or why it can't. Checked on every frame while the
    /// dialog is open, so it does no more than one look at the disk.
    pub fn new_vault_target(&self) -> Result<PathBuf, String> {
        let Some(dialog) = &self.dialogs.new_vault else {
            return Err(String::new());
        };
        let name =
            doc_storage::validate_vault_name(&dialog.name.text).map_err(|e| e.to_string())?;
        if let Some(problem) = &dialog.location_problem {
            return Err(problem.clone());
        }
        let target = dialog.parent.join(name);
        if target.exists() {
            return Err(format!(
                "A folder named “{name}” already exists here. Use Open Folder as Vault… to open it."
            ));
        }
        Ok(target)
    }

    pub fn set_new_vault_template(&mut self, template: VaultTemplate) {
        if let Some(dialog) = &mut self.dialogs.new_vault {
            dialog.template = template;
        }
    }

    /// Pick the location with the system folder picker.
    pub fn choose_new_vault_location(&mut self, tx: &mut Tx) {
        let Some(dialog) = &self.dialogs.new_vault else {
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
        if self.dialogs.new_vault.is_none() {
            return;
        }
        let problem = self.new_vault_location_problem(&parent);
        if let Some(dialog) = &mut self.dialogs.new_vault {
            dialog.parent = parent;
            dialog.location_problem = problem;
            dialog.error = None;
        }
    }

    /// Create the vault and open it. On failure the dialog stays open with the reason.
    pub fn submit_new_vault_dialog(&mut self) {
        let target = match self.new_vault_target() {
            Ok(target) => target,
            Err(reason) => {
                if let Some(dialog) = &mut self.dialogs.new_vault {
                    dialog.error = Some(reason);
                }
                return;
            }
        };
        let Some(dialog) = &self.dialogs.new_vault else {
            return;
        };
        let (parent, template) = (dialog.parent.clone(), dialog.template);
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match create_vault(&parent, &name, template) {
            Ok(root) => {
                self.dialogs.new_vault = None;
                self.kernel.config.new_vault_parent = Some(parent);
                // Listed right away, so it isn't lost if opening it waits on a question
                // (a running agent) that the user then cancels.
                // (Not as the last vault, which is the one the app reopens at start.)
                if let Ok(canonical) = std::fs::canonicalize(&root) {
                    let last = self.kernel.config.last_vault.clone();
                    self.kernel.config.record_recent_vault(canonical);
                    self.kernel.config.last_vault = last;
                    self.refresh_recent_vaults();
                }
                self.persist_config();
                // Opening goes through the usual path (it asks first if an agent is running).
                self.request_open_vault(root);
                if self.kernel.is_open_vault(&target) {
                    self.set_status(format!("Created vault {name}"));
                } else {
                    self.set_status(format!(
                        "Created vault {name}; it is in Recent Vaults when you want to open it"
                    ));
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
                if let Some(dialog) = &mut self.dialogs.new_vault {
                    dialog.error = Some(reason);
                }
            }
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
        s.dialogs.new_vault.as_mut().unwrap().name = TextEdit::new(name);
    }

    #[test]
    fn creating_a_vault_makes_the_folder_and_opens_it() {
        let dir = TempDir::new().unwrap();
        let mut s = state();
        dialog_at(&mut s, dir.path(), "Thesis");
        s.submit_new_vault_dialog();
        let root = dir.path().join("Thesis");
        assert!(s.dialogs.new_vault.is_none());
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
        assert_eq!(s.dialogs.new_vault.as_ref().unwrap().parent, dir.path());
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
        assert!(s.kernel.index.all_notes().is_empty());
        assert!(s.active_buffer().is_none());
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
            let dialog = s.dialogs.new_vault.as_ref().expect("dialog stays open");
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

    fn press(s: AppState, key: rune::Key, mods: rune::Mods) -> AppState {
        let mut rt = rune::Runtime::new(s, |_, _| rune::el(), (200.0, 100.0), rune::Env::default());
        rt.update(|s, tx| {
            crate::shortcuts::on_key_capture(s, &rune::KeyEvent { key, mods }, tx);
        });
        rt.state
    }

    #[test]
    fn app_shortcuts_do_not_open_ui_under_the_dialog() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("Note.md"), "# Note").unwrap();
        let mut s = state();
        s.open_vault_path(dir.path().to_path_buf());
        s.open_new_vault_dialog();
        for key in ["n", "o", "p"] {
            s = press(s, rune::Key::Text(key.into()), rune::Mods::CMD);
        }
        s = press(
            s,
            rune::Key::Text("o".into()),
            rune::Mods::CMD.union(rune::Mods::SHIFT),
        );
        assert!(s.tree.new_item.is_none());
        assert!(s.palette.mode.is_none());
        assert!(s.dialogs.new_vault.is_some());
        s = press(s, rune::Key::Escape, rune::Mods::NONE);
        assert!(s.dialogs.new_vault.is_none());
    }

    #[test]
    fn opening_it_again_keeps_what_was_typed() {
        let dir = TempDir::new().unwrap();
        let mut s = state();
        dialog_at(&mut s, dir.path(), "Half typed");
        s.set_new_vault_template(VaultTemplate::Empty);
        s.open_new_vault_dialog();
        let dialog = s.dialogs.new_vault.as_ref().unwrap();
        assert_eq!(dialog.name.text, "Half typed");
        assert_eq!(dialog.parent, dir.path());
        assert_eq!(dialog.template, VaultTemplate::Empty);
    }

    #[test]
    fn a_vault_is_not_created_inside_any_vault_on_disk() {
        let dir = TempDir::new().unwrap();
        let mut s = state();
        // Made with New Vault, then pushed out of Recent Vaults by ten others.
        dialog_at(&mut s, dir.path(), "Oldest");
        s.submit_new_vault_dialog();
        s.kernel.config.recent_vaults.clear();
        s.close_vault();
        // An Obsidian vault the app has never seen.
        let obsidian = dir.path().join("Garden");
        std::fs::create_dir_all(obsidian.join(".obsidian")).unwrap();
        for parent in [dir.path().join("Oldest"), obsidian.join("Topics")] {
            dialog_at(&mut s, &parent, "Inner");
            assert!(s.new_vault_target().is_err(), "{}", parent.display());
        }
    }

    #[test]
    fn a_new_vault_is_in_recent_vaults() {
        let dir = TempDir::new().unwrap();
        let mut s = state();
        dialog_at(&mut s, dir.path(), "Later");
        s.submit_new_vault_dialog();
        let root = std::fs::canonicalize(dir.path().join("Later")).unwrap();
        assert!(s.recent_vaults.contains(&root));
    }
}
