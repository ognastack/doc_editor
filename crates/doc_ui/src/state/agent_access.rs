//! The user's settings for what agents may do in the open vault: the access level (off, read
//! only, read and write) and where writes may go (anywhere, or only in some folders).
//!
//! "Agents" means everything that reaches the vault through the editor: the agent panel's agent
//! (its file requests) and terminal tools (the `doc` command and its MCP server). An agent that
//! runs its own commands or file tools isn't limited by these settings; its own permission
//! settings govern that. Plugins aren't limited by them either. The policy itself is the
//! kernel's (`doc_kernel::agent_access`).
//!
//! The settings live in the app config, keyed by vault root, never in the vault, so writing
//! notes can't change them (a program with full access to the computer could edit the config
//! file). They are read on every request, so they follow whichever vault is open. Each change
//! is saved on its own, merged into the config file as it is on disk, so two app processes
//! don't undo each other's changes.

use std::path::Path;

use doc_kernel::{folder_within, folders_after_removal, folders_after_rename, normalize_folder};
use doc_storage::config::{ApiAccess, WriteScope};
use doc_storage::normalize_slash_path;

use super::AppState;

/// The most existing folders suggested under the folder field.
const MAX_FOLDER_SUGGESTIONS: usize = 8;

/// What the user sees when an access change couldn't be written to the config file.
pub const NOT_SAVED: &str = "Couldn't save this setting; it applies until you quit";

/// A level's name, the same in the settings, the status bar, the palette and tooltips.
pub fn access_label(access: ApiAccess) -> &'static str {
    match access {
        ApiAccess::Off => "Off",
        ApiAccess::ReadOnly => "Read only",
        ApiAccess::ReadWrite => "Read and write",
    }
}

/// Status bar wording for a level: `Agents: Read only`.
pub fn access_status_label(access: ApiAccess) -> String {
    format!("Agents: {}", access_label(access))
}

/// One allowed folder as the settings show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderRow {
    pub name: String,
    /// It is no folder of the vault now (renamed or deleted outside the editor): shown as
    /// "(not found)".
    pub missing: bool,
}

impl AppState {
    /// What agents may do in the open vault.
    pub fn api_access(&self) -> ApiAccess {
        self.kernel.api_access()
    }

    /// Change the open vault's access level, and say so.
    pub fn set_api_access(&mut self, access: ApiAccess) {
        let Some(root) = self.kernel.vault_root().map(Path::to_path_buf) else {
            self.set_status("Open a vault first");
            return;
        };
        self.kernel.config.set_api_access_for(&root, access);
        if self.persist_agent_access(&root) {
            self.set_status(match access {
                ApiAccess::Off => "Agents: Off. Agents can't use this vault",
                ApiAccess::ReadOnly => "Agents: Read only. Agents can read notes in this vault",
                ApiAccess::ReadWrite => {
                    "Agents: Read and write. Agents can read and change notes in this vault"
                }
            });
        }
    }

    /// Whether agents may write anywhere in the open vault or only in its allowed folders.
    pub fn agent_write_scope(&self) -> WriteScope {
        self.kernel.agent_write_scope()
    }

    /// Choose where agents may write in the open vault. The folder list is kept either way.
    pub fn set_agent_write_scope(&mut self, scope: WriteScope) {
        let Some(root) = self.kernel.vault_root().map(Path::to_path_buf) else {
            return;
        };
        self.kernel.config.set_agent_write_scope_for(&root, scope);
        if self.persist_agent_access(&root) {
            self.set_status(match scope {
                WriteScope::Anywhere => "Agents can change notes anywhere in this vault",
                WriteScope::OnlyFolders => "Agents can change notes only in the listed folders",
            });
        }
    }

    /// Whether the status bar should say writes are limited to folders: they are, and the
    /// level lets agents write.
    pub fn agent_folders_limit_writes(&self) -> bool {
        self.api_access() == ApiAccess::ReadWrite && self.kernel.agent_writes_limited()
    }

    /// The open vault's allowed folders, as entered.
    pub fn agent_write_folders(&self) -> Vec<String> {
        self.kernel.agent_write_folder_names()
    }

    /// The allowed folders as the settings list them, each marked if it isn't in the vault.
    pub fn agent_folder_rows(&self) -> Vec<FolderRow> {
        self.agent_write_folders()
            .into_iter()
            .map(|name| FolderRow {
                missing: !self.kernel.agent_write_folder_exists(&name),
                name,
            })
            .collect()
    }

    /// Show the agent panel's access settings (the status bar indicator, a palette command).
    pub fn open_agent_settings(&mut self) {
        self.open_agent_panel();
        self.agent.settings_open = true;
        self.agent.folder_error = None;
        self.refresh_vault_folders();
    }

    pub fn close_agent_settings(&mut self) {
        self.agent.settings_open = false;
        self.agent.folder_error = None;
    }

    /// Re-list the vault's folders, for the folder field's suggestions.
    pub fn refresh_vault_folders(&mut self) {
        self.agent.vault_folders = self.vault_folder_paths();
    }

    /// Existing folders that match what is typed in the folder field and aren't allowed yet,
    /// directly or by being inside an allowed one.
    pub fn agent_folder_suggestions(&self) -> Vec<String> {
        let typed = self.agent.folder_input.text.trim().to_lowercase();
        let allowed = self.agent_write_folders();
        self.agent
            .vault_folders
            .iter()
            .filter(|f| !allowed.iter().any(|a| folder_within(f, a)))
            .filter(|f| typed.is_empty() || f.to_lowercase().contains(&typed))
            .take(MAX_FOLDER_SUGGESTIONS)
            .cloned()
            .collect()
    }

    /// Add the folder typed in the field. It must be a folder of this vault.
    pub fn agent_add_typed_folder(&mut self) {
        let typed = self.agent.folder_input.text.clone();
        if self.agent_add_write_folder(&typed) {
            self.agent.folder_input.replace_text("");
        }
    }

    /// Allow agents to write in `folder` (vault-relative). Returns whether it was added; if
    /// not, `agent.folder_error` says why. A folder inside one already allowed is refused; an
    /// allowed folder inside the new one is dropped, since the new one covers it.
    pub fn agent_add_write_folder(&mut self, folder: &str) -> bool {
        let Some(root) = self.kernel.vault_root().map(Path::to_path_buf) else {
            return false;
        };
        let clean = match normalize_folder(folder) {
            Ok(clean) => normalize_slash_path(&clean),
            Err(e) => {
                self.agent.folder_error = Some(e.to_string());
                return false;
            }
        };
        self.refresh_vault_folders();
        // The vault's own spelling of it (`research` typed for `Research`).
        let Some(existing) = self
            .agent
            .vault_folders
            .iter()
            .find(|f| **f == clean)
            .or_else(|| {
                self.agent
                    .vault_folders
                    .iter()
                    .find(|f| f.to_lowercase() == clean.to_lowercase())
            })
            .cloned()
        else {
            self.agent.folder_error = Some(format!("There is no folder “{clean}” in this vault"));
            return false;
        };
        let mut folders = self.agent_write_folders();
        if folders.contains(&existing) {
            self.agent.folder_error = Some(format!("“{existing}” is already allowed"));
            return false;
        }
        if let Some(parent) = folders.iter().find(|f| folder_within(&existing, f)) {
            self.agent.folder_error = Some(format!("Already allowed: it's inside {parent}"));
            return false;
        }
        folders.retain(|f| !folder_within(f, &existing));
        folders.push(existing);
        folders.sort_by_key(|f| f.to_lowercase());
        self.kernel
            .config
            .set_agent_write_folders_for(&root, folders);
        self.agent.folder_error = None;
        self.persist_agent_access(&root);
        true
    }

    /// Stop allowing writes in `folder`. Removing the last one leaves writes limited to the
    /// (now empty) list: nowhere. Allowing writes anywhere is its own choice.
    pub fn agent_remove_write_folder(&mut self, folder: &str) {
        let Some(root) = self.kernel.vault_root().map(Path::to_path_buf) else {
            return;
        };
        let mut folders = self.agent_write_folders();
        folders.retain(|f| f != folder);
        let now_empty = folders.is_empty();
        self.kernel
            .config
            .set_agent_write_folders_for(&root, folders);
        if self.persist_agent_access(&root) && now_empty && self.kernel.agent_writes_limited() {
            self.set_status("No folders allowed: agents can't change notes in this vault");
        }
    }

    /// The editor renamed or moved vault path `from` to `to`: allowed folders that are it or
    /// inside it follow.
    pub(crate) fn agent_folders_follow_rename(&mut self, from: &Path, to: &Path) {
        let Some(root) = self.kernel.vault_root().map(Path::to_path_buf) else {
            return;
        };
        let folders = self.agent_write_folders();
        let next = folders_after_rename(
            &folders,
            &normalize_slash_path(from),
            &normalize_slash_path(to),
        );
        if next != folders {
            self.kernel.config.set_agent_write_folders_for(&root, next);
            self.persist_agent_access(&root);
        }
    }

    /// The editor moved vault path `removed` to the Trash: allowed folders that are it or
    /// inside it are dropped (writes stay limited to the rest, or to none).
    pub(crate) fn agent_folders_follow_removal(&mut self, removed: &Path) {
        let Some(root) = self.kernel.vault_root().map(Path::to_path_buf) else {
            return;
        };
        let folders = self.agent_write_folders();
        let next = folders_after_removal(&folders, &normalize_slash_path(removed));
        if next != folders {
            self.kernel.config.set_agent_write_folders_for(&root, next);
            self.persist_agent_access(&root);
        }
    }

    /// Read the agent access settings again from the config file (another app process may
    /// have changed them), keeping this process's unsaved ones. On vault open.
    pub(crate) fn reload_agent_access(&mut self) {
        if !self.persist_enabled {
            return;
        }
        if let Some(path) = self.config_path.clone() {
            self.kernel
                .config
                .reload_agent_access_from(&path, &self.unsaved_access_roots);
        }
    }

    /// Save the access settings of vault `root`, merged into the config file. Returns whether
    /// it was saved; if not, the status bar says the change applies until the app quits.
    pub(crate) fn persist_agent_access(&mut self, root: &Path) -> bool {
        // Changes waiting for the user that the settings no longer allow are refused now.
        self.access_changed_for_proposals();
        let result = match (&self.config_path, self.persist_enabled) {
            (Some(path), true) => self.kernel.config.save_agent_access_to(path, root),
            _ => Ok(()),
        };
        match result {
            Ok(()) => {
                self.unsaved_access_roots.retain(|r| r != root);
                true
            }
            Err(e) => {
                eprintln!("doc-editor: could not save the agent access settings: {e}");
                if !self.unsaved_access_roots.iter().any(|r| r == root) {
                    self.unsaved_access_roots.push(root.to_path_buf());
                }
                self.set_status(NOT_SAVED);
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::config::AppConfig;
    use std::path::PathBuf;

    fn state_with_vault(dirs: &[&str]) -> (tempfile::TempDir, AppState) {
        let dir = tempfile::tempdir().unwrap();
        for d in dirs {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        std::fs::write(dir.path().join("A.md"), "a\n").unwrap();
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        (dir, s)
    }

    #[test]
    fn folders_are_added_from_the_vault_and_removed() {
        let (_d, mut s) = state_with_vault(&["Research/AI", "Drafts", ".git"]);
        s.open_agent_settings();
        assert!(s.agent.settings_open);
        assert_eq!(
            s.agent_folder_suggestions(),
            ["Drafts", "Research", "Research/AI"]
        );
        s.agent.folder_input.replace_text("research/ai/");
        s.agent_add_typed_folder();
        assert_eq!(
            s.agent_write_folders(),
            ["Research/AI"],
            "the vault's spelling"
        );
        assert_eq!(s.agent_write_scope(), WriteScope::OnlyFolders);
        assert!(s.agent.folder_input.text.is_empty());
        assert_eq!(s.agent_folder_suggestions(), ["Drafts", "Research"]);

        for (typed, why) in [
            ("Research/AI", "already allowed"),
            ("Nope", "no folder"),
            ("../x", "inside this vault"),
            (".git", "Hidden"),
            ("  ", "Enter a folder"),
        ] {
            assert!(!s.agent_add_write_folder(typed), "{typed}");
            let err = s.agent.folder_error.clone().unwrap();
            assert!(err.contains(why), "{typed}: {err}");
        }
        assert!(s.agent_add_write_folder("Drafts"));
        assert_eq!(s.agent_write_folders(), ["Drafts", "Research/AI"]);
        s.agent_remove_write_folder("Research/AI");
        s.agent_remove_write_folder("Drafts");
        assert!(s.agent_write_folders().is_empty());
        // Removing the last folder never widens: writes are limited to none of them.
        assert_eq!(s.agent_write_scope(), WriteScope::OnlyFolders);
        assert!(s.kernel.check_agent_write(Path::new("A.md")).is_err());
        assert!(
            s.status_message
                .as_ref()
                .is_some_and(|(m, _)| m.contains("can't change notes")),
            "{:?}",
            s.status_message
        );
        s.set_agent_write_scope(WriteScope::Anywhere);
        assert!(s.kernel.check_agent_write(Path::new("A.md")).is_ok());
    }

    #[test]
    fn nested_folders_are_refused_or_replace_their_children() {
        let (_d, mut s) = state_with_vault(&["Research/AI/Deep", "Research2"]);
        assert!(s.agent_add_write_folder("Research/AI"));
        assert!(s.agent_add_write_folder("Research2"));
        assert!(!s.agent_add_write_folder("Research/AI/Deep"));
        assert_eq!(
            s.agent.folder_error.as_deref(),
            Some("Already allowed: it's inside Research/AI")
        );
        s.refresh_vault_folders();
        assert!(
            !s.agent_folder_suggestions()
                .contains(&"Research/AI/Deep".to_owned()),
            "descendants of a listed folder aren't suggested"
        );
        // A parent covers its listed children; a sibling with a longer name isn't one.
        assert!(s.agent_add_write_folder("Research"));
        assert_eq!(s.agent_write_folders(), ["Research", "Research2"]);
        assert_eq!(s.agent_folder_suggestions(), Vec::<String>::new());
    }

    #[test]
    fn folders_follow_renames_and_trash_in_the_editor_and_missing_ones_are_marked() {
        let (dir, mut s) = state_with_vault(&["Research/AI", "Drafts"]);
        assert!(s.agent_add_write_folder("Research/AI"));
        assert!(s.agent_add_write_folder("Drafts"));
        s.commit_tree_rename("Research", "Work");
        assert_eq!(s.agent_write_folders(), ["Drafts", "Work/AI"]);
        s.dialogs.delete = Some(PathBuf::from("Drafts"));
        s.confirm_trash_entry();
        assert_eq!(s.agent_write_folders(), ["Work/AI"]);
        assert_eq!(s.agent_write_scope(), WriteScope::OnlyFolders);

        // Renamed behind the editor's back: still listed, marked.
        std::fs::rename(dir.path().join("Work/AI"), dir.path().join("Work/ML")).unwrap();
        assert_eq!(
            s.agent_folder_rows(),
            [FolderRow {
                name: "Work/AI".into(),
                missing: true
            }]
        );
    }

    #[test]
    fn the_level_and_folders_follow_the_open_vault() {
        let (_a, mut s) = state_with_vault(&["Drafts"]);
        assert_eq!(s.api_access(), ApiAccess::ReadOnly, "the default");
        s.set_api_access(ApiAccess::ReadWrite);
        assert!(s.agent_add_write_folder("Drafts"));
        let first = s.kernel.vault_root().unwrap().to_path_buf();

        let b = tempfile::tempdir().unwrap();
        std::fs::create_dir(b.path().join("Drafts")).unwrap();
        s.open_vault_path(b.path().to_path_buf());
        assert_eq!(s.api_access(), ApiAccess::ReadOnly);
        assert!(s.agent_write_folders().is_empty());
        assert_eq!(s.agent_write_scope(), WriteScope::Anywhere);
        s.set_api_access(ApiAccess::Off);

        s.open_vault_path(first);
        assert_eq!(s.api_access(), ApiAccess::ReadWrite);
        assert_eq!(s.agent_write_folders(), ["Drafts"]);
    }

    #[test]
    fn access_changes_are_merged_into_the_config_file_and_failures_said() {
        let (_d, mut s) = state_with_vault(&["Drafts"]);
        let cfg_dir = tempfile::tempdir().unwrap();
        let path = cfg_dir.path().join("config.json");
        s.persist_enabled = true;
        s.config_path = Some(path.clone());
        // Another process allowed writing in another vault meanwhile.
        let mut other = AppConfig::default();
        other.set_api_access_for(Path::new("/elsewhere"), ApiAccess::ReadWrite);
        other.save_to(&path).unwrap();

        s.set_api_access(ApiAccess::ReadWrite);
        let disk = AppConfig::load_from(&path).unwrap();
        let root = s.kernel.vault_root().unwrap().to_path_buf();
        assert_eq!(disk.api_access_for(&root), ApiAccess::ReadWrite);
        assert_eq!(
            disk.api_access_for(Path::new("/elsewhere")),
            ApiAccess::ReadWrite,
            "the other process's change is kept"
        );
        // An ordinary save keeps it too.
        s.persist_config();
        let disk = AppConfig::load_from(&path).unwrap();
        assert_eq!(
            disk.api_access_for(Path::new("/elsewhere")),
            ApiAccess::ReadWrite
        );

        // A config file that can't be written: the change applies, and the user is told.
        let blocker = cfg_dir.path().join("file");
        std::fs::write(&blocker, "").unwrap();
        s.config_path = Some(blocker.join("config.json"));
        s.set_api_access(ApiAccess::Off);
        assert_eq!(s.api_access(), ApiAccess::Off);
        assert_eq!(s.status_message.as_ref().unwrap().0, NOT_SAVED);
        assert_eq!(s.unsaved_access_roots, [root]);
        s.reload_agent_access();
        assert_eq!(s.api_access(), ApiAccess::Off, "kept until quit");
        s.persist_enabled = false;
    }
}
