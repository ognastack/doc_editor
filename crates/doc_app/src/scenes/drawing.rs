//! The drawing window, and a drawing in a note.

use super::*;

/// The drawing window with a small sketch: boxes, arrows, an ellipse and pen strokes in a
/// few colours, the rectangle tool and blue chosen.
pub fn scene_drawing_window(s: &mut AppState) {
    use doc_ui::state::drawing::{Drawing, Item, PALETTE, PadTool, Tool};
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.open_note(Path::new("Welcome.md"), None);
    s.windows.registry = WindowRegistry::default();
    let shape = |tool: Tool, pts: &[[f32; 2]], color: usize, width: f32, fill: bool| {
        let mut it = Item::new(tool, pts[0], PALETTE[color].1, width, fill);
        for p in &pts[1..] {
            it.extend(*p);
        }
        it
    };
    let mut d = Drawing::default();
    // Three steps, left to right, with arrows between them.
    d.items.push(shape(
        Tool::Rect,
        &[[80.0, 220.0], [260.0, 330.0]],
        6,
        4.0,
        true,
    ));
    d.items.push(shape(
        Tool::Rect,
        &[[390.0, 220.0], [570.0, 330.0]],
        5,
        4.0,
        true,
    ));
    d.items.push(shape(
        Tool::Ellipse,
        &[[700.0, 205.0], [890.0, 345.0]],
        7,
        4.0,
        true,
    ));
    d.items.push(shape(
        Tool::Arrow,
        &[[270.0, 275.0], [380.0, 275.0]],
        0,
        4.0,
        false,
    ));
    d.items.push(shape(
        Tool::Arrow,
        &[[580.0, 275.0], [690.0, 275.0]],
        0,
        4.0,
        false,
    ));
    // A loop back underneath, drawn by hand.
    let mut back = Vec::new();
    for i in 0..=40 {
        let t = i as f32 / 40.0;
        let x = 795.0 - t * 625.0;
        let y = 360.0 + (t * std::f32::consts::PI).sin() * 110.0 + (t * 23.0).sin() * 2.0;
        back.push([x, y]);
    }
    d.items.push(shape(Tool::Pen, &back, 3, 4.0, false));
    d.items.push(shape(
        Tool::Arrow,
        &[[200.0, 380.0], [170.0, 345.0]],
        3,
        4.0,
        false,
    ));
    // A sun in the corner, and an underline.
    let mut sun = Vec::new();
    for i in 0..=48 {
        let a = i as f32 / 48.0 * std::f32::consts::TAU;
        sun.push([110.0 + 38.0 * a.cos(), 100.0 + 38.0 * a.sin()]);
    }
    d.items.push(shape(Tool::Pen, &sun, 4, 8.0, false));
    for i in 0..8 {
        let a = i as f32 / 8.0 * std::f32::consts::TAU;
        let (c, s2) = (a.cos(), a.sin());
        d.items.push(shape(
            Tool::Line,
            &[
                [110.0 + 52.0 * c, 100.0 + 52.0 * s2],
                [110.0 + 66.0 * c, 100.0 + 66.0 * s2],
            ],
            4,
            4.0,
            false,
        ));
    }
    d.items.push(shape(
        Tool::Line,
        &[[390.0, 120.0], [570.0, 120.0]],
        2,
        8.0,
        false,
    ));
    let key = s.show_drawing_unsaved(Path::new("Drawings/Plan sketch.svg"), d);
    s.set_drawing_tool(&key, PadTool::Draw(Tool::Rect));
    s.set_drawing_color(&key, PALETTE[6].1);
}

/// A drawing in a note: the sketch saved and linked under the Welcome note's intro, shown
/// in the preview. Runs on a copy of the demo vault (the drawing is a real file).
pub fn scene_drawing_in_note(s: &mut AppState) {
    scene_drawing_window(s);
    let Some(drawing) = s
        .windows
        .drawing_pads
        .values()
        .next()
        .map(|p| p.canvas.borrow().drawing.clone())
    else {
        return;
    };
    let Some(src) = find_demo_vault_dir() else {
        return;
    };
    // One fixed folder, emptied first, so runs leave one copy behind at most.
    let copy = std::env::temp_dir().join("doc-editor-drawing-scene");
    let _ = std::fs::remove_dir_all(&copy);
    if copy_dir(&src, &copy).is_err() {
        return;
    }
    s.windows.registry = WindowRegistry::default();
    s.windows.drawing_pads.clear();
    if let Ok(canonical) = std::fs::canonicalize(&copy) {
        s.kernel.config.set_vault_trusted(&canonical, true);
    }
    s.open_vault_path(copy);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = false;
    s.open_note(Path::new("Welcome.md"), None);
    let Ok(file) = s.kernel.create_drawing(&drawing) else {
        return;
    };
    if let Some(edit) = s.active_edit_mut() {
        let at = edit.text.find("\n\n> Plain").unwrap_or(0);
        let link = format!("\n\n![Drawing]({})", file.display()).replace(' ', "%20");
        let text = format!("{}{link}{}", &edit.text[..at], &edit.text[at..]);
        edit.replace_text_recorded(&text);
        edit.anchor = 0;
        edit.focus = 0;
    }
    s.on_active_buffer_changed();
}

pub(super) const SCENES: &[Scene] = &[
    ("drawing-window", scene_drawing_window),
    ("drawing-in-note", scene_drawing_in_note),
];
