pub mod icons;
pub mod plugin_ui;
pub mod shortcuts;
pub mod state;
pub mod theme;
pub mod views;

pub use shortcuts::{on_key_capture, on_open_files};
pub use state::{
    AgentStatus, AppState, InspectorTab, NewItemKind, NewItemPrompt, NoteJump, PaletteMode,
    ScrollDriver, SidebarMode, TabViewState, VaultChange,
};
pub use theme::EditorTheme;
pub use views::shell::app_view;
pub use views::welcome::find_demo_vault_dir;
