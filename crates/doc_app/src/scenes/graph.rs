//! The local and vault graphs.

use super::*;

pub fn scene_graph_local(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Editor;
    s.layout.sidebar_open = false;
    s.open_note(Path::new("Welcome.md"), None);
    s.open_graph_tab();
    s.set_graph_depth(2);
    s.settle_graph_now();
}

/// The whole demo vault's graph in its window (capture it with `--window win-1`).
pub fn scene_graph_vault(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.windows.registry = WindowRegistry::default();
    s.open_note(Path::new("Welcome.md"), None);
    s.open_vault_graph();
    s.settle_one_graph_now(doc_ui::state::graph::GraphWhich::Vault);
}

pub(super) const SCENES: &[Scene] = &[
    ("graph-local", scene_graph_local),
    ("graph-vault", scene_graph_vault),
];
