//! The Customize editor: a user theme's values by group, a search, a contrast warning, a
//! built-in theme that has to be copied first, a style snippet; and the theme picker with a
//! theme a plugin ships. The themes are copies of `theme_fixtures/good`, so edits never touch
//! the fixtures.

use super::*;

/// Whether screenshots asked for Modern (`--modern`): the user theme builds on it, and the
/// built-in theme shown is Modern. The parity test draws Classic.
fn modern_asked() -> bool {
    rune::extra_args().iter().any(|a| a == "--modern")
}

/// The demo vault in `mode`, reading themes from a fresh copy of the `good` fixtures.
pub(super) fn customize_base(s: &mut AppState, mode: ThemeMode) {
    vault_scene_base(s);
    s.kernel.config.appearance.mode = mode.into();
    super::modern::light_if_asked(s);
    let dir = scene_scratch_dir().join("customize-themes");
    let _ = std::fs::remove_dir_all(&dir);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/scenes/theme_fixtures/good");
    copy_dir(&fixtures, &dir).expect("copy the theme fixtures");
    if modern_asked() {
        let round = dir.join("themes/round.toml");
        let text = std::fs::read_to_string(&round).expect("the round fixture");
        let text = text.replace("builtin:classic", "builtin:modern");
        std::fs::write(&round, text).expect("write the round copy");
        s.kernel.config.appearance.theme = MODERN.to_owned();
    }
    s.use_theme_dir(Some(&dir));
    s.windows.registry = WindowRegistry::default();
}

/// The "Round" theme in use, with its editor open (`--window win-1`).
fn customize_round(s: &mut AppState) {
    customize_base(s, ThemeMode::Dark);
    s.select_theme("user:round");
    s.open_customize();
    s.status_message = None;
}

/// The rows group of a user theme: colours, numbers, and corners picked from the scale.
pub fn scene_customize(s: &mut AppState) {
    customize_round(s);
    s.customize.group = Some("row".into());
}

/// Searching by what values are for: "corner" finds every corner radius.
pub fn scene_customize_search(s: &mut AppState) {
    customize_round(s);
    s.customize.query = TextEdit::new("corner");
}

/// Muted text made too faint: its row, and the surfaces it sits on, say so.
pub fn scene_customize_contrast(s: &mut AppState) {
    customize_round(s);
    s.customize.group = Some("text".into());
    let faint = if s.customize_dark() {
        "#4a4a4a"
    } else {
        "#b4b4b4"
    };
    let _ = s.customize_set("text.muted", faint);
    s.customize_flush();
    s.status_message = None;
}

/// A built-in theme: its values are shown, and "Duplicate to edit" makes a copy.
pub fn scene_customize_builtin(s: &mut AppState) {
    customize_base(s, ThemeMode::Dark);
    s.open_customize();
    s.customize.group = Some("accent".into());
}

/// A style snippet: only what it sets is listed (and it can be switched on from here).
pub fn scene_customize_snippet(s: &mut AppState) {
    customize_round(s);
    s.customize_snippet(Some("tight-rows"));
}

/// A file changed on disk while edits waited to be written: "Keep mine" or "Take theirs".
pub fn scene_customize_conflict(s: &mut AppState) {
    customize_round(s);
    s.customize.group = Some("row".into());
    let _ = s.customize_set("row.radius", "3");
    let path = s.customize.session.as_ref().map(|x| x.path.clone());
    if let Some(path) = path {
        let theirs = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .replace("radius = ", "radius = 1");
        std::fs::write(&path, theirs).expect("change the theme on disk");
    }
    if let Some(session) = &mut s.customize.session {
        session.make_save_due();
    }
    s.customize_flush();
    s.status_message = None;
}

/// Plugin "Dusk Themes" shipping the theme "Dusk".
fn with_plugin_theme(s: &mut AppState) {
    let dusk = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/scenes/theme_fixtures/plugin/dusk.toml"),
    )
    .expect("the plugin theme fixture");
    s.kernel
        .plugin_look
        .set_themes(vec![doc_kernel::themes::PluginThemes {
            plugin_id: "dusk-themes".into(),
            plugin_name: "Dusk Themes".into(),
            themes: vec![("dusk".into(), dusk.into())],
        }]);
    s.sync_plugin_themes();
}

/// A plugin's theme in use: its values are shown, from the plugin, and copied to be edited.
pub fn scene_customize_plugin(s: &mut AppState) {
    customize_base(s, ThemeMode::Dark);
    with_plugin_theme(s);
    s.select_theme("plugin:dusk-themes/dusk");
    s.open_customize();
    s.customize.group = Some("accent".into());
    s.status_message = None;
}

/// The Appearance window with a plugin's theme among the cards, labelled with the plugin.
pub fn scene_appearance_plugin_theme(s: &mut AppState) {
    customize_base(s, ThemeMode::Dark);
    with_plugin_theme(s);
    s.open_appearance();
    s.status_message = None;
}

/// The theme picker listing a theme a plugin ships, by the plugin's name, highlighted.
pub fn scene_palette_themes_plugin(s: &mut AppState) {
    customize_base(s, ThemeMode::Dark);
    with_plugin_theme(s);
    s.palette.mode = Some(PaletteMode::ThemePicker);
    s.palette.query = TextEdit::new("");
    s.theme_picker_opened();
    while s.look.picker_highlight.as_deref() != Some("plugin:dusk-themes/dusk") {
        s.palette.selected += 1;
        s.theme_picker_moved();
    }
}

pub(super) const SCENES: &[Scene] = &[
    ("customize", scene_customize),
    ("customize-search", scene_customize_search),
    ("customize-contrast", scene_customize_contrast),
    ("customize-builtin", scene_customize_builtin),
    ("customize-snippet", scene_customize_snippet),
    ("customize-conflict", scene_customize_conflict),
    ("customize-plugin", scene_customize_plugin),
    ("appearance-plugin-theme", scene_appearance_plugin_theme),
    ("palette-themes-plugin", scene_palette_themes_plugin),
];
