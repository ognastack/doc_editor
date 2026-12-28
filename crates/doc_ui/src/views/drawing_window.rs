//! The drawing window: a toolbar (tools, colours, widths, fill, undo) over a canvas with the
//! drawing's page (see [`crate::state::drawing`]).

use std::path::Path;

use doc_markdown::drawing::{Item, PALETTE, Tool, WIDTHS, corners, parse_hex};
use rune::{Color, El, LineCap, Phase, Shape, Tx, col, row, text};
use rune_kit::{ControlSize, IconButton, IconButtonVariant};

use crate::icons;
use crate::state::AppState;
use crate::state::drawing::{PadCanvas, PadTool, page_fit};
use crate::style::{Styled, edges};
use crate::theme::EditorTheme;
use doc_theme::{R, Space};

/// Key of window `key`'s canvas.
pub fn drawing_canvas_key(key: &str) -> String {
    format!("drawing-canvas-{key}")
}

/// Key of a toolbar control in window `key`: `tool-pen`, `color-2`, `width-0`, `undo`…
pub fn drawing_control_key(key: &str, control: &str) -> String {
    format!("drawing-{control}-{key}")
}

pub fn drawing_window_view(s: &AppState, key: &str, file: &Path, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let Some(pad) = s.windows.drawing_pads.get(key) else {
        return col()
            .w_full()
            .h_full()
            .center()
            .fill(theme.editor_bg)
            .child(
                text(format!("Opening {}…", file.display()))
                    .font(k.ty.text_small)
                    .color(c.text_muted),
            );
    };
    if let Some(err) = &pad.error {
        return col()
            .w_full()
            .h_full()
            .center()
            .gap(theme.sp(Space::S3))
            .fill(theme.editor_bg)
            .child(text(err.clone()).font(k.ty.body).color(c.danger.fg).wrap())
            .child(
                text("Close the window and try again.")
                    .font(k.ty.text_small)
                    .color(c.text_muted),
            );
    }

    let mut bar = row()
        .key(format!("drawing-toolbar-{key}"))
        .w_full()
        .px(t.drawing.bar.padding_x)
        .py(t.drawing.bar.padding_y)
        .gap(t.drawing.bar.gap)
        .items_center()
        .fill(t.drawing.bar.fill)
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted);

    // Tools.
    let tools: [(PadTool, &'static rune::Icon, &str, &str); 6] = [
        (PadTool::Draw(Tool::Pen), &icons::DRAW_PEN, "Pen", "pen"),
        (PadTool::Draw(Tool::Line), &icons::DRAW_LINE, "Line", "line"),
        (
            PadTool::Draw(Tool::Arrow),
            &icons::DRAW_ARROW,
            "Arrow",
            "arrow",
        ),
        (
            PadTool::Draw(Tool::Rect),
            &icons::DRAW_RECT,
            "Rectangle",
            "rect",
        ),
        (
            PadTool::Draw(Tool::Ellipse),
            &icons::DRAW_ELLIPSE,
            "Ellipse",
            "ellipse",
        ),
        (
            PadTool::Eraser,
            &icons::DRAW_ERASER,
            "Eraser: click or drag over a shape to remove it",
            "eraser",
        ),
    ];
    for (tool, glyph, help, name) in tools {
        let wkey = key.to_owned();
        let on = pad.tool == tool;
        let plate = on && t.drawing.tool_plate;
        let button = IconButton::new(glyph)
            .variant(if plate {
                IconButtonVariant::Ghost
            } else if on {
                IconButtonVariant::Neutral
            } else {
                IconButtonVariant::GhostMuted
            })
            .control_size(ControlSize::Regular)
            .pressed(on)
            .label(help.split(':').next().unwrap_or(help))
            .help(help)
            .on_press(move |s: &mut AppState, _tx: &mut Tx| s.set_drawing_tool(&wkey, tool))
            .build(k)
            .key(drawing_control_key(key, &format!("tool-{name}")));
        bar = bar.child(if plate {
            // The same plate as the chosen line width's: plain to see on a dark bar.
            row()
                .radius(t.drawing.tool_radius)
                .fill(t.drawing.tool_on)
                .child(button)
        } else {
            button
        });
    }
    bar = bar.child(separator(theme));

    // Colours.
    for (i, (name, hex)) in PALETTE.iter().enumerate() {
        let wkey = key.to_owned();
        let on = pad.color == *hex && pad.tool != PadTool::Eraser;
        let swatch = row()
            .w(t.drawing.swatch)
            .h(t.drawing.swatch)
            .radius(t.radius.full)
            .fill(hex_color(hex))
            .border(
                if on {
                    t.drawing.swatch_chosen_border
                } else {
                    t.drawing.swatch_border
                },
                if on { c.text_base } else { c.border_muted },
            );
        let cell = row()
            .key(drawing_control_key(key, &format!("color-{i}")))
            .w(t.drawing.cell)
            .h(t.drawing.cell)
            .center()
            .radius(t.drawing.tool_radius)
            .label(format!("{name}{}", if on { " (chosen)" } else { "" }))
            .child(swatch);
        bar = bar.child(k.interactive(
            cell.on_press(move |s: &mut AppState, _tx: &mut Tx| s.set_drawing_color(&wkey, hex)),
        ));
    }
    bar = bar.child(separator(theme));

    // Widths: a short line as thick as each.
    for (i, (name, width)) in WIDTHS.iter().enumerate() {
        let wkey = key.to_owned();
        let on = (pad.width - width).abs() < 0.01;
        let sample = row()
            .w(t.drawing.sample_length)
            .h((width / 2.0 + 1.0).min(t.drawing.sample_max))
            .radius(t.drawing.sample_radius)
            .fill(if on { c.text_base } else { c.text_muted });
        let cell = row()
            .key(drawing_control_key(key, &format!("width-{i}")))
            .w(t.drawing.width_cell)
            .h(t.drawing.cell)
            .center()
            .radius(t.drawing.tool_radius)
            .fill(if on {
                t.drawing.tool_on
            } else {
                Color::TRANSPARENT
            })
            .label(format!("{name} line{}", if on { " (chosen)" } else { "" }))
            .child(sample);
        let width = *width;
        bar = bar.child(k.interactive(
            cell.on_press(move |s: &mut AppState, _tx: &mut Tx| s.set_drawing_width(&wkey, width)),
        ));
    }
    {
        let wkey = key.to_owned();
        bar = bar.child(
            IconButton::new(&icons::DRAW_FILL)
                .variant(if pad.fill {
                    IconButtonVariant::Neutral
                } else {
                    IconButtonVariant::GhostMuted
                })
                .control_size(ControlSize::Regular)
                .pressed(pad.fill)
                .label("Fill")
                .help("Fill rectangles and ellipses with a wash of their colour")
                .on_press(move |s: &mut AppState, _tx: &mut Tx| s.toggle_drawing_fill(&wkey))
                .build(k)
                .key(drawing_control_key(key, "fill")),
        );
    }
    bar = bar.child(row().grow(1.0));

    let action = |glyph: &'static rune::Icon,
                  label: &str,
                  help: &str,
                  name: &str,
                  enabled: bool,
                  f: fn(&mut AppState, &str)| {
        let wkey = key.to_owned();
        IconButton::new(glyph)
            .variant(IconButtonVariant::GhostMuted)
            .control_size(ControlSize::Regular)
            .disabled(!enabled)
            .label(label.to_owned())
            .help(help.to_owned())
            .on_press(move |s: &mut AppState, _tx: &mut Tx| f(s, &wkey))
            .build(k)
            .key(drawing_control_key(key, name))
    };
    bar = bar
        .child(action(
            &icons::UNDO,
            "Undo",
            "Undo (Cmd/Ctrl+Z)",
            "undo",
            pad.can_undo(),
            |s, k| s.drawing_undo(k),
        ))
        .child(action(
            &icons::REDO,
            "Redo",
            "Redo (Cmd/Ctrl+Shift+Z)",
            "redo",
            pad.can_redo(),
            |s, k| s.drawing_redo(k),
        ))
        .child(action(
            &icons::CLEAR,
            "Clear",
            "Clear the page",
            "clear",
            !pad.is_empty(),
            |s, k| s.drawing_clear(k),
        ));

    // The canvas.
    let live = pad.canvas.clone();
    let size_cell = pad.canvas_size.clone();
    let look = PageLook {
        desk: theme.editor_bg,
        edge: theme.t.drawing.page_edge,
        page: theme.t.drawing.page,
        page_radius: theme.t.drawing.page_radius,
        fill_alpha: theme.t.drawing.fill_alpha,
    };
    let wkey = key.to_owned();
    let canvas = col()
        .key(drawing_canvas_key(key))
        .w_full()
        .grow(1.0)
        .min_h(t.drawing.canvas_min_height)
        .clip_rounded(theme.radius(R::None))
        .label(format!("Drawing canvas for {}", file.display()))
        .shape_with_live(&pad.rev, move |size, _scale, shape| {
            size_cell.set(size);
            paint(shape, size, &live.borrow(), look)
        })
        .on_drag(move |s: &mut AppState, d: &mut rune::Drag, _tx: &mut Tx| {
            let (at, size) = ([d.x, d.y], [d.w, d.h]);
            match d.phase {
                Phase::Down => s.drawing_press(&wkey, at, size),
                Phase::Move => s.drawing_drag(&wkey, at, size),
                Phase::Up => s.drawing_release(&wkey, d.cancelled()),
            }
        });

    let footer = row()
        .w_full()
        .px(theme.sp(Space::S6))
        .py(theme.t.drawing.footer_padding_y)
        .fill(theme.sidebar_bg)
        .rule(edges::TOP, theme.hairline(), c.border_muted)
        .child(
            text(format!("{} · saved after every stroke", file.display()))
                .font(k.ty.text_small)
                .color(c.text_muted)
                .truncate(),
        );

    col()
        .key(format!("drawing-window-{key}"))
        .w_full()
        .h_full()
        .fill(theme.editor_bg)
        .child(bar)
        .child(canvas)
        .child(footer)
}

fn separator(theme: &EditorTheme) -> El {
    row()
        .w(theme.t.border_width)
        .h(theme.t.drawing.separator_height)
        .mx(theme.t.drawing.separator_margin)
        .fill(theme.t.toolbar.separator)
}

/// A `#rrggbb` colour (black when it isn't one).
pub fn hex_color(hex: &str) -> Color {
    let [r, g, b] = parse_hex(hex).unwrap_or([0x1f, 0x23, 0x28]);
    Color::srgb_u8(r, g, b) // style-ok: a colour the user picked for their drawing
}

/// The colours a drawing is shown with: the desk around the page, the page's edge, the page,
/// and how strongly filled shapes are tinted.
#[derive(Clone, Copy)]
struct PageLook {
    desk: Color,
    edge: Color,
    page: Color,
    page_radius: f32,
    fill_alpha: f32,
}

/// The desk, the page and its shapes, the stroke being drawn on top.
fn paint(mut shape: Shape, size: [f32; 2], canvas: &PadCanvas, look: PageLook) -> Shape {
    let d = &canvas.drawing;
    let (scale, origin) = page_fit(size, (d.width, d.height));
    let at = |p: [f32; 2]| [origin[0] + p[0] * scale, origin[1] + p[1] * scale];
    shape = shape.rect([0.0, 0.0, size[0], size[1]], look.desk);
    let page = [origin[0], origin[1], d.width * scale, d.height * scale];
    let edge = [page[0] - 1.0, page[1] - 1.0, page[2] + 2.0, page[3] + 2.0];
    if look.page_radius > 0.0 {
        shape = shape.rounded_rect(edge, look.page_radius + 1.0, look.edge);
        shape = shape.rounded_rect(page, look.page_radius, look.page);
    } else {
        shape = shape.rect(edge, look.edge);
        shape = shape.rect(page, look.page);
    }
    for item in d.items.iter().chain(canvas.current.iter()) {
        shape = paint_item(shape, item, &at, scale, look.fill_alpha);
    }
    shape
}

fn paint_item(
    mut shape: Shape,
    item: &Item,
    at: &impl Fn([f32; 2]) -> [f32; 2],
    scale: f32,
    fill_alpha: f32,
) -> Shape {
    let color = hex_color(&item.color);
    let width = (item.width * scale).max(0.75);
    let (a, b) = item.ends();
    match item.tool {
        Tool::Pen => {
            if item.points.len() == 1 {
                let p = at(a);
                let r = width / 2.0;
                return shape.rounded_rect([p[0] - r, p[1] - r, 2.0 * r, 2.0 * r], r, color);
            }
            let mut path = rune::Path::new().move_to(at(a));
            for (c, e) in item.smooth() {
                path = path.quad_to(at(c), at(e));
            }
            shape = shape.stroke_path(&path, width, LineCap::Round, color);
        }
        Tool::Line => {
            shape = shape.line(at(a), at(b), width, LineCap::Round, color);
        }
        Tool::Arrow => {
            shape = shape.line(at(a), at(b), width, LineCap::Round, color);
            if let Some((l, r)) = item.arrow_head() {
                let path = rune::Path::new()
                    .move_to(at(l))
                    .line_to(at(b))
                    .line_to(at(r));
                shape = shape.stroke_path(&path, width, LineCap::Round, color);
            }
        }
        Tool::Rect => {
            let (x0, y0, x1, y1) = corners(a, b);
            let path = rune::Path::new()
                .move_to(at([x0, y0]))
                .line_to(at([x1, y0]))
                .line_to(at([x1, y1]))
                .line_to(at([x0, y1]))
                .close();
            if item.fill {
                shape = shape.fill_path(&path, color.alpha(fill_alpha));
            }
            shape = shape.stroke_path(&path, width, LineCap::Round, color);
        }
        Tool::Ellipse => {
            let (x0, y0, x1, y1) = corners(a, b);
            let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
            let (rx, ry) = ((x1 - x0) / 2.0, (y1 - y0) / 2.0);
            let n = 72;
            let pts: Vec<[f32; 2]> = (0..n)
                .map(|i| {
                    let t = i as f32 / n as f32 * std::f32::consts::TAU;
                    at([cx + rx * t.cos(), cy + ry * t.sin()])
                })
                .collect();
            let path = rune::Path::new().polygon(pts);
            if item.fill {
                shape = shape.fill_path(&path, color.alpha(fill_alpha));
            }
            shape = shape.stroke_path(&path, width, LineCap::Round, color);
        }
    }
    shape
}
