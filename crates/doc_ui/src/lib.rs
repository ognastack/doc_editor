pub mod fonts;
pub mod graph_layout;
pub mod icons;
pub mod insert_tools;
pub mod plugin_ui;
pub mod shortcuts;
pub mod state;
pub mod style;
pub mod theme;
pub mod views;
pub mod window_kinds;
pub mod windows;

pub use shortcuts::{on_key_capture, on_open_files};
pub use state::terminal::on_ime;
pub use state::{
    AgentStatus, AppState, InspectorTab, NewItemKind, NewItemPrompt, NoteJump, PaletteMode,
    ScrollDriver, SidebarMode, TabViewState, VaultChange,
};
pub use theme::EditorTheme;
pub use views::shell::app_view;
pub use views::welcome::find_demo_vault_dir;

/// Work every agent-change diff out in full, so scenes draw the same parts on any machine
/// (see [`doc_markdown::diff::run_diffs_in_full`]).
pub fn run_diffs_in_full() {
    doc_markdown::diff::run_diffs_in_full();
}
pub use views::window::{
    main_window_close, main_window_focus, main_window_poll, on_quit, on_quit_request,
};
pub use windows::{MAIN_WINDOW, WindowContent, WindowEvent, WindowScope};
