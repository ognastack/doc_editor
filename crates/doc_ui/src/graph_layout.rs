//! Lays out a graph with forces: nodes push each other apart, edges pull their ends together,
//! and a light pull keeps everything near the middle. The simulation cools as it runs and
//! stops once still, so an idle graph costs nothing.
//!
//! Pure geometry with no UI types, so it is tested on its own. Positions are kept by node id:
//! rebuilding the graph (a link added, the open note changed) keeps every node that is still
//! there where it was, and starts a new node beside a neighbour already placed. A node's
//! first spot comes from its id, so the same graph lays out the same way every time.

use std::collections::HashMap;

/// Distance an edge pulls its ends towards.
const LINK_DISTANCE: f32 = 70.0;
/// How hard nodes push apart (scaled by `1/distance`).
const CHARGE: f32 = 900.0;
/// Beyond this, nodes don't push each other.
const CHARGE_RANGE: f32 = 600.0;
/// Pull towards the middle, per unit of distance.
const GRAVITY: f32 = 0.03;
/// Velocity kept from one step to the next.
const VELOCITY_KEEP: f32 = 0.6;
/// How much of the remaining heat each step gives up.
const COOLING: f32 = 0.03;
/// Below this heat the layout is still.
const STILL: f32 = 0.004;
/// Above this many nodes repulsion is approximated (Barnes–Hut).
const EXACT_REPULSION_UP_TO: usize = 300;
/// Barnes–Hut accuracy: a group of nodes this many times further away than it is wide
/// pushes as one.
const THETA: f32 = 0.9;

/// One node's place in the layout.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Body {
    pos: [f32; 2],
    vel: [f32; 2],
    pinned: bool,
}

/// Node positions and the simulation that moves them.
#[derive(Debug, Clone, Default)]
pub struct Layout {
    ids: Vec<String>,
    bodies: Vec<Body>,
    edges: Vec<(usize, usize)>,
    /// Ends per node: an edge between busy nodes pulls less, so hubs don't collapse.
    degree: Vec<usize>,
    /// 1 when just (re)started, falling to 0.
    heat: f32,
    /// Places of nodes no longer in the graph, kept in case they come back.
    remembered: HashMap<String, Body>,
    /// The node held at the middle, by id.
    anchor_id: Option<String>,
}

impl Layout {
    /// Lay out a new set of nodes and edges, keeping the place of every node already known.
    /// `anchor`, when given, is held at the middle (the open note in a local graph).
    pub fn set_graph(&mut self, ids: &[&str], edges: &[(usize, usize)], anchor: Option<usize>) {
        for (id, body) in self.ids.drain(..).zip(self.bodies.drain(..)) {
            self.remembered.insert(id, body);
        }
        // The old anchor is free again; nodes the user pinned stay pinned.
        let new_anchor_id = anchor.and_then(|a| ids.get(a)).map(|s| (*s).to_owned());
        if let Some(old) = self.anchor_id.take()
            && Some(&old) != new_anchor_id.as_ref()
            && let Some(b) = self.remembered.get_mut(&old)
        {
            b.pinned = false;
        }
        let n = ids.len();
        let mut degree = vec![0usize; n];
        let mut adjacent: Vec<Vec<usize>> = vec![Vec::new(); n];
        for &(a, b) in edges {
            degree[a] += 1;
            degree[b] += 1;
            adjacent[a].push(b);
            adjacent[b].push(a);
        }
        let mut bodies: Vec<Option<Body>> = ids
            .iter()
            .map(|id| self.remembered.get(*id).copied())
            .collect();
        let known = bodies.iter().filter(|b| b.is_some()).count();
        // New nodes start beside a placed neighbour, spreading out from what is placed (a
        // breadth-first walk, so each node and edge is looked at once); a part of the graph
        // with nothing placed starts from a spot on a spiral picked by its first node's id.
        let spread = 30.0 * (n as f32).sqrt().max(1.0);
        let mut queue: std::collections::VecDeque<usize> =
            (0..n).filter(|&i| bodies[i].is_some()).collect();
        let mut next_unplaced = 0usize;
        loop {
            while let Some(from) = queue.pop_front() {
                let near = bodies[from].expect("queued nodes are placed").pos;
                for &to in &adjacent[from] {
                    if bodies[to].is_none() {
                        let [jx, jy] = jitter(ids[to], LINK_DISTANCE * 0.6);
                        bodies[to] = Some(Body {
                            pos: [near[0] + jx, near[1] + jy],
                            vel: [0.0; 2],
                            pinned: false,
                        });
                        queue.push_back(to);
                    }
                }
            }
            while next_unplaced < n && bodies[next_unplaced].is_some() {
                next_unplaced += 1;
            }
            if next_unplaced == n {
                break;
            }
            bodies[next_unplaced] = Some(Body {
                pos: jitter(ids[next_unplaced], spread),
                vel: [0.0; 2],
                pinned: false,
            });
            queue.push_back(next_unplaced);
        }
        self.bodies = bodies.into_iter().map(|b| b.expect("placed")).collect();
        if let Some(a) = anchor.filter(|&a| a < n) {
            // A new anchor that was already placed: move everything so it is the middle,
            // rather than pulling it there through its neighbours.
            let [ox, oy] = self.bodies[a].pos;
            if ox != 0.0 || oy != 0.0 {
                for b in &mut self.bodies {
                    b.pos = [b.pos[0] - ox, b.pos[1] - oy];
                }
                for b in self.remembered.values_mut() {
                    b.pos = [b.pos[0] - ox, b.pos[1] - oy];
                }
            }
            self.bodies[a] = Body {
                pos: [0.0, 0.0],
                vel: [0.0; 2],
                pinned: true,
            };
        }
        self.anchor_id = new_anchor_id.filter(|_| anchor.is_some_and(|a| a < n));
        self.ids = ids.iter().map(|s| (*s).to_owned()).collect();
        self.edges = edges.to_vec();
        self.degree = degree;
        // A graph that only gained or lost a few nodes settles from where it was; a layout
        // still settling keeps its heat.
        let fresh = n - known.min(n);
        // The floor shrinks for big graphs, where one changed note shouldn't shake them all.
        let floor = (0.3 * (300.0 / n.max(1) as f32).min(1.0)).max(0.08);
        let heat = if known == 0 {
            1.0
        } else {
            (floor + fresh as f32 / n.max(1) as f32).min(1.0)
        };
        self.heat = self.heat.max(heat);
        if self.remembered.len() > 4 * n.max(256) {
            self.remembered.clear();
        }
    }

    /// Advance the simulation one step. True while it is still moving.
    pub fn step(&mut self) -> bool {
        if self.is_still() {
            return false;
        }
        let n = self.bodies.len();
        let heat = self.heat;
        let mut force = vec![[0.0f32; 2]; n];
        // Repulsion: every pair for a small graph, a Barnes–Hut tree (far groups of nodes push
        // as one) for a big one, so a step stays about n log n.
        if n <= EXACT_REPULSION_UP_TO {
            for i in 0..n {
                for j in i + 1..n {
                    let (pi, pj) = (self.bodies[i].pos, self.bodies[j].pos);
                    let [fx, fy] = push_between(pi, pj, i * 7 + j * 13);
                    force[i][0] += fx;
                    force[i][1] += fy;
                    force[j][0] -= fx;
                    force[j][1] -= fy;
                }
            }
        } else {
            let positions: Vec<[f32; 2]> = self.bodies.iter().map(|b| b.pos).collect();
            let tree = QuadTree::build(&positions);
            let mut stack = Vec::with_capacity(64);
            for (i, f) in force.iter_mut().enumerate() {
                let [fx, fy] = tree.push_on(i, positions[i], &mut stack);
                f[0] += fx;
                f[1] += fy;
            }
        }
        for &(a, b) in &self.edges {
            let (pa, pb) = (self.bodies[a].pos, self.bodies[b].pos);
            let (dx, dy) = (pb[0] - pa[0], pb[1] - pa[1]);
            let d = (dx * dx + dy * dy).sqrt().max(0.01);
            let busy = self.degree[a].min(self.degree[b]).max(1) as f32;
            let pull = (d - LINK_DISTANCE) / d / busy * 0.5;
            force[a][0] += dx * pull;
            force[a][1] += dy * pull;
            force[b][0] -= dx * pull;
            force[b][1] -= dy * pull;
        }
        for ((b, f), id) in self.bodies.iter_mut().zip(&force).zip(&self.ids) {
            if b.pinned {
                b.vel = [0.0; 2];
                continue;
            }
            if !(f[0].is_finite()
                && f[1].is_finite()
                && b.pos[0].is_finite()
                && b.pos[1].is_finite())
            {
                // Never let a bad number spread: put the node back near the middle.
                b.pos = jitter(id, LINK_DISTANCE);
                b.vel = [0.0; 2];
                continue;
            }
            for ((pos, vel), fk) in b.pos.iter_mut().zip(b.vel.iter_mut()).zip(f) {
                let fk = fk - *pos * GRAVITY;
                // A step never jumps further than a link, however strong the push.
                *vel = ((*vel + fk * heat) * VELOCITY_KEEP).clamp(-LINK_DISTANCE, LINK_DISTANCE);
                *pos += *vel;
            }
        }
        self.heat -= self.heat * COOLING;
        !self.is_still()
    }

    /// Run until still (or `max_steps`): for a picture with no animation, like a snapshot.
    pub fn settle(&mut self, max_steps: usize) {
        for _ in 0..max_steps {
            if !self.step() {
                break;
            }
        }
    }

    pub fn is_still(&self) -> bool {
        self.heat < STILL || self.bodies.is_empty()
    }

    /// Warm the simulation up again, e.g. after a node was dragged.
    pub fn reheat(&mut self, heat: f32) {
        self.heat = self.heat.max(heat);
    }

    pub fn len(&self) -> usize {
        self.bodies.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bodies.is_empty()
    }

    pub fn position(&self, i: usize) -> [f32; 2] {
        self.bodies[i].pos
    }

    pub fn positions(&self) -> Vec<[f32; 2]> {
        self.bodies.iter().map(|b| b.pos).collect()
    }

    /// Put node `i` at `pos` and hold it there (dragging).
    pub fn pin(&mut self, i: usize, pos: [f32; 2]) {
        if let Some(b) = self.bodies.get_mut(i) {
            b.pos = pos;
            b.vel = [0.0; 2];
            b.pinned = true;
        }
    }

    pub fn unpin(&mut self, i: usize) {
        if let Some(b) = self.bodies.get_mut(i) {
            b.pinned = false;
        }
    }

    pub fn is_pinned(&self, i: usize) -> bool {
        self.bodies.get(i).is_some_and(|b| b.pinned)
    }

    /// The box holding every node: `[min_x, min_y, max_x, max_y]`.
    pub fn bounds(&self) -> Option<[f32; 4]> {
        let mut it = self.bodies.iter().map(|b| b.pos);
        let first = it.next()?;
        Some(it.fold([first[0], first[1], first[0], first[1]], |r, p| {
            [
                r[0].min(p[0]),
                r[1].min(p[1]),
                r[2].max(p[0]),
                r[3].max(p[1]),
            ]
        }))
    }
}

/// The push node `a` gets from node `b` (and `b` the opposite): along the line between them,
/// `CHARGE / distance`, none beyond [`CHARGE_RANGE`]. Two nodes on one spot part in a
/// direction fixed by `salt`.
fn push_between(a: [f32; 2], b: [f32; 2], salt: usize) -> [f32; 2] {
    let (mut dx, mut dy) = (b[0] - a[0], b[1] - a[1]);
    let mut d2 = dx * dx + dy * dy;
    if d2 > CHARGE_RANGE * CHARGE_RANGE {
        return [0.0; 2];
    }
    if d2 < 1e-6 {
        // On one spot: no direction to push along, so pick one.
        let angle = salt as f32;
        dx = angle.cos();
        dy = angle.sin();
        d2 = 1.0;
    } else if d2 < 1.0 {
        // Very close: the push tops out at a distance of 1.
        let d = d2.sqrt();
        dx /= d;
        dy /= d;
        d2 = 1.0;
    }
    let push = CHARGE / d2;
    [-dx * push, -dy * push]
}

/// A Barnes–Hut quadtree over node positions: each cell knows how many nodes it holds and
/// their middle, so a far cell pushes as one node of that weight.
struct QuadTree {
    cells: Vec<Cell>,
}

struct Cell {
    /// `[x, y, size]` of the square.
    square: [f32; 3],
    count: f32,
    center: [f32; 2],
    /// The one node in a leaf; `usize::MAX` for an inner cell or an empty one.
    node: usize,
    children: [u32; 4],
}

const NO_CHILD: u32 = u32::MAX;
/// Nodes closer than this share a leaf (stops endless splitting of nodes on one spot).
const MIN_CELL: f32 = 0.5;
/// However the nodes lie, the tree is never deeper than this.
const MAX_DEPTH: u32 = 48;
/// The tree's square never reaches further than this from the middle.
const MAX_EXTENT: f32 = 1.0e7;

impl QuadTree {
    fn build(positions: &[[f32; 2]]) -> Self {
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in positions
            .iter()
            .filter(|p| p[0].is_finite() && p[1].is_finite())
        {
            x0 = x0.min(p[0]);
            y0 = y0.min(p[1]);
            x1 = x1.max(p[0]);
            y1 = y1.max(p[1]);
        }
        let mut size = (x1 - x0).max(y1 - y0).max(1.0) * 1.001;
        if !(size.is_finite() && x0.is_finite() && y0.is_finite()) || size > MAX_EXTENT {
            // Huge or broken positions: a bounded square (nodes outside it land in edge
            // cells, and splitting still ends at the depth cap).
            x0 = x0.clamp(-MAX_EXTENT, MAX_EXTENT);
            y0 = y0.clamp(-MAX_EXTENT, MAX_EXTENT);
            if !x0.is_finite() {
                x0 = -MAX_EXTENT;
            }
            if !y0.is_finite() {
                y0 = -MAX_EXTENT;
            }
            size = MAX_EXTENT * 2.0;
        }
        let mut tree = QuadTree {
            cells: vec![Cell::new([x0, y0, size])],
        };
        for (i, &p) in positions.iter().enumerate() {
            if p[0].is_finite() && p[1].is_finite() {
                tree.insert(0, i, p, positions);
            }
        }
        tree
    }

    fn insert(&mut self, cell: usize, node: usize, p: [f32; 2], positions: &[[f32; 2]]) {
        let mut cell = cell;
        let mut depth = 0;
        loop {
            depth += 1;
            let c = &mut self.cells[cell];
            let n = c.count;
            c.center = [
                (c.center[0] * n + p[0]) / (n + 1.0),
                (c.center[1] * n + p[1]) / (n + 1.0),
            ];
            c.count += 1.0;
            let is_leaf = c.children == [NO_CHILD; 4];
            if is_leaf && n == 0.0 {
                c.node = node;
                return;
            }
            if is_leaf && (c.square[2] <= MIN_CELL || depth >= MAX_DEPTH) {
                // Too small to split: the nodes share this leaf.
                return;
            }
            if is_leaf {
                // Move the node already here down a level first.
                let old = c.node;
                c.node = usize::MAX;
                if old != usize::MAX {
                    let child = self.child_for(cell, positions[old]);
                    let ch = &mut self.cells[child];
                    ch.count = 1.0;
                    ch.center = positions[old];
                    ch.node = old;
                }
            }
            cell = self.child_for(cell, p);
        }
    }

    /// The child of `cell` holding `p`, made if missing.
    fn child_for(&mut self, cell: usize, p: [f32; 2]) -> usize {
        let [x, y, size] = self.cells[cell].square;
        let half = size / 2.0;
        let q = usize::from(p[0] >= x + half) + 2 * usize::from(p[1] >= y + half);
        if self.cells[cell].children[q] == NO_CHILD {
            let square = [
                x + if q & 1 == 1 { half } else { 0.0 },
                y + if q & 2 == 2 { half } else { 0.0 },
                half,
            ];
            self.cells.push(Cell::new(square));
            let idx = (self.cells.len() - 1) as u32;
            self.cells[cell].children[q] = idx;
        }
        self.cells[cell].children[q] as usize
    }

    /// The push on node `i` at `p` from every other node.
    fn push_on(&self, i: usize, p: [f32; 2], stack: &mut Vec<usize>) -> [f32; 2] {
        let mut force = [0.0f32; 2];
        stack.clear();
        stack.push(0);
        while let Some(ci) = stack.pop() {
            let c = &self.cells[ci];
            if c.count == 0.0 {
                continue;
            }
            let is_leaf = c.children == [NO_CHILD; 4];
            let [x, y, size] = c.square;
            let holds_p = p[0] >= x && p[0] <= x + size && p[1] >= y && p[1] <= y + size;
            if is_leaf {
                // A leaf: its node (or the few nodes sharing a tiny one), less `i` if it is
                // one of them.
                let (weight, center) = if c.node == i || (holds_p && c.count > 1.0) {
                    let w = c.count - 1.0;
                    if w <= 0.0 {
                        continue;
                    }
                    let center = [
                        (c.center[0] * c.count - p[0]) / w,
                        (c.center[1] * c.count - p[1]) / w,
                    ];
                    (w, center)
                } else {
                    (c.count, c.center)
                };
                let [fx, fy] = push_between(p, center, i * 7 + ci * 13);
                force[0] += fx * weight;
                force[1] += fy * weight;
                continue;
            }
            let (dx, dy) = (c.center[0] - p[0], c.center[1] - p[1]);
            let d = (dx * dx + dy * dy).sqrt();
            if !holds_p && d > 0.0 && size / d < THETA {
                let [fx, fy] = push_between(p, c.center, ci);
                force[0] += fx * c.count;
                force[1] += fy * c.count;
            } else {
                stack.extend(
                    c.children
                        .iter()
                        .filter(|&&k| k != NO_CHILD)
                        .map(|&k| k as usize),
                );
            }
        }
        force
    }
}

impl Cell {
    fn new(square: [f32; 3]) -> Self {
        Cell {
            square,
            count: 0.0,
            center: [0.0; 2],
            node: usize::MAX,
            children: [NO_CHILD; 4],
        }
    }
}

/// A point within `radius` of the origin picked by `id` (FNV-1a), the same every run.
fn jitter(id: &str, radius: f32) -> [f32; 2] {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in id.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    let angle = (h & 0xffff) as f32 / 65535.0 * std::f32::consts::TAU;
    let dist = (0.35 + ((h >> 16) & 0xffff) as f32 / 65535.0 * 0.65) * radius;
    [angle.cos() * dist, angle.sin() * dist]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn star(n: usize) -> (Vec<String>, Vec<(usize, usize)>) {
        let ids = (0..n).map(|i| format!("note:{i}")).collect();
        let edges = (1..n).map(|i| (0, i)).collect();
        (ids, edges)
    }

    fn refs(ids: &[String]) -> Vec<&str> {
        ids.iter().map(String::as_str).collect()
    }

    fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
    }

    #[test]
    fn settles_and_stops() {
        let (ids, edges) = star(12);
        let mut l = Layout::default();
        l.set_graph(&refs(&ids), &edges, Some(0));
        let mut steps = 0;
        while l.step() {
            steps += 1;
            assert!(steps < 1000, "never settles");
        }
        assert!(l.is_still());
        assert!(!l.step(), "a still layout does no work");
        // The anchor stays in the middle; leaves sit near a link's length away, apart.
        assert_eq!(l.position(0), [0.0, 0.0]);
        for i in 1..12 {
            let d = dist(l.position(0), l.position(i));
            assert!((20.0..300.0).contains(&d), "leaf {i} at {d}");
            for j in i + 1..12 {
                assert!(
                    dist(l.position(i), l.position(j)) > 10.0,
                    "{i} and {j} overlap"
                );
            }
        }
        for p in l.positions() {
            assert!(p[0].is_finite() && p[1].is_finite());
        }
    }

    #[test]
    fn the_same_graph_lays_out_the_same_way() {
        let (ids, edges) = star(20);
        let run = || {
            let mut l = Layout::default();
            l.set_graph(&refs(&ids), &edges, None);
            l.settle(2000);
            l.positions()
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn rebuilding_keeps_places_and_grows_from_neighbours() {
        let (mut ids, mut edges) = star(8);
        let mut l = Layout::default();
        l.set_graph(&refs(&ids), &edges, Some(0));
        l.settle(2000);
        let before = l.positions();
        // One new leaf on node 3.
        ids.push("note:new".into());
        edges.push((3, 8));
        l.set_graph(&refs(&ids), &edges, Some(0));
        for (i, p) in before.iter().enumerate() {
            assert_eq!(l.position(i), *p, "node {i} kept its place");
        }
        assert!(
            dist(l.position(8), l.position(3)) <= LINK_DISTANCE,
            "starts beside 3"
        );
        assert!(l.heat < 1.0, "a small change settles from where it was");
        l.settle(2000);
        // Removing nodes and adding them back puts them where they were.
        let settled = l.positions();
        l.set_graph(&refs(&ids[..4]), &edges[..3], Some(0));
        l.set_graph(&refs(&ids), &edges, Some(0));
        assert_eq!(l.positions(), settled);
    }

    #[test]
    fn pinned_nodes_hold_and_nodes_on_one_spot_part() {
        let ids = ["a", "b", "c"];
        let mut l = Layout::default();
        l.set_graph(&ids, &[(0, 1)], None);
        l.pin(2, [500.0, 500.0]);
        l.bodies[0].pos = [10.0, 10.0];
        l.bodies[1].pos = [10.0, 10.0];
        l.reheat(1.0);
        l.settle(500);
        assert_eq!(l.position(2), [500.0, 500.0]);
        assert!(dist(l.position(0), l.position(1)) > 5.0);
        l.unpin(2);
        assert!(!l.is_pinned(2));
    }

    #[test]
    fn empty_and_single() {
        let mut l = Layout::default();
        l.set_graph(&[], &[], None);
        assert!(l.is_still() && l.bounds().is_none());
        l.set_graph(&["only"], &[], Some(0));
        l.settle(100);
        assert_eq!(l.bounds(), Some([0.0, 0.0, 0.0, 0.0]));
    }

    #[test]
    fn pins_outlive_a_rebuild_and_a_moved_anchor_is_freed() {
        let (ids, edges) = star(6);
        let mut l = Layout::default();
        l.set_graph(&refs(&ids), &edges, Some(0));
        l.settle(2000);
        l.pin(3, [200.0, 50.0]);
        // The same graph again (something elsewhere changed): the pin holds.
        l.set_graph(&refs(&ids), &edges, Some(0));
        assert!(l.is_pinned(3));
        assert_eq!(l.position(3), [200.0, 50.0]);
        // Another anchor: the old one is free, the user's pin still holds.
        l.set_graph(&refs(&ids), &edges, Some(1));
        assert!(!l.is_pinned(0));
        assert!(l.is_pinned(1) && l.is_pinned(3));
    }

    #[test]
    fn a_rebuild_never_cools_a_layout_still_settling() {
        let (ids, edges) = star(8);
        let mut l = Layout::default();
        l.set_graph(&refs(&ids), &edges, Some(0));
        let heat = l.heat;
        l.set_graph(&refs(&ids), &edges, Some(0));
        assert!(l.heat >= heat);
    }

    #[test]
    fn a_big_graph_steps_fast_with_the_tree_and_pushes_like_exact() {
        // Barnes–Hut's push is close to every-pair's.
        let n = 400;
        let positions: Vec<[f32; 2]> = (0..n).map(|i| jitter(&format!("n{i}"), 250.0)).collect();
        let tree = QuadTree::build(&positions);
        let mut worst = 0.0f32;
        let mut scale = 0.0f32;
        for i in (0..n).step_by(37) {
            let mut exact = [0.0f32; 2];
            for j in 0..n {
                if j != i {
                    let f = push_between(positions[i], positions[j], 0);
                    exact[0] += f[0];
                    exact[1] += f[1];
                }
            }
            let approx = tree.push_on(i, positions[i], &mut Vec::new());
            worst = worst.max(dist(exact, approx));
            scale = scale.max(exact[0].hypot(exact[1]));
        }
        assert!(worst <= scale * 0.15 + 1.0, "off by {worst} of {scale}");

        // A 3,000-note tag hub (depth 2 around a busy tag) settles, finite, without
        // freezing: each step is far from every-pair's 3,000² work.
        let (ids, edges) = star(3000);
        let mut l = Layout::default();
        l.set_graph(&refs(&ids), &edges, Some(0));
        let started = std::time::Instant::now();
        for _ in 0..10 {
            l.step();
        }
        let per_step = started.elapsed() / 10;
        assert!(
            per_step
                < std::time::Duration::from_millis(if cfg!(debug_assertions) { 250 } else { 8 }),
            "{per_step:?} a step"
        );
        assert!(
            l.positions()
                .iter()
                .all(|p| p[0].is_finite() && p[1].is_finite())
        );
    }

    #[test]
    fn huge_and_broken_positions_never_hang_or_spread() {
        let ids: Vec<String> = (0..400).map(|i| format!("n{i}")).collect();
        let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        let edges: Vec<(usize, usize)> = (1..400).map(|i| (0, i)).collect();
        let mut l = Layout::default();
        l.set_graph(&refs, &edges, Some(0));
        l.bodies[5].pos = [3e38, 0.0];
        l.bodies[6].pos = [-3e38, 0.0];
        l.bodies[7].pos = [f32::NAN, 1.0];
        for _ in 0..3 {
            l.step();
        }
        assert!(
            l.bodies
                .iter()
                .all(|b| b.pos[0].is_finite() && b.pos[1].is_finite()),
            "every node ends up somewhere real"
        );
    }

    #[test]
    fn placing_a_long_chain_is_linear() {
        // Edges listed far end first: the old repeat-until-placed loop was quadratic here.
        let n = 20_000;
        let ids: Vec<String> = (0..n).map(|i| format!("n{i}")).collect();
        let edges: Vec<(usize, usize)> = (1..n).rev().map(|i| (i - 1, i)).collect();
        let mut l = Layout::default();
        let started = std::time::Instant::now();
        l.set_graph(&refs(&ids), &edges, Some(0));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(l.len(), n);
    }
}
