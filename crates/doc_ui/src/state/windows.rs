//! Drives native windows from the pure [`WindowRegistry`](crate::windows::WindowRegistry):
//! opening and focusing through a `Tx`, closing, focus tracking, following renames and
//! removals, titles, placement, and saving/restoring with the vault session.

use std::path::Path;
use std::time::{Duration, Instant};

use doc_kernel::core_commands;
use rune::{Tx, WindowPlacement};

use super::AppState;
use crate::windows::{
    MAIN_WINDOW, SavedWindow, WindowContent, WindowEntry, WindowEvent, WindowRequest, WindowScope,
};

/// How long after the last move or resize a window's new place is saved.
const PLACEMENT_SAVE_DELAY: Duration = Duration::from_millis(600);

/// Where a command runs when it is issued in an extra window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandTarget {
    /// Runs where it was issued: it changes app or vault state, not one window's UI.
    Anywhere,
    /// Needs the main window's UI (the editor, the sidebar, a dialog that edits notes): it
    /// runs in the main window once that window has focus.
    MainWindow,
}

/// Which window a command belongs to when no extra window handles it itself.
pub(crate) fn command_target(command_id: &str) -> CommandTarget {
    use core_commands::*;
    match command_id {
        OPEN_VAULT
        | SWITCH_VAULT
        | CLOSE_VAULT
        | SAVE_ACTIVE_NOTE
        | OVERWRITE_ACTIVE_TO_DISK
        | RELOAD_ACTIVE_FROM_DISK
        | CYCLE_VIEW_MODE
        | VIEW_EDITOR
        | VIEW_SPLIT
        | VIEW_PREVIEW
        | TOGGLE_SIDEBAR
        | TOGGLE_BACKLINKS
        | STOP_AGENT
        | TOGGLE_THEME
        | OPEN_COMMAND_PALETTE
        | OPEN_PLUGIN_MANAGER
        | RELOAD_PLUGINS
        | TRUST_VAULT_PLUGINS
        | REVOKE_VAULT_TRUST => CommandTarget::Anywhere,
        // The quick switcher, find, new note/folder, formatting, the agent and search panes,
        // closing a tab, and plugin commands (which act on the active note).
        _ => CommandTarget::MainWindow,
    }
}

/// The window a `Tx` belongs to (the main window when the runtime does not say).
pub fn tx_window(tx: &Tx) -> &str {
    tx.window_key().unwrap_or(MAIN_WINDOW)
}

/// Close a native window the registry has already forgotten.
fn close_native(entry: &WindowEntry) {
    if let Some(handle) = &entry.handle {
        handle.close();
    }
}

impl AppState {
    /// Open a window showing `content`, or focus the one that already shows it. Returns its key.
    pub fn open_window(&mut self, content: WindowContent) -> String {
        let key = self.windows.open(content, None);
        self.save_current_session();
        key
    }

    /// Close an extra window from app code (a command, a menu).
    pub fn close_window(&mut self, key: &str) {
        if let Some(entry) = self.windows.remove(key) {
            close_native(&entry);
            self.save_current_session();
        }
    }

    /// Close every window that belongs to the open vault (the vault is being left). The
    /// session must have been saved before, so they reopen with the vault.
    pub(crate) fn close_vault_windows(&mut self) {
        for entry in self.windows.remove_scope(WindowScope::Vault) {
            close_native(&entry);
        }
    }

    /// Tell every window about a rename or removal; windows that can no longer show their
    /// content close.
    pub fn notify_windows(&mut self, event: WindowEvent) {
        for entry in self.windows.apply_event(&event) {
            close_native(&entry);
        }
    }

    /// Carry out window changes that need a `Tx` (opening, focusing). Called from `poll` in
    /// every window, so a window asked for anywhere opens within the turn.
    pub fn flush_window_requests(&mut self, tx: &mut Tx) {
        for request in self.windows.take_requests() {
            match request {
                WindowRequest::Open(key) => {
                    let title = self.window_title(&key);
                    let Some(entry) = self.windows.get_mut(&key) else {
                        continue;
                    };
                    let spec = crate::views::window::window_spec(entry, &title);
                    entry.handle = Some(tx.open_shared_window(spec));
                    entry.shown_title = Some(title);
                }
                WindowRequest::Focus(key) => tx.focus_window(key),
            }
        }
    }

    /// The title `key`'s window should have now.
    pub fn window_title(&self, key: &str) -> String {
        let vault = self.has_vault().then(|| self.kernel.vault_name());
        match self.windows.get(key) {
            Some(entry) => entry.content.title(vault.as_deref()),
            None => "Doc Editor".into(),
        }
    }

    /// Send the window its title if it changed (a rename, a vault rename). Call with the
    /// window's own `Tx`: Rune sets the title of the window a handler runs in.
    pub fn sync_window_title(&mut self, tx: &mut Tx) {
        let key = tx_window(tx).to_owned();
        let title = self.window_title(&key);
        if let Some(entry) = self.windows.get_mut(&key)
            && entry.shown_title.as_deref() != Some(title.as_str())
        {
            tx.set_title(title.clone());
            entry.shown_title = Some(title);
        }
    }

    /// A window gained or lost keyboard focus. Menus and the palette belong to the window
    /// they were opened in, so they close when focus moves to another window; a command
    /// waiting for the main window runs once it has focus.
    pub fn window_focus_changed(&mut self, focused: bool, tx: &mut Tx) {
        let key = tx_window(tx).to_owned();
        if self.windows.set_focus(&key, focused) {
            self.close_transient_overlays();
        }
        if focused
            && key == MAIN_WINDOW
            && let Some(command) = self.pending_main_command.take()
        {
            self.execute_command(&command, tx);
        }
    }

    fn close_transient_overlays(&mut self) {
        self.close_palette();
        self.vault_menu_open = false;
        self.tree_menu = None;
        self.tree_bg_menu = None;
    }

    /// Whether overlays (palette, dialogs) are drawn in `window`: they follow keyboard focus.
    pub fn shows_overlays_in(&self, window: &str) -> bool {
        self.windows.focused() == window
    }

    /// The user closed an extra window (its close button, Cmd/Ctrl+W, the menu). It is no
    /// longer part of the vault's session.
    pub fn window_close_requested(&mut self, tx: &mut Tx) {
        let key = tx_window(tx).to_owned();
        if self.windows.remove(&key).is_some() {
            self.save_current_session();
        }
    }

    /// An extra window closed for any reason, quitting included. Forget it without saving,
    /// so quitting keeps the windows in the session and they reopen next time.
    pub fn window_closed(&mut self, tx: &mut Tx) {
        let key = tx_window(tx).to_owned();
        self.windows.remove(&key);
    }

    /// An extra window could not be opened.
    pub fn window_open_failed(&mut self, reason: &str, tx: &mut Tx) {
        let key = tx_window(tx).to_owned();
        if self.windows.remove(&key).is_some() {
            self.set_status(format!("Could not open window: {reason}"));
            self.save_current_session();
        }
    }

    /// An extra window moved or resized: remember where, and save soon after it settles.
    pub fn window_placement_changed(&mut self, placement: WindowPlacement, tx: &mut Tx) {
        let key = tx_window(tx).to_owned();
        if let Some(entry) = self.windows.get_mut(&key) {
            entry.placement = Some(placement.into());
            self.window_save_due = Some(Instant::now() + PLACEMENT_SAVE_DELAY);
            tx.wake_after(PLACEMENT_SAVE_DELAY + Duration::from_millis(50));
        }
    }

    /// Save the session once window moves have settled. Returns whether anything was saved.
    pub(crate) fn poll_window_save(&mut self) -> bool {
        match self.window_save_due {
            Some(due) if Instant::now() >= due => {
                self.window_save_due = None;
                self.save_current_session();
                true
            }
            _ => false,
        }
    }

    /// The vault's windows for its saved session.
    pub(crate) fn saved_windows_json(&self) -> Vec<serde_json::Value> {
        self.windows
            .saved_vault_windows()
            .iter()
            .filter_map(|w| serde_json::to_value(w).ok())
            .collect()
    }

    /// Reopen the windows saved with the vault that was just opened. Entries this version
    /// cannot read, and windows whose note no longer exists, are skipped.
    pub(crate) fn restore_vault_windows(&mut self, saved: &[serde_json::Value]) {
        for value in saved {
            let Ok(window) = serde_json::from_value::<SavedWindow>(value.clone()) else {
                continue;
            };
            if window.content.scope() != WindowScope::Vault {
                continue;
            }
            if let Some(note) = window.content.note()
                && !self.note_exists(note)
            {
                continue;
            }
            self.windows.open(window.content, window.placement);
        }
    }

    fn note_exists(&self, rel: &Path) -> bool {
        self.kernel.index.contains_note(rel)
    }

    /// Run a command issued in the extra window `key`. Returns whether the window handled
    /// it; otherwise it runs as an app command (see [`command_target`]).
    pub(crate) fn window_command(&mut self, key: &str, command_id: &str, _tx: &mut Tx) -> bool {
        let Some(entry) = self.windows.get(key) else {
            return false;
        };
        // Cmd/Ctrl+W closes the window, whatever it shows.
        if command_id == core_commands::CLOSE_ACTIVE_TAB {
            self.close_window(key);
            return true;
        }
        match &entry.content {
            WindowContent::Probe { .. } => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use doc_storage::config::AppConfig;

    use super::*;
    use crate::windows::SavedPlacement;

    fn state() -> AppState {
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s
    }

    fn probe(note: Option<&str>) -> WindowContent {
        WindowContent::Probe {
            label: "Probe".into(),
            note: note.map(PathBuf::from),
        }
    }

    #[test]
    fn app_commands_run_anywhere_and_editor_commands_go_to_main() {
        assert_eq!(
            command_target(core_commands::TOGGLE_THEME),
            CommandTarget::Anywhere
        );
        assert_eq!(
            command_target(core_commands::SWITCH_VAULT),
            CommandTarget::Anywhere
        );
        assert_eq!(
            command_target(core_commands::OPEN_QUICK_SWITCHER),
            CommandTarget::MainWindow
        );
        assert_eq!(
            command_target(core_commands::FORMAT_BOLD),
            CommandTarget::MainWindow
        );
        assert_eq!(
            command_target("some-plugin.command"),
            CommandTarget::MainWindow
        );
    }

    #[test]
    fn saved_windows_round_trip_and_skip_unknown_entries() {
        let mut s = state();
        let key = s.open_window(probe(None));
        s.windows.get_mut(&key).unwrap().placement = Some(SavedPlacement {
            position: (1, 2),
            content_position: (1, 30),
            content_size: (640, 480),
            scale: 1.0,
            maximized: false,
            full_screen: false,
        });
        let mut saved = s.saved_windows_json();
        assert_eq!(saved.len(), 1);
        // A window kind from a newer version, and garbage, are skipped.
        saved.push(serde_json::json!({"content": {"kind": "from_the_future"}}));
        saved.push(serde_json::json!(42));

        let mut t = state();
        t.restore_vault_windows(&saved);
        assert_eq!(t.windows.entries().len(), 1);
        let restored = &t.windows.entries()[0];
        assert_eq!(restored.content, probe(None));
        assert_eq!(restored.placement.unwrap().content_size, (640, 480));
    }

    #[test]
    fn windows_for_missing_notes_are_not_restored() {
        let mut s = state();
        s.open_window(probe(Some("Gone.md")));
        let saved = s.saved_windows_json();
        let mut t = state();
        t.restore_vault_windows(&saved);
        assert!(t.windows.is_empty());
    }

    #[test]
    fn overlays_follow_focus() {
        let mut s = state();
        assert!(s.shows_overlays_in(MAIN_WINDOW));
        let key = s.open_window(probe(None));
        s.windows.set_focus(&key, true);
        assert!(s.shows_overlays_in(&key));
        assert!(!s.shows_overlays_in(MAIN_WINDOW));
    }
}

#[cfg(test)]
mod vault_tests {
    use std::path::{Path, PathBuf};

    use doc_storage::config::{AppConfig, VaultSession};
    use tempfile::TempDir;

    use super::*;

    fn vault(notes: &[&str]) -> TempDir {
        let dir = TempDir::new().unwrap();
        for note in notes {
            std::fs::write(dir.path().join(note), format!("# {note}")).unwrap();
        }
        dir
    }

    fn probe(note: &str) -> WindowContent {
        WindowContent::Probe {
            label: "Probe".into(),
            note: Some(PathBuf::from(note)),
        }
    }

    /// A state whose config already holds a session for `root` with these windows.
    fn state_with_saved_windows(root: &Path, windows: &[WindowContent]) -> AppState {
        let mut config = AppConfig::default();
        let canonical = std::fs::canonicalize(root).unwrap();
        config.save_session(
            &canonical,
            VaultSession {
                windows: windows
                    .iter()
                    .map(|c| {
                        serde_json::to_value(SavedWindow {
                            content: c.clone(),
                            placement: None,
                        })
                        .unwrap()
                    })
                    .collect(),
                ..VaultSession::default()
            },
        );
        let mut s = AppState::with_config(config, Box::new(doc_kernel::NoopPluginRuntime));
        s.persist_enabled = false;
        s
    }

    #[test]
    fn vault_windows_reopen_with_the_vault_and_close_when_it_is_left() {
        let a = vault(&["Welcome.md", "Plan.md"]);
        let b = vault(&["Other.md"]);
        let mut s = state_with_saved_windows(a.path(), &[probe("Plan.md"), probe("Gone.md")]);

        s.open_vault_path(a.path().to_path_buf());
        // Gone.md is not in the vault, so only Plan.md's window comes back.
        let keys: Vec<String> = s.windows.entries().iter().map(|e| e.key.clone()).collect();
        assert_eq!(keys.len(), 1);
        assert_eq!(s.windows.get(&keys[0]).unwrap().content, probe("Plan.md"));
        assert!(
            s.windows
                .take_requests()
                .contains(&WindowRequest::Open(keys[0].clone()))
        );

        s.open_vault_path(b.path().to_path_buf());
        assert!(s.windows.is_empty(), "leaving a vault closes its windows");

        s.close_vault();
        assert!(s.windows.is_empty());
    }

    #[test]
    fn closing_the_vault_closes_its_windows() {
        let a = vault(&["Welcome.md"]);
        let mut s = state_with_saved_windows(a.path(), &[probe("Welcome.md")]);
        s.open_vault_path(a.path().to_path_buf());
        assert_eq!(s.windows.entries().len(), 1);
        s.close_vault();
        assert!(s.windows.is_empty());
    }

    #[test]
    fn renaming_a_note_retitles_its_window() {
        let a = vault(&["Welcome.md", "Plan.md"]);
        let mut s = state_with_saved_windows(a.path(), &[]);
        s.open_vault_path(a.path().to_path_buf());
        let key = s.open_window(probe("Plan.md"));
        assert!(s.window_title(&key).starts_with("Probe: Plan"));

        s.commit_tree_rename("Plan.md", "Roadmap.md");
        assert_eq!(s.windows.get(&key).unwrap().content, probe("Roadmap.md"));
        assert!(s.window_title(&key).starts_with("Probe: Roadmap"));
    }
}
