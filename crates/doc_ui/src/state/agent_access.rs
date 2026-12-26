//! The user's settings for what agents may do in the open vault: the editor API's access level
//! (terminal tools, the `doc` command, its MCP server) and the folders agents may write in (those
//! and the agent panel's agent). Both live in the app config, keyed by vault root, never in the
//! vault, and are read on every call, so they follow whichever vault is open.

use std::path::Path;

use doc_kernel::normalize_folder;
use doc_storage::config::ApiAccess;
use doc_storage::normalize_slash_path;

use super::AppState;

/// The most existing folders suggested under the folder field.
const MAX_FOLDER_SUGGESTIONS: usize = 8;

/// Status bar wording for a level.
pub fn access_status_label(access: ApiAccess) -> &'static str {
    match access {
        ApiAccess::Off => "Agents: off",
        ApiAccess::ReadOnly => "Agents: read only",
        ApiAccess::ReadWrite => "Agents: read & write",
    }
}

impl AppState {
    /// What the editor API may do in the open vault.
    pub fn api_access(&self) -> ApiAccess {
        self.kernel.api_access()
    }

    /// Change the open vault's API access level, and say so.
    pub fn set_api_access(&mut self, access: ApiAccess) {
        let Some(root) = self.kernel.vault_root().map(Path::to_path_buf) else {
            self.set_status("Open a vault first");
            return;
        };
        self.kernel.config.set_api_access_for(&root, access);
        self.persist_config();
        self.set_status(match access {
            ApiAccess::Off => "Agents and terminal tools can't use this vault",
            ApiAccess::ReadOnly => "Agents and terminal tools can read notes in this vault",
            ApiAccess::ReadWrite => {
                "Agents and terminal tools can read and change notes in this vault"
            }
        });
    }

    /// The open vault's allowed folders, as entered.
    pub fn agent_write_folders(&self) -> Vec<String> {
        self.kernel.agent_write_folder_names()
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

    /// Existing folders that match what is typed in the folder field and aren't allowed yet.
    pub fn agent_folder_suggestions(&self) -> Vec<String> {
        let typed = self.agent.folder_input.text.trim().to_lowercase();
        let allowed = self.agent_write_folders();
        self.agent
            .vault_folders
            .iter()
            .filter(|f| !allowed.contains(f))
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
    /// not, `agent.folder_error` says why.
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
        folders.push(existing);
        folders.sort_by_key(|f| f.to_lowercase());
        self.kernel
            .config
            .set_agent_write_folders_for(&root, folders);
        self.agent.folder_error = None;
        self.persist_config();
        true
    }

    /// Stop allowing writes in `folder`. With the last one gone, agents may write anywhere
    /// their access level lets them.
    pub fn agent_remove_write_folder(&mut self, folder: &str) {
        let Some(root) = self.kernel.vault_root().map(Path::to_path_buf) else {
            return;
        };
        let mut folders = self.agent_write_folders();
        folders.retain(|f| f != folder);
        self.kernel
            .config
            .set_agent_write_folders_for(&root, folders);
        self.persist_config();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::config::AppConfig;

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
        let root = s.kernel.vault_root().unwrap().to_path_buf();
        assert!(s.kernel.config.agent_write_folders_for(&root).is_empty());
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
        s.set_api_access(ApiAccess::Off);

        s.open_vault_path(first);
        assert_eq!(s.api_access(), ApiAccess::ReadWrite);
        assert_eq!(s.agent_write_folders(), ["Drafts"]);
    }
}
