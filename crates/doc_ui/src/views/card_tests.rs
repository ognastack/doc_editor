//! Card panes in every shape the window and the Appearance choices give them: the sidebar
//! hidden, the inspector closed, compact, sharp, and the smallest window with every pane open.

use doc_storage::config::{AppConfig, CornerChoice, DensityChoice};
use rune::{ElementInfo, Env, Runtime};
use std::path::Path;

use crate::state::AppState;

/// The app on a small vault with a note open, in Modern, `size` big.
fn app(
    size: (f32, f32),
    setup: impl FnOnce(&mut AppState),
) -> (tempfile::TempDir, Runtime<AppState>) {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(dir.path().join("One.md"), "# One\nfirst words [[Two]]").unwrap();
    std::fs::write(dir.path().join("Two.md"), "# Two\nmore words [[One]]").unwrap();
    let mut config = AppConfig::default();
    config.appearance.theme = doc_theme::MODERN_ID.to_owned();
    let mut s = AppState::with_config(config, Box::new(doc_kernel::NoopPluginRuntime));
    s.persist_enabled = false;
    s.open_vault_path(dir.path().to_path_buf());
    s.open_note(Path::new("One.md"), None);
    setup(&mut s);
    let mut rt = Runtime::new(s, crate::views::shell::app_view, size, Env::default());
    for i in 0..4 {
        rt.frame(i as f64 * 0.016);
    }
    (dir, rt)
}

fn element(rt: &Runtime<AppState>, key: &str) -> Option<ElementInfo> {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
}

/// `key`'s box, which must be drawn, have room and lie inside the `size` window.
fn inside(rt: &Runtime<AppState>, key: &str, size: (f32, f32)) -> [f32; 4] {
    let e = element(rt, key).unwrap_or_else(|| panic!("no {key}"));
    let [x, y, w, h] = e.rect;
    assert!(w > 1.0 && h > 1.0, "{key} has no room: {:?}", e.rect);
    let slack = 0.5;
    assert!(
        x >= -slack && y >= -slack && x + w <= size.0 + slack && y + h <= size.1 + slack,
        "{key} runs out of the {size:?} window: {:?}",
        e.rect
    );
    e.rect
}

#[test]
fn cards_hold_with_the_sidebar_hidden_and_the_inspector_closed() {
    let size = (1200.0, 800.0);
    let (_dir, rt) = app(size, |s| {
        s.layout.sidebar_open = false;
        s.layout.backlinks_open = false;
    });
    assert!(rt.state.theme().cards());
    assert!(element(&rt, "left-sidebar").is_none());
    let editor = inside(&rt, "editor-pane", size);
    inside(&rt, "top-bar", size);
    inside(&rt, "status-bar", size);
    // The note's card keeps the gutter on both sides, and takes the rest of the width.
    let gutter = rt.state.theme().gutter();
    assert!(gutter > 0.0);
    assert!(editor[0] >= gutter - 0.5, "{editor:?}");
    let center = inside(&rt, "center-doc-area", size);
    assert!(
        center[0] + center[2] <= size.0 - gutter + 0.5,
        "{center:?} keeps the gutter on its right"
    );

    // The sidebar alone: its card and the note's sit side by side, a gutter apart.
    let (_dir, rt) = app(size, |s| s.layout.backlinks_open = false);
    let side = inside(&rt, "left-sidebar", size);
    let center = inside(&rt, "center-doc-area", size);
    assert!(
        side[0] + side[2] + gutter - 1.0 <= center[0],
        "{side:?} then {center:?}"
    );
}

#[test]
fn compact_cards_have_narrower_gutters_and_sharp_cards_tighter_corners() {
    let size = (1200.0, 800.0);
    let (_dir, regular) = app(size, |_| {});
    let (_dir, compact) = app(size, |s| s.set_density(Some(DensityChoice::Compact)));
    let (_dir, sharp) = app(size, |s| s.set_corners(CornerChoice::Sharp));
    let (r, c) = (
        regular.state.theme().gutter(),
        compact.state.theme().gutter(),
    );
    assert!(c > 0.0 && c < r, "compact {c}, regular {r}");
    for rt in [&regular, &compact, &sharp] {
        inside(rt, "left-sidebar", size);
        inside(rt, "editor-pane", size);
    }
    let round = element(&regular, "left-sidebar").unwrap().radius;
    let square = element(&sharp, "left-sidebar").unwrap().radius;
    // Sharp corners are the theme's at a fraction of their radius.
    assert!(round > 0.0, "{round}");
    assert!(square < round * 0.6, "sharp {square}, theme's {round}");
    assert_eq!(square, sharp.state.theme().t.panel.card_radius);
}

/// The smallest window the app opens at, with the sidebar and the inspector open: every card
/// still fits, in order, with room for the note.
#[test]
fn the_smallest_window_fits_the_sidebar_the_note_and_the_inspector() {
    let size = (760.0, 520.0);
    let (_dir, rt) = app(size, |s| {
        s.layout.sidebar_open = true;
        s.layout.backlinks_open = true;
    });
    inside(&rt, "top-bar", size);
    inside(&rt, "status-bar", size);
    let side = inside(&rt, "left-sidebar", size);
    let center = inside(&rt, "center-doc-area", size);
    let inspector = inside(&rt, "inspector-tabs-header", size);
    assert!(side[0] + side[2] <= center[0] + 0.5, "{side:?} {center:?}");
    assert!(
        center[0] + center[2] <= inspector[0] + 0.5,
        "{center:?} {inspector:?}"
    );
    assert!(center[2] > 150.0, "the note keeps room: {center:?}");
    let editor = inside(&rt, "editor-pane", size);
    assert!(editor[3] > 200.0, "{editor:?}");
}
