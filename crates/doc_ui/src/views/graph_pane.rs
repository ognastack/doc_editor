//! The local graph tab: the open note, what it links to and what links to it, drawn as dots
//! and lines. Hover lights up a node's neighbours; click opens; drag pans or moves and pins a
//! node (Alt+click lets it go); scroll pans; pinch or Cmd/Ctrl+scroll zooms.

use doc_kernel::{GraphEdgeKind, GraphNodeKind};
use rune::{Color, El, LineCap, Phase, Shape, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, TextInput};

use crate::icons;
use crate::state::AppState;
use crate::state::graph::{GraphFilterKind, GraphPanel, GraphWhich, LiveView};
use crate::style::{Styled, edges};
use crate::theme::EditorTheme;
use doc_theme::{IconSize, R, Space};

/// Key of the graph's drawing area.
pub const GRAPH_CANVAS_KEY: &str = "graph-canvas";
const LABEL_CHARS: usize = 28;
/// In a crowded graph, how many of the pointed-at node's neighbours are named.
const NEIGHBOUR_LABELS: usize = 24;
/// In a crowded graph with nothing pointed at, how many of the biggest hubs are named.
const HUB_LABELS: usize = 12;

/// One node as the drawing needs it (its place comes from [`LiveView`]).
#[derive(Clone, Copy)]
struct DrawNode {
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
        .px(theme.t.graph.toolbar_padding_x)
        .py(theme.t.graph.toolbar_padding_y)
        .gap(theme.t.graph.toolbar_gap)
        .center_y()
        .child(depth_button(1, "1 step"))
        .child(depth_button(2, "2 steps"))
        .child(row().grow(1.0))
        .child(
            Button::new("Vault")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.open_vault_graph())
                .build(k)
                .key("graph-open-vault"),
        )
        .child(
            Button::new("Fit")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.graph_panel.reset_view())
                .build(k)
                .key("graph-reset-view"),
        );

    // Let pinned nodes go (Alt+click lets one go).
    let toolbar = if s.graph_has_pins(GraphWhich::Local) {
        toolbar.child(
            Button::new("Unpin")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.graph_unpin_all(GraphWhich::Local))
                .build(k)
                .key("graph-unpin-all"),
        )
    } else {
        toolbar
    };

    if s.active_buffer().is_none() {
        return col().key("graph-pane").w_full().grow(1.0).min_h(0.0).child(
            col().w_full().padding(theme.sp(Space::S8)).child(
                text("Open a note to see how it connects")
                    .font(k.ty.text_small)
                    .color(c.text_faint),
            ),
        );
    }

    graph_body(s, GraphWhich::Local, toolbar, theme)
}

/// The canvas, its labels and the footer, for either graph.
fn graph_body(s: &AppState, which: GraphWhich, toolbar: El, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let panel = s.graph(which);

    let colors = theme.t.graph.clone();
    let focus = panel.focus();
    let lit_set: Option<Vec<bool>> = focus.map(|f| {
        let mut v = vec![false; panel.graph.nodes.len()];
        for &m in panel
            .adjacency
            .get(f)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            v[m] = true;
        }
        if let Some(x) = v.get_mut(f) {
            *x = true;
        }
        v
    });
    let is_lit = |i: usize| {
        lit_set
            .as_ref()
            .is_none_or(|v| v.get(i).copied().unwrap_or(false))
    };
    let nodes: Vec<DrawNode> = panel
        .graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| DrawNode {
            radius: panel.radius(i),
            kind: n.kind,
            color: node_color(&colors, n.kind),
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
    panel.label_room.set(theme.t.graph.label_room);
    let live = panel.live.clone();
    let accent = theme.accent;

    let mut canvas = col()
        .key(GRAPH_CANVAS_KEY)
        .w_full()
        .grow(1.0)
        .min_h(120.0)
        .clip_rounded(theme.radius(R::None))
        .label(match which {
            GraphWhich::Local => format!(
                "Connections of {}",
                s.active_buffer()
                    .map(|b| b.title.as_str())
                    .unwrap_or("the open note")
            ),
            GraphWhich::Vault => "Connections between the vault's notes".to_owned(),
        })
        .shape_with_live(&panel.rev, move |size, _scale, shape| {
            size_cell.set(size);
            draw(
                shape,
                size,
                &live.borrow(),
                &nodes,
                &edges,
                dimmed,
                &colors,
                accent,
            )
        })
        .on_pointer_move_local(
            move |s: &mut AppState, ev: rune::PointerEvent, _tx: &mut Tx| {
                s.graph(which).canvas_size.set([ev.w, ev.h]);
                s.graph_hover(which, Some(([ev.x, ev.y], [ev.w, ev.h])));
            },
        )
        .on_hover_change(move |s: &mut AppState, inside: bool, _tx: &mut Tx| {
            if !inside {
                s.graph_hover(which, None);
            }
        })
        .on_drag(move |s: &mut AppState, d: &mut rune::Drag, tx: &mut Tx| {
            let (at, size) = ([d.x, d.y], [d.w, d.h]);
            match d.phase {
                Phase::Down => s.graph_press(which, at, size),
                Phase::Move => s.graph_drag(which, at, [d.dx, d.dy], size),
                Phase::Up => s.graph_release(which, at, [d.dx, d.dy], size, d.cancelled(), tx),
            }
        })
        .on_wheel(
            move |s: &mut AppState, ev: rune::WheelEvent, _tx: &mut Tx| {
                let panel = s.graph_mut(which);
                if ev.mods.cmd || ev.mods.ctrl {
                    // Cmd+scroll zooms (the system turns Ctrl+scroll into a pinch, but not Cmd).
                    let size = panel.canvas_size.get();
                    panel.zoom_about((1.0 + ev.dy / 200.0).clamp(0.5, 2.0), [ev.x, ev.y], size);
                    return true;
                }
                // A notched wheel moves a line's worth, not half the graph.
                let (dx, dy) = match (ev.notch, ev.ticks) {
                    (true, Some(t)) => (ev.dx.clamp(-40.0, 40.0), t * 40.0),
                    _ => (ev.dx, ev.dy),
                };
                panel.auto_fit = false;
                panel.pan = [panel.pan[0] + dx, panel.pan[1] + dy];
                panel.redraw();
                true
            },
        )
        .on_layout_tx(move |s: &mut AppState, rect: [f32; 4], tx: &mut Tx| {
            // A new size (first layout, a dragged splitter): fit again at once, with the
            // labels, rather than a frame later or at the next unrelated event.
            let panel = s.graph(which);
            if panel.canvas_size.get() != [rect[2], rect[3]] {
                panel.canvas_size.set([rect[2], rect[3]]);
                if panel.auto_fit {
                    tx.request_poll();
                }
            }
        })
        .on_magnify(
            move |s: &mut AppState, ev: rune::MagnifyEvent, _tx: &mut Tx| {
                let panel = s.graph_mut(which);
                let size = panel.canvas_size.get();
                panel.zoom_about(1.0 + ev.delta, [ev.x, ev.y], size);
                true
            },
        );

    // Labels: text placed from the canvas's middle, so they need no size.
    let center_idx = panel
        .graph
        .nodes
        .iter()
        .position(|n| n.path.as_deref() == s.active_buffer().map(|b| b.rel_path.as_path()));
    let many = panel.crowded();
    let named = if many {
        crowded_labels(panel, focus, center_idx)
    } else {
        Vec::new()
    };
    for (i, node) in panel.graph.nodes.iter().enumerate() {
        let wanted = !many || named.get(i).copied().unwrap_or(false);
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
        let label_el = text(label)
            .key(format!("graph-label-{i}"))
            .font(if strong {
                k.ty.small_medium
            } else {
                k.ty.small
            })
            .color(if is_lit(i) {
                if strong { c.text_base } else { c.text_muted }
            } else {
                fade(c.text_faint, theme.t.graph.dim_label_fade)
            });
        // The open note's and the focused node's names sit on a patch of background, so they
        // stay readable over a dense tangle of lines.
        let label_el = if strong {
            label_el
                .fill(fade(theme.sidebar_bg, theme.t.graph.label_fade))
                .px(theme.t.graph.label_padding_x)
                .radius(theme.t.graph.label_radius)
        } else {
            label_el
        };
        canvas = canvas.child(
            label_el
                .absolute_frac(0.5, 0.5)
                .offset(pan[0] + p[0] * zoom + r + 3.0, pan[1] + p[1] * zoom - 7.0),
        );
    }

    if panel.graph.nodes.is_empty() && panel.layout.is_still() {
        canvas = canvas.child(
            text(match which {
                GraphWhich::Local => "This note isn't in the vault's index yet",
                GraphWhich::Vault => "Nothing to show: no notes match these filters",
            })
            .font(k.ty.small)
            .color(c.text_faint)
            .absolute_frac(0.5, 0.5)
            .offset(-110.0, -8.0),
        );
    }
    if which == GraphWhich::Local && panel.graph.nodes.len() == 1 {
        canvas = canvas.child(
            text("No links yet: link a note with [[ ]] or add a #tag")
                .font(k.ty.small)
                .color(c.text_faint)
                .absolute_frac(0.5, 0.5)
                .offset(-120.0, 24.0),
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
        .child(node_footer(s, which, focus, theme))
}

/// What the node under the pointer (or the chosen one) is, under the canvas.
fn node_footer(s: &AppState, which: GraphWhich, idx: Option<usize>, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let frame = col()
        .key("graph-footer")
        .w_full()
        .h(theme.t.graph.footer_height)
        .px(theme.sp(Space::S5))
        .py(theme.sp(Space::S3))
        .gap(theme.sp(Space::S1))
        .rule(edges::TOP, theme.hairline(), c.border_muted);
    let Some(node) = idx.and_then(|i| s.graph(which).graph.nodes.get(i)) else {
        return frame.child(
            text("Point at a dot to see what it is. Click to open; drag to move and pin.")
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
            if s.graph(which).filter.expanded_sites.contains(&node.label) {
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
                .gap(theme.sp(Space::S3))
                .center_y()
                .child(icon(&icons::GRAPH, theme.icon(IconSize::Xs)).color(c.icon_muted))
                .child(
                    text(node.label.clone())
                        .font(k.ty.ui_medium)
                        .color(c.text_base)
                        .truncate(),
                ),
        )
        .child(
            text(if idx.is_some_and(|i| s.graph(which).is_user_pinned(i)) {
                format!("{what} · pinned (Alt+click lets go)")
            } else {
                what.to_owned()
            })
            .font(k.ty.small)
            .color(c.text_faint)
            .truncate(),
        );
    if let Some(d) = detail {
        footer = footer.child(text(d).font(k.ty.small).color(c.text_muted).truncate());
    }
    footer
}

/// What the graph is drawn with.
type GraphLook = doc_theme::GraphTokens<Color>;

/// A node's colour, by its kind.
fn node_color(g: &GraphLook, kind: GraphNodeKind) -> Color {
    match kind {
        GraphNodeKind::Note => g.note,
        GraphNodeKind::Source => g.source,
        GraphNodeKind::MissingNote => g.missing,
        GraphNodeKind::Site | GraphNodeKind::WebLink => g.site,
        GraphNodeKind::Tag => g.tag,
    }
}

/// `color` at `factor` of its own opacity (`Color::alpha` replaces opacity, which would
/// make an already faint colour stronger).
fn fade(color: Color, factor: f32) -> Color {
    color.alpha(color.a * factor)
}

fn circle(shape: Shape, c: [f32; 2], r: f32, color: Color) -> Shape {
    shape.rounded_rect([c[0] - r, c[1] - r, 2.0 * r, 2.0 * r], r, color)
}

#[allow(clippy::too_many_arguments)]
fn draw(
    mut shape: Shape,
    size: [f32; 2],
    live: &LiveView,
    nodes: &[DrawNode],
    edges: &[(usize, usize, GraphEdgeKind, bool)],
    dimmed: bool,
    colors: &GraphLook,
    accent: Color,
) -> Shape {
    let (pan, zoom) = (live.pan, live.zoom);
    let pos = |i: usize| live.positions.get(i).copied().unwrap_or_default();
    let at = |p: [f32; 2]| {
        [
            size[0] / 2.0 + pan[0] + p[0] * zoom,
            size[1] / 2.0 + pan[1] + p[1] * zoom,
        ]
    };
    let node_scale = zoom.sqrt();
    for &(a, b, kind, touches) in edges {
        if a >= nodes.len() || b >= nodes.len() {
            continue;
        }
        let base = match kind {
            GraphEdgeKind::Tagged | GraphEdgeKind::Web => fade(colors.edge, colors.tag_edge_fade),
            _ => colors.edge,
        };
        let color = if touches {
            fade(accent, colors.focus_edge_fade)
        } else if dimmed {
            fade(base, colors.dim_edge_fade)
        } else {
            base
        };
        let width = if touches {
            colors.focus_edge_width
        } else {
            colors.edge_width
        };
        shape = shape.line(at(pos(a)), at(pos(b)), width, LineCap::Round, color);
    }
    for (i, n) in nodes.iter().enumerate() {
        let p = at(pos(i));
        let r = n.radius * node_scale;
        let color = if n.lit || !dimmed {
            n.color
        } else {
            fade(n.color, colors.dim_node_fade)
        };
        if n.center {
            shape = circle(shape, p, r + 3.5, fade(accent, colors.center_ring_fade));
        }
        shape = match n.kind {
            GraphNodeKind::Note => circle(shape, p, r, color),
            GraphNodeKind::Source => {
                let s = circle(shape, p, r + 1.5, color);
                let s = circle(s, p, r, colors.bg);
                circle(s, p, r - 1.5, color)
            }
            GraphNodeKind::MissingNote => {
                let s = circle(shape, p, r, fade(color, colors.missing_fade));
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

/// Which names to show when there are too many for all: the open note, the node pointed at
/// and its neighbours (up to [`NEIGHBOUR_LABELS`]), and the best-connected hubs.
fn crowded_labels(panel: &GraphPanel, focus: Option<usize>, center: Option<usize>) -> Vec<bool> {
    let n = panel.graph.nodes.len();
    let mut named = vec![false; n];
    for i in [focus, center].into_iter().flatten() {
        if i < n {
            named[i] = true;
        }
    }
    if let Some(f) = focus {
        for &m in panel
            .adjacency
            .get(f)
            .into_iter()
            .flatten()
            .take(NEIGHBOUR_LABELS)
        {
            named[m] = true;
        }
    }
    if focus.is_none() {
        let mut by_degree: Vec<usize> = (0..n).collect();
        by_degree.sort_by_key(|&i| (std::cmp::Reverse(panel.graph.nodes[i].degree), i));
        for &i in by_degree.iter().take(HUB_LABELS) {
            if panel.graph.nodes[i].degree >= 3 {
                named[i] = true;
            }
        }
    }
    named
}

/// The vault graph's window: search and filters over the whole vault's graph.
pub fn vault_graph_view(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let panel = &s.vault_graph;
    let filter = &panel.filter;
    let toggle = |label: &'static str, on: bool, kind: GraphFilterKind, key: &'static str| {
        Button::new(label)
            .variant(if on {
                ButtonVariant::Neutral
            } else {
                ButtonVariant::Ghost
            })
            .control_size(ControlSize::Small)
            .on_press(move |s: &mut AppState| s.toggle_vault_graph_filter(kind))
            .build(k)
            .key(key)
    };
    let matches = s.vault_graph_matches(1);
    let search = TextInput::new(&panel.search)
        .placeholder("Find a note, tag or site…")
        .leading_icon(k.glyph.search)
        .clear_button()
        .width(Some(240.0))
        .on_edit(|s: &mut AppState| &mut s.vault_graph.search)
        .on_change(|s: &mut AppState, _tx: &mut Tx| {
            s.vault_graph_find();
        })
        .on_key_preview(|s: &mut AppState, ev: &rune::KeyEvent, tx: &mut Tx| {
            if ev.key == rune::Key::Enter {
                // Enter opens what was found.
                if let Some(&idx) = s.vault_graph_matches(1).first() {
                    let is_tag = s.vault_graph.graph.nodes[idx].kind == GraphNodeKind::Tag;
                    if is_tag {
                        // The search already picked it; activating would un-pick it.
                        s.vault_graph.center_on(idx);
                    } else {
                        s.activate_graph_node(GraphWhich::Vault, idx, tx);
                    }
                }
                return true;
            }
            false
        })
        .build(k)
        .key("vault-graph-search");
    let not_found = !panel.search.text.trim().is_empty() && matches.is_empty();
    let mut toolbar = row()
        .key("vault-graph-toolbar")
        .w_full()
        .px(theme.t.graph.vault_toolbar_padding_x)
        .py(theme.t.graph.vault_toolbar_padding_y)
        .gap(theme.t.graph.toolbar_gap)
        .center_y()
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
        .child(search);
    if not_found {
        toolbar = toolbar.child(text("No match").font(k.ty.small).color(c.text_faint));
    }
    toolbar = toolbar
        .child(row().grow(1.0))
        .child(
            text("Show")
                .font(k.ty.small)
                .color(c.text_faint)
                .px(theme.sp(Space::S2)),
        )
        .child(toggle(
            "Tags",
            filter.tags,
            GraphFilterKind::Tags,
            "vault-graph-tags",
        ))
        .child(toggle(
            "Web",
            filter.web,
            GraphFilterKind::Web,
            "vault-graph-web",
        ))
        .child(toggle(
            "Sources",
            filter.sources,
            GraphFilterKind::Sources,
            "vault-graph-sources",
        ))
        .child(toggle(
            "Missing",
            filter.missing_notes,
            GraphFilterKind::MissingNotes,
            "vault-graph-missing",
        ))
        .child(toggle(
            "Unlinked",
            filter.orphans,
            GraphFilterKind::Orphans,
            "vault-graph-orphans",
        ));
    if s.graph_has_pins(GraphWhich::Vault) {
        toolbar = toolbar.child(
            Button::new("Unpin")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.graph_unpin_all(GraphWhich::Vault))
                .build(k)
                .key("vault-graph-unpin"),
        );
    }
    toolbar = toolbar.child(
        Button::new("Fit")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut AppState| s.vault_graph.reset_view())
            .build(k)
            .key("vault-graph-fit"),
    );
    // A link each way between two notes is one connection.
    let connections = panel
        .graph
        .edges
        .iter()
        .map(|e| (e.from.min(e.to), e.from.max(e.to)))
        .collect::<std::collections::HashSet<_>>()
        .len();
    let counts = format!(
        "{} nodes · {} connections",
        panel.graph.nodes.len(),
        connections
    );
    col()
        .key("vault-graph")
        .w_full()
        .h_full()
        .fill(theme.sidebar_bg)
        .child(graph_body(s, GraphWhich::Vault, toolbar, theme))
        .child(
            row()
                .w_full()
                .px(theme.sp(Space::S5))
                .py(theme.sp(Space::S2))
                .child(text(counts).font(k.ty.small).color(c.text_faint)),
        )
}
