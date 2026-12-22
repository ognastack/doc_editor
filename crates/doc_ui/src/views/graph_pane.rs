//! The local graph tab: the open note, what it links to and what links to it, drawn as dots
//! and lines. Hover lights up a node's neighbours; click opens; drag pans or moves a node;
//! scroll pans; pinch or Cmd/Ctrl+scroll zooms.

use doc_kernel::{GraphEdgeKind, GraphNodeKind};
use rune::{Color, El, LineCap, Phase, Shape, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};

use crate::icons;
use crate::state::AppState;
use crate::theme::EditorTheme;

/// Key of the graph's drawing area.
pub const GRAPH_CANVAS_KEY: &str = "graph-canvas";
/// With up to this many nodes every label shows; above it, only the open note's and those
/// around the node under the pointer.
const ALL_LABELS_UP_TO: usize = 30;
const LABEL_CHARS: usize = 28;
/// The footer under the canvas: name, kind and address of the node pointed at.
const FOOTER_HEIGHT: f32 = 58.0;

/// One node as the drawing needs it.
#[derive(Clone, Copy)]
struct DrawNode {
    pos: [f32; 2],
    radius: f32,
    kind: GraphNodeKind,
    color: Color,
    lit: bool,
    center: bool,
}

pub fn graph_view(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let panel = &s.graph_panel;

    let depth_button = |depth: usize, label: &'static str| {
        let active = panel.depth == depth;
        Button::new(label)
            .variant(if active {
                ButtonVariant::Neutral
            } else {
                ButtonVariant::Ghost
            })
            .control_size(ControlSize::Small)
            .on_press(move |s: &mut AppState| s.set_graph_depth(depth))
            .build(k)
            .key(format!("graph-depth-{depth}"))
    };
    let toolbar = row()
        .key("graph-toolbar")
        .w_full()
        .px(8.0)
        .py(6.0)
        .gap(4.0)
        .center_y()
        .child(depth_button(1, "1 step"))
        .child(depth_button(2, "2 steps"))
        .child(row().grow(1.0))
        .child(
            Button::new("Fit")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.graph_panel.reset_view())
                .build(k)
                .key("graph-reset-view"),
        );

    if s.active_buffer().is_none() {
        return col()
            .key("graph-pane")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(toolbar)
            .child(
                col().w_full().padding(16.0).child(
                    text("Open a note to see how it connects")
                        .font(k.ty.text_small)
                        .color(c.text_faint),
                ),
            );
    }

    let colors = NodeColors {
        note: theme.accent,
        source: c.success.icon,
        missing: theme.wikilink_missing,
        site: c.warning.icon,
        tag: c.text_muted,
        edge: c.border_base,
        bg: theme.sidebar_bg,
    };
    let focus = panel.focus();
    let lit_set: Option<Vec<usize>> = focus.map(|f| {
        let mut v = panel.adjacency.get(f).cloned().unwrap_or_default();
        v.push(f);
        v
    });
    let is_lit = |i: usize| lit_set.as_ref().is_none_or(|v| v.contains(&i));
    let nodes: Vec<DrawNode> = panel
        .graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| DrawNode {
            pos: panel.layout.position(i),
            radius: panel.radius(i),
            kind: n.kind,
            color: colors.of(n.kind),
            lit: is_lit(i),
            center: n.path.is_some()
                && n.path.as_deref() == s.active_buffer().map(|b| b.rel_path.as_path()),
        })
        .collect();
    let edges: Vec<(usize, usize, GraphEdgeKind, bool)> = panel
        .graph
        .edges
        .iter()
        .map(|e| {
            let touches = focus.is_some_and(|f| e.from == f || e.to == f);
            (e.from, e.to, e.kind, touches)
        })
        .collect();
    let (pan, zoom, dimmed) = (panel.pan, panel.zoom, focus.is_some());
    let size_cell = panel.canvas_size.clone();
    let accent = theme.accent;

    let mut canvas = col()
        .key(GRAPH_CANVAS_KEY)
        .w_full()
        .grow(1.0)
        .min_h(120.0)
        .clip_rounded(0.0)
        .shape_with_rev(panel.rev.clone(), move |size, _scale, shape| {
            size_cell.set(size);
            draw(
                shape, size, pan, zoom, &nodes, &edges, dimmed, &colors, accent,
            )
        })
        .on_pointer_move_local(|s: &mut AppState, ev: rune::PointerEvent, _tx: &mut Tx| {
            s.graph_panel.canvas_size.set([ev.w, ev.h]);
            s.graph_hover(Some(([ev.x, ev.y], [ev.w, ev.h])));
        })
        .on_hover_change(|s: &mut AppState, inside: bool, _tx: &mut Tx| {
            if !inside {
                s.graph_hover(None);
            }
        })
        .on_drag(|s: &mut AppState, d: &mut rune::Drag, tx: &mut Tx| {
            let (at, size) = ([d.x, d.y], [d.w, d.h]);
            match d.phase {
                Phase::Down => {
                    if d.clicks == 2 {
                        s.graph_unpin_at(at, size);
                    } else {
                        s.graph_press(at, size);
                    }
                }
                Phase::Move => s.graph_drag(at, [d.dx, d.dy], size),
                Phase::Up => s.graph_release([d.dx, d.dy], tx),
            }
        })
        .on_wheel(|s: &mut AppState, ev: rune::WheelEvent, _tx: &mut Tx| {
            let panel = &mut s.graph_panel;
            panel.auto_fit = false;
            panel.pan = [panel.pan[0] + ev.dx, panel.pan[1] + ev.dy];
            panel.redraw();
            true
        })
        .on_magnify(|s: &mut AppState, ev: rune::MagnifyEvent, _tx: &mut Tx| {
            let size = s.graph_panel.canvas_size.get();
            s.graph_panel.zoom_about(1.0 + ev.delta, [ev.x, ev.y], size);
            true
        });

    // Labels: text placed from the canvas's middle, so they need no size.
    let center_idx = panel
        .graph
        .nodes
        .iter()
        .position(|n| n.path.as_deref() == s.active_buffer().map(|b| b.rel_path.as_path()));
    let many = panel.graph.nodes.len() > ALL_LABELS_UP_TO;
    for (i, node) in panel.graph.nodes.iter().enumerate() {
        let wanted = if many {
            Some(i) == center_idx || lit_set.as_ref().is_some_and(|v| v.contains(&i))
        } else {
            true
        };
        if !wanted {
            continue;
        }
        let p = panel.layout.position(i);
        let r = panel.radius(i) * zoom.sqrt();
        let label: String = if node.label.chars().count() > LABEL_CHARS {
            let cut: String = node.label.chars().take(LABEL_CHARS - 1).collect();
            format!("{cut}…")
        } else {
            node.label.clone()
        };
        let strong = Some(i) == focus || Some(i) == center_idx;
        canvas = canvas.child(
            text(label)
                .key(format!("graph-label-{i}"))
                .font(if strong {
                    k.ty.small_medium
                } else {
                    k.ty.small
                })
                .color(if is_lit(i) {
                    if strong { c.text_base } else { c.text_muted }
                } else {
                    c.text_faint.alpha(0.5)
                })
                .absolute_frac(0.5, 0.5)
                .offset(pan[0] + p[0] * zoom + r + 3.0, pan[1] + p[1] * zoom - 7.0),
        );
    }

    // The footer always takes its room, so the canvas (and every node) doesn't move when it
    // starts saying something.
    col()
        .key("graph-pane")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(toolbar)
        .child(canvas)
        .child(node_footer(s, focus, theme))
}

/// What the node under the pointer (or the chosen one) is, under the canvas.
fn node_footer(s: &AppState, idx: Option<usize>, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let frame = col()
        .key("graph-footer")
        .w_full()
        .h(FOOTER_HEIGHT)
        .px(10.0)
        .py(6.0)
        .gap(2.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], c.border_muted);
    let Some(node) = idx.and_then(|i| s.graph_panel.graph.nodes.get(i)) else {
        return frame.child(
            text("Point at a dot to see what it is. Click to open; drag to move.")
                .font(k.ty.small)
                .color(c.text_faint)
                .wrap(),
        );
    };
    let (what, detail) = match node.kind {
        GraphNodeKind::Note => ("Note", node.path.as_ref().map(|p| p.display().to_string())),
        GraphNodeKind::Source => ("Source", node.url.clone()),
        GraphNodeKind::MissingNote => ("Not written yet: click to create", None),
        GraphNodeKind::Site => (
            if s.graph_panel.filter.expanded_sites.contains(&node.label) {
                "Website: click to group its links"
            } else {
                "Website: click to show its links"
            },
            None,
        ),
        GraphNodeKind::WebLink => ("Web link", node.url.clone()),
        GraphNodeKind::Tag => ("Tag", None),
    };
    let mut footer = frame
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(icon(&icons::GRAPH, 11.0).color(c.icon_muted))
                .child(
                    text(node.label.clone())
                        .font(k.ty.ui_medium)
                        .color(c.text_base)
                        .truncate(),
                ),
        )
        .child(text(what).font(k.ty.small).color(c.text_faint));
    if let Some(d) = detail {
        footer = footer.child(text(d).font(k.ty.small).color(c.text_muted).truncate());
    }
    footer
}

#[derive(Clone, Copy)]
struct NodeColors {
    note: Color,
    source: Color,
    missing: Color,
    site: Color,
    tag: Color,
    edge: Color,
    bg: Color,
}

impl NodeColors {
    fn of(&self, kind: GraphNodeKind) -> Color {
        match kind {
            GraphNodeKind::Note => self.note,
            GraphNodeKind::Source => self.source,
            GraphNodeKind::MissingNote => self.missing,
            GraphNodeKind::Site | GraphNodeKind::WebLink => self.site,
            GraphNodeKind::Tag => self.tag,
        }
    }
}

fn circle(shape: Shape, c: [f32; 2], r: f32, color: Color) -> Shape {
    shape.rounded_rect([c[0] - r, c[1] - r, 2.0 * r, 2.0 * r], r, color)
}

#[allow(clippy::too_many_arguments)]
fn draw(
    mut shape: Shape,
    size: [f32; 2],
    pan: [f32; 2],
    zoom: f32,
    nodes: &[DrawNode],
    edges: &[(usize, usize, GraphEdgeKind, bool)],
    dimmed: bool,
    colors: &NodeColors,
    accent: Color,
) -> Shape {
    let at = |p: [f32; 2]| {
        [
            size[0] / 2.0 + pan[0] + p[0] * zoom,
            size[1] / 2.0 + pan[1] + p[1] * zoom,
        ]
    };
    let node_scale = zoom.sqrt();
    for &(a, b, kind, touches) in edges {
        let (Some(na), Some(nb)) = (nodes.get(a), nodes.get(b)) else {
            continue;
        };
        let base = match kind {
            GraphEdgeKind::Tagged | GraphEdgeKind::Web => colors.edge.alpha(0.55),
            _ => colors.edge,
        };
        let color = if touches {
            accent.alpha(0.8)
        } else if dimmed {
            base.alpha(0.25)
        } else {
            base
        };
        let width = if touches { 1.6 } else { 1.0 };
        shape = shape.line(at(na.pos), at(nb.pos), width, LineCap::Round, color);
    }
    for n in nodes {
        let p = at(n.pos);
        let r = n.radius * node_scale;
        let color = if n.lit || !dimmed {
            n.color
        } else {
            n.color.alpha(0.25)
        };
        if n.center {
            shape = circle(shape, p, r + 3.5, accent.alpha(0.35));
        }
        shape = match n.kind {
            GraphNodeKind::Note => circle(shape, p, r, color),
            GraphNodeKind::Source => {
                let s = circle(shape, p, r + 1.5, color);
                let s = circle(s, p, r, colors.bg);
                circle(s, p, r - 1.5, color)
            }
            GraphNodeKind::MissingNote => {
                let s = circle(shape, p, r, color.alpha(color.a * 0.8));
                circle(s, p, (r - 1.6).max(1.0), colors.bg)
            }
            GraphNodeKind::Site | GraphNodeKind::WebLink => {
                shape.rounded_rect([p[0] - r, p[1] - r, 2.0 * r, 2.0 * r], r * 0.3, color)
            }
            GraphNodeKind::Tag => shape.fill(
                vec![
                    [p[0], p[1] - r * 1.2],
                    [p[0] + r * 1.2, p[1]],
                    [p[0], p[1] + r * 1.2],
                    [p[0] - r * 1.2, p[1]],
                ],
                color,
            ),
        };
    }
    shape
}
