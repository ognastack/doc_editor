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
}

impl Layout {
    /// Lay out a new set of nodes and edges, keeping the place of every node already known.
    /// `anchor`, when given, is held at the middle (the open note in a local graph).
    pub fn set_graph(&mut self, ids: &[&str], edges: &[(usize, usize)], anchor: Option<usize>) {
        for (id, body) in self.ids.drain(..).zip(self.bodies.drain(..)) {
            self.remembered.insert(id, body);
        }
        let mut degree = vec![0usize; ids.len()];
        for &(a, b) in edges {
            degree[a] += 1;
            degree[b] += 1;
        }
        let mut bodies: Vec<Option<Body>> = ids
            .iter()
            .map(|id| self.remembered.get(*id).copied())
            .collect();
        let known = bodies.iter().filter(|b| b.is_some()).count();
        // New nodes start beside a placed neighbour, in order, so a new branch grows from
        // where it joins; nodes with no placed neighbour start on a spiral by id.
        let spread = 30.0 * (ids.len() as f32).sqrt().max(1.0);
        loop {
            let mut placed_any = false;
            for &(a, b) in edges {
                for (from, to) in [(a, b), (b, a)] {
                    if bodies[to].is_none()
                        && let Some(near) = bodies[from]
                    {
                        let [jx, jy] = jitter(ids[to], LINK_DISTANCE * 0.6);
                        bodies[to] = Some(Body {
                            pos: [near.pos[0] + jx, near.pos[1] + jy],
                            vel: [0.0; 2],
                            pinned: false,
                        });
                        placed_any = true;
                    }
                }
            }
            if !placed_any {
                match bodies.iter().position(Option::is_none) {
                    Some(i) => {
                        bodies[i] = Some(Body {
                            pos: jitter(ids[i], spread),
                            vel: [0.0; 2],
                            pinned: false,
                        });
                    }
                    None => break,
                }
            }
        }
        self.bodies = bodies.into_iter().map(|b| b.expect("placed")).collect();
        for b in &mut self.bodies {
            // An anchor from an earlier graph is free again unless it is the anchor now.
            b.pinned = false;
        }
        if let Some(a) = anchor.filter(|&a| a < ids.len()) {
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
        self.ids = ids.iter().map(|s| (*s).to_owned()).collect();
        self.edges = edges.to_vec();
        self.degree = degree;
        // A graph that only gained or lost a few nodes settles from where it was.
        let fresh = ids.len() - known.min(ids.len());
        self.heat = if known == 0 {
            1.0
        } else {
            (0.3 + fresh as f32 / ids.len().max(1) as f32).min(1.0)
        };
        if self.remembered.len() > 4 * ids.len().max(256) {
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
        // Repulsion between every pair (fine for the hundreds of nodes a local graph has).
        for i in 0..n {
            for j in i + 1..n {
                let (pi, pj) = (self.bodies[i].pos, self.bodies[j].pos);
                let (mut dx, mut dy) = (pj[0] - pi[0], pj[1] - pi[1]);
                let mut d2 = dx * dx + dy * dy;
                if d2 > CHARGE_RANGE * CHARGE_RANGE {
                    continue;
                }
                if d2 < 1.0 {
                    // Two nodes on one spot: part them in a direction fixed by their order.
                    let angle = (i * 7 + j * 13) as f32;
                    dx = angle.cos();
                    dy = angle.sin();
                    d2 = 1.0;
                }
                let push = CHARGE / d2;
                force[i][0] -= dx * push;
                force[i][1] -= dy * push;
                force[j][0] += dx * push;
                force[j][1] += dy * push;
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
        for (b, f) in self.bodies.iter_mut().zip(&force) {
            if b.pinned {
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
}
