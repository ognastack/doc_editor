//! Appearance: the settings window, the theme picker, a user theme in use and a vault's own
//! theme. The themes come from `theme_fixtures/` in this folder, never the user's.

use super::*;

/// A folder of theme fixtures (`good`, `broken`, `vault`).
fn fixtures(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/scenes/theme_fixtures")
        .join(name)
}

/// The demo vault in `mode`, with the themes from fixture folder `dir`.
fn themed_base(s: &mut AppState, dir: &str, mode: ThemeMode) {
    vault_scene_base(s);
    s.kernel.config.appearance.mode = mode.into();
    s.use_theme_dir(Some(&fixtures(dir)));
    s.windows.registry = WindowRegistry::default();
}

/// The Appearance window (capture with `--window win-1`): theme cards, choices, two style
/// snippets with one on, and no problems.
pub fn scene_appearance(s: &mut AppState) {
    themed_base(s, "good", ThemeMode::Dark);
    s.toggle_style("tight-rows");
    s.open_appearance();
}

/// The Appearance window in the light mode, with a custom accent typed in.
pub fn scene_appearance_light(s: &mut AppState) {
    themed_base(s, "good", ThemeMode::Light);
    let _ = s.set_accent(Some("#0e7490"));
    s.open_appearance();
}

/// The Appearance window listing what's wrong with broken theme files: a TOML error, a
/// misspelt key, a colour that isn't one, a name that doesn't exist and a theme that extends
/// itself; and a font field holding a font that isn't installed.
pub fn scene_appearance_diagnostics(s: &mut AppState) {
    themed_base(s, "broken", ThemeMode::Dark);
    s.select_theme("user:typos");
    s.open_appearance();
    s.look.drafts.ui_font = TextEdit::new("No Such Font");
    s.commit_appearance_field("ui_font");
}

/// The theme picker with "Round" highlighted: the whole app is drawn in it until Enter.
pub fn scene_palette_themes(s: &mut AppState) {
    themed_base(s, "good", ThemeMode::Dark);
    s.palette.mode = Some(PaletteMode::ThemePicker);
    s.palette.query = TextEdit::new("");
    s.palette.selected = s
        .theme_picker_items()
        .iter()
        .position(|c| c.id == "user:round")
        .unwrap_or(0);
}

/// A user theme in use: big round corners and a teal accent.
pub fn scene_user_theme(s: &mut AppState) {
    themed_base(s, "good", ThemeMode::Dark);
    s.select_theme("user:round");
    s.status_message = None;
}

/// The light mode of [`scene_user_theme`].
pub fn scene_user_theme_light(s: &mut AppState) {
    scene_user_theme(s);
    s.kernel.config.appearance.mode = ThemeMode::Light.into();
}

/// A vault with its own theme: the banner asks before using it.
pub fn scene_vault_theme_banner(s: &mut AppState) {
    themed_base(s, "good", ThemeMode::Dark);
    s.look.sources.vault_root = Some(fixtures("vault"));
    s.look.registry.load(&s.look.sources);
    s.theme_changed();
}

pub(super) const SCENES: &[Scene] = &[
    ("appearance", scene_appearance),
    ("appearance-light", scene_appearance_light),
    ("appearance-diagnostics", scene_appearance_diagnostics),
    ("palette-themes", scene_palette_themes),
    ("user-theme", scene_user_theme),
    ("user-theme-light", scene_user_theme_light),
    ("vault-theme-banner", scene_vault_theme_banner),
];
