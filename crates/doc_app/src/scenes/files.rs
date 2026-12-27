//! Vault files that aren't notes, shown in place of the editor.

use super::*;

/// A vault file that isn't a note, shown in place of the editor.
fn show_file(s: &mut AppState, path: &str) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.layout.backlinks_open = false;
    s.open_note(Path::new("Welcome.md"), None);
    s.open_file(Path::new(path));
}

pub fn scene_file_table(s: &mut AppState) {
    show_file(s, "Research/editors.csv");
}

pub fn scene_file_code(s: &mut AppState) {
    show_file(s, "Scripts/word_count.py");
}

pub fn scene_file_image(s: &mut AppState) {
    show_file(s, "Design/badge.svg");
}

pub(super) const SCENES: &[Scene] = &[
    ("file-table", scene_file_table),
    ("file-code", scene_file_code),
    ("file-image", scene_file_image),
];
