//! Drives native windows from the pure [`WindowRegistry`](crate::windows::WindowRegistry):
//! opening and focusing through a `Tx`, closing, focus tracking, following renames and
//! removals, titles, placement, and saving/restoring with the vault session.

use std::path::Path;
use std::time::{Duration, Instant};

use doc_kernel::core_commands;
use rune::{Tx, WindowPlacement};

use super::AppState;
use super::{diagrams, drawing, note_windows};
use crate::windows::{
    MAIN_WINDOW, SavedWindow, WindowContent, WindowEntry, WindowEvent, WindowRequest, WindowScope,
};

/// How long after the last move or resize a window's new place is saved.
const PLACEMENT_SAVE_DELAY: Duration = Duration::from_millis(600);

/// How long a command handed from an extra window to the main window waits for the main
/// window to take focus. Activation can be refused (Wayland only asks for attention); the
/// command must not then run whenever the user next clicks the main window.
const PENDING_MAIN_COMMAND_TIMEOUT: Duration = Duration::from_secs(2);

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
/// Work an extra window hands to the main window because it needs that window's own `Tx`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingMain {
    /// A command that needs the main window's UI (see [`command_target`]).
    Command(String),
    /// Scroll the active editor to a 1-based line (a note a plugin opened from its window).
    ScrollToLine(usize),
}

pub(crate) fn command_target(command_id: &str) -> CommandTarget {
    use core_commands::*;
    match command_id {
        OPEN_VAULT
        | NEW_VAULT
        | SWITCH_VAULT
        | CLOSE_VAULT
        // Saves the active tab if it can be saved without asking (never over a conflict).
        | SAVE_ACTIVE_NOTE
        | CYCLE_VIEW_MODE
        | VIEW_EDITOR
        | VIEW_SPLIT
        | VIEW_PREVIEW
        | TOGGLE_SIDEBAR
        | TOGGLE_BACKLINKS
        | STOP_AGENT
        // The access level is an app setting; the status bar shows it in the main window.
        | AGENT_ACCESS_OFF
        | AGENT_ACCESS_READ_ONLY
        | AGENT_ACCESS_READ_WRITE
        | TOGGLE_THEME
        // Appearance is the app's: its window, the theme picker and the choices.
        | OPEN_APPEARANCE
        | SELECT_THEME
        | MODE_LIGHT
        | MODE_DARK
        | MODE_SYSTEM
        | RELOAD_THEMES
        | OPEN_THEMES_FOLDER
        | DUPLICATE_THEME
        | RESET_APPEARANCE
        | OPEN_COMMAND_PALETTE
        | OPEN_PLUGIN_MANAGER
        | RELOAD_PLUGINS
        | TRUST_VAULT_PLUGINS
        | REVOKE_VAULT_TRUST
        // Opens the main window's active note; run from a viewer it still means that note
        // (the viewer's own note is already in a window).
        | OPEN_NOTE_WINDOW
        // Opens (or focuses) its own window; it never touches the active note.
        | QUICK_CAPTURE
        // Opens (or focuses) the graph window.
        | OPEN_VAULT_GRAPH => CommandTarget::Anywhere,
        // Reload from Disk and Keep Mine drop or overwrite a version of the main window's
        // active note: from a window that isn't that note's editor (which handles them on its
        // own note), they run where the note they act on can be seen.
        // The quick switcher, find, new note/folder, formatting, the agent and search panes,
        // closing a tab, and any ID not listed. Plugin commands land here too, but
        // `execute_command` runs them in the window that asked: their effects already reach
        // the right window.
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
        let key = self.windows.registry.open(content, None);
        self.stamp_window_files(&key);
        self.save_current_session();
        key
    }

    /// Close an extra window from app code (a command, a menu).
    pub fn close_window(&mut self, key: &str) {
        if let Some(entry) = self.forget_window(key) {
            close_native(&entry);
            self.save_current_session();
        }
    }

    /// Close an extra window without saving the session; returns what it showed.
    pub(super) fn close_window_quietly(&mut self, key: &str) -> Option<WindowEntry> {
        let entry = self.forget_window(key)?;
        close_native(&entry);
        Some(entry)
    }

    /// Remove a window from the registry. Menus and the palette open in it close: focus
    /// falls back to the main window, and their inputs belonged to the closing window.
    fn forget_window(&mut self, key: &str) -> Option<WindowEntry> {
        // A diagram window's last edits go into its note while it is still known.
        if matches!(
            self.windows.registry.get(key).map(|e| &e.content),
            Some(WindowContent::Diagram { .. })
        ) {
            self.flush_diagram(key);
        }
        let was_focused = self.windows.registry.is_focused(key);
        let entry = self.windows.registry.remove(key)?;
        if entry.content == WindowContent::VaultGraph {
            // A press or hover over the closed window's canvas will never finish.
            self.vault_graph.forget_pointer();
        }
        if was_focused {
            self.close_transient_overlays();
        }
        Some(entry)
    }

    /// Close windows the registry already removed, closing overlays if one had focus.
    fn close_removed(&mut self, focused_before: &str, removed: Vec<WindowEntry>) {
        if removed.iter().any(|e| e.key == focused_before) {
            self.close_transient_overlays();
        }
        for entry in &removed {
            close_native(entry);
        }
    }

    /// Close every window that belongs to the open vault (the vault is being left). The
    /// session must have been saved before, so they reopen with the vault.
    pub(crate) fn close_vault_windows(&mut self) {
        let focused = self.windows.registry.focused().to_owned();
        let removed = self.windows.registry.remove_scope(WindowScope::Vault);
        self.windows.held_plugin.clear();
        self.windows.failed.clear();
        self.close_removed(&focused, removed);
    }

    /// Tell every window about a rename or removal; windows that can no longer show their
    /// content close.
    pub fn notify_windows(&mut self, event: WindowEvent) {
        self.main_file_follows(&event);
        let focused = self.windows.registry.focused().to_owned();
        let removed = self.windows.registry.apply_event(&event);
        self.close_removed(&focused, removed);
    }

    /// Carry out window changes that need a `Tx` (opening, focusing). Called from `poll` in
    /// every window, so a window asked for anywhere opens within the turn.
    pub fn flush_window_requests(&mut self, tx: &mut Tx) {
        for request in self.windows.registry.take_requests() {
            match request {
                WindowRequest::Open(key) => {
                    let title = self.window_title(&key);
                    let Some(entry) = self.windows.registry.get_mut(&key) else {
                        continue;
                    };
                    let spec = crate::views::window::window_spec(entry, &title);
                    entry.open_inactive = false;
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
        match self.windows.registry.get(key) {
            Some(entry) => {
                let slot_title = match &entry.content {
                    WindowContent::PluginSlot { plugin_id, slot_id } => self
                        .kernel
                        .slots
                        .find(plugin_id, slot_id)
                        .map(|slot| slot.title.as_str()),
                    _ => None,
                };
                entry.content.title(vault.as_deref(), slot_title)
            }
            None => "Doc Editor".into(),
        }
    }

    /// Send the window its title if it changed (a rename, a vault rename). Call with the
    /// window's own `Tx`: Rune sets the title of the window a handler runs in.
    pub fn sync_window_title(&mut self, tx: &mut Tx) {
        let key = tx_window(tx).to_owned();
        let title = self.window_title(&key);
        if let Some(entry) = self.windows.registry.get_mut(&key)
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
        if self.windows.registry.set_focus(&key, focused) {
            self.close_transient_overlays();
        }
        if self
            .windows
            .registry
            .get(&key)
            .is_some_and(|e| e.content == WindowContent::AgentActivity)
        {
            self.activity_focus_changed(focused);
        }
        // A late event from a window that is already gone says nothing about where the
        // user is: it must not drop work handed to the main window.
        if !focused || (key != MAIN_WINDOW && self.windows.registry.get(&key).is_none()) {
            return;
        }
        // Handed-over work runs only if the main window is what took focus, soon after.
        if let Some((work, asked_at)) = self.windows.pending_main_command.take()
            && key == MAIN_WINDOW
            && asked_at.elapsed() <= PENDING_MAIN_COMMAND_TIMEOUT
        {
            match work {
                PendingMain::Command(command) => self.execute_command(&command, tx),
                PendingMain::ScrollToLine(line) => self.scroll_active_to_line(line, tx),
            }
        }
    }

    /// Hand work from an extra window to the main window: it runs once the main window has
    /// focus (see [`Self::window_focus_changed`]).
    pub(crate) fn run_in_main_window(&mut self, work: PendingMain, tx: &mut Tx) {
        self.windows.pending_main_command = Some((work, Instant::now()));
        tx.focus_window(MAIN_WINDOW);
    }

    pub(crate) fn close_transient_overlays(&mut self) {
        self.close_palette();
        self.vault_menu_open = false;
        self.tree.menu = None;
        self.tree.background_menu = None;
    }

    /// Whether overlays (palette, dialogs) are drawn in `window`: they follow keyboard focus.
    pub fn shows_overlays_in(&self, window: &str) -> bool {
        self.windows.registry.focused() == window
    }

    /// The user closed an extra window (its close button, Cmd/Ctrl+W, the menu). It is no
    /// longer part of the vault's session.
    pub fn window_close_requested(&mut self, tx: &mut Tx) {
        let key = tx_window(tx).to_owned();
        if self.forget_window(&key).is_some() {
            self.save_current_session();
        }
    }

    /// An extra window closed for any reason, quitting included. Forget it without saving,
    /// so quitting keeps the windows in the session and they reopen next time.
    pub fn window_closed(&mut self, tx: &mut Tx) {
        let key = tx_window(tx).to_owned();
        // A move still waiting to be saved is saved now, while this window is still
        // registered: when quitting, no poll comes after the windows close.
        if self.windows.registry.get(&key).is_some() && self.windows.save_due.take().is_some() {
            self.save_current_session();
        }
        // The Customize editor's edits are written as its window goes, typed ones too.
        if self
            .windows
            .registry
            .get(&key)
            .is_some_and(|e| e.content == WindowContent::Customize)
        {
            self.customize_window_closing();
        }
        self.forget_window(&key);
    }

    /// An extra window could not be opened. It stays in the vault's session (see
    /// `windows.failed`), so a passing failure (at launch, say) does not drop it for good.
    pub fn window_open_failed(&mut self, reason: &str, tx: &mut Tx) {
        let key = tx_window(tx).to_owned();
        let Some(entry) = self.forget_window(&key) else {
            return;
        };
        if entry.content.scope() == WindowScope::Vault
            && !self
                .windows
                .failed
                .iter()
                .any(|w| w.content.shows_same_as(&entry.content))
        {
            self.windows.failed.push(SavedWindow {
                content: entry.content,
                placement: entry.placement,
            });
        }
        self.set_status(format!("Could not open window: {reason}"));
    }

    /// An extra window moved or resized: remember where, and save soon after it settles.
    pub fn window_placement_changed(&mut self, placement: WindowPlacement, tx: &mut Tx) {
        let key = tx_window(tx).to_owned();
        if let Some(entry) = self.windows.registry.get_mut(&key) {
            entry.placement = Some(placement.into());
            self.windows.save_due = Some(Instant::now() + PLACEMENT_SAVE_DELAY);
            tx.wake_after(PLACEMENT_SAVE_DELAY + Duration::from_millis(50));
        }
    }

    /// Save the session once window moves have settled. Returns whether anything was saved.
    /// Runs from every window's poll: the `wake_after` scheduled on a move wakes the window
    /// that moved, not the main one.
    pub fn poll_window_save(&mut self) -> bool {
        match self.windows.save_due {
            Some(due) if Instant::now() >= due => {
                self.windows.save_due = None;
                self.save_current_session();
                true
            }
            _ => false,
        }
    }

    /// The vault's windows for its saved session.
    pub(crate) fn saved_windows_json(&self) -> Vec<serde_json::Value> {
        let open = self.windows.registry.saved_vault_windows();
        // A failed window opened again since is already in `open`.
        let failed = self
            .windows
            .failed
            .iter()
            .filter(|f| !open.iter().any(|w| w.content.shows_same_as(&f.content)));
        open.iter()
            .chain(&self.windows.held_plugin)
            .chain(failed)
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
            // Plugins are loaded before windows are restored, so their state is known.
            if matches!(window.content, WindowContent::PluginSlot { .. }) {
                self.restore_plugin_window(window);
                continue;
            }
            self.windows
                .registry
                .restore_inactive(window.content, window.placement);
        }
        self.sync_viewer_docs();
    }

    fn note_exists(&self, rel: &Path) -> bool {
        // A file window's file isn't a note: it is in the vault's other files.
        self.kernel.index.contains_note(rel)
            || self.kernel.attachment_files.iter().any(|p| p == rel)
    }

    /// Run a command issued in the extra window `key`. Returns whether the window handled
    /// it; otherwise it runs as an app command (see [`command_target`]).
    pub(crate) fn window_command(&mut self, key: &str, command_id: &str, tx: &mut Tx) -> bool {
        let Some(entry) = self.windows.registry.get(key) else {
            return false;
        };
        // Cmd/Ctrl+W closes the window, whatever it shows.
        if command_id == core_commands::CLOSE_ACTIVE_TAB {
            self.close_window(key);
            return true;
        }
        // In a note window, these act on its note, with the window's own `tx` (the picker
        // opens over it, the link goes to the clipboard).
        if self.windows.editors.contains_key(key) {
            match command_id {
                core_commands::INSERT_EMBED => {
                    self.in_window_editor(key, |s| s.open_embed_picker(tx));
                    return true;
                }
                core_commands::COPY_BLOCK_LINK => {
                    self.in_window_editor(key, |s| s.copy_block_link(tx));
                    return true;
                }
                _ => {}
            }
        }
        let _ = entry;
        self.window_kind_command(key, command_id)
    }
}

/// The extra windows: which are open, and each kind's state for them.
pub struct WindowsState {
    pub registry: crate::windows::WindowRegistry,
    /// When to save the session after a window moved (moves arrive in bursts while dragging).
    pub save_due: Option<Instant>,
    /// Work from an extra window that needs the main window's UI (a command, a scroll); it
    /// runs there once the main window has focus (see `state::windows`).
    pub pending_main_command: Option<(PendingMain, Instant)>,
    /// Saved windows of plugins that are not active right now (vault not trusted yet, the
    /// plugin failed to load or faulted). They stay in the session and reopen once the plugin
    /// is active again (see `state::plugin_windows`).
    pub held_plugin: Vec<crate::windows::SavedWindow>,
    /// Vault windows that could not be opened this run. They stay in the session, so a
    /// passing failure (at launch, say) does not drop them for good.
    pub failed: Vec<crate::windows::SavedWindow>,
    /// Each editor window's own view of its note, by window key.
    pub editors: note_windows::WindowEditors,
    /// Each diagram window's draft, by window key.
    pub diagram_drafts: diagrams::DiagramDrafts,
    /// Drawing windows' canvases, by window key.
    pub drawing_pads: drawing::DrawingPads,
    /// For each window that shows a vault file, the vault's file list (`vault_files_rev`) it
    /// was last checked against (see `window_kinds::close_windows_whose_files_left`).
    pub files_seen: std::collections::HashMap<String, u64>,
    /// The editor window an editing helper is running for (see `in_window_editor`); `None`
    /// means the main window's active tab.
    pub editing: Option<String>,
}

impl Default for WindowsState {
    fn default() -> Self {
        Self {
            registry: crate::windows::WindowRegistry::default(),
            save_due: None,
            pending_main_command: None,
            held_plugin: Vec::new(),
            failed: Vec::new(),
            editors: Default::default(),
            diagram_drafts: Default::default(),
            drawing_pads: Default::default(),
            files_seen: Default::default(),
            editing: None,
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
        // Unknown IDs default to the main window (a registered plugin command is exempted
        // by `execute_command`, not here).
        assert_eq!(
            command_target("some-plugin.command"),
            CommandTarget::MainWindow
        );
    }

    #[test]
    fn saved_windows_round_trip_and_skip_unknown_entries() {
        let mut s = state();
        let key = s.open_window(probe(None));
        s.windows.registry.get_mut(&key).unwrap().placement = Some(SavedPlacement {
            position: (1, 2),
            content_position: (1, 30),
            content_size: (640, 480),
            scale: 1.0,
            maximized: false,
            full_screen: false,
            restore: None,
            display: None,
            work_area: None,
        });
        let mut saved = s.saved_windows_json();
        assert_eq!(saved.len(), 1);
        // A window kind from a newer version, and garbage, are skipped.
        saved.push(serde_json::json!({"content": {"kind": "from_the_future"}}));
        saved.push(serde_json::json!(42));

        let mut t = state();
        t.restore_vault_windows(&saved);
        assert_eq!(t.windows.registry.entries().len(), 1);
        let restored = &t.windows.registry.entries()[0];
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
        assert!(t.windows.registry.is_empty());
    }

    #[test]
    fn overlays_follow_focus() {
        let mut s = state();
        assert!(s.shows_overlays_in(MAIN_WINDOW));
        let key = s.open_window(probe(None));
        s.windows.registry.set_focus(&key, true);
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
        let keys: Vec<String> = s
            .windows
            .registry
            .entries()
            .iter()
            .map(|e| e.key.clone())
            .collect();
        assert_eq!(keys.len(), 1);
        assert_eq!(
            s.windows.registry.get(&keys[0]).unwrap().content,
            probe("Plan.md")
        );
        assert!(
            s.windows
                .registry
                .take_requests()
                .contains(&WindowRequest::Open(keys[0].clone()))
        );

        s.open_vault_path(b.path().to_path_buf());
        assert!(
            s.windows.registry.is_empty(),
            "leaving a vault closes its windows"
        );

        s.close_vault();
        assert!(s.windows.registry.is_empty());
    }

    #[test]
    fn closing_the_vault_closes_its_windows() {
        let a = vault(&["Welcome.md"]);
        let mut s = state_with_saved_windows(a.path(), &[probe("Welcome.md")]);
        s.open_vault_path(a.path().to_path_buf());
        assert_eq!(s.windows.registry.entries().len(), 1);
        s.close_vault();
        assert!(s.windows.registry.is_empty());
    }

    #[test]
    fn renaming_a_note_retitles_its_window() {
        let a = vault(&["Welcome.md", "Plan.md"]);
        let mut s = state_with_saved_windows(a.path(), &[]);
        s.open_vault_path(a.path().to_path_buf());
        let key = s.open_window(probe("Plan.md"));
        assert!(s.window_title(&key).starts_with("Probe: Plan"));

        s.commit_tree_rename("Plan.md", "Roadmap.md");
        assert_eq!(
            s.windows.registry.get(&key).unwrap().content,
            probe("Roadmap.md")
        );
        assert!(s.window_title(&key).starts_with("Probe: Roadmap"));
    }
}

/// Regression tests driving the window hooks through a Rune runtime, so `Tx::window_key`
/// names the window as it does in the app.
#[cfg(test)]
mod hook_tests {
    use doc_storage::config::{AppConfig, VaultSession};
    use rune::{Env, Key, KeyEvent, Mods, Runtime, el};

    use super::*;
    use crate::state::PaletteMode;

    fn state() -> AppState {
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s
    }

    fn probe() -> WindowContent {
        WindowContent::Probe {
            label: "P".into(),
            note: None,
        }
    }

    /// Run `f` as a handler in window `key`.
    fn in_window(s: &mut AppState, key: &str, f: impl FnOnce(&mut AppState, &mut Tx)) {
        let taken = std::mem::replace(s, state());
        let mut rt = Runtime::new(taken, |_, _| el(), (200.0, 100.0), Env::default());
        rt.set_window_key(Some(key));
        rt.update(f);
        *s = rt.state;
    }

    #[test]
    fn switching_apps_keeps_overlays_in_the_extra_window() {
        let mut s = state();
        let key = s.open_window(probe());
        in_window(&mut s, &key, |s, tx| s.window_focus_changed(true, tx));
        s.palette.mode = Some(PaletteMode::CommandPalette);
        s.plugin_manager_open = true;
        // The app is deactivated: the window blurs and no window gains focus.
        in_window(&mut s, &key, |s, tx| s.window_focus_changed(false, tx));
        assert!(s.palette.mode.is_some());
        assert!(s.shows_overlays_in(&key));
        assert!(!s.shows_overlays_in(MAIN_WINDOW));
    }

    #[test]
    fn closing_the_focused_window_closes_its_palette() {
        let mut s = state();
        let key = s.open_window(probe());
        in_window(&mut s, &key, |s, tx| s.window_focus_changed(true, tx));
        s.palette.mode = Some(PaletteMode::CommandPalette);
        s.plugin_manager_open = true;
        in_window(&mut s, &key, |s, tx| {
            s.execute_command(core_commands::CLOSE_ACTIVE_TAB, tx)
        });
        assert!(s.windows.registry.is_empty());
        assert!(
            s.palette.mode.is_none(),
            "the palette belonged to the closed window"
        );
        // A modal is not tied to a window: it moves to the main window.
        assert!(s.plugin_manager_open);
        assert!(s.shows_overlays_in(MAIN_WINDOW));
    }

    #[test]
    fn late_focus_from_a_closed_window_is_ignored() {
        let mut s = state();
        let key = s.open_window(probe());
        s.close_window(&key);
        in_window(&mut s, &key, |s, tx| s.window_focus_changed(true, tx));
        assert!(s.shows_overlays_in(MAIN_WINDOW));
    }

    #[test]
    fn late_focus_from_a_closed_window_keeps_handed_over_work() {
        let mut s = state();
        let gone = s.open_window(probe());
        let key = s.open_window(probe());
        s.close_window(&gone);
        in_window(&mut s, &key, |s, tx| {
            s.execute_command(core_commands::TOGGLE_AGENT_PANEL, tx)
        });
        in_window(&mut s, &gone, |s, tx| s.window_focus_changed(true, tx));
        assert!(s.windows.pending_main_command.is_some());
    }

    #[test]
    fn formatting_from_a_window_without_an_editor_stays_there() {
        let mut s = state();
        let key = s.open_window(probe());
        in_window(&mut s, &key, |s, tx| {
            s.execute_command(core_commands::FORMAT_HEADING_1, tx)
        });
        assert!(
            s.windows.pending_main_command.is_none(),
            "not sent to the main window's note"
        );
    }

    #[test]
    fn handed_over_commands_run_only_when_main_takes_focus_soon() {
        let mut s = state();
        let key = s.open_window(probe());
        in_window(&mut s, &key, |s, tx| {
            s.execute_command(core_commands::TOGGLE_AGENT_PANEL, tx)
        });
        assert!(s.windows.pending_main_command.is_some());
        // Focus went elsewhere first: the command is dropped, not kept for later.
        in_window(&mut s, &key, |s, tx| s.window_focus_changed(true, tx));
        assert!(s.windows.pending_main_command.is_none());
        in_window(&mut s, MAIN_WINDOW, |s, tx| {
            s.window_focus_changed(true, tx)
        });
        assert!(!s.layout.backlinks_open);

        // A stale command does not run.
        in_window(&mut s, &key, |s, tx| {
            s.execute_command(core_commands::TOGGLE_AGENT_PANEL, tx)
        });
        if let Some((_, at)) = &mut s.windows.pending_main_command {
            *at -= PENDING_MAIN_COMMAND_TIMEOUT * 2;
        }
        in_window(&mut s, MAIN_WINDOW, |s, tx| {
            s.window_focus_changed(true, tx)
        });
        assert!(!s.layout.backlinks_open);

        // A fresh one runs in the main window.
        in_window(&mut s, &key, |s, tx| s.window_focus_changed(true, tx));
        in_window(&mut s, &key, |s, tx| {
            s.execute_command(core_commands::TOGGLE_AGENT_PANEL, tx)
        });
        in_window(&mut s, MAIN_WINDOW, |s, tx| {
            s.window_focus_changed(true, tx)
        });
        assert!(
            s.layout.backlinks_open,
            "the agent panel opened in the main window"
        );
    }

    #[test]
    fn escape_in_an_extra_window_leaves_the_main_find_bar() {
        let mut s = state();
        let key = s.open_window(probe());
        s.find.open = true;
        s.vault_menu_open = true;
        let ev = KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        };
        in_window(&mut s, &key, |s, tx| {
            crate::shortcuts::on_key_capture(s, &ev, tx);
        });
        assert!(s.find.open);
        assert!(s.vault_menu_open);
        in_window(&mut s, MAIN_WINDOW, |s, tx| {
            crate::shortcuts::on_key_capture(s, &ev, tx);
        });
        assert!(!s.vault_menu_open);
    }

    #[test]
    fn a_failed_open_keeps_the_window_in_the_session() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("A.md"), "# A").unwrap();
        let mut s = state();
        s.open_vault_path(dir.path().to_path_buf());
        let key = s.open_window(probe());
        let root = s.kernel.vault_root().unwrap().to_path_buf();
        assert_eq!(s.kernel.config.session_for(&root).windows.len(), 1);
        in_window(&mut s, &key, |s, tx| s.window_open_failed("no display", tx));
        assert!(s.windows.registry.is_empty());
        assert_eq!(s.kernel.config.session_for(&root).windows.len(), 1);
        // A later save (switching tabs, say) keeps it too.
        s.save_current_session();
        assert_eq!(s.kernel.config.session_for(&root).windows.len(), 1);
        // Opening it again does not save it twice.
        s.open_window(probe());
        s.save_current_session();
        assert_eq!(s.kernel.config.session_for(&root).windows.len(), 1);
    }

    #[test]
    fn a_session_saved_with_duplicate_windows_restores_one_without_focus() {
        let mut s = state();
        let saved = serde_json::to_value(SavedWindow {
            content: probe(),
            placement: None,
        })
        .unwrap();
        s.restore_vault_windows(&[saved.clone(), saved]);
        assert_eq!(s.windows.registry.entries().len(), 1);
        let requests = s.windows.registry.take_requests();
        assert!(
            !requests
                .iter()
                .any(|r| matches!(r, crate::windows::WindowRequest::Focus(_)))
        );
    }

    #[test]
    fn quitting_right_after_a_move_saves_the_new_placement() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("A.md"), "# A").unwrap();
        let mut s = state();
        s.open_vault_path(dir.path().to_path_buf());
        let key = s.open_window(probe());
        let root = s.kernel.vault_root().unwrap().to_path_buf();
        let mut placement = s.windows.registry.get(&key).unwrap().placement;
        placement.get_or_insert(crate::windows::SavedPlacement {
            position: (10, 20),
            content_position: (10, 48),
            content_size: (640, 480),
            scale: 1.0,
            maximized: false,
            full_screen: false,
            restore: None,
            display: None,
            work_area: None,
        });
        s.windows.registry.get_mut(&key).unwrap().placement = placement;
        // The move has not settled yet when the app quits and the window closes.
        s.windows.save_due = Some(Instant::now() + Duration::from_secs(60));
        in_window(&mut s, &key, |s, tx| s.window_closed(tx));
        let saved = s.kernel.config.session_for(&root).windows;
        assert_eq!(saved.len(), 1);
        let window: SavedWindow = serde_json::from_value(saved[0].clone()).unwrap();
        assert_eq!(window.placement.map(|p| p.position), Some((10, 20)));
    }

    #[test]
    fn windows_survive_a_vault_round_trip_through_the_session() {
        let a = tempfile::TempDir::new().unwrap();
        let b = tempfile::TempDir::new().unwrap();
        std::fs::write(a.path().join("Plan.md"), "# Plan").unwrap();
        std::fs::write(b.path().join("Other.md"), "# Other").unwrap();
        let mut s = state();
        s.open_vault_path(a.path().to_path_buf());
        let content = WindowContent::Probe {
            label: "P".into(),
            note: Some("Plan.md".into()),
        };
        let key = s.open_window(content.clone());
        // A move settles and is saved by the moved window's own poll.
        s.windows.registry.get_mut(&key).unwrap().placement =
            Some(crate::windows::SavedPlacement {
                position: (40, 50),
                content_position: (40, 78),
                content_size: (700, 500),
                scale: 1.0,
                maximized: false,
                full_screen: false,
                restore: None,
                display: None,
                work_area: None,
            });
        s.windows.save_due = Some(Instant::now());
        assert!(s.poll_window_save());

        s.open_vault_path(b.path().to_path_buf());
        assert!(s.windows.registry.is_empty());
        let session: VaultSession = s
            .kernel
            .config
            .session_for(&std::fs::canonicalize(a.path()).unwrap());
        assert_eq!(session.windows.len(), 1);

        s.open_vault_path(a.path().to_path_buf());
        assert_eq!(s.windows.registry.entries().len(), 1);
        let restored = &s.windows.registry.entries()[0];
        assert_eq!(restored.content, content);
        assert_eq!(restored.placement.unwrap().position, (40, 50));
        assert!(
            restored.open_inactive,
            "restored windows stay behind the main window"
        );
    }
}
