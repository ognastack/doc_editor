mod agent;
mod callouts;
mod capture;
pub mod clip;
mod commands;
pub mod diagrams;
pub mod drawing;
pub mod files;
mod find;
pub mod formatting;
pub mod graph;
pub mod images;
pub use agent::{AgentPanel, AgentStatus, CUSTOM_PRESET, split_command_line};
pub mod api;
mod new_vault;
pub mod note_windows;
pub mod paste;
mod plugin_bridge;
mod plugin_windows;
mod scroll;
pub mod slash;
mod tables;
pub mod tags;
mod templates;
pub mod terminal;
mod typing;
mod vault_ops;
pub use new_vault::NewVaultDialog;
mod viewer;
pub use viewer::{ViewerDoc, ViewerSource};
mod windows;
pub use windows::{PendingMain, tx_window};

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use doc_kernel::{
    DocumentBuffer, FileSearchResult, NoopPluginRuntime, PluginRuntime, WorkspaceKernel,
};
use doc_storage::config::{AppConfig, ThemeMode, VaultSession, ViewMode};
use doc_storage::normalize_slash_path;

use rune::{ImageCache, PointerPress, TextEdit, Waker};
use rune_kit::code_editor::CodeLayoutHandle;
use rune_kit::shell::TabDragState;
use rune_kit::{FileNode, TreeModel, math};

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
    pub autosave_wake_tx: Option<Sender<Instant>>,
    /// Notes typed in whose index, preview and plugins update once typing pauses, with when
    /// (see `state::typing`).
    pub pending_note_updates: Vec<(String, Instant)>,

    // Layout & chrome
    pub sidebar_open: bool,
    pub sidebar_ratio: f32,
    pub sidebar_mode: SidebarMode,
    pub tags_panel: tags::TagsPanel,
    pub split_ratio: f32,
    pub backlinks_open: bool,
    pub backlinks_ratio: f32,
    pub inspector_tab: InspectorTab,
    /// The local graph tab's state.
    pub graph_panel: graph::GraphPanel,
    /// The whole vault's graph, shown in its own window.
    pub vault_graph: graph::GraphPanel,

    // File tree
    pub file_tree: TreeModel<FileNode<()>>,
    /// `kernel.vault_files_rev` the file tree was last built from.
    pub file_tree_rev: u64,
    pub tree_filter: TextEdit,
    pub tree_menu: Option<(String, PointerPress)>,
    pub tree_bg_menu: Option<PointerPress>,
    pub new_item_dialog: Option<NewItemPrompt>,
    /// The "New Vault…" dialog, while open (`state::new_vault`).
    pub new_vault_dialog: Option<NewVaultDialog>,
    /// "Clip Web Page…" or "Paste as Clipping", while open (`state::clip`).
    pub clip_dialog: Option<clip::ClipDialog>,
    /// Downloads a page for Clip Web Page (tests put a stand-in here).
    pub clip_fetch: clip::ClipFetch,
    /// The source notes, read once while the Cite Source picker is open.
    pub source_picker_cache: RefCell<Option<Vec<doc_kernel::SourceEntry>>>,
    pub delete_confirm: Option<PathBuf>,

    // Rune per-tab UI adapters keyed by buffer ID (`normalize_slash_path`)
    pub tab_views: HashMap<String, TabViewState>,
    pub tab_drag: TabDragState,

    // Preview engines
    pub math: math::Client,
    pub images: Option<Arc<ImageCache>>,
    pub retained_images: Rc<RefCell<images::RetainedImages>>,
    /// Folding callouts (`[!kind]-` / `+`) the reader opened or closed, as their
    /// [`crate::views::preview_pane::callout_fold_key`]:
    /// each is the other way from how its note writes it.
    pub callout_folds: HashSet<String>,
    /// The source picker open now puts its pick in a footnote (Cite Source as Footnote…).
    pub cite_as_footnote: bool,
    /// The vault file shown in the main area in place of the editor (not a note).
    pub main_file: Option<PathBuf>,
    /// Every shown file's preview: the main area's and each file window's.
    pub file_views: HashMap<PathBuf, files::FileView>,
    /// `vault_files_rev` when the shown files were last checked against the vault.
    pub files_seen_rev: u64,
    /// Counts file reads, so each read gets a fresh image (see `FileView::version`).
    pub file_view_version: u64,
    /// The shown files the watcher was last told about.
    pub watched_files: Vec<PathBuf>,
    /// How a PDF's text is read: the app sets a helper process (see `files::PdfTextReader`).
    pub pdf_text: files::PdfTextReader,

    // Find & replace in active note
    pub find_open: bool,
    pub find_replace_open: bool,
    pub find_query: TextEdit,
    pub replace_query: TextEdit,
    pub find_case_sensitive: bool,
    pub find_whole_word: bool,
    pub find_matches: Vec<Range<usize>>,
    pub find_current: usize,

    // Vault full-text search
    pub vault_search_query: TextEdit,
    pub vault_search_case: bool,
    pub vault_search_results: Vec<FileSearchResult>,
    pub vault_search_in_flight: bool,
    pub vault_search_gen: u64,
    pub vault_search_rx: Option<Receiver<(u64, Vec<FileSearchResult>)>>,
    /// Cancellation flag of the in-flight background search (set when superseded).
    pub vault_search_cancel: Option<Arc<std::sync::atomic::AtomicBool>>,

    // Overlays
    pub palette: Option<PaletteMode>,
    pub palette_query: TextEdit,
    pub palette_selected: usize,
    pub plugin_manager_open: bool,
    /// The vault switcher menu under the vault name in the sidebar.
    pub vault_menu_open: bool,
    pub vault_change_confirm: Option<VaultChange>,
    /// Recent vaults whose folders existed at the last [`AppState::refresh_recent_vaults`].
    /// Views read this instead of touching the disk on every frame (a recent vault on an
    /// offline network share can block a `stat` for seconds).
    pub recent_vaults: Vec<PathBuf>,

    // Coding agent (ACP)
    pub agent: AgentPanel,
    /// The terminal panel under the editor.
    pub terminal: terminal::TerminalPanel,
    /// The editor API's server, started with the first terminal (see `state::api`).
    pub api: Option<doc_api::Server>,
    pub agent_detection_done: bool,
    /// Login-shell `PATH`, resolved once in the background (GUI launches get a minimal `PATH`).
    pub login_path: agent::LoginPath,

    // Extra native windows
    pub windows: crate::windows::WindowRegistry,
    /// When to save the session after a window moved (moves arrive in bursts while dragging).
    pub window_save_due: Option<Instant>,
    /// Work from an extra window that needs the main window's UI (a command, a scroll); it
    /// runs there once the main window has focus (see `state::windows`).
    pub pending_main_command: Option<(PendingMain, Instant)>,
    /// Saved windows of plugins that are not active right now (vault not trusted yet, the
    /// plugin failed to load or faulted). They stay in the session and reopen once the plugin
    /// is active again (see `state::plugin_windows`).
    pub held_plugin_windows: Vec<crate::windows::SavedWindow>,
    /// Vault windows that could not be opened this run. They stay in the session, so a
    /// passing failure (at launch, say) does not drop them for good.
    pub failed_windows: Vec<crate::windows::SavedWindow>,
    /// The quick-capture draft, kept while its window is closed unsent.
    pub capture_text: TextEdit,
    /// Why the last capture could not be added, shown in the capture window.
    pub capture_error: Option<String>,
    /// Folder a note from the template picker goes in, if the template names none.
    pub template_parent_dir: Option<PathBuf>,
    /// A fixed time for templates and daily notes, in tests and snapshot scenes.
    pub clock_override: Option<chrono::NaiveDateTime>,
    /// The index's `(properties_generation, modified_generation)` that open property tables
    /// were last drawn from.
    pub tables_generation: (u64, u64, u64),
    /// Notes shown in viewer windows that have no open tab, read from disk (`state::viewer`).
    pub viewer_docs: viewer::ViewerDocs,
    /// Each editor window's own view of its note, by window key.
    pub window_editors: note_windows::WindowEditors,
    /// Each diagram window's draft, by window key.
    pub diagram_drafts: diagrams::DiagramDrafts,
    /// Drawing windows' canvases, by window key.
    pub drawing_pads: drawing::DrawingPads,
    /// For each window that shows a vault file, the vault's file list (`vault_files_rev`) it
    /// was last checked against (see `window_kinds::close_windows_whose_files_left`).
    pub window_files_seen: std::collections::HashMap<String, u64>,
    /// The slash menu, while one is open (see `slash.rs`).
    pub slash_menu: Option<slash::SlashMenu>,
    /// The `/query` a slash pick is replacing, for the formatting edit it runs to take out in
    /// the same undo step.
    pub pending_slash_removal: Option<std::ops::Range<usize>>,
    /// The editor window an editing helper is running for (see `in_window_editor`); `None`
    /// means the main window's active tab.
    pub editing_window: Option<String>,

    // Status message
    pub status_message: Option<(String, Instant)>,

    // Disable disk config persistence during headless test scenes
    pub persist_enabled: bool,
}

impl AppState {
    pub fn new() -> Self {
        Self::with_plugin_runtime(Box::new(NoopPluginRuntime))
    }

    /// The app's state: the user's saved config, reopening the vault that was open last.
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
            sidebar_open: true,
            sidebar_ratio: 0.21,
            sidebar_mode: SidebarMode::Files,
            tags_panel: Default::default(),
            split_ratio: 0.50,
            backlinks_open: false,
            backlinks_ratio: 0.78,
            inspector_tab: InspectorTab::Backlinks,
            graph_panel: graph::GraphPanel::default(),
            vault_graph: graph::GraphPanel::for_vault(),
            file_tree: TreeModel::new().key("vault-tree"),
            file_tree_rev: 0,
            tree_filter: TextEdit::new(""),
            tree_menu: None,
            tree_bg_menu: None,
            new_item_dialog: None,
            new_vault_dialog: None,
            clip_dialog: None,
            clip_fetch: doc_kernel::download_clipping_cancellable,
            source_picker_cache: RefCell::new(None),
            delete_confirm: None,
            tab_views: HashMap::new(),
            tab_drag: TabDragState::new(),
            math: math::Client::default(),
            images: None,
            retained_images: Rc::new(RefCell::new(images::RetainedImages::default())),
            callout_folds: HashSet::new(),
            cite_as_footnote: false,
            main_file: None,
            file_views: HashMap::new(),
            files_seen_rev: 0,
            file_view_version: 0,
            watched_files: Vec::new(),
            pdf_text: doc_kernel::files::extract_pdf_text,
            find_open: false,
            find_replace_open: false,
            find_query: TextEdit::new(""),
            replace_query: TextEdit::new(""),
            find_case_sensitive: false,
            find_whole_word: false,
            find_matches: Vec::new(),
            find_current: 0,
            vault_search_query: TextEdit::new(""),
            vault_search_case: false,
            vault_search_results: Vec::new(),
            vault_search_in_flight: false,
            vault_search_gen: 0,
            vault_search_rx: None,
            vault_search_cancel: None,
            palette: None,
            palette_query: TextEdit::new(""),
            palette_selected: 0,
            plugin_manager_open: false,
            vault_menu_open: false,
            vault_change_confirm: None,
            recent_vaults: Vec::new(),
            agent: AgentPanel::default(),
            terminal: terminal::TerminalPanel::default(),
            api: None,
            agent_detection_done: false,
            login_path: Arc::new(std::sync::OnceLock::new()),
            windows: crate::windows::WindowRegistry::default(),
            window_save_due: None,
            pending_main_command: None,
            held_plugin_windows: Vec::new(),
            failed_windows: Vec::new(),
            capture_text: TextEdit::new(""),
            capture_error: None,
            template_parent_dir: None,
            clock_override: None,
            tables_generation: (0, 0, 0),
            viewer_docs: HashMap::new(),
            window_editors: Default::default(),
            diagram_drafts: Default::default(),
            drawing_pads: Default::default(),
            window_files_seen: Default::default(),
            slash_menu: None,
            pending_slash_removal: None,
            editing_window: None,
            status_message: None,
            persist_enabled: true,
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
        self.math.set_waker(wake.clone());
        self.images = Some(Arc::new(ImageCache::new(wake.clone())));
        self.plugins.attach_wake(Some(wake.clone()));

        let (tx, rx) = mpsc::channel::<Instant>();
        let timer_wake = wake.clone();
        let _ = thread::Builder::new()
            .name("autosave-timer".into())
            .spawn(move || {
                let mut next_deadline: Option<Instant> = None;
                loop {
                    let wait = next_deadline.map(|d| d.saturating_duration_since(Instant::now()));
                    match wait {
                        Some(dur) => match rx.recv_timeout(dur) {
                            Ok(new_dl) => next_deadline = Some(new_dl),
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                next_deadline = None;
                                timer_wake();
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        },
                        None => match rx.recv() {
                            Ok(new_dl) => next_deadline = Some(new_dl),
                            Err(_) => break,
                        },
                    }
                }
            });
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
    }

    pub fn theme_mode(&self) -> ThemeMode {
        self.kernel.config.theme
    }

    pub fn view_mode(&self) -> ViewMode {
        self.kernel.config.view_mode
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status_message = Some((msg.into(), Instant::now()));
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
    /// The editor that editing commands act on: a note window's while `editing_window`
    /// names it, else the main window's active tab.
    pub fn active_edit(&self) -> Option<&TextEdit> {
        if let Some(key) = &self.editing_window {
            return self.window_editors.get(key).map(|w| &w.view.edit);
        }
        let id = &self.kernel.buffers.active()?.id;
        self.tab_views.get(id).map(|v| &v.edit)
    }

    pub fn active_edit_mut(&mut self) -> Option<&mut TextEdit> {
        if let Some(key) = self.editing_window.clone() {
            return self.window_edit_mut(&key);
        }
        let id = self.kernel.buffers.active()?.id.clone();
        self.tab_views.get_mut(&id).map(|v| &mut v.edit)
    }

    pub fn on_active_selection_changed(&mut self) {
        if self.editing_window.is_some() {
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
        if let Some(key) = self.editing_window.clone() {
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

    pub fn flush_active_if_dirty(&mut self) {
        if let Some(idx) = self.kernel.buffers.active_index
            && let Err(e) = self.kernel.save_buffer(idx)
        {
            self.set_status(format!("Save failed: {e}"));
        }
    }

    pub fn flush_all_dirty(&mut self) {
        // Diagram windows' last edits go into their notes first.
        self.flush_diagram_windows();
        if let Some((path, err)) = self.kernel.flush_all_dirty().first() {
            self.set_status(format!("Save failed for {}: {err}", path.display()));
        }
    }

    pub fn force_save_active(&mut self) {
        let Some(idx) = self.kernel.buffers.active_index else {
            return;
        };
        self.kernel.buffers.buffers[idx].dirty = true;
        match self.kernel.save_buffer(idx) {
            Ok(_) => {
                self.sync_plugins_after_change();
                self.set_status("Saved");
            }
            Err(e) => self.set_status(format!("Save failed: {e}")),
        }
    }

    pub fn poll(&mut self) -> bool {
        let mut changed = false;

        if self.math.changed() {
            changed = true;
        }

        if self.plugins.poll_async_updates(&mut self.kernel) {
            // A background render may have faulted a plugin that has windows.
            self.sync_plugin_windows();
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
        if self.kernel.vault_files_rev != self.file_tree_rev {
            self.rebuild_file_tree();
            changed = true;
        }

        if self.retained_images.borrow_mut().begin_frame() {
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
        if let Some(rx) = &self.vault_search_rx {
            let mut latest = None;
            while let Ok(item) = rx.try_recv() {
                latest = Some(item);
            }
            if let Some((gen_id, results)) = latest
                && gen_id == self.vault_search_gen
            {
                self.vault_search_results = results;
                self.vault_search_in_flight = false;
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
        if self.sidebar_open && self.sidebar_mode == SidebarMode::Tags && self.refresh_tags_panel()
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
                self.retained_images.borrow_mut().clear_files();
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
                sidebar_open: self.sidebar_open,
                sidebar_ratio: self.sidebar_ratio,
                split_ratio: self.split_ratio,
                backlinks_open: self.backlinks_open,
                backlinks_ratio: self.backlinks_ratio,
                terminal_ratio: self.terminal.ratio,
                windows: self.saved_windows_json(),
            };
            self.kernel.config.save_session(&root, session);
            self.persist_config();
        }
    }

    pub fn persist_config(&self) {
        if self.persist_enabled {
            let _ = self.kernel.config.save_default();
        }
    }
}
