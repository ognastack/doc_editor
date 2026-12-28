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
use rune::{LiveRev, TextEdit, Tx};

use super::{AppState, InspectorTab};
use crate::graph_layout::Layout;
use crate::windows::WindowContent;

/// How long the vault's connections must be still before the graph is rebuilt.
pub const REBUILD_DELAY: Duration = Duration::from_millis(300);
/// Layout steps per frame while it moves, at most.
const STEPS_PER_FRAME: usize = 3;
/// A frame's layout work stops after this, whatever the steps left.
const STEP_BUDGET: Duration = Duration::from_millis(4);
/// Graphs bigger than this take a layout step every other frame.
const STEP_EVERY_OTHER_FRAME_ABOVE: usize = 3000;
/// Above this many nodes only the open note's and the focused node's names are shown, and
/// the rest of the view is rebuilt every few frames while the graph moves, not every frame.
pub const ALL_LABELS_UP_TO: usize = 30;
/// A press that moves less than this (points) is a click.
const CLICK_SLOP: f32 = 4.0;
pub const MIN_ZOOM: f32 = 0.05;
pub const MAX_ZOOM: f32 = 4.0;

/// What the graph was last built for.
#[derive(Debug, Clone, PartialEq)]
struct BuiltFor {
    generation: u64,
    center: PathBuf,
    depth: usize,
    filter: GraphFilter,
    /// A picked tag whose notes are shown too.
    tag: Option<String>,
}

/// A press on the graph being dragged.
#[derive(Debug, Clone, PartialEq)]
enum GraphDrag {
    /// The background: moves the view.
    Pan { start_pan: [f32; 2] },
    /// A node: moves and pins it. By id, so a rebuild mid-drag keeps hold of it.
    Node { id: String, grab: [f32; 2] },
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
    /// Bumped whenever what is drawn changes, so the drawing is rebuilt (and the window
    /// repainted, without rebuilding the rest of the view).
    pub rev: LiveRev,
    /// Where the pointer last was over the canvas, to keep the hover right while nodes move.
    pointer: Option<([f32; 2], [f32; 2])>,
    /// Frames moved since the view was last rebuilt for new label places.
    frames_since_labels: u32,
    /// The vault graph's search box.
    pub search: TextEdit,
    /// A node brought to the middle that is kept there while the layout still moves, until
    /// the user pans or zooms.
    pub follow: Option<String>,
    /// How far fitting may zoom in: the normal size for the side panel, more for the
    /// roomy vault window.
    pub max_fit_zoom: f32,
    /// Above [`STEP_EVERY_OTHER_FRAME_ABOVE`] nodes, the layout steps on alternate frames.
    skip_step: bool,
    /// The canvas's size as last drawn, for gestures that don't report it (pinch).
    pub canvas_size: Rc<Cell<[f32; 2]>>,
    /// The share of the canvas's width fitting keeps free right of the dots for their labels
    /// (`graph.label_room`), as the theme last drawn has it.
    pub label_room: Rc<Cell<f32>>,
    /// What the drawing reads when it is redrawn without the view being rebuilt: node
    /// places and the view's pan and zoom, copied on every [`Self::redraw`].
    pub live: Rc<std::cell::RefCell<LiveView>>,
}

/// The moving part of the drawing (see [`GraphPanel::live`]).
#[derive(Debug, Clone, Default)]
pub struct LiveView {
    pub positions: Vec<[f32; 2]>,
    pub pan: [f32; 2],
    pub zoom: f32,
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
            rev: LiveRev::new(),
            pointer: None,
            frames_since_labels: 0,
            search: TextEdit::new(""),
            follow: None,
            max_fit_zoom: 1.0,
            skip_step: false,
            canvas_size: Rc::new(Cell::new([0.0; 2])),
            label_room: Rc::new(Cell::new(DEFAULT_LABEL_ROOM)),
            live: Rc::default(),
        }
    }
}

/// [`GraphPanel::label_room`] before a theme sets it: Classic's.
const DEFAULT_LABEL_ROOM: f32 = 0.3;

impl GraphPanel {
    /// The vault window's panel: it has room to zoom small vaults in further.
    pub fn for_vault() -> Self {
        Self {
            max_fit_zoom: 1.6,
            ..Self::default()
        }
    }

    pub fn redraw(&self) {
        {
            let mut live = self.live.borrow_mut();
            live.positions.clear();
            live.positions
                .extend((0..self.layout.len()).map(|i| self.layout.position(i)));
            live.pan = self.pan;
            live.zoom = self.zoom;
        }
        self.rev.bump();
    }

    /// Whether `idx` is the open note, held in the middle.
    pub fn is_center(&self, idx: usize) -> bool {
        self.built.as_ref().is_some_and(|b| {
            self.graph.nodes.get(idx).and_then(|n| n.path.as_ref()) == Some(&b.center)
        })
    }

    /// Whether a node is pinned where the user dragged it (the open note doesn't count).
    pub fn is_user_pinned(&self, idx: usize) -> bool {
        self.layout.is_pinned(idx) && !self.is_center(idx)
    }

    /// Too many nodes to name them all.
    pub fn crowded(&self) -> bool {
        self.graph.nodes.len() > ALL_LABELS_UP_TO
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
        self.follow = None;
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
        self.follow = None;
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
        // Labels sit to the right of their dots; leave room for them and the dots (less in a
        // narrow canvas, and little when most labels are hidden).
        let margin_left = (w * 0.08).clamp(8.0, 24.0);
        let margin_right = if self.crowded() {
            margin_left
        } else {
            (w * self.label_room.get()).clamp(24.0, 120.0)
        };
        let margin_y = (h * 0.06).clamp(10.0, 28.0);
        let fit_w = (w - margin_left - margin_right).max(20.0) / (x1 - x0).max(1.0);
        let fit_h = (h - 2.0 * margin_y).max(20.0) / (y1 - y0).max(1.0);
        let zoom = fit_w
            .min(fit_h)
            .clamp(MIN_ZOOM, self.max_fit_zoom.max(MIN_ZOOM));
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
        let same_note = self.built.as_ref().map(|b| &b.center) == Some(&built.center);
        if same_note && graph == self.graph {
            // Something elsewhere in the vault changed: nothing to redo here.
            self.built = Some(built);
            self.pending = None;
            return;
        }
        let center_id = VaultGraph::note_id(&built.center);
        let ids: Vec<&str> = graph.nodes.iter().map(|n| n.id.as_str()).collect();
        let edges: Vec<(usize, usize)> = graph.edges.iter().map(|e| (e.from, e.to)).collect();
        self.layout.set_graph(&ids, &edges, graph.node(&center_id));
        self.adjacency = graph.adjacency();
        // Indices are new: carry the hover over by id (a drag is held by id already).
        let hovered = self
            .hover
            .and_then(|i| self.graph.nodes.get(i))
            .map(|n| n.id.clone());
        self.hover = hovered.and_then(|id| graph.node(&id));
        if let Some(GraphDrag::Node { id, .. }) = &self.drag
            && graph.node(id).is_none()
        {
            self.drag = None;
        }
        if self
            .selected
            .as_deref()
            .is_some_and(|id| graph.node(id).is_none())
        {
            self.selected = None;
        }
        if !same_note {
            // Another note: fit it again.
            self.auto_fit = true;
            self.selected = None;
            self.hover = None;
            self.follow = None;
        }
        self.graph = graph;
        self.built = Some(built);
        self.pending = None;
        self.redraw();
    }

    /// Pick node `idx` and slide the view so it is in the middle (the zoom stays, but no
    /// further out than needed to read names).
    pub fn center_on(&mut self, idx: usize) {
        let Some(node) = self.graph.nodes.get(idx) else {
            return;
        };
        self.selected = Some(node.id.clone());
        self.follow = Some(node.id.clone());
        self.auto_fit = false;
        self.zoom = self.zoom.max(0.6);
        self.recenter(idx);
    }

    /// Slide the view so node `idx` is in the middle.
    fn recenter(&mut self, idx: usize) {
        let p = self.layout.position(idx);
        let pan = [-p[0] * self.zoom, -p[1] * self.zoom];
        if (pan[0] - self.pan[0]).abs() > 0.25 || (pan[1] - self.pan[1]).abs() > 0.25 {
            self.pan = pan;
            self.redraw();
        }
    }

    /// Forget the pointer and any press: the canvas went away (its window closed).
    pub fn forget_pointer(&mut self) {
        self.drag = None;
        self.pointer = None;
        if self.hover.take().is_some() {
            self.redraw();
        }
    }

    /// The picked tag, if the selection is one.
    fn picked_tag(&self) -> Option<String> {
        self.selected.clone().filter(|id| id.starts_with("tag:"))
    }

    fn clear(&mut self) -> bool {
        if self.built.is_none() && self.graph.nodes.is_empty() {
            return false;
        }
        *self = Self {
            depth: self.depth,
            filter: self.filter.clone(),
            zoom: self.zoom,
            max_fit_zoom: self.max_fit_zoom,
            rev: self.rev.clone(),
            pointer: self.pointer,
            canvas_size: self.canvas_size.clone(),
            label_room: self.label_room.clone(),
            live: self.live.clone(),
            ..Self::default()
        };
        self.redraw();
        true
    }
}

/// Which graph: the open note's, in the right-hand panel, or the whole vault's, in its own
/// window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphWhich {
    Local,
    Vault,
}

impl AppState {
    pub fn graph(&self, which: GraphWhich) -> &GraphPanel {
        match which {
            GraphWhich::Local => &self.graph_panel,
            GraphWhich::Vault => &self.vault_graph,
        }
    }

    pub fn graph_mut(&mut self, which: GraphWhich) -> &mut GraphPanel {
        match which {
            GraphWhich::Local => &mut self.graph_panel,
            GraphWhich::Vault => &mut self.vault_graph,
        }
    }

    /// Whether the local graph is on screen.
    pub fn graph_tab_showing(&self) -> bool {
        self.layout.backlinks_open && self.layout.inspector_tab == InspectorTab::Graph
    }

    /// Whether the vault graph's window is open.
    pub fn vault_graph_showing(&self) -> bool {
        self.windows
            .registry
            .entries()
            .iter()
            .any(|e| e.content == WindowContent::VaultGraph)
    }

    /// Show the local graph tab.
    pub fn open_graph_tab(&mut self) {
        self.layout.backlinks_open = true;
        self.layout.inspector_tab = InspectorTab::Graph;
    }

    /// Open the vault graph's window (or bring it forward).
    pub fn open_vault_graph(&mut self) {
        if !self.has_vault() {
            self.set_status("Open a vault to see its graph.");
            return;
        }
        self.vault_graph.search.focused = true;
        self.open_window(WindowContent::VaultGraph);
    }

    /// Rebuild each showing graph when it is out of date and move its layout on. Called at
    /// the start of each frame; true when something to draw changed.
    pub fn poll_graph(&mut self, tx: &mut Tx) -> bool {
        let local = self.poll_one_graph(GraphWhich::Local, tx);
        let vault = self.poll_one_graph(GraphWhich::Vault, tx);
        local | vault
    }

    /// Poll one graph from the window that draws it, so its wakes go to that window (a
    /// window that is hidden or covered doesn't run, and shouldn't hold the other back).
    pub fn poll_graph_in(&mut self, which: GraphWhich, tx: &mut Tx) -> bool {
        self.poll_one_graph(which, tx)
    }

    /// What `which` should show now, or `None` when it isn't showing.
    fn graph_wanted(&self, which: GraphWhich) -> Option<Result<BuiltFor, ()>> {
        let generation = self.kernel.graph_generation();
        let panel = self.graph(which);
        let center = match which {
            GraphWhich::Local => {
                if !self.graph_tab_showing() {
                    return None;
                }
                match self.active_buffer() {
                    Some(b) => b.rel_path.clone(),
                    // Nothing to centre on: the graph is emptied.
                    None => return Some(Err(())),
                }
            }
            GraphWhich::Vault => {
                if !self.vault_graph_showing() || !self.has_vault() {
                    return None;
                }
                PathBuf::new()
            }
        };
        let same_center = panel.built.as_ref().is_some_and(|b| b.center == center);
        Some(Ok(BuiltFor {
            generation,
            center,
            depth: panel.depth,
            filter: panel.filter.clone(),
            tag: match which {
                // A tag picked around another note goes with that note: it is dropped when
                // the note changes, so it isn't built in for one frame first.
                GraphWhich::Local if same_center => panel.picked_tag(),
                _ => None,
            },
        }))
    }

    fn build_graph(&self, which: GraphWhich, wanted: &BuiltFor) -> VaultGraph {
        match which {
            GraphWhich::Local => {
                let also: Vec<&str> = wanted.tag.iter().map(String::as_str).collect();
                self.kernel
                    .local_graph_around(&wanted.center, wanted.depth, &wanted.filter, &also)
            }
            GraphWhich::Vault => self.kernel.vault_graph(&wanted.filter),
        }
    }

    fn poll_one_graph(&mut self, which: GraphWhich, tx: &mut Tx) -> bool {
        let wanted = match self.graph_wanted(which) {
            None => return false,
            Some(Err(())) => return self.graph_mut(which).clear(),
            Some(Ok(w)) => w,
        };
        let panel = self.graph_mut(which);
        let now = Instant::now();
        let rebuild = match &panel.built {
            None => true,
            Some(b)
                if b.center != wanted.center
                    || b.depth != wanted.depth
                    || b.filter != wanted.filter
                    || b.tag != wanted.tag =>
            {
                true
            }
            Some(b) if b.generation != wanted.generation => match panel.pending {
                Some((g, since)) if g == wanted.generation => {
                    let waited = now.duration_since(since);
                    if waited >= REBUILD_DELAY {
                        true
                    } else {
                        tx.wake_after(REBUILD_DELAY - waited);
                        false
                    }
                }
                _ => {
                    panel.pending = Some((wanted.generation, now));
                    tx.wake_after(REBUILD_DELAY);
                    false
                }
            },
            Some(_) => false,
        };
        let mut changed = false;
        if rebuild {
            let graph = self.build_graph(which, &wanted);
            self.graph_mut(which).rebuild(graph, wanted);
            changed = true;
        }
        let panel = self.graph_mut(which);
        if !panel.layout.is_still() {
            // A very big graph steps every other frame, so the window stays responsive.
            panel.skip_step = panel.layout.len() > STEP_EVERY_OTHER_FRAME_ABOVE && !panel.skip_step;
            let started = Instant::now();
            for _ in 0..STEPS_PER_FRAME {
                if panel.skip_step {
                    break;
                }
                panel.layout.step();
                if started.elapsed() >= STEP_BUDGET {
                    break;
                }
            }
            if let Some(idx) = panel.follow.as_deref().and_then(|id| panel.graph.node(id))
                && panel.drag.is_none()
            {
                panel.recenter(idx);
            }
            if panel.drag.is_none()
                && let Some((at, size)) = panel.pointer
            {
                // Nodes slide under a still pointer: keep the hover on what is under it.
                panel.hover = panel.node_at(at, size);
            }
            panel.redraw();
            tx.wake_after(Duration::from_millis(16));
            // The drawing follows on its own (`rev`); labels need the view rebuilt. With many
            // nodes only a few are named, so they can lag a few frames.
            panel.frames_since_labels += 1;
            let every = if panel.crowded() { 4 } else { 1 };
            if panel.frames_since_labels >= every || panel.layout.is_still() {
                panel.frames_since_labels = 0;
                changed = true;
            }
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
        self.settle_one_graph_now(GraphWhich::Local);
    }

    /// [`Self::settle_graph_now`] for either graph.
    pub fn settle_one_graph_now(&mut self, which: GraphWhich) {
        let wanted = match self.graph_wanted(which) {
            Some(Ok(w)) => w,
            _ => {
                self.graph_mut(which).clear();
                return;
            }
        };
        let graph = self.build_graph(which, &wanted);
        let panel = self.graph_mut(which);
        panel.rebuild(graph, wanted);
        panel.layout.settle(5000);
        panel.fit();
        panel.redraw();
    }

    pub fn set_graph_depth(&mut self, depth: usize) {
        self.graph_panel.depth = depth.clamp(1, 2);
    }

    /// Show or hide a kind of node in the vault graph.
    pub fn toggle_vault_graph_filter(&mut self, kind: GraphFilterKind) {
        let f = &mut self.vault_graph.filter;
        let flag = match kind {
            GraphFilterKind::MissingNotes => &mut f.missing_notes,
            GraphFilterKind::Sources => &mut f.sources,
            GraphFilterKind::Web => &mut f.web,
            GraphFilterKind::Tags => &mut f.tags,
            GraphFilterKind::Orphans => &mut f.orphans,
        };
        *flag = !*flag;
        // A different set of nodes: fit them again.
        self.vault_graph.auto_fit = true;
    }

    /// The vault graph's nodes whose name matches the search, best first (at most `limit`).
    pub fn vault_graph_matches(&self, limit: usize) -> Vec<usize> {
        let query = self.vault_graph.search.text.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<(usize, usize)> = self
            .vault_graph
            .graph
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| {
                let label = n.label.to_lowercase();
                // Tags read "#name": "name" finds them as well.
                let label = label.strip_prefix('#').map(str::to_owned).unwrap_or(label);
                let query = query.strip_prefix('#').unwrap_or(&query);
                let rank = if label == query {
                    0
                } else if label.starts_with(query) {
                    1
                } else if label.contains(query) {
                    2
                } else if n
                    .path
                    .as_ref()
                    .is_some_and(|p| p.to_string_lossy().to_lowercase().contains(query))
                {
                    3
                } else {
                    return None;
                };
                Some((rank, i))
            })
            .collect();
        found.sort_by_key(|&(rank, i)| {
            (
                rank,
                std::cmp::Reverse(self.vault_graph.graph.nodes[i].degree),
                i,
            )
        });
        found.into_iter().take(limit).map(|(_, i)| i).collect()
    }

    /// Pick the best search match and bring it to the middle of the vault graph.
    pub fn vault_graph_find(&mut self) -> bool {
        if self.vault_graph.search.text.trim().is_empty() {
            // The search was cleared: let go of what it found.
            let panel = &mut self.vault_graph;
            panel.follow = None;
            if panel.selected.take().is_some() {
                panel.redraw();
            }
            return false;
        }
        let Some(&idx) = self.vault_graph_matches(1).first() else {
            return false;
        };
        self.vault_graph.center_on(idx);
        true
    }

    /// The pointer moved over the graph canvas (`[x, y]` in a canvas of `size`).
    pub fn graph_hover(&mut self, which: GraphWhich, at: Option<([f32; 2], [f32; 2])>) {
        let panel = self.graph_mut(which);
        panel.pointer = at;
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
    pub fn graph_press(&mut self, which: GraphWhich, at: [f32; 2], size: [f32; 2]) {
        let panel = self.graph_mut(which);
        panel.drag = Some(match panel.node_at(at, size) {
            // The open note stays in the middle: dragging it moves the view.
            Some(idx) if !panel.is_center(idx) => {
                let p = panel.to_screen(panel.layout.position(idx), size);
                GraphDrag::Node {
                    id: panel.graph.nodes[idx].id.clone(),
                    grab: [p[0] - at[0], p[1] - at[1]],
                }
            }
            _ => GraphDrag::Pan {
                start_pan: panel.pan,
            },
        });
    }

    /// The press moved by `travel` and is now at `at`.
    pub fn graph_drag(
        &mut self,
        which: GraphWhich,
        at: [f32; 2],
        travel: [f32; 2],
        size: [f32; 2],
    ) {
        let panel = self.graph_mut(which);
        panel.pointer = Some((at, size));
        if travel[0].hypot(travel[1]) < CLICK_SLOP {
            return;
        }
        match panel.drag.clone() {
            Some(GraphDrag::Pan { start_pan }) => {
                panel.auto_fit = false;
                panel.follow = None;
                panel.pan = [start_pan[0] + travel[0], start_pan[1] + travel[1]];
            }
            Some(GraphDrag::Node { id, grab }) => {
                let Some(idx) = panel.graph.node(&id) else {
                    return;
                };
                // A node is kept inside the canvas, where it can be seen and grabbed again.
                let x = (at[0] + grab[0]).clamp(8.0, (size[0] - 8.0).max(8.0));
                let y = (at[1] + grab[1]).clamp(8.0, (size[1] - 8.0).max(8.0));
                let p = panel.to_graph([x, y], size);
                panel.auto_fit = false;
                panel.layout.pin(idx, p);
                panel.hover = Some(idx);
                panel.layout.reheat(0.3);
            }
            None => return,
        }
        panel.redraw();
    }

    /// The press came up at `at` (or was cancelled). A press that hardly moved is a click on
    /// what it went down on: Alt+click lets a pinned node go, a plain click opens it.
    pub fn graph_release(
        &mut self,
        which: GraphWhich,
        at: [f32; 2],
        travel: [f32; 2],
        size: [f32; 2],
        cancelled: bool,
        tx: &mut Tx,
    ) {
        let panel = self.graph_mut(which);
        let Some(drag) = panel.drag.take() else {
            return;
        };
        let inside = at[0] >= 0.0 && at[1] >= 0.0 && at[0] <= size[0] && at[1] <= size[1];
        if !inside {
            // The hover-off that came during the drag was held back: let it go now.
            panel.pointer = None;
            if panel.hover.take().is_some() {
                panel.redraw();
            }
        }
        if cancelled || travel[0].hypot(travel[1]) >= CLICK_SLOP {
            return;
        }
        let GraphDrag::Node { id, .. } = drag else {
            // A click on the background lets a picked tag or site go.
            if panel.selected.take().is_some() {
                panel.redraw();
            }
            return;
        };
        let Some(idx) = panel.graph.node(&id) else {
            return;
        };
        if tx.mods().alt {
            if panel.is_user_pinned(idx) {
                panel.layout.unpin(idx);
                panel.layout.reheat(0.3);
                panel.redraw();
            }
            return;
        }
        self.activate_graph_node(which, idx, tx);
    }

    /// Let every node the user pinned go.
    pub fn graph_unpin_all(&mut self, which: GraphWhich) {
        let panel = self.graph_mut(which);
        let mut any = false;
        for i in 0..panel.layout.len() {
            if panel.is_user_pinned(i) {
                panel.layout.unpin(i);
                any = true;
            }
        }
        if any {
            panel.layout.reheat(0.3);
            panel.redraw();
        }
    }

    /// Whether any node is pinned where the user dragged it.
    pub fn graph_has_pins(&self, which: GraphWhich) -> bool {
        let panel = self.graph(which);
        (0..panel.layout.len()).any(|i| panel.is_user_pinned(i))
    }

    /// Clicking a node: open the note or page it stands for, create a missing note, expand a
    /// site, or light up a tag's notes. In the vault graph, an opened note is also picked
    /// and brought to the middle.
    pub fn activate_graph_node(&mut self, which: GraphWhich, idx: usize, tx: &mut Tx) {
        let Some(node) = self.graph(which).graph.nodes.get(idx).cloned() else {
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
                        if which == GraphWhich::Vault {
                            // The note opens in the main window: bring it forward.
                            tx.focus_window(crate::windows::MAIN_WINDOW);
                        }
                    }
                }
                if which == GraphWhich::Vault {
                    self.vault_graph.center_on(idx);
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
                let panel = self.graph_mut(which);
                let site = node.label.clone();
                let expanded = &mut panel.filter.expanded_sites;
                if !expanded.remove(&site) {
                    expanded.insert(site);
                }
                panel.selected = Some(node.id.clone());
                panel.redraw();
            }
            GraphNodeKind::Tag => {
                let panel = self.graph_mut(which);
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

/// A kind of node the vault graph can hide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphFilterKind {
    MissingNotes,
    Sources,
    Web,
    Tags,
    Orphans,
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

    /// A theme's label room is kept free right of the dots when the graph is fitted.
    #[test]
    fn fitting_keeps_the_themes_room_for_labels() {
        let (_dir, mut rt) = app();
        run(&mut rt);
        let room_right = |rt: &mut Runtime<AppState>, room: f32| {
            let panel = &mut rt.state.graph_panel;
            panel.label_room.set(room);
            assert!(panel.fit());
            let [w, h] = panel.canvas_size.get();
            let right = (0..panel.layout.len())
                .map(|i| panel.to_screen(panel.layout.position(i), [w, h])[0])
                .fold(f32::MIN, f32::max);
            (w - right, w)
        };
        let (narrow, w) = room_right(&mut rt, 0.3);
        let (wide, _) = room_right(&mut rt, 0.42);
        assert!(wide > narrow + 1.0, "{wide} vs {narrow}");
        assert!(
            wide + 0.5 >= (w * 0.42).clamp(24.0, 120.0) - 13.0,
            "{wide} of {w}"
        );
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
        rt.update(|s, _tx| s.layout.inspector_tab = InspectorTab::Backlinks);
        let before = rt.state.graph_panel.rev.get();
        rt.update(|s, tx| {
            s.kernel.index.upsert_note("Beta.md".into(), "No links.");
            std::thread::sleep(REBUILD_DELAY + Duration::from_millis(30));
            assert!(!s.poll_graph(tx));
        });
        assert_eq!(rt.state.graph_panel.rev.get(), before);
    }

    fn canvas_rect(rt: &Runtime<AppState>) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(GRAPH_CANVAS_KEY))
            .expect("graph canvas drawn")
            .rect
    }

    #[test]
    fn a_cancelled_press_opens_nothing_and_the_open_note_cannot_be_dragged_off() {
        let (_dir, mut rt) = app();
        run(&mut rt);
        let [_, _, w, h] = canvas_rect(&rt);
        let alpha = rt.state.graph_panel.graph.node("note:Alpha.md").unwrap();
        let p = {
            let panel = &rt.state.graph_panel;
            panel.to_screen(panel.layout.position(alpha), [w, h])
        };
        rt.update(|s, tx| {
            s.graph_press(GraphWhich::Local, p, [w, h]);
            s.graph_release(GraphWhich::Local, p, [0.0, 0.0], [w, h], true, tx);
        });
        assert_eq!(
            rt.state.active_buffer().unwrap().rel_path,
            Path::new("Hub.md")
        );

        // Dragging the open note pans the view; the note stays in the middle.
        let hub = rt.state.graph_panel.graph.node("note:Hub.md").unwrap();
        let p = {
            let panel = &rt.state.graph_panel;
            panel.to_screen(panel.layout.position(hub), [w, h])
        };
        let pan = rt.state.graph_panel.pan;
        rt.update(|s, tx| {
            s.graph_press(GraphWhich::Local, p, [w, h]);
            s.graph_drag(GraphWhich::Local, [p[0] + 50.0, p[1]], [50.0, 0.0], [w, h]);
            s.graph_release(
                GraphWhich::Local,
                [p[0] + 50.0, p[1]],
                [50.0, 0.0],
                [w, h],
                false,
                tx,
            );
        });
        let panel = &rt.state.graph_panel;
        assert_eq!(panel.layout.position(hub), [0.0, 0.0]);
        assert_eq!(panel.pan, [pan[0] + 50.0, pan[1]]);
    }

    #[test]
    fn a_dragged_pin_survives_rebuilds_and_alt_click_lets_it_go_without_opening() {
        let (_dir, mut rt) = app();
        run(&mut rt);
        let [_, _, w, h] = canvas_rect(&rt);
        let beta = rt.state.graph_panel.graph.node("note:Beta.md").unwrap();
        let p = {
            let panel = &rt.state.graph_panel;
            panel.to_screen(panel.layout.position(beta), [w, h])
        };
        // Drag Beta far outside the canvas: it stops at the edge, and the hover goes.
        rt.update(|s, tx| {
            s.graph_press(GraphWhich::Local, p, [w, h]);
            s.graph_drag(
                GraphWhich::Local,
                [-600.0, p[1]],
                [-600.0 - p[0], 0.0],
                [w, h],
            );
            s.graph_release(
                GraphWhich::Local,
                [-600.0, p[1]],
                [-600.0 - p[0], 0.0],
                [w, h],
                false,
                tx,
            );
        });
        {
            let panel = &rt.state.graph_panel;
            assert!(panel.is_user_pinned(beta));
            assert_eq!(panel.hover, None);
            let at = panel.to_screen(panel.layout.position(beta), [w, h]);
            assert!(at[0] >= 7.0, "kept in view: {at:?}");
        }
        assert!(rt.state.graph_has_pins(GraphWhich::Local));

        // Another note gets a link: the graph rebuilds, the pin holds.
        rt.update(|s, tx| {
            s.kernel
                .index
                .upsert_note("Alpha.md".into(), "Back to [[Hub]] and [[Beta]].");
            s.poll_graph(tx);
        });
        std::thread::sleep(REBUILD_DELAY + Duration::from_millis(20));
        run(&mut rt);
        assert!(
            !rt.state.graph_panel.graph.edges.is_empty()
                && rt.state.graph_panel.built.as_ref().unwrap().generation
                    == rt.state.kernel.graph_generation(),
            "rebuilt"
        );
        let beta = rt.state.graph_panel.graph.node("note:Beta.md").unwrap();
        assert!(rt.state.graph_panel.is_user_pinned(beta));

        // Unpin lets every pin go; nothing opened along the way.
        rt.update(|s, _| s.graph_unpin_all(GraphWhich::Local));
        assert!(!rt.state.graph_has_pins(GraphWhich::Local));
        assert_eq!(
            rt.state.active_buffer().unwrap().rel_path,
            Path::new("Hub.md")
        );
    }

    #[test]
    fn a_site_can_be_grouped_again_and_a_tag_brings_its_notes_at_one_step() {
        let (_dir, mut rt) = app();
        rt.update(|s, _| {
            s.kernel
                .index
                .upsert_note("Tagged.md".into(), "#research elsewhere");
        });
        run(&mut rt);
        assert!(!ids(&rt.state).contains(&"note:Tagged.md".to_string()));

        // Pick the tag: its other notes come in.
        let tag = rt.state.graph_panel.graph.node("tag:research").unwrap();
        rt.update(|s, tx| s.activate_graph_node(GraphWhich::Local, tag, tx));
        run(&mut rt);
        assert!(ids(&rt.state).contains(&"note:Tagged.md".to_string()));

        // Expand the site, then group it again from the same graph.
        let site = rt
            .state
            .graph_panel
            .graph
            .node("site:site.example")
            .unwrap();
        rt.update(|s, tx| s.activate_graph_node(GraphWhich::Local, site, tx));
        run(&mut rt);
        let site = rt
            .state
            .graph_panel
            .graph
            .node("site:site.example")
            .expect("an expanded site stays, to group it again");
        assert!(ids(&rt.state).contains(&"url:https://site.example/a".to_string()));
        rt.update(|s, tx| s.activate_graph_node(GraphWhich::Local, site, tx));
        run(&mut rt);
        assert!(!ids(&rt.state).contains(&"url:https://site.example/a".to_string()));
    }

    #[test]
    fn the_vault_graph_window_shows_every_note_filters_and_finds() {
        let (_dir, mut rt) = app();
        rt.update(|s, _| s.open_vault_graph());
        assert!(rt.state.vault_graph_showing());
        rt.update(|s, tx| {
            s.poll_graph(tx);
        });
        let has = |rt: &Runtime<AppState>, id: &str| rt.state.vault_graph.graph.node(id).is_some();
        assert!(
            has(&rt, "note:Far.md"),
            "the whole vault, not one note's neighbours"
        );
        assert!(has(&rt, "tag:research"));

        // Hide tags.
        rt.update(|s, tx| {
            s.toggle_vault_graph_filter(GraphFilterKind::Tags);
            s.poll_graph(tx);
        });
        assert!(!has(&rt, "tag:research"));

        // Search picks and centres a note; Enter-style activation opens it.
        rt.update(|s, _| {
            s.vault_graph.search = TextEdit::new("far");
            assert!(s.vault_graph_find());
        });
        let far = rt.state.vault_graph.graph.node("note:Far.md").unwrap();
        assert_eq!(
            rt.state.vault_graph.selected.as_deref(),
            Some("note:Far.md")
        );
        rt.update(|s, tx| s.activate_graph_node(GraphWhich::Vault, far, tx));
        assert_eq!(
            rt.state.active_buffer().unwrap().rel_path,
            Path::new("Far.md")
        );
        // The vault graph doesn't recentre its layout on the open note: nothing is pinned.
        assert!(!rt.state.vault_graph.layout.is_pinned(far));

        // Closing the window stops its work.
        let key = rt
            .state
            .windows
            .registry
            .entries()
            .iter()
            .find(|e| e.content == WindowContent::VaultGraph)
            .unwrap()
            .key
            .clone();
        rt.update(|s, _| s.close_window(&key));
        rt.update(|s, tx| {
            s.kernel.index.upsert_note("Beta.md".into(), "[[Far]]");
            std::thread::sleep(REBUILD_DELAY + Duration::from_millis(20));
            s.poll_graph(tx);
        });
        assert_ne!(
            rt.state.vault_graph.built.as_ref().unwrap().generation,
            rt.state.kernel.graph_generation(),
            "not rebuilt while closed"
        );
    }

    #[test]
    fn a_picked_tag_is_not_built_around_the_next_note() {
        let (_dir, mut rt) = app();
        rt.update(|s, _| {
            s.kernel
                .index
                .upsert_note("Tagged.md".into(), "#research elsewhere");
        });
        run(&mut rt);
        let tag = rt.state.graph_panel.graph.node("tag:research").unwrap();
        rt.update(|s, tx| s.activate_graph_node(GraphWhich::Local, tag, tx));
        run(&mut rt);
        assert!(rt.state.graph_panel.built.as_ref().unwrap().tag.is_some());
        rt.update(|s, tx| {
            s.open_note(Path::new("Far.md"), None);
            s.poll_graph(tx);
        });
        assert_eq!(
            rt.state.graph_panel.built.as_ref().unwrap().tag,
            None,
            "the first build around the new note leaves the old tag out"
        );
    }

    #[test]
    fn vault_search_finds_tags_by_name_follows_and_lets_go_when_cleared() {
        let (_dir, mut rt) = app();
        rt.update(|s, _| s.open_vault_graph());
        rt.update(|s, tx| {
            s.poll_graph(tx);
            s.vault_graph.search = TextEdit::new("research");
            assert!(s.vault_graph_find());
        });
        assert_eq!(
            rt.state.vault_graph.selected.as_deref(),
            Some("tag:research"),
            "\"research\" is the tag's exact name"
        );
        assert_eq!(rt.state.vault_graph.follow.as_deref(), Some("tag:research"));
        // While the layout moves, the found node stays in the middle.
        rt.update(|s, tx| {
            s.vault_graph.layout.reheat(1.0);
            s.poll_graph(tx);
        });
        let panel = &rt.state.vault_graph;
        let idx = panel.graph.node("tag:research").unwrap();
        let p = panel.layout.position(idx);
        assert!((panel.pan[0] + p[0] * panel.zoom).abs() < 0.5);
        assert!((panel.pan[1] + p[1] * panel.zoom).abs() < 0.5);

        rt.update(|s, _| {
            s.vault_graph.search = TextEdit::new("");
            s.vault_graph_find();
        });
        assert_eq!(rt.state.vault_graph.selected, None);
        assert_eq!(rt.state.vault_graph.follow, None);
    }

    #[test]
    fn a_thousand_note_vault_graph_builds_and_settles_within_budget() {
        let dir = tempfile::TempDir::new().unwrap();
        for i in 0..1000 {
            let text = format!(
                "#topic{} [[n{}]] [[n{}]] https://site{}.example/p{i}",
                i % 20,
                (i * 7 + 1) % 1000,
                (i * 13 + 5) % 1000,
                i % 30
            );
            std::fs::write(dir.path().join(format!("n{i}.md")), text).unwrap();
        }
        let mut s = AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s.open_vault_graph();
        let mut rt = Runtime::new(
            s,
            crate::views::shell::app_view,
            (1200.0, 800.0),
            Env::default(),
        );
        let started = Instant::now();
        rt.update(|s, tx| {
            s.poll_graph(tx);
        });
        let first = started.elapsed();
        let n = rt.state.vault_graph.graph.nodes.len();
        assert!(n >= 1000 + 20 + 30, "{n} nodes");
        // A settling frame's layout work stays inside its budget, give or take one step.
        let mut worst = Duration::ZERO;
        for _ in 0..20 {
            let t = Instant::now();
            rt.update(|s, tx| {
                s.poll_graph(tx);
            });
            worst = worst.max(t.elapsed());
        }
        if !cfg!(debug_assertions) {
            assert!(first < Duration::from_millis(60), "first poll {first:?}");
            assert!(worst < Duration::from_millis(12), "a frame {worst:?}");
        }
        eprintln!("vault graph: {n} nodes, first poll {first:?}, worst frame {worst:?}");
    }
}
