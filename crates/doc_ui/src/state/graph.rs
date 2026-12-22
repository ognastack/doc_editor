//! The local graph: the open note and what it connects to, in a tab of the right-hand panel.
//!
//! The graph is rebuilt from the kernel only while the tab is showing, when the open note
//! or the depth changes (at once) or when the vault's connections change (once they have
//! been still for [`REBUILD_DELAY`]: typing a link letter by letter changes them per key).
//! The layout then runs a few steps per frame until still, and stops asking for frames.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use doc_kernel::{GraphFilter, GraphNodeKind, VaultGraph};
use rune::Tx;

use super::{AppState, InspectorTab};
use crate::graph_layout::Layout;

/// How long the vault's connections must be still before the graph is rebuilt.
pub const REBUILD_DELAY: Duration = Duration::from_millis(300);
/// Layout steps per frame while it moves.
const STEPS_PER_FRAME: usize = 3;
/// A press that moves less than this (points) is a click.
const CLICK_SLOP: f32 = 4.0;
pub const MIN_ZOOM: f32 = 0.2;
pub const MAX_ZOOM: f32 = 4.0;

/// What the graph was last built for.
#[derive(Debug, Clone, PartialEq)]
struct BuiltFor {
    generation: u64,
    center: PathBuf,
    depth: usize,
    filter: GraphFilter,
}

/// A press on the graph being dragged.
#[derive(Debug, Clone, Copy, PartialEq)]
enum GraphDrag {
    /// The background: moves the view.
    Pan { start_pan: [f32; 2] },
    /// A node: moves and pins it.
    Node { idx: usize, grab: [f32; 2] },
}

/// The local graph's state.
pub struct GraphPanel {
    pub graph: VaultGraph,
    pub adjacency: Vec<Vec<usize>>,
    pub layout: Layout,
    /// 1 or 2 edges out from the open note.
    pub depth: usize,
    pub filter: GraphFilter,
    pub hover: Option<usize>,
    /// A node chosen without leaving the note (a tag, a site): it and its neighbours stay lit.
    pub selected: Option<String>,
    /// View offset (points) and scale.
    pub pan: [f32; 2],
    pub zoom: f32,
    /// Keep the whole graph in view as it settles, until the user pans or zooms.
    pub auto_fit: bool,
    drag: Option<GraphDrag>,
    built: Option<BuiltFor>,
    /// A changed generation seen but not yet built, and since when.
    pending: Option<(u64, Instant)>,
    /// Bumped whenever what is drawn changes, so the drawing is rebuilt.
    pub rev: Rc<Cell<u64>>,
    /// The canvas's size as last drawn, for gestures that don't report it (pinch).
    pub canvas_size: Rc<Cell<[f32; 2]>>,
}

impl Default for GraphPanel {
    fn default() -> Self {
        Self {
            graph: VaultGraph::default(),
            adjacency: Vec::new(),
            layout: Layout::default(),
            depth: 1,
            filter: GraphFilter::default(),
            hover: None,
            selected: None,
            pan: [0.0; 2],
            zoom: 1.0,
            auto_fit: true,
            drag: None,
            built: None,
            pending: None,
            rev: Rc::new(Cell::new(0)),
            canvas_size: Rc::new(Cell::new([0.0; 2])),
        }
    }
}

impl GraphPanel {
    pub fn redraw(&self) {
        self.rev.set(self.rev.get() + 1);
    }

    /// A node's radius in graph units: bigger with more connections.
    pub fn radius(&self, idx: usize) -> f32 {
        let degree = self.graph.nodes[idx].degree as f32;
        let base = match self.graph.nodes[idx].kind {
            GraphNodeKind::WebLink => 3.0,
            GraphNodeKind::Tag | GraphNodeKind::Site => 4.0,
            _ => 4.5,
        };
        (base + degree.sqrt() * 1.4).min(13.0)
    }

    /// Where graph point `p` is drawn in a canvas of size `[w, h]`.
    pub fn to_screen(&self, p: [f32; 2], size: [f32; 2]) -> [f32; 2] {
        [
            size[0] / 2.0 + self.pan[0] + p[0] * self.zoom,
            size[1] / 2.0 + self.pan[1] + p[1] * self.zoom,
        ]
    }

    /// The graph point under canvas point `[x, y]`.
    pub fn to_graph(&self, at: [f32; 2], size: [f32; 2]) -> [f32; 2] {
        [
            (at[0] - size[0] / 2.0 - self.pan[0]) / self.zoom,
            (at[1] - size[1] / 2.0 - self.pan[1]) / self.zoom,
        ]
    }

    /// The node under canvas point `at`, the nearest when several are.
    pub fn node_at(&self, at: [f32; 2], size: [f32; 2]) -> Option<usize> {
        let mut best: Option<(usize, f32)> = None;
        for i in 0..self.layout.len() {
            let s = self.to_screen(self.layout.position(i), size);
            let d = ((s[0] - at[0]).powi(2) + (s[1] - at[1]).powi(2)).sqrt();
            let reach = self.radius(i) * self.zoom.sqrt() + 4.0;
            if d <= reach && best.is_none_or(|(_, bd)| d < bd) {
                best = Some((i, d));
            }
        }
        best.map(|(i, _)| i)
    }

    /// The node the highlight is about: the hovered one, else the selected one.
    pub fn focus(&self) -> Option<usize> {
        self.hover
            .or_else(|| self.selected.as_deref().and_then(|id| self.graph.node(id)))
    }

    /// Zoom by `factor` about canvas point `at`, which stays put.
    pub fn zoom_about(&mut self, factor: f32, at: [f32; 2], size: [f32; 2]) {
        self.auto_fit = false;
        let before = self.to_graph(at, size);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let after = self.to_screen(before, size);
        self.pan[0] += at[0] - after[0];
        self.pan[1] += at[1] - after[1];
        self.redraw();
    }

    /// Fit the whole graph in view again, and keep it fitted as it settles.
    pub fn reset_view(&mut self) {
        self.auto_fit = true;
        if !self.fit() {
            self.pan = [0.0; 2];
            self.zoom = 1.0;
        }
        self.redraw();
    }

    /// Pan and zoom so every node, with room for its label, is in the canvas, never zooming
    /// in past the normal size. False when the canvas hasn't been drawn yet.
    pub fn fit(&mut self) -> bool {
        let [w, h] = self.canvas_size.get();
        let Some([x0, y0, x1, y1]) = self.layout.bounds() else {
            return false;
        };
        if w < 40.0 || h < 40.0 {
            return false;
        }
        // Labels sit to the right of their dots; leave room for them and the dots.
        let (margin_left, margin_right, margin_y) = (24.0, 120.0, 28.0);
        let fit_w = (w - margin_left - margin_right).max(20.0) / (x1 - x0).max(1.0);
        let fit_h = (h - 2.0 * margin_y).max(20.0) / (y1 - y0).max(1.0);
        let zoom = fit_w.min(fit_h).clamp(MIN_ZOOM, 1.0);
        // The box's middle, nudged left by half the label room difference.
        let mid = [(x0 + x1) / 2.0, (y0 + y1) / 2.0];
        let pan = [
            -mid[0] * zoom - (margin_right - margin_left) / 2.0,
            -mid[1] * zoom,
        ];
        if (zoom - self.zoom).abs() > 1e-3
            || (pan[0] - self.pan[0]).abs() > 0.5
            || (pan[1] - self.pan[1]).abs() > 0.5
        {
            self.zoom = zoom;
            self.pan = pan;
            self.redraw();
        }
        true
    }

    fn rebuild(&mut self, graph: VaultGraph, built: BuiltFor) {
        let center_id = VaultGraph::note_id(&built.center);
        let ids: Vec<&str> = graph.nodes.iter().map(|n| n.id.as_str()).collect();
        let edges: Vec<(usize, usize)> = graph.edges.iter().map(|e| (e.from, e.to)).collect();
        self.layout.set_graph(&ids, &edges, graph.node(&center_id));
        self.adjacency = graph.adjacency();
        // Indices are new: nothing may point into the old graph.
        self.hover = None;
        self.drag = None;
        if self
            .selected
            .as_deref()
            .is_some_and(|id| graph.node(id).is_none())
        {
            self.selected = None;
        }
        if self.built.as_ref().map(|b| &b.center) != Some(&built.center) {
            // Another note: fit it again.
            self.auto_fit = true;
            self.selected = None;
        }
        self.graph = graph;
        self.built = Some(built);
        self.pending = None;
        self.redraw();
    }

    fn clear(&mut self) -> bool {
        if self.built.is_none() && self.graph.nodes.is_empty() {
            return false;
        }
        *self = Self {
            depth: self.depth,
            filter: self.filter.clone(),
            zoom: self.zoom,
            rev: self.rev.clone(),
            canvas_size: self.canvas_size.clone(),
            ..Self::default()
        };
        self.redraw();
        true
    }
}

impl AppState {
    /// Whether the local graph is on screen.
    pub fn graph_tab_showing(&self) -> bool {
        self.backlinks_open && self.inspector_tab == InspectorTab::Graph
    }

    /// Show the local graph tab.
    pub fn open_graph_tab(&mut self) {
        self.backlinks_open = true;
        self.inspector_tab = InspectorTab::Graph;
    }

    /// Rebuild the local graph when it is out of date and move its layout on. Called at the
    /// start of each frame; true when something to draw changed.
    pub fn poll_graph(&mut self, tx: &mut Tx) -> bool {
        if !self.graph_tab_showing() {
            return false;
        }
        let Some(center) = self.active_buffer().map(|b| b.rel_path.clone()) else {
            return self.graph_panel.clear();
        };
        let generation = self.kernel.graph_generation();
        let panel = &mut self.graph_panel;
        let wanted = BuiltFor {
            generation,
            center: center.clone(),
            depth: panel.depth,
            filter: panel.filter.clone(),
        };
        let now = Instant::now();
        let rebuild = match &panel.built {
            None => true,
            Some(b) if b.center != center || b.depth != panel.depth || b.filter != panel.filter => {
                true
            }
            Some(b) if b.generation != generation => match panel.pending {
                Some((g, since)) if g == generation => {
                    let waited = now.duration_since(since);
                    if waited >= REBUILD_DELAY {
                        true
                    } else {
                        tx.wake_after(REBUILD_DELAY - waited);
                        false
                    }
                }
                _ => {
                    panel.pending = Some((generation, now));
                    tx.wake_after(REBUILD_DELAY);
                    false
                }
            },
            Some(_) => false,
        };
        let mut changed = false;
        if rebuild {
            let graph =
                self.kernel
                    .local_graph(&center, self.graph_panel.depth, &self.graph_panel.filter);
            self.graph_panel.rebuild(graph, wanted);
            changed = true;
        }
        let panel = &mut self.graph_panel;
        if !panel.layout.is_still() {
            for _ in 0..STEPS_PER_FRAME {
                panel.layout.step();
            }
            panel.redraw();
            tx.wake_after(Duration::from_millis(16));
            changed = true;
        }
        if panel.auto_fit && panel.drag.is_none() {
            let before = panel.rev.get();
            panel.fit();
            changed |= panel.rev.get() != before;
        }
        changed
    }

    /// Build the local graph now and run its layout until still: for snapshots and tests,
    /// which show one frame.
    pub fn settle_graph_now(&mut self) {
        let Some(center) = self.active_buffer().map(|b| b.rel_path.clone()) else {
            self.graph_panel.clear();
            return;
        };
        let panel = &self.graph_panel;
        let built = BuiltFor {
            generation: self.kernel.graph_generation(),
            center: center.clone(),
            depth: panel.depth,
            filter: panel.filter.clone(),
        };
        let graph = self.kernel.local_graph(&center, panel.depth, &panel.filter);
        self.graph_panel.rebuild(graph, built);
        self.graph_panel.layout.settle(5000);
        self.graph_panel.fit();
        self.graph_panel.redraw();
    }

    pub fn set_graph_depth(&mut self, depth: usize) {
        self.graph_panel.depth = depth.clamp(1, 2);
    }

    /// The pointer moved over the graph canvas (`[x, y]` in a canvas of `size`).
    pub fn graph_hover(&mut self, at: Option<([f32; 2], [f32; 2])>) {
        let panel = &mut self.graph_panel;
        if panel.drag.is_some() {
            return;
        }
        let hover = at.and_then(|(at, size)| panel.node_at(at, size));
        if hover != panel.hover {
            panel.hover = hover;
            panel.redraw();
        }
    }

    /// A press on the graph canvas went down at `at`.
    pub fn graph_press(&mut self, at: [f32; 2], size: [f32; 2]) {
        let panel = &mut self.graph_panel;
        panel.drag = Some(match panel.node_at(at, size) {
            Some(idx) => {
                let p = panel.to_screen(panel.layout.position(idx), size);
                GraphDrag::Node {
                    idx,
                    grab: [p[0] - at[0], p[1] - at[1]],
                }
            }
            None => GraphDrag::Pan {
                start_pan: panel.pan,
            },
        });
    }

    /// The press moved by `travel` and is now at `at`.
    pub fn graph_drag(&mut self, at: [f32; 2], travel: [f32; 2], size: [f32; 2]) {
        let panel = &mut self.graph_panel;
        if travel[0].hypot(travel[1]) < CLICK_SLOP {
            return;
        }
        match panel.drag {
            Some(GraphDrag::Pan { start_pan }) => {
                panel.auto_fit = false;
                panel.pan = [start_pan[0] + travel[0], start_pan[1] + travel[1]];
            }
            Some(GraphDrag::Node { idx, grab }) => {
                let p = panel.to_graph([at[0] + grab[0], at[1] + grab[1]], size);
                panel.auto_fit = false;
                panel.layout.pin(idx, p);
                panel.hover = Some(idx);
                panel.layout.reheat(0.3);
            }
            None => return,
        }
        panel.redraw();
    }

    /// The press came up. A press that hardly moved is a click on what it went down on.
    pub fn graph_release(&mut self, travel: [f32; 2], tx: &mut Tx) {
        let Some(drag) = self.graph_panel.drag.take() else {
            return;
        };
        if travel[0].hypot(travel[1]) >= CLICK_SLOP {
            return;
        }
        if let GraphDrag::Node { idx, .. } = drag {
            self.activate_graph_node(idx, tx);
        }
    }

    /// Unpin a node (double-click).
    pub fn graph_unpin_at(&mut self, at: [f32; 2], size: [f32; 2]) {
        let panel = &mut self.graph_panel;
        if let Some(idx) = panel.node_at(at, size) {
            // The open note stays in the middle.
            let is_center = panel
                .built
                .as_ref()
                .is_some_and(|b| panel.graph.nodes[idx].path.as_ref() == Some(&b.center));
            if !is_center {
                panel.layout.unpin(idx);
                panel.layout.reheat(0.3);
                panel.redraw();
            }
        }
    }

    /// Clicking a node: open the note or page it stands for, create a missing note, expand a
    /// site, or light up a tag's notes.
    pub fn activate_graph_node(&mut self, idx: usize, tx: &mut Tx) {
        let Some(node) = self.graph_panel.graph.nodes.get(idx).cloned() else {
            return;
        };
        match node.kind {
            GraphNodeKind::Note | GraphNodeKind::Source => {
                if let Some(path) = &node.path {
                    // Cmd/Ctrl+click opens it in a viewer window, as links do.
                    if tx.mods().primary() {
                        self.open_note_window(path);
                    } else {
                        self.open_note_and_scroll(path, None, tx);
                    }
                }
            }
            GraphNodeKind::MissingNote => {
                if let Some(target) = &node.target {
                    self.create_note_from_link(target, None, tx);
                }
            }
            GraphNodeKind::WebLink => {
                if let Some(url) = &node.url {
                    self.open_external_link(url, tx);
                }
            }
            GraphNodeKind::Site => {
                let site = node.label.clone();
                let expanded = &mut self.graph_panel.filter.expanded_sites;
                if !expanded.remove(&site) {
                    expanded.insert(site);
                }
                self.graph_panel.selected = Some(node.id.clone());
            }
            GraphNodeKind::Tag => {
                let panel = &mut self.graph_panel;
                panel.selected = if panel.selected.as_deref() == Some(node.id.as_str()) {
                    None
                } else {
                    Some(node.id.clone())
                };
                panel.redraw();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rune::{Env, Runtime};

    use super::*;
    use crate::views::graph_pane::GRAPH_CANVAS_KEY;

    fn app() -> (tempfile::TempDir, Runtime<AppState>) {
        let dir = tempfile::TempDir::new().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "Hub.md",
            "#research See [[Alpha]], [[Beta]] and [[Gamma idea]].\nhttps://site.example/a\n",
        );
        write("Alpha.md", "Back to [[Hub]].");
        write("Beta.md", "Nothing.");
        write("Far.md", "[[Alpha]]");
        let mut s = AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s.open_note(Path::new("Hub.md"), None);
        s.open_graph_tab();
        let rt = Runtime::new(
            s,
            crate::views::shell::app_view,
            (1200.0, 800.0),
            Env::default(),
        );
        (dir, rt)
    }

    /// Frames with the app's per-frame poll, until the layout is still.
    fn run(rt: &mut Runtime<AppState>) {
        for i in 0..400 {
            rt.update(|s, tx| {
                s.poll_graph(tx);
            });
            rt.frame(i as f64 / 60.0);
            if rt.state.graph_panel.layout.is_still() {
                break;
            }
        }
        rt.update(|s, tx| {
            s.poll_graph(tx);
        });
        rt.frame(10.0);
    }

    fn ids(s: &AppState) -> Vec<String> {
        s.graph_panel
            .graph
            .nodes
            .iter()
            .map(|n| n.id.clone())
            .collect()
    }

    /// Where node `id` is drawn, in window points.
    fn node_point(rt: &Runtime<AppState>, id: &str) -> (f32, f32) {
        let canvas = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(GRAPH_CANVAS_KEY))
            .expect("graph canvas drawn");
        let [x, y, w, h] = canvas.rect;
        let panel = &rt.state.graph_panel;
        let i = panel.graph.node(id).unwrap();
        let p = panel.to_screen(panel.layout.position(i), [w, h]);
        (x + p[0], y + p[1])
    }

    fn click(rt: &mut Runtime<AppState>, (x, y): (f32, f32)) {
        rt.pointer_move(x, y);
        rt.frame(20.0);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(20.1);
    }

    #[test]
    fn the_tab_shows_the_open_note_and_its_neighbours_fitted() {
        let (_dir, mut rt) = app();
        run(&mut rt);
        let s = &rt.state;
        let mut sorted = ids(s);
        sorted.sort();
        assert_eq!(
            sorted,
            [
                "missing:gamma idea",
                "note:Alpha.md",
                "note:Beta.md",
                "note:Hub.md",
                "site:site.example",
                "tag:research",
            ]
        );
        assert!(
            s.graph_panel.layout.is_still(),
            "settled, so no more frames"
        );
        // Every node is inside the canvas once fitted.
        let canvas = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(GRAPH_CANVAS_KEY))
            .unwrap();
        for id in ids(&rt.state) {
            let (x, y) = node_point(&rt, &id);
            let [cx, cy, cw, ch] = canvas.rect;
            assert!(
                x > cx && x < cx + cw && y > cy && y < cy + ch,
                "{id} at {x},{y} outside {:?}",
                canvas.rect
            );
        }
        // Labels for every node of a small graph.
        let labels = rt
            .elements()
            .into_iter()
            .filter(|e| {
                e.key
                    .as_deref()
                    .is_some_and(|k| k.starts_with("graph-label-"))
            })
            .count();
        assert_eq!(labels, 6);
    }

    #[test]
    fn clicking_a_note_opens_it_and_recentres() {
        let (_dir, mut rt) = app();
        run(&mut rt);
        let at = node_point(&rt, "note:Alpha.md");
        click(&mut rt, at);
        assert_eq!(
            rt.state.active_buffer().unwrap().rel_path,
            Path::new("Alpha.md")
        );
        run(&mut rt);
        let s = &rt.state;
        let center = s.graph_panel.graph.node("note:Alpha.md").unwrap();
        assert_eq!(s.graph_panel.layout.position(center), [0.0, 0.0]);
        assert!(
            s.graph_panel.graph.node("note:Far.md").is_some(),
            "Alpha's own links"
        );
        assert!(
            s.graph_panel.graph.node("note:Beta.md").is_none(),
            "two steps away"
        );
    }

    #[test]
    fn clicking_a_missing_note_creates_it_and_a_tag_lights_its_notes() {
        let (dir, mut rt) = app();
        run(&mut rt);
        let at = node_point(&rt, "tag:research");
        click(&mut rt, at);
        assert_eq!(
            rt.state.graph_panel.selected.as_deref(),
            Some("tag:research")
        );
        assert_eq!(
            rt.state.active_buffer().unwrap().rel_path,
            Path::new("Hub.md"),
            "a tag doesn't leave the note"
        );
        let at = node_point(&rt, "missing:gamma idea");
        click(&mut rt, at);
        assert!(dir.path().join("Gamma idea.md").exists());
        assert_eq!(
            rt.state.active_buffer().unwrap().rel_path,
            Path::new("Gamma idea.md")
        );
    }

    #[test]
    fn a_site_expands_and_dragging_pans_without_clicking() {
        let (_dir, mut rt) = app();
        run(&mut rt);
        let at = node_point(&rt, "site:site.example");
        click(&mut rt, at);
        run(&mut rt);
        assert!(
            rt.state
                .graph_panel
                .graph
                .node("url:https://site.example/a")
                .is_some()
        );
        // A drag from a node moves (and pins) it, and opens nothing.
        let (x, y) = node_point(&rt, "note:Beta.md");
        rt.pointer_move(x, y);
        rt.frame(30.0);
        rt.pointer_down(x, y);
        rt.pointer_move(x + 40.0, y + 30.0);
        rt.frame(30.1);
        rt.pointer_up(x + 40.0, y + 30.0);
        rt.frame(30.2);
        let s = &rt.state;
        assert_eq!(s.active_buffer().unwrap().rel_path, Path::new("Hub.md"));
        let beta = s.graph_panel.graph.node("note:Beta.md").unwrap();
        assert!(s.graph_panel.layout.is_pinned(beta));
        assert!(
            !s.graph_panel.auto_fit,
            "the user placed things: no more fitting"
        );
    }

    #[test]
    fn connection_changes_rebuild_after_a_pause_and_only_while_showing() {
        let (_dir, mut rt) = app();
        run(&mut rt);
        rt.update(|s, _tx| {
            s.kernel
                .index
                .upsert_note("Beta.md".into(), "Now links [[Far]].");
        });
        rt.update(|s, tx| {
            s.poll_graph(tx);
        });
        assert!(
            rt.state.graph_panel.graph.node("note:Far.md").is_none(),
            "not rebuilt at once"
        );
        std::thread::sleep(REBUILD_DELAY + Duration::from_millis(30));
        rt.update(|s, tx| {
            s.poll_graph(tx);
        });
        assert!(
            rt.state.graph_panel.graph.node("note:Far.md").is_none(),
            "one step out only"
        );
        rt.update(|s, _tx| s.set_graph_depth(2));
        run(&mut rt);
        assert!(rt.state.graph_panel.graph.node("note:Far.md").is_some());
        // Hidden: nothing is rebuilt.
        rt.update(|s, _tx| s.inspector_tab = InspectorTab::Backlinks);
        let before = rt.state.graph_panel.rev.get();
        rt.update(|s, tx| {
            s.kernel.index.upsert_note("Beta.md".into(), "No links.");
            std::thread::sleep(REBUILD_DELAY + Duration::from_millis(30));
            assert!(!s.poll_graph(tx));
        });
        assert_eq!(rt.state.graph_panel.rev.get(), before);
    }
}
