//! The Prism theme: frosted glass panes and overlays over a gradient page. Each scene is drawn
//! in both modes (`--light` for the light one in screenshots), and `prism-reduced` shows it
//! with the system asking to reduce transparency (`--prefer reduce-transparency`; the parity
//! test asks for it too).

use super::*;

/// Prism's id.
pub(crate) const PRISM: &str = "builtin:prism";

/// `setup`, then drawn in Prism.
fn in_prism(s: &mut AppState, setup: fn(&mut AppState)) {
    setup(s);
    s.kernel.config.appearance.theme = PRISM.to_owned();
    modern::light_if_asked(s);
    s.theme_changed();
    s.status_message = None;
}

/// A note in Split, the sidebar beside it.
pub fn scene_prism_note(s: &mut AppState) {
    in_prism(s, editor::scene_split_dark);
}

/// A vault open with no note: the dashboard, its figures and chart in the accent's gradient.
pub fn scene_prism_dashboard(s: &mut AppState) {
    in_prism(s, modern::dashboard_base);
}

/// The agent pane beside a note.
pub fn scene_prism_agent(s: &mut AppState) {
    in_prism(s, agent::scene_agent_session);
}

/// The terminal open under the note.
pub fn scene_prism_terminal(s: &mut AppState) {
    in_prism(s, terminal::scene_terminal);
}

/// The command palette open over a note: glass over glass.
pub fn scene_prism_palette(s: &mut AppState) {
    in_prism(s, |s| {
        editor::scene_split_dark(s);
        s.palette.mode = Some(PaletteMode::CommandPalette);
        s.palette.query = TextEdit::new("");
        s.palette.selected = 0;
    });
}

/// A note in its own window (`--window win-1`): one glass card on the page.
pub fn scene_prism_note_window(s: &mut AppState) {
    in_prism(s, windows::scene_note_viewer);
}

/// The Appearance window (`--window win-1`) with Prism chosen.
pub fn scene_prism_appearance(s: &mut AppState) {
    appearance::themed_base(s, "good", ThemeMode::Dark);
    s.select_theme(PRISM);
    modern::light_if_asked(s);
    s.open_appearance();
    s.status_message = None;
}

/// The Customize window (`--window win-1`) on Prism, its Glass group open: the gradients
/// as text, and the window itself drawn opaque so its long lists stay readable.
pub fn scene_prism_customize(s: &mut AppState) {
    customize::customize_base(s, ThemeMode::Dark);
    s.select_theme(PRISM);
    s.open_customize();
    s.customize.group = Some("glass".into());
    s.status_message = None;
}

/// The note with the system asking to reduce transparency: the page flat, the panes and the
/// palette over them opaque. Snap it with `--prefer reduce-transparency`; the parity test
/// sets it for this scene (`REDUCED_TRANSPARENCY`).
pub fn scene_prism_reduced(s: &mut AppState) {
    scene_prism_palette(s);
}

/// The scenes drawn with the system asking to reduce transparency.
#[cfg(all(test, target_os = "linux"))]
pub(crate) const REDUCED_TRANSPARENCY: &[&str] = &["prism-reduced"];

pub(super) const SCENES: &[Scene] = &[
    ("prism-note", scene_prism_note),
    ("prism-dashboard", scene_prism_dashboard),
    ("prism-agent", scene_prism_agent),
    ("prism-terminal", scene_prism_terminal),
    ("prism-palette", scene_prism_palette),
    ("prism-note-window", scene_prism_note_window),
    ("prism-appearance", scene_prism_appearance),
    ("prism-customize", scene_prism_customize),
    ("prism-reduced", scene_prism_reduced),
];
