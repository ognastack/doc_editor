//! The diagram window.

use super::*;

/// The diagram window on the demo vault's architecture diagram, beside its live drawing.
pub fn scene_diagram_window(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.open_note(Path::new("Architecture.md"), None);
    s.windows.registry = WindowRegistry::default();
    s.open_diagram_window(Path::new("Architecture.md"), 0);
}

/// The diagram window after adding a decision and a step from the Add row.
pub fn scene_diagram_window_items(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.open_note(Path::new("Architecture.md"), None);
    s.windows.registry = WindowRegistry::default();
    if let Some(key) = s.open_diagram_window(Path::new("Architecture.md"), 0) {
        s.apply_diagram_template(&key, 0);
        if let Some(edit) = s.diagram_edit_mut(&key) {
            edit.focus = edit.text.len();
            edit.anchor = edit.focus;
        }
        s.add_diagram_item(&key, 5);
        s.add_diagram_item(&key, 2);
    }
}

/// The diagram window with the Bar Chart template and a line series added over it.
pub fn scene_diagram_window_chart(s: &mut AppState) {
    scene_diagram_window(s);
    let key = s.windows.registry.entries()[0].key.clone();
    let bar = AppState::diagram_template_named("Bar Chart").unwrap_or(0);
    s.apply_diagram_template(&key, bar);
    if let Some(edit) = s.diagram_edit_mut(&key) {
        edit.text.push_str("\n    line [40, 58, 85, 104]");
        edit.focus = edit.text.len();
        edit.anchor = edit.focus;
    }
}

/// The diagram window with the Quadrant template, in light.
pub fn scene_diagram_window_quadrant(s: &mut AppState) {
    scene_diagram_window(s);
    s.kernel.config.appearance.mode = ThemeMode::Light.into();
    let key = s.windows.registry.entries()[0].key.clone();
    let quadrant = AppState::diagram_template_named("Quadrant").unwrap_or(0);
    s.apply_diagram_template(&key, quadrant);
}

/// The diagram window with a source that can't be drawn: it says why.
pub fn scene_diagram_window_error(s: &mut AppState) {
    scene_diagram_window(s);
    let key = s.windows.registry.entries()[0].key.clone();
    if let Some(edit) = s.diagram_edit_mut(&key) {
        edit.text = "kanban\n  Todo\n    Write the plan".into();
    }
}

/// The diagram window after a template was picked (a sequence diagram), in light.
pub fn scene_diagram_window_light(s: &mut AppState) {
    scene_diagram_window(s);
    s.kernel.config.appearance.mode = ThemeMode::Light.into();
    let key = s.windows.registry.entries()[0].key.clone();
    s.apply_diagram_template(&key, 1);
}

pub(super) const SCENES: &[Scene] = &[
    ("diagram-window", scene_diagram_window),
    ("diagram-window-error", scene_diagram_window_error),
    ("diagram-window-items", scene_diagram_window_items),
    ("diagram-window-chart", scene_diagram_window_chart),
    ("diagram-window-quadrant", scene_diagram_window_quadrant),
    ("diagram-window-light", scene_diagram_window_light),
];
