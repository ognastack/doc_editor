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
pub(super) fn themed_base(s: &mut AppState, dir: &str, mode: ThemeMode) {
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

/// The theme picker, as its command opens it (on the theme in use).
fn open_picker(s: &mut AppState) {
    s.palette.mode = Some(PaletteMode::ThemePicker);
    s.palette.query = TextEdit::new("");
    s.theme_picker_opened();
}

/// The theme picker with "Round" highlighted: the whole app is drawn in it until Enter.
pub fn scene_palette_themes(s: &mut AppState) {
    themed_base(s, "good", ThemeMode::Dark);
    open_picker(s);
    while s.look.picker_highlight.as_deref() != Some("user:round") {
        s.palette.selected += 1;
        s.theme_picker_moved();
    }
}

/// The theme picker with a query no theme matches: nothing is previewed.
pub fn scene_palette_themes_none(s: &mut AppState) {
    themed_base(s, "good", ThemeMode::Dark);
    open_picker(s);
    s.palette.query = TextEdit::new("nothing like this");
    s.theme_picker_query_changed();
}

/// A user theme in use: big round corners and a teal accent.
pub fn scene_user_theme(s: &mut AppState) {
    themed_base(s, "good", ThemeMode::Dark);
    s.select_theme("user:round");
    s.status_message = None;
}

/// The demo vault, with its theme read from the `vault` fixture (`allowed`: in use).
fn with_vault_theme(s: &mut AppState, allowed: bool) {
    themed_base(s, "good", ThemeMode::Dark);
    if allowed && let Some(root) = s.kernel.vault_root().map(Path::to_path_buf) {
        s.kernel
            .config
            .appearance
            .set_vault_theme_choice(&root, true);
    }
    s.look.sources.vault_root = Some(fixtures("vault"));
    s.look.sources.vault_allowed = allowed;
    s.look.registry.load(&s.look.sources);
    s.theme_changed();
}

/// A vault with its own theme: the banner asks before using it.
pub fn scene_vault_theme_banner(s: &mut AppState) {
    with_vault_theme(s, false);
}

/// The Appearance window while a vault's theme waits for an answer: the banner on top, and
/// the "Use this vault's theme" switch, off.
pub fn scene_appearance_banner(s: &mut AppState) {
    with_vault_theme(s, false);
    s.open_appearance();
}

/// A vault's own theme in use (its pink accent), after the user said yes.
pub fn scene_vault_theme_in_use(s: &mut AppState) {
    with_vault_theme(s, true);
}

pub(super) const SCENES: &[Scene] = &[
    ("appearance", scene_appearance),
    ("appearance-light", scene_appearance_light),
    ("appearance-diagnostics", scene_appearance_diagnostics),
    ("palette-themes", scene_palette_themes),
    ("user-theme", scene_user_theme),
    ("vault-theme-banner", scene_vault_theme_banner),
    ("appearance-banner", scene_appearance_banner),
    ("palette-themes-none", scene_palette_themes_none),
    ("vault-theme-in-use", scene_vault_theme_in_use),
];
