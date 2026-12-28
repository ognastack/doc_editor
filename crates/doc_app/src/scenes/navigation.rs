//! Getting around: the quick switcher, command palette, vault search and backlinks.

use super::*;

pub fn scene_quick_switcher(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.open_note(Path::new("Welcome.md"), None);
    s.palette.mode = Some(PaletteMode::QuickSwitcher);
    s.palette.query = TextEdit::new("rend");
    s.palette.selected = 0;
}

pub fn scene_command_palette(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.open_note(Path::new("Welcome.md"), None);
    s.palette.mode = Some(PaletteMode::CommandPalette);
    s.palette.query = TextEdit::new("reading");
    s.palette.selected = 0;
}

pub fn scene_vault_search(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.layout.sidebar_mode = SidebarMode::Search;
    s.vault_search.query = TextEdit::new("Rune");
    s.trigger_vault_search();
}

pub fn scene_backlinks(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.layout.backlinks_open = true;
    s.layout.inspector_tab = InspectorTab::Backlinks;
    s.open_note(Path::new("Architecture.md"), None);
    s.open_note(Path::new("Welcome.md"), None);
}

pub(super) const SCENES: &[Scene] = &[
    ("quick-switcher", scene_quick_switcher),
    ("command-palette", scene_command_palette),
    ("vault-search", scene_vault_search),
    ("backlinks", scene_backlinks),
];
