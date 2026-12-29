//! The Modern theme: card panes on a tinted page, its dashboard, and every kind of pane and
//! window in it; and the Panes choice turning cards on under Classic and off under Modern.

use super::*;

/// `setup`, then drawn in Modern (in the light mode with `--light`, for screenshots; the
/// parity test draws every scene in both modes).
fn in_modern(s: &mut AppState, setup: fn(&mut AppState)) {
    setup(s);
    s.kernel.config.appearance.theme = MODERN.to_owned();
    light_if_asked(s);
    s.theme_changed();
    s.status_message = None;
}

/// The light mode when the app was started with `--light`.
pub(super) fn light_if_asked(s: &mut AppState) {
    if rune::extra_args().iter().any(|a| a == "--light") {
        s.kernel.config.appearance.mode = ThemeMode::Light.into();
    }
}

/// A note in Split, the sidebar beside it.
pub fn scene_modern_note(s: &mut AppState) {
    in_modern(s, editor::scene_split_dark);
}

/// The demo vault with every tab closed, its notes' times pinned to a fixed clock (so "Last
/// edited" and the activity chart read the same on every run).
pub(super) fn dashboard_base(s: &mut AppState) {
    load_demo_vault(s);
    dashboard_base_after_load(s);
}

/// [`dashboard_base`] on a vault already open.
fn dashboard_base_after_load(s: &mut AppState) {
    seed_recent_vaults(s);
    s.layout.sidebar_open = true;
    s.layout.sidebar_mode = SidebarMode::Files;
    s.layout.backlinks_open = false;
    let tabs: Vec<String> = s
        .kernel
        .buffers
        .tabs()
        .iter()
        .map(|t| t.id.clone())
        .collect();
    for id in tabs {
        s.close_tab(&id);
    }
    pin_note_times(
        s,
        &[
            ("Architecture.md", 2 * 60),
            ("Design/Renderer.md", 26 * 60),
            ("Tasks.md", 3 * 24 * 60 + 90),
            ("Welcome.md", 9 * 24 * 60),
        ],
    );
}

/// Fixes the clock at 16:40 on 26 December 2026 (UTC) and each note's time `minutes` before it.
fn pin_note_times(s: &mut AppState, notes: &[(&str, u64)]) {
    s.set_fixed_clock(2026, 12, 26, 16, 40);
    let now = std::time::SystemTime::from(s.activity_now());
    for (path, minutes) in notes {
        let at = now - std::time::Duration::from_secs(minutes * 60);
        s.kernel
            .index
            .set_note_modified(std::path::Path::new(path), Some(at));
    }
}

/// A vault open with no note: the dashboard of the vault's numbers, recent notes, quick
/// actions and the last two weeks' edits (the demo vault has no tags, so no tags card).
pub fn scene_modern_dashboard(s: &mut AppState) {
    in_modern(s, dashboard_base);
}

/// The dashboard of a vault with tags (a few notes added to the index): the Tags figure and
/// card, and a busier chart.
pub fn scene_modern_dashboard_tags(s: &mut AppState) {
    in_modern(s, |s| {
        dashboard_base(s);
        let extra = [
            (
                "Ideas/Roadmap.md",
                "# Roadmap\n#planning #product [[Tasks]]",
                30,
            ),
            ("Ideas/Pricing.md", "# Pricing\n#product #research", 5 * 60),
            (
                "Journal/Monday.md",
                "# Monday\n#journal #planning",
                2 * 24 * 60,
            ),
            ("Journal/Friday.md", "# Friday\n#journal", 6 * 24 * 60),
            (
                "Research/Notes.md",
                "# Notes\n#research #reading",
                11 * 24 * 60,
            ),
        ];
        let mut times: Vec<(&str, u64)> = Vec::new();
        for (path, text, minutes) in extra {
            s.kernel.index.upsert_note(path.into(), text);
            times.push((path, minutes));
        }
        pin_note_times(s, &times);
        // The demo notes' times again: pinning only moves the notes named.
        pin_note_times(
            s,
            &[
                ("Architecture.md", 2 * 60),
                ("Design/Renderer.md", 26 * 60),
                ("Tasks.md", 3 * 24 * 60 + 90),
                ("Welcome.md", 9 * 24 * 60),
            ],
        );
    });
}

/// The dashboard over a vault that asks for plugin trust: the banner as a card of its own.
pub fn scene_modern_dashboard_banner(s: &mut AppState) {
    in_modern(s, |s| {
        load_demo_vault_with_trust(s, false);
        dashboard_base_after_load(s);
    });
}

/// No vault open: the welcome screen in Modern.
pub fn scene_modern_welcome(s: &mut AppState) {
    in_modern(s, editor::scene_welcome);
}

/// The agent pane beside a note.
pub fn scene_modern_agent(s: &mut AppState) {
    in_modern(s, agent::scene_agent_session);
}

/// The terminal open under the note.
pub fn scene_modern_terminal(s: &mut AppState) {
    in_modern(s, terminal::scene_terminal);
}

/// The graph of the open note in the inspector.
pub fn scene_modern_graph(s: &mut AppState) {
    in_modern(s, graph::scene_graph_local);
}

/// A note in its own window (`--window win-1`): one card on the page.
pub fn scene_modern_note_window(s: &mut AppState) {
    in_modern(s, windows::scene_note_viewer);
}

/// A diagram's window (`--window win-1`).
pub fn scene_modern_diagram_window(s: &mut AppState) {
    in_modern(s, diagrams::scene_diagram_window);
}

/// A drawing's window (`--window win-1`).
pub fn scene_modern_drawing_window(s: &mut AppState) {
    in_modern(s, drawing::scene_drawing_window);
}

/// The Review Agent Changes window (`--window win-1`).
pub fn scene_modern_review_window(s: &mut AppState) {
    in_modern(s, agent::scene_agent_review);
}

/// The Appearance window (`--window win-1`) with Modern chosen.
pub fn scene_modern_appearance(s: &mut AppState) {
    appearance::themed_base(s, "good", ThemeMode::Dark);
    s.select_theme(MODERN);
    light_if_asked(s);
    s.open_appearance();
    s.status_message = None;
}

/// Classic with Panes set to Cards: Classic's colours in card panes.
pub fn scene_classic_cards(s: &mut AppState) {
    editor::scene_split_dark(s);
    s.set_panes(doc_storage::config::PaneChoice::Cards);
    light_if_asked(s);
    s.status_message = None;
}

/// Modern with Panes set to Flat: Modern's colours and shapes, edge to edge.
pub fn scene_modern_flat(s: &mut AppState) {
    in_modern(s, editor::scene_split_dark);
    s.set_panes(doc_storage::config::PaneChoice::Flat);
}

/// The Appearance window (`--window win-1`) under Classic with Panes set to Cards.
pub fn scene_appearance_panes_cards(s: &mut AppState) {
    appearance::themed_base(s, "good", ThemeMode::Dark);
    s.set_panes(doc_storage::config::PaneChoice::Cards);
    light_if_asked(s);
    s.open_appearance();
}

pub(super) const SCENES: &[Scene] = &[
    ("modern-note", scene_modern_note),
    ("modern-dashboard", scene_modern_dashboard),
    ("modern-dashboard-tags", scene_modern_dashboard_tags),
    ("modern-dashboard-banner", scene_modern_dashboard_banner),
    ("modern-welcome", scene_modern_welcome),
    ("modern-agent", scene_modern_agent),
    ("modern-terminal", scene_modern_terminal),
    ("modern-graph", scene_modern_graph),
    ("modern-note-window", scene_modern_note_window),
    ("modern-diagram-window", scene_modern_diagram_window),
    ("modern-drawing-window", scene_modern_drawing_window),
    ("modern-review-window", scene_modern_review_window),
    ("modern-appearance", scene_modern_appearance),
    ("classic-cards", scene_classic_cards),
    ("modern-flat", scene_modern_flat),
    ("appearance-panes-cards", scene_appearance_panes_cards),
];
