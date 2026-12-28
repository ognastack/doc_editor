//! Extra windows: the probes, note viewers and note windows.

use super::*;

/// The demo vault with a probe window on Welcome.md (capture it with `--window win-1`).
pub fn scene_window_probe(s: &mut AppState) {
    vault_scene_base(s);
    // Start from no windows, so the probe is `win-1` whatever the user's last vault restored.
    s.windows.registry = WindowRegistry::default();
    s.open_window(WindowContent::Probe {
        label: "Probe window".into(),
        note: Some("Welcome.md".into()),
    });
}

/// The probe window with a modal open. Modals are drawn in the window with focus; in a
/// headless run that is the window being captured, so `--window win-1` shows the modal in
/// the probe window and a capture of the main window shows it there.
pub fn scene_window_probe_modal(s: &mut AppState) {
    scene_window_probe(s);
    s.plugin_manager_open = true;
}

/// The probe window with the command palette open; capture small with `--window win-1`.
pub fn scene_window_probe_palette(s: &mut AppState) {
    scene_window_probe(s);
    s.palette.mode = Some(PaletteMode::CommandPalette);
    s.palette.query = TextEdit::new("");
    s.palette.selected = 0;
}

/// The probe window with the New Vault dialog open; capture small with `--window win-1`.
pub fn scene_window_probe_new_vault(s: &mut AppState) {
    scene_window_probe(s);
    s.open_new_vault_dialog();
    s.set_new_vault_parent(std::path::PathBuf::from("/Users/you/Documents/Doc Editor"));
    if let Some(dialog) = &mut s.dialogs.new_vault {
        dialog.name = TextEdit::new("Thesis");
    }
}

/// An editor window on a note with no open tab, in Split; capture with `--window win-1`.
pub fn scene_note_viewer(s: &mut AppState) {
    vault_scene_base(s);
    s.windows.registry = WindowRegistry::default();
    s.open_note_window(Path::new("Design/Renderer.md"));
}

/// A viewer window on the note open in the active tab, in the light theme.
pub fn scene_note_viewer_light(s: &mut AppState) {
    vault_scene_base(s);
    s.kernel.config.appearance.mode = ThemeMode::Light.into();
    s.windows.registry = WindowRegistry::default();
    s.open_note_window(Path::new("Welcome.md"));
}

/// A note in its own window, in Split mode, with the formatting toolbar; the cursor is on a
/// heading, so H1 shows as on. Capture with `--window win-1`.
pub fn scene_note_window_toolbar(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.open_note(Path::new("Welcome.md"), None);
    s.windows.registry = WindowRegistry::default();
    if let Some(key) = s.open_note_window(Path::new("Welcome.md")) {
        s.sync_window_editors();
        s.set_window_mode(&key, ViewMode::Split);
        if let Some(edit) = s.window_edit_mut(&key) {
            edit.anchor = 4;
            edit.focus = 4;
        }
    }
}

pub(super) const SCENES: &[Scene] = &[
    ("window-probe", scene_window_probe),
    ("window-probe-modal", scene_window_probe_modal),
    ("window-probe-palette", scene_window_probe_palette),
    ("window-probe-new-vault", scene_window_probe_new_vault),
    ("note-viewer", scene_note_viewer),
    ("note-viewer-light", scene_note_viewer_light),
    ("note-window-toolbar", scene_note_window_toolbar),
];
