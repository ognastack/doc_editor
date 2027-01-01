pub mod activity;
mod agent;
pub mod agent_access;
pub mod agent_config_trust;
#[cfg(test)]
mod agent_config_trust_tests;
#[cfg(test)]
mod agent_instructions_tests;
mod callouts;
mod capture;
pub mod clip;
mod commands;
pub mod customize;
pub mod dashboard;
pub mod diagrams;
pub mod dialogs;
pub mod drawing;
pub mod embed_picker;
mod embeds;
pub mod files;
mod find;
pub mod formatting;
pub mod graph;
pub mod images;
pub mod layout;
pub mod look;
pub mod proposals;
pub mod review;
mod theme_plugins;
pub use agent::{AgentPanel, AgentStatus, CUSTOM_PRESET, split_command_line};
pub(crate) use agent::{CARD_DIFF_ROWS, PermissionGate, is_reject_kind};
pub mod api;
#[cfg(test)]
mod editor_tools_tests;
mod new_vault;
pub mod note_windows;
pub mod paste;
mod plugin_bridge;
mod plugin_windows;
pub mod preview;
mod quit;
mod scroll;
pub mod slash;
mod tables;
pub mod tags;
mod templates;
pub mod terminal;
mod typing;
mod vault_ops;
#[cfg(test)]
mod web_trust_tests;
pub use new_vault::NewVaultDialog;
mod viewer;
pub mod web_exposure;
pub use viewer::{ViewerDoc, ViewerSource};
mod windows;
pub use windows::{PendingMain, tx_window};
// The group types of `AppState`'s fields, nameable from outside the crate.
pub use capture::CaptureState;
pub use commands::PaletteState;
pub use find::FindState;
pub use vault_ops::{FileTreeState, VaultSearch};
pub use windows::WindowsState;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Duration, Instant};

use doc_kernel::{DocumentBuffer, NoopPluginRuntime, PluginRuntime, WorkspaceKernel};
use doc_storage::config::{AppConfig, VaultSession, ViewMode};
use doc_storage::normalize_slash_path;

use rune::{ImageCache, TextEdit, Waker};
use rune_kit::code_editor::CodeLayoutHandle;
use rune_kit::shell::TabDragState;

pub const SCROLL_SYNC_LOCKOUT: Duration = Duration::from_millis(160);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarMode {
    Files,
    Search,
    /// Every `#tag` in the vault.
    Tags,
    PluginSlot {
        plugin_id: String,
        slot_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InspectorTab {
    Backlinks,
    /// The open note's headings.
    Outline,
    Agent,
    /// The open note's local graph.
    Graph,
    PluginSlot {
        plugin_id: String,
        slot_id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteMode {
    QuickSwitcher,
    CommandPalette,
    /// Recent vaults plus "Open folder…" (`Cmd/Ctrl+Shift+O`).
    VaultSwitcher,
    /// The vault's templates, for "New Note from Template…" (`Cmd/Ctrl+Shift+N`).
    TemplatePicker,
    /// Source notes, for "Cite Source…".
    SourcePicker,
    /// The themes, previewed live as they are highlighted; Escape goes back.
    ThemePicker,
    /// Notes, then their headings (`Note#`) or blocks (`Note#^`), for "Insert Embed…".
    EmbedPicker,
}

/// A vault change waiting for the user to confirm stopping the running agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultChange {
    /// Open `root`, then `note` (an absolute path inside it) if one was handed over by the OS.
    Open {
        root: PathBuf,
        note: Option<PathBuf>,
    },
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewItemKind {
    Note,
    Folder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollDriver {
    Editor,
    Preview,
}

#[derive(Debug, Clone)]
pub enum NoteJump {
    Line(usize),
    Heading(String),
}

pub struct NewItemPrompt {
    pub kind: NewItemKind,
    pub parent_dir: Option<PathBuf>,
    pub input: TextEdit,
    pub error: Option<String>,
    /// The template a new note starts from ("New Note from Template…").
    pub template: Option<PathBuf>,
    /// That template's `template-folder:`, read once when it was picked.
    pub template_folder: Option<PathBuf>,
}

/// Pure Rune presentation state attached to an open [`DocumentBuffer`] in `WorkspaceKernel`.
pub struct TabViewState {
    pub edit: TextEdit,
    pub layout_handle: CodeLayoutHandle,
    pub preview_scroll_y: f32,
    pub preview_scroll_max: f32,
    pub last_scroll_driver: Option<(ScrollDriver, Instant)>,
}

impl TabViewState {
    pub fn new(initial_text: &str) -> Self {
        Self {
            edit: TextEdit::new(initial_text).with_return_inserts_newline(true),
            layout_handle: CodeLayoutHandle::new(),
            preview_scroll_y: 0.0,
            preview_scroll_max: 0.0,
            last_scroll_driver: None,
        }
    }
}

/// Layer 5 UI State holding the headless [`WorkspaceKernel`], pluggable [`PluginRuntime`],
/// and Rune-specific presentation state.
pub struct AppState {
    pub kernel: WorkspaceKernel,
    pub plugins: Box<dyn PluginRuntime>,

    pub waker: Option<Waker>,
    pub autosave_wake_tx: Option<Sender<(WakeKind, Instant)>>,
    /// Notes typed in whose index, preview and plugins update once typing pauses, with when
    /// (see `state::typing`).
    pub pending_note_updates: Vec<(String, Instant)>,

    // Layout & chrome
    /// How the main window is laid out: sidebar, split and inspector.
    pub layout: layout::Layout,
    pub tags_panel: tags::TagsPanel,
    /// The local graph tab's state.
    pub graph_panel: graph::GraphPanel,
    /// The whole vault's graph, shown in its own window.
    pub vault_graph: graph::GraphPanel,

    /// The sidebar's file tree: its nodes, filter, menus and the New Note or Folder prompt.
    pub tree: vault_ops::FileTreeState,
    /// The dialogs and confirmations the main window can show.
    pub dialogs: dialogs::Dialogs,
    /// Downloads a page for Clip Web Page (tests put a stand-in here).
    pub clip_fetch: clip::ClipFetch,

    // Rune per-tab UI adapters keyed by buffer ID (`normalize_slash_path`)
    pub tab_views: HashMap<String, TabViewState>,
    pub tab_drag: TabDragState,

    // Preview engines
    /// What the preview keeps between frames.
    pub preview: preview::PreviewState,
    /// Vault files that aren't notes, shown in the main area or in file windows.
    pub files: files::FilesState,

    /// Find and replace in the active note.
    pub find: find::FindState,

    /// Full-text search across the vault, run in the background.
    pub vault_search: vault_ops::VaultSearch,

    // Overlays
    /// The command palette and its other modes (quick switcher, template picker...), while open.
    pub palette: commands::PaletteState,
    pub plugin_manager_open: bool,
    /// The vault switcher menu under the vault name in the sidebar.
    pub vault_menu_open: bool,
    /// Recent vaults whose folders existed at the last [`AppState::refresh_recent_vaults`].
    /// Views read this instead of touching the disk on every frame (a recent vault on an
    /// offline network share can block a `stat` for seconds).
    pub recent_vaults: Vec<PathBuf>,

    // Coding agent (ACP)
    pub agent: AgentPanel,
    /// The Agent Activity window's list and filters (`state::activity`).
    pub activity: activity::ActivityWindow,
    /// The Review Agent Changes window's selection, diffs and marks (`state::review`).
    pub review: review::ReviewWindow,
    /// Changes waiting for the user, when the vault asks before each change
    /// (`state::proposals`).
    pub proposals: proposals::Proposals,
    /// The terminal panel under the editor.
    pub terminal: terminal::TerminalPanel,
    /// The editor API's server, started with the first terminal (see `state::api`).
    pub api: Option<doc_api::Server>,
    /// An `editor.open` held for the next frame: at most one is answered per frame, so a
    /// caller can't flick the user's tabs (and run plugins' on-open hooks) many times a frame.
    pub api_deferred: Option<doc_api::Call>,
    /// The notes clipped from the web each agent session read (`state::web_exposure`).
    pub web_exposure: web_exposure::WebExposure,
    pub agent_detection_done: bool,
    /// Login-shell `PATH`, resolved once in the background (GUI launches get a minimal `PATH`).
    pub login_path: agent::LoginPath,

    /// The extra windows: which are open, and each kind's state for them.
    pub windows: windows::WindowsState,
    /// The quick-capture window's draft and its last error.
    pub capture: capture::CaptureState,
    /// Folder a note from the template picker goes in, if the template names none.
    pub template_parent_dir: Option<PathBuf>,
    /// A fixed time for templates and daily notes, in tests and snapshot scenes.
    pub clock_override: Option<chrono::NaiveDateTime>,
    /// The time an API create or capture is dated, while a change the user approved is
    /// applied: when it was asked for (`state::proposals`).
    pub api_time: Option<chrono::NaiveDateTime>,
    /// While a held change that waited because its session read web content is made: its
    /// entry says "after reading a web source" even if the session started afresh since.
    pub(crate) applying_after_web: bool,
    /// The index's `(properties_generation, modified_generation)` that open property tables
    /// were last drawn from.
    pub tables_generation: (u64, u64, u64),
    /// The index's `generation` that open notes' embeds were last checked at
    /// (`state::embeds`).
    pub embeds_generation: u64,
    /// Notes shown in viewer windows that have no open tab, read from disk (`state::viewer`).
    pub viewer_docs: viewer::ViewerDocs,
    /// The slash menu, while open, and the `/query` a pick replaces.
    pub slash: slash::SlashState,

    // Status message
    pub status_message: Option<(String, Instant)>,
    /// When a quit was last held for edits that couldn't be saved (see `state::quit`).
    pub quit_held_at: Option<Instant>,

    // Disable disk config persistence during headless test scenes
    pub persist_enabled: bool,
    /// The config file saves go to (the user's, unless a test points elsewhere).
    pub config_path: Option<PathBuf>,
    /// Vaults whose agent access change couldn't be saved: it applies until the app quits, so
    /// re-reading the access settings from the file keeps this process's entries for them.
    pub unsaved_access_roots: Vec<PathBuf>,
    /// The theme, built once per mode and theme change (`AppState::theme`).
    pub look: look::LookState,
    /// The Customize editor (theme and snippet values).
    pub customize: customize::CustomizeState,
    /// The dashboard's figures, kept until the index changes (`AppState::dashboard_data`).
    pub dashboard_cache: dashboard::DashboardCache,
}

impl AppState {
    pub fn new() -> Self {
        Self::with_plugin_runtime(Box::new(NoopPluginRuntime))
    }

    /// The app's state: the user's saved config, reopening the vault that was open last. The
    /// agent activity log stays in memory until [`Self::use_activity_data_dir`] (the app
    /// calls it, except when it runs a scene).
    pub fn with_plugin_runtime(plugins: Box<dyn PluginRuntime>) -> Self {
        let mut state = Self::with_config(AppConfig::load_default(), plugins);
        if let Some(last) = state.kernel.config.last_vault.clone()
            && last.is_dir()
        {
            state.open_vault_path(last);
        }
        state
    }

    /// State built from `config` alone: no vault opened and nothing read from or written to
    /// the user's config dir, so tests and tools can use it safely (writes still follow
    /// `persist_enabled`).
    pub fn with_config(config: AppConfig, plugins: Box<dyn PluginRuntime>) -> Self {
        let mut state = Self {
            kernel: WorkspaceKernel::new(config),
            plugins,
            waker: None,
            autosave_wake_tx: None,
            pending_note_updates: Vec::new(),
            layout: Default::default(),
            tags_panel: Default::default(),
            graph_panel: graph::GraphPanel::default(),
            vault_graph: graph::GraphPanel::for_vault(),
            tree: Default::default(),
            dialogs: Default::default(),
            clip_fetch: doc_kernel::download_clipping_cancellable,
            tab_views: HashMap::new(),
            tab_drag: TabDragState::new(),
            preview: Default::default(),
            files: Default::default(),
            find: Default::default(),
            vault_search: Default::default(),
            palette: Default::default(),
            plugin_manager_open: false,
            vault_menu_open: false,
            recent_vaults: Vec::new(),
            agent: AgentPanel::default(),
            activity: Default::default(),
            review: Default::default(),
            proposals: Default::default(),
            terminal: terminal::TerminalPanel::default(),
            api: None,
            api_deferred: None,
            web_exposure: Default::default(),
            agent_detection_done: false,
            login_path: Arc::new(std::sync::OnceLock::new()),
            windows: Default::default(),
            capture: Default::default(),
            template_parent_dir: None,
            clock_override: None,
            api_time: None,
            applying_after_web: false,
            tables_generation: (0, 0, 0),
            embeds_generation: 0,
            viewer_docs: HashMap::new(),
            slash: Default::default(),
            status_message: None,
            quit_held_at: None,
            persist_enabled: true,
            config_path: AppConfig::default_config_path(),
            unsaved_access_roots: Vec::new(),
            look: Default::default(),
            customize: Default::default(),
            dashboard_cache: Default::default(),
        };
        {
            let prefs = &state.kernel.config.agent;
            if !prefs.custom_program.is_empty() {
                let line = doc_agent::AgentCommand::new(
                    prefs.custom_program.clone(),
                    prefs.custom_args.clone(),
                )
                .display();
                state.agent.custom_command.replace_text(&line);
            }
        }
        state.refresh_recent_vaults();
        state
    }

    /// Re-check which recent vaults still exist. Called when the recent list can have
    /// changed (vault opened or closed) and when a vault list is about to be shown.
    pub fn refresh_recent_vaults(&mut self) {
        self.recent_vaults = self.kernel.config.existing_recent_vaults();
    }

    /// Whether `root` (a canonical path, as recent vaults are stored) is the open vault.
    /// Cheap enough for views; user actions use `WorkspaceKernel::is_open_vault`, which also
    /// resolves symlinks and `..`.
    pub fn is_current_vault(&self, root: &Path) -> bool {
        self.kernel.vault_root() == Some(root)
    }

    pub fn attach_waker(&mut self, wake: Waker) {
        self.preview.math.set_waker(wake.clone());
        self.preview.images = Some(Arc::new(ImageCache::new(wake.clone())));
        self.plugins.attach_wake(Some(wake.clone()));

        let (tx, rx) = mpsc::channel::<(WakeKind, Instant)>();
        let timer_wake = wake.clone();
        let _ = thread::Builder::new()
            .name("autosave-timer".into())
            .spawn(move || run_wake_timer(rx, move || timer_wake()));
        self.autosave_wake_tx = Some(tx);
        self.waker = Some(wake.clone());

        // Resolve the login-shell PATH off the UI thread so installed agent CLIs are found even
        // when the app was launched from Finder / a desktop launcher.
        let login_path = Arc::clone(&self.login_path);
        let path_wake = wake.clone();
        let _ = thread::Builder::new()
            .name("login-path".into())
            .spawn(move || {
                let _ = login_path.set(doc_agent::login_shell_path());
                path_wake();
            });

        if let Some(root) = self.kernel.vault_root().map(Path::to_path_buf)
            && let Ok(w) = doc_storage::watcher::VaultWatcher::start_with_wake(root, Some(wake))
        {
            self.kernel.watcher = Some(w);
        }
        self.start_theme_watcher();
    }

    pub fn view_mode(&self) -> ViewMode {
        self.kernel.config.view_mode
    }

    /// Show `msg` in the status bar. It often names a note or an agent, so characters that
    /// would hide or disguise text are shown as markers, and it stays on one line.
    pub fn set_status(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        let msg = if msg
            .chars()
            .any(|c| c == '\n' || doc_agent::transcript::is_hiding_char(c))
        {
            doc_agent::transcript::one_line_revealed(&msg, 400)
        } else {
            msg
        };
        self.status_message = Some((msg, Instant::now()));
    }

    pub fn has_vault(&self) -> bool {
        self.kernel.store.is_some()
    }

    pub fn active_buffer(&self) -> Option<&DocumentBuffer> {
        self.kernel.buffers.active()
    }

    pub fn active_tab_view(&self) -> Option<&TabViewState> {
        let id = &self.kernel.buffers.active()?.id;
        self.tab_views.get(id)
    }

    /// The text edit being edited: the active tab's, or an editor window's while one runs an
    /// editing helper (see [`Self::in_window_editor`]).
    /// The editor that editing commands act on: a note window's while `windows.editing`
    /// names it, else the main window's active tab.
    pub fn active_edit(&self) -> Option<&TextEdit> {
        if let Some(key) = &self.windows.editing {
            return self.windows.editors.get(key).map(|w| &w.view.edit);
        }
        let id = &self.kernel.buffers.active()?.id;
        self.tab_views.get(id).map(|v| &v.edit)
    }

    pub fn active_edit_mut(&mut self) -> Option<&mut TextEdit> {
        if let Some(key) = self.windows.editing.clone() {
            return self.window_edit_mut(&key);
        }
        let id = self.kernel.buffers.active()?.id.clone();
        self.tab_views.get_mut(&id).map(|v| &mut v.edit)
    }

    pub fn on_active_selection_changed(&mut self) {
        if self.windows.editing.is_some() {
            // A window's cursor is its own: the buffer's is the tab's.
            return;
        }
        let Some(idx) = self.kernel.buffers.active_index else {
            return;
        };
        let id = self.kernel.buffers.buffers[idx].id.clone();
        if let Some(view) = self.tab_views.get(&id) {
            self.kernel.buffers.buffers[idx].cursor_byte = view.edit.focus;
            self.kernel.buffers.buffers[idx].selection_anchor = view.edit.anchor;
        }
    }

    pub fn on_active_buffer_changed(&mut self) {
        if let Some(key) = self.windows.editing.clone() {
            self.on_window_editor_changed(&key);
            return;
        }
        let Some(idx) = self.kernel.buffers.active_index else {
            return;
        };
        let id = self.kernel.buffers.buffers[idx].id.clone();
        let Some((text, focus, anchor)) = self
            .tab_views
            .get(&id)
            .map(|v| (v.edit.text.clone(), v.edit.focus, v.edit.anchor))
        else {
            return;
        };
        self.note_text_edited(idx, text, (focus, anchor), note_windows::EditFrom::Tab);
    }

    pub fn refresh_all_previews(&mut self) {
        let count = self.kernel.buffers.buffers.len();
        for i in 0..count {
            self.prepare_buffer_at(i);
        }
        self.reprepare_viewer_docs();
    }

    /// Save the active tab's edits (switching tabs). A tab in conflict with the disk is left
    /// alone: it waits for Reload or Keep Mine, like autosave does.
    pub fn flush_active_if_dirty(&mut self) {
        if let Some(idx) = self.kernel.buffers.active_index
            && !self.kernel.buffers.buffers[idx].conflict_on_disk
            && let Err(e) = self.kernel.save_buffer(idx)
        {
            self.set_status(format!("Save failed: {e}"));
        }
    }

    /// Save everything before the windows close (switching or closing the vault, quitting):
    /// a diagram window's draft that can't go into its block is added at its note's end.
    pub fn flush_all_dirty(&mut self) {
        // Diagram windows' last edits go into their notes first.
        self.flush_diagram_windows();
        self.flush_dirty_notes();
    }

    /// Save everything while the windows stay open (before an agent reads the vault): a
    /// diagram window in conflict with its note keeps its draft and its choice.
    pub fn flush_all_dirty_keeping_windows(&mut self) {
        self.write_diagram_windows();
        self.flush_dirty_notes();
    }

    fn flush_dirty_notes(&mut self) {
        if let Some((path, err)) = self.kernel.flush_all_dirty().first() {
            self.set_status(format!("Save failed for {}: {err}", path.display()));
        }
    }

    /// Save the active tab now (`Cmd/Ctrl+S`). A tab whose file changed on disk while it had
    /// unsaved edits is not saved over the other version: that takes Keep Mine.
    pub fn save_active_note(&mut self) {
        let Some(idx) = self.kernel.buffers.active_index else {
            return;
        };
        if self.kernel.buffers.buffers[idx].conflict_on_disk {
            let name = self.kernel.buffers.buffers[idx].id.clone();
            self.set_status(format!(
                "{name} changed on disk: Reload from Disk or Keep Mine to resolve it"
            ));
            return;
        }
        match self.kernel.save_buffer(idx) {
            Ok(_) => {
                self.sync_plugins_after_change();
                self.set_status("Saved");
            }
            Err(e) => self.set_status(format!("Save failed: {e}")),
        }
    }

    /// Write the active tab to disk, over the disk's version if that changed (Keep Mine).
    pub fn force_save_active(&mut self) {
        let Some(idx) = self.kernel.buffers.active_index else {
            return;
        };
        self.overwrite_note_to_disk(idx);
    }

    /// Write buffer `idx` to disk, over the disk's version if that changed (Keep Mine).
    pub fn overwrite_note_to_disk(&mut self, idx: usize) {
        if idx >= self.kernel.buffers.buffers.len() {
            return;
        }
        match self.kernel.keep_mine(idx) {
            Ok(_) => {
                self.sync_plugins_after_change();
                self.set_status("Saved");
            }
            Err(e) => self.set_status(format!("Save failed: {e}")),
        }
    }

    pub fn poll(&mut self) -> bool {
        let mut changed = false;

        if self.preview.math.changed() {
            changed = true;
        }

        if self.plugins.poll_async_updates(&mut self.kernel) {
            // A background render may have faulted a plugin that has windows.
            self.sync_plugin_windows();
            changed = true;
        }
        if self.sync_plugin_themes() {
            changed = true;
        }
        if self.follow_theme_in_plugins() {
            changed = true;
        }
        if self.poll_agent() {
            changed = true;
        }
        if self.poll_terminals() {
            changed = true;
        }
        if self.poll_api() {
            changed = true;
        }
        if self.poll_clip() {
            changed = true;
        }
        if self.poll_files() {
            changed = true;
        }
        if self.poll_themes() {
            changed = true;
        }
        if self.poll_note_updates(false) {
            changed = true;
        }
        if !self.agent_detection_done && self.login_path.get().is_some() {
            self.agent_refresh_detection();
            self.agent_detection_done = true;
            changed = true;
        }
        // Notes created or removed by plugin host calls change the file list without a
        // watcher-driven tree event.
        if self.kernel.vault_files_rev != self.tree.rev {
            self.rebuild_file_tree();
            changed = true;
        }

        if self.preview.retained_images.borrow_mut().begin_frame() {
            changed = true;
        }

        // 1. Debounced auto-save flush
        let autosave = self.kernel.flush_due_autosaves(Instant::now());
        if !autosave.saved.is_empty() {
            self.schedule_plugins_after_edit();
            changed = true;
        }
        if let Some((path, err)) = autosave.failed.first() {
            self.set_status(format!("Autosave failed for {}: {err}", path.display()));
            changed = true;
        }

        // 2. Drain disk watcher events
        let outcome = self.kernel.drain_disk_events_with(|_| None);
        if self.apply_disk_outcome(outcome) {
            changed = true;
        }

        // 3. Drain background full-text vault search results
        if let Some(rx) = &self.vault_search.rx {
            let mut latest = None;
            while let Ok(item) = rx.try_recv() {
                latest = Some(item);
            }
            if let Some((gen_id, results)) = latest
                && gen_id == self.vault_search.generation
            {
                self.vault_search.results = results;
                self.vault_search.in_flight = false;
                changed = true;
            }
        }

        if self.poll_window_save() {
            changed = true;
        }
        // Every kind of window, in `window_kinds::KINDS` order.
        if self.sync_window_kinds() {
            changed = true;
        }
        if self.refresh_property_tables() {
            changed = true;
        }
        if self.refresh_embeds() {
            changed = true;
        }
        if self.layout.sidebar_open
            && self.layout.sidebar_mode == SidebarMode::Tags
            && self.refresh_tags_panel()
        {
            changed = true;
        }

        if let Some((_, ts)) = &self.status_message
            && ts.elapsed() > Duration::from_secs(4)
        {
            self.status_message = None;
            changed = true;
        }

        changed
    }

    /// Bring buffers, previews, windows and plugins up to date with a batch of changes the
    /// disk watcher reported. Returns whether anything changed.
    pub(crate) fn apply_disk_outcome(&mut self, outcome: doc_kernel::DiskSyncOutcome) -> bool {
        if outcome.tree_changed
            || !outcome.reloaded_paths.is_empty()
            || !outcome.conflict_paths.is_empty()
            || !outcome.removed_paths.is_empty()
            || !outcome.changed_paths.is_empty()
            || !outcome.attachments_changed.is_empty()
        {
            // A tree change re-prepares every preview below; windows only refresh their text
            // then.
            self.window_files_changed(&crate::window_kinds::DiskChanges {
                notes: &outcome.changed_paths,
                files: &outcome.attachments_changed,
                tree_changed: outcome.tree_changed,
            });
            self.follow_outside_renames(
                &outcome.removed_paths,
                &outcome.removed_hashes,
                &outcome.created_paths,
            );
            for rel in &outcome.reloaded_paths {
                let id = normalize_slash_path(rel);
                if let Some(idx) = self.kernel.buffers.position_by_id(&id) {
                    let content = self.kernel.buffers.buffers[idx].content.clone();
                    let prepared = self.prepare_document_for(rel, &content);
                    self.kernel.buffers.buffers[idx].prepared = prepared;
                    if let Some(view) = self.tab_views.get_mut(&id) {
                        let prev_focus =
                            doc_markdown::editor_ops::snap_char_boundary(&content, view.edit.focus);
                        view.edit.replace_text(&content);
                        view.edit.anchor = prev_focus;
                        view.edit.focus = prev_focus;
                    }
                }
            }
            if outcome.tree_changed {
                // Images may have been added, replaced or removed on disk.
                self.preview.retained_images.borrow_mut().clear_files();
                self.rebuild_file_tree();
                self.refresh_all_previews();
            }
            // Some editors and sync clients save by removing and re-creating a file; only a
            // note still gone after the whole batch closes its windows.
            let gone: Vec<PathBuf> = outcome
                .removed_paths
                .iter()
                .filter(|rel| !self.kernel.index.contains_note(rel))
                .cloned()
                .collect();
            if !gone.is_empty() {
                for rel in gone {
                    self.notify_windows(crate::windows::WindowEvent::Removed { path: rel });
                }
                self.save_current_session();
            }
            if let Some(msg) = outcome.status_message {
                self.set_status(msg);
            }
            self.sync_plugins_after_change();
            return true;
        }
        false
    }

    /// Record the open vault's session in the config, and write the config to disk when
    /// `persist_enabled` (tests and scenes keep it in memory only).
    pub fn save_current_session(&mut self) {
        if let Some(root) = self.kernel.vault_root().map(Path::to_path_buf) {
            let session = VaultSession {
                open_tabs: self
                    .kernel
                    .buffers
                    .tabs()
                    .iter()
                    .map(|b| b.rel_path.clone())
                    .collect(),
                active_tab: self.active_buffer().map(|b| b.rel_path.clone()),
                sidebar_open: self.layout.sidebar_open,
                sidebar_ratio: self.layout.sidebar_ratio,
                split_ratio: self.layout.split_ratio,
                backlinks_open: self.layout.backlinks_open,
                backlinks_ratio: self.layout.backlinks_ratio,
                terminal_ratio: self.terminal.ratio,
                windows: self.saved_windows_json(),
            };
            self.kernel.config.save_session(&root, session);
            self.persist_config();
        }
    }

    /// Write the config to disk (when `persist_enabled`). The agent access settings are
    /// taken from the file as it is: they are saved on their own when they change (see
    /// `state::agent_access`), so this never undoes another app process's access change.
    pub fn persist_config(&self) {
        if self.persist_enabled
            && let Some(path) = &self.config_path
        {
            let _ = self.kernel.config.save_keeping_agent_access_to(path);
        }
    }
}

/// What a wake-up deadline is for: each kind has its own delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeKind {
    /// A note's autosave (typing in a tab or a window, an agent's edit).
    Note,
    /// A diagram window's draft going into its note.
    Diagram,
    /// The first change waiting for the user to expire.
    Proposal,
    /// The Customize editor's edits to a theme file being written.
    Theme,
}

impl AppState {
    /// Have the UI woken at `at` for an autosave of this kind.
    pub(crate) fn schedule_wake(&self, kind: WakeKind, at: Instant) {
        if let Some(tx) = &self.autosave_wake_tx {
            let _ = tx.send((kind, at));
        }
    }
}

/// Wake the UI at the deadlines sent on `rx` (autosaves of notes and diagram drafts), until
/// the sender is dropped. Only the latest deadline of each kind is kept: a later one of the
/// same kind (the next key typed) makes the earlier one moot, since a wake-up saves everything
/// due, so typing doesn't wake the app once per key. But an earlier deadline of the other kind
/// (a diagram's shorter delay) never replaces a later one still to come, or that note would
/// wait for the next key.
fn run_wake_timer(rx: mpsc::Receiver<(WakeKind, Instant)>, wake: impl Fn()) {
    let mut deadlines: [Option<Instant>; 4] = [None; 4];
    let slot = |kind: WakeKind| match kind {
        WakeKind::Note => 0,
        WakeKind::Diagram => 1,
        WakeKind::Proposal => 2,
        WakeKind::Theme => 3,
    };
    loop {
        let next = deadlines.iter().flatten().min().copied();
        let received = match next {
            Some(d) => rx.recv_timeout(d.saturating_duration_since(Instant::now())),
            None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
        };
        match received {
            Ok((kind, deadline)) => {
                let d = &mut deadlines[slot(kind)];
                *d = Some(match (kind, *d) {
                    (_, None) => deadline,
                    // The earliest expiry is the one to wake for (each wake reschedules
                    // the next).
                    (WakeKind::Proposal, Some(old)) => old.min(deadline),
                    (_, Some(old)) => old.max(deadline),
                });
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let now = Instant::now();
                for d in &mut deadlines {
                    if d.is_some_and(|d| d <= now) {
                        *d = None;
                    }
                }
                wake();
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(test)]
mod timer_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn counting_timer() -> (
        mpsc::Sender<(WakeKind, Instant)>,
        Arc<AtomicUsize>,
        thread::JoinHandle<()>,
    ) {
        let (tx, rx) = mpsc::channel::<(WakeKind, Instant)>();
        let wakes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&wakes);
        let timer = thread::spawn(move || {
            run_wake_timer(rx, move || {
                counted.fetch_add(1, Ordering::SeqCst);
            })
        });
        (tx, wakes, timer)
    }

    #[test]
    fn an_earlier_deadline_does_not_cancel_a_later_one() {
        let (tx, wakes, timer) = counting_timer();
        let start = Instant::now();
        // A note's autosave, then a diagram's shorter one sent just after.
        tx.send((WakeKind::Note, start + Duration::from_millis(250)))
            .unwrap();
        tx.send((WakeKind::Diagram, start + Duration::from_millis(60)))
            .unwrap();
        thread::sleep(Duration::from_millis(500));
        assert_eq!(wakes.load(Ordering::SeqCst), 2, "woken for both deadlines");
        drop(tx);
        timer.join().unwrap();
    }

    #[test]
    fn typing_wakes_once_after_the_last_key_not_once_per_key() {
        let (tx, wakes, timer) = counting_timer();
        // Twenty keys about 5 ms apart, each pushing the note's autosave 150 ms past itself, as
        // typing does. The deadline follows each key, so a slow machine that oversleeps still
        // types faster than the autosave delay.
        for _ in 0..20 {
            tx.send((WakeKind::Note, Instant::now() + Duration::from_millis(150)))
                .unwrap();
            thread::sleep(Duration::from_millis(5));
        }
        thread::sleep(Duration::from_millis(400));
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        drop(tx);
        timer.join().unwrap();
    }
}

/// A config as a fresh install's, but in Classic: what tests that measure Classic's layout or
/// switch between themes start from.
#[cfg(test)]
pub(crate) fn classic_config() -> AppConfig {
    let mut config = AppConfig::default();
    config.appearance.theme = doc_theme::CLASSIC_ID.to_owned();
    config
}
