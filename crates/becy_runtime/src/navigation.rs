//! Navigation and AI: a baked walkable surface, pathfinding, agents that
//! follow paths, patrol routes and a built-in AI controller.
//!
//! * [`NavMeshSurface`]: the volume to bake and the agent dimensions (radius,
//!   height, max slope, step height). Baking rasterizes the triangles of the
//!   scene's static meshes into a 2.5D grid of walkable cells: a cell is
//!   walkable where an upward surface is flat enough, has head room for the
//!   agent, and is at least the agent radius away from edges, walls and
//!   steps that are too high. The result ([`NavMesh`]) is runtime data, never
//!   saved; it is baked when the game starts (and on demand in the editor).
//! * Pathfinding: A* over the cells (8 directions; diagonals don't cut
//!   corners; steps up to `step_height`), then string pulling so paths are
//!   straight lines between corners.
//! * [`NavAgent`]: moves along paths at its speed, on the surface. Game code
//!   calls [`NavAgentState::set_destination`]. Agents with a
//!   [`crate::physics::CharacterBody`] are steered through its `input`
//!   instead (physics moves them).
//! * [`PatrolRoute`]: waypoints (scene objects) visited in order.
//! * [`AiController`]: Idle/Patrol → Chase (target with a tag seen within
//!   the detection radius and field of view, with line of sight) → Attack
//!   in range → Return when the target is lost. Decisions are visible in
//!   [`AiState`] and announced as [`AiEvent`] messages.

use crate::inspect::{Category, ComponentCategory, InspectorRange};
use crate::{EntityIndex, ObjectRef, SceneObject};
use bevy::prelude::*;
use std::collections::BinaryHeap;

// ============================================================ authoring

/// Bake volume and agent settings. Put it on an object at the centre of the
/// level; `size` is the box around it to bake.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Navigation"))]
pub struct NavMeshSurface {
    /// Bake box (centred on the object).
    pub size: Vec3,
    /// Grid resolution (metres). Smaller = more precise, slower to bake.
    #[reflect(@InspectorRange::new(0.05, 2.0))]
    pub cell_size: f32,
    #[reflect(@Category("Agent"), @InspectorRange::new(0.0, 5.0))]
    pub agent_radius: f32,
    #[reflect(@Category("Agent"), @InspectorRange::new(0.1, 10.0))]
    pub agent_height: f32,
    /// Steepest walkable slope.
    #[reflect(@Category("Agent"), @InspectorRange::new(0.0, 89.0))]
    pub max_slope_degrees: f32,
    /// Highest step an agent climbs (stairs, kerbs).
    #[reflect(@Category("Agent"), @InspectorRange::new(0.0, 5.0))]
    pub step_height: f32,
    /// Bake when the game starts.
    pub bake_on_start: bool,
}

impl Default for NavMeshSurface {
    fn default() -> Self {
        Self {
            size: Vec3::new(40.0, 10.0, 40.0),
            cell_size: 0.25,
            agent_radius: 0.4,
            agent_height: 1.8,
            max_slope_degrees: 40.0,
            step_height: 0.35,
            bake_on_start: true,
        }
    }
}

/// Leave this object (and its children) out of baking (props that move).
#[derive(Component, Reflect, Clone, Copy, Default, Debug)]
#[reflect(Component, Default, Clone, @ComponentCategory("Navigation"))]
pub struct NavIgnore;

/// A box that changes walking cost (mud, water: avoid; road: prefer) or
/// isn't walkable at all. Applied when baking.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Navigation"))]
pub struct NavArea {
    /// Size of the box (centred on the object, rotated with it).
    pub size: Vec3,
    /// Cost multiplier (1 = normal, 3 = avoid, 0.5 = prefer).
    #[reflect(@InspectorRange::new(0.05, 100.0))]
    pub cost: f32,
    /// Not walkable at all (a no-go zone).
    pub blocked: bool,
}

impl Default for NavArea {
    fn default() -> Self {
        Self {
            size: Vec3::new(4.0, 2.0, 4.0),
            cost: 3.0,
            blocked: false,
        }
    }
}

/// An off-mesh connection from this object to `end` (local offset): jumps
/// across gaps, ladders, teleporters. Agents move straight along it.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Navigation"))]
pub struct NavLink {
    /// The other end, relative to this object.
    pub end: Vec3,
    /// Usable both ways.
    pub bidirectional: bool,
    /// Extra cost (metres-equivalent) of taking the link.
    #[reflect(@InspectorRange::new(0.0, 100.0))]
    pub cost: f32,
}

impl Default for NavLink {
    fn default() -> Self {
        Self {
            end: Vec3::new(0.0, 0.0, 3.0),
            bidirectional: true,
            cost: 1.0,
        }
    }
}

/// A moving or temporary obstacle (a crate, a closed door): blocks the
/// cells under it at runtime without re-baking; agents re-plan around it.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Navigation"))]
pub struct NavObstacle {
    /// Half size of the blocked box (rotated with the object).
    pub half_extents: Vec3,
}

impl Default for NavObstacle {
    fn default() -> Self {
        Self {
            half_extents: Vec3::splat(0.5),
        }
    }
}

/// Walks along paths on the nav mesh.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Navigation"))]
pub struct NavAgent {
    /// Metres per second.
    #[reflect(@InspectorRange::new(0.0, 50.0))]
    pub speed: f32,
    /// Turn rate (degrees per second; 0 = don't rotate).
    #[reflect(@InspectorRange::new(0.0, 2000.0))]
    pub turn_speed: f32,
    /// Stop this close to the destination.
    #[reflect(@InspectorRange::new(0.0, 10.0))]
    pub stopping_distance: f32,
    /// Height of the object's origin above the ground.
    pub base_offset: f32,
    /// Keep this far from other agents (0 = no avoidance).
    #[reflect(default, @InspectorRange::new(0.0, 10.0))]
    pub avoidance_radius: f32,
}

impl Default for NavAgent {
    fn default() -> Self {
        Self {
            speed: 3.5,
            turn_speed: 540.0,
            stopping_distance: 0.2,
            base_offset: 0.0,
            avoidance_radius: 0.5,
        }
    }
}

/// Waypoints visited in order by an agent's AI (or game code).
#[derive(Component, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Component, Default, Clone, @ComponentCategory("Navigation"))]
pub struct PatrolRoute {
    pub waypoints: Vec<ObjectRef>,
    /// Back and forth instead of looping.
    pub ping_pong: bool,
    /// Seconds to wait at each waypoint.
    pub wait: f32,
}

/// A simple enemy brain: patrol, notice, chase, attack, give up.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Navigation"))]
pub struct AiController {
    /// Objects with this tag (Tags component) are targets.
    pub target_tag: String,
    #[reflect(@Category("Senses"), @InspectorRange::new(0.0, 500.0))]
    pub detection_radius: f32,
    /// Field of view (degrees, 360 = all around).
    #[reflect(@Category("Senses"), @InspectorRange::new(1.0, 360.0))]
    pub field_of_view: f32,
    /// Give up beyond this distance…
    #[reflect(@Category("Senses"), @InspectorRange::new(0.0, 1000.0))]
    pub lose_radius: f32,
    /// …after this many seconds without seeing the target.
    #[reflect(@Category("Senses"), @InspectorRange::new(0.0, 60.0))]
    pub forget_after: f32,
    #[reflect(@Category("Combat"), @InspectorRange::new(0.0, 100.0))]
    pub attack_range: f32,
    #[reflect(@Category("Combat"), @InspectorRange::new(0.0, 60.0))]
    pub attack_cooldown: f32,
    /// Speed multiplier while chasing.
    #[reflect(@Category("Combat"), @InspectorRange::new(0.1, 5.0))]
    pub chase_speed: f32,
}

impl Default for AiController {
    fn default() -> Self {
        Self {
            target_tag: "player".into(),
            detection_radius: 8.0,
            field_of_view: 120.0,
            lose_radius: 14.0,
            forget_after: 3.0,
            attack_range: 1.5,
            attack_cooldown: 1.0,
            chase_speed: 1.4,
        }
    }
}

// ============================================================ nav mesh data

/// Baked walkable grid (runtime only).
#[derive(Component, Clone, Debug)]
pub struct NavMesh {
    /// World position of cell (0, 0)'s corner.
    pub origin: Vec2,
    pub cell: f32,
    pub width: usize,
    pub depth: usize,
    /// Walkable levels stacked in the grid (a bridge over a road = 2). A
    /// cell's row `z` holds its level too: level = `z / depth`.
    pub layers: usize,
    /// Walkable height per cell (`None` = blocked).
    pub heights: Vec<Option<f32>>,
    /// Connected region per walkable cell (`u32::MAX` = none). Regions
    /// joined by off-mesh links share a number.
    pub regions: Vec<u32>,
    pub step: f32,
    /// Walking cost multiplier per cell (NavArea; 1 = normal).
    pub costs: Vec<f32>,
    /// Cells blocked right now by dynamic obstacles (not baked).
    pub blocked: Vec<bool>,
    /// Off-mesh links: (from cell index, to cell index, extra cost, from point, to point).
    pub links: Vec<(usize, usize, f32, Vec3, Vec3)>,
    /// Bake statistics: walkable cells, triangles rasterized, milliseconds.
    pub stats: (usize, usize, f32),
}

pub type Cell = (usize, usize);

impl NavMesh {
    pub fn index(&self, c: Cell) -> usize {
        c.1 * self.width + c.0
    }
    /// Rows of the grid (all levels).
    pub fn rows(&self) -> usize {
        self.depth * self.layers.max(1)
    }
    /// (x, z, level) of a cell.
    pub fn planar(&self, c: Cell) -> (usize, usize, usize) {
        (c.0, c.1 % self.depth.max(1), c.1 / self.depth.max(1))
    }
    /// The cell at planar (x, z) on `level`.
    pub fn at(&self, x: usize, z: usize, level: usize) -> Cell {
        (x, level * self.depth + z)
    }
    /// The cell under `p`: on the level whose floor is just below `p`
    /// (within a step), else the nearest level.
    pub fn cell_of(&self, p: Vec3) -> Option<Cell> {
        let x = ((p.x - self.origin.x) / self.cell).floor();
        let z = ((p.z - self.origin.y) / self.cell).floor();
        if !(x >= 0.0 && z >= 0.0 && (x as usize) < self.width && (z as usize) < self.depth) {
            return None;
        }
        let (x, z) = (x as usize, z as usize);
        if self.layers <= 1 {
            return Some((x, z));
        }
        let levels: Vec<(usize, f32)> = (0..self.layers)
            .filter_map(|l| self.height(self.at(x, z, l)).map(|h| (l, h)))
            .collect();
        let below = levels
            .iter()
            .filter(|(_, h)| *h <= p.y + self.step + 0.25)
            .max_by(|a, b| a.1.total_cmp(&b.1));
        let level = below
            .or_else(|| {
                levels
                    .iter()
                    .min_by(|a, b| (a.1 - p.y).abs().total_cmp(&(b.1 - p.y).abs()))
            })
            .map(|(l, _)| *l)
            .unwrap_or(0);
        Some(self.at(x, z, level))
    }
    pub fn center(&self, c: Cell) -> Vec3 {
        let h = self.heights[self.index(c)].unwrap_or(0.0);
        let (x, z, _) = self.planar(c);
        Vec3::new(
            self.origin.x + (x as f32 + 0.5) * self.cell,
            h,
            self.origin.y + (z as f32 + 0.5) * self.cell,
        )
    }
    /// The neighbour of `c` at planar offset (dx, dz) that an agent can step
    /// onto (on whichever level lines up with `c`'s height).
    pub fn neighbour(&self, c: Cell, dx: i64, dz: i64) -> Option<Cell> {
        let (x, z, _) = self.planar(c);
        let (nx, nz) = (x as i64 + dx, z as i64 + dz);
        if nx < 0 || nz < 0 || nx as usize >= self.width || nz as usize >= self.depth {
            return None;
        }
        let h = self.height(c)?;
        (0..self.layers.max(1))
            .map(|l| self.at(nx as usize, nz as usize, l))
            .filter(|n| {
                self.height(*n)
                    .is_some_and(|nh| (nh - h).abs() <= self.step + 1e-4)
            })
            .min_by(|a, b| {
                (self.height(*a).unwrap() - h)
                    .abs()
                    .total_cmp(&(self.height(*b).unwrap() - h).abs())
            })
    }
    pub fn height(&self, c: Cell) -> Option<f32> {
        self.heights[self.index(c)]
    }
    pub fn walkable(&self, c: Cell) -> bool {
        self.height(c).is_some()
    }
    pub fn walkable_count(&self) -> usize {
        self.heights.iter().filter(|h| h.is_some()).count()
    }
    /// Can an agent step from `a` to its neighbour `b`?
    fn passable(&self, a: Cell, b: Cell) -> bool {
        if self.blocked.get(self.index(b)).copied().unwrap_or(false)
            || self.blocked.get(self.index(a)).copied().unwrap_or(false)
        {
            return false;
        }
        self.passable_static(a, b)
    }
    fn passable_static(&self, a: Cell, b: Cell) -> bool {
        match (self.height(a), self.height(b)) {
            (Some(ha), Some(hb)) => (ha - hb).abs() <= self.step + 1e-4,
            _ => false,
        }
    }
    /// Cost multiplier of a cell.
    pub fn cost(&self, c: Cell) -> f32 {
        self.costs.get(self.index(c)).copied().unwrap_or(1.0)
    }
    /// Recompute which cells dynamic obstacles block (oriented boxes).
    /// Returns whether anything changed.
    pub fn apply_obstacles(&mut self, obstacles: &[(GlobalTransform, Vec3)]) -> bool {
        let mut next = vec![false; self.width * self.rows()];
        for (gt, half) in obstacles {
            let inv = gt.affine().inverse();
            // Cells overlapping the box's footprint (with the cell's half size as margin).
            let corners: Vec<Vec3> = [-1.0f32, 1.0]
                .iter()
                .flat_map(|x| [-1.0f32, 1.0].map(move |z| Vec3::new(*x, 0.0, z)))
                .map(|c| gt.transform_point(c * *half))
                .collect();
            let (lo, hi) = corners.iter().fold((Vec3::MAX, Vec3::MIN), |(lo, hi), c| {
                (lo.min(*c), hi.max(*c))
            });
            let x0 = ((lo.x - self.origin.x) / self.cell).floor().max(0.0) as usize;
            let z0 = ((lo.z - self.origin.y) / self.cell).floor().max(0.0) as usize;
            let x1 =
                (((hi.x - self.origin.x) / self.cell).ceil().max(0.0) as usize).min(self.width);
            let z1 =
                (((hi.z - self.origin.y) / self.cell).ceil().max(0.0) as usize).min(self.depth);
            for level in 0..self.layers.max(1) {
                for z in z0..z1 {
                    for x in x0..x1 {
                        let c = self.at(x, z, level);
                        let Some(h) = self.height(c) else { continue };
                        let p = Vec3::new(
                            self.origin.x + (x as f32 + 0.5) * self.cell,
                            h,
                            self.origin.y + (z as f32 + 0.5) * self.cell,
                        );
                        let l = inv.transform_point3(p);
                        let m = self.cell * 0.5;
                        if l.x.abs() <= half.x + m
                            && l.z.abs() <= half.z + m
                            && l.y.abs() <= half.y + 1.0
                        {
                            next[self.index(c)] = true;
                        }
                    }
                }
            }
        }
        let changed = next != self.blocked;
        self.blocked = next;
        changed
    }
    /// Height of the surface under `p` (if on the mesh).
    pub fn sample_height(&self, p: Vec3) -> Option<f32> {
        self.cell_of(p).and_then(|c| self.height(c))
    }
    /// The walkable cell nearest to `p` (within `max_cells` rings).
    pub fn nearest_walkable(&self, p: Vec3, max_cells: usize) -> Option<Cell> {
        let x = ((p.x - self.origin.x) / self.cell).floor() as i64;
        let z = ((p.z - self.origin.y) / self.cell).floor() as i64;
        let mut best: Option<(f32, Cell)> = None;
        for r in 0..=max_cells as i64 {
            for dz in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dz.abs()) != r {
                        continue;
                    }
                    let (cx, cz) = (x + dx, z + dz);
                    if cx < 0 || cz < 0 || cx as usize >= self.width || cz as usize >= self.depth {
                        continue;
                    }
                    for level in 0..self.layers.max(1) {
                        let c = self.at(cx as usize, cz as usize, level);
                        if let Some(h) = self.height(c) {
                            // Vertical distance counts extra (prefer the floor you're on).
                            let q = self.center(c).with_y(h);
                            let d = q.xz().distance_squared(p.xz()) + 4.0 * (q.y - p.y).powi(2);
                            if best.is_none_or(|b| d < b.0) {
                                best = Some((d, c));
                            }
                        }
                    }
                }
            }
            if best.is_some() {
                break;
            }
        }
        best.map(|b| b.1)
    }
    /// Straight walk between two cells stays on walkable, step-compatible cells.
    pub fn line_of_sight(&self, a: Vec3, b: Vec3) -> bool {
        let (Some(mut prev), Some(_)) = (self.cell_of(a), self.cell_of(b)) else {
            return false;
        };
        if !self.walkable(prev) {
            return false;
        }
        let d = b - a;
        let steps = ((d.x.abs().max(d.z.abs())) / (self.cell * 0.25))
            .ceil()
            .max(1.0) as usize;
        for i in 1..=steps {
            let p = a + d * (i as f32 / steps as f32);
            let Some(c) = self.cell_of(p) else {
                return false;
            };
            if c != prev {
                if !self.passable(prev, c) {
                    return false;
                }
                // Moving diagonally between cells: both side cells must be open.
                let (pp, cp) = (self.planar(prev), self.planar(c));
                let (dx, dz) = (cp.0 as i64 - pp.0 as i64, cp.1 as i64 - pp.1 as i64);
                if dx != 0
                    && dz != 0
                    && !(self
                        .neighbour(prev, dx, 0)
                        .is_some_and(|s| self.passable(prev, s))
                        && self
                            .neighbour(prev, 0, dz)
                            .is_some_and(|s| self.passable(prev, s)))
                {
                    return false;
                }
                prev = c;
            }
        }
        true
    }

    /// Shortest path from `from` to `to` (smoothed corners, world points),
    /// `None` when unreachable.
    pub fn find_path(&self, from: Vec3, to: Vec3) -> Option<Vec<Vec3>> {
        let snap = (1.5 / self.cell).ceil() as usize;
        let start = self.nearest_walkable(from, snap)?;
        let goal = self.nearest_walkable(to, snap)?;
        if self.regions[self.index(start)] != self.regions[self.index(goal)] {
            return None;
        }
        let goal_point = {
            let c = self.center(goal);
            if self.cell_of(to) == Some(goal) {
                to.with_y(c.y)
            } else {
                c
            }
        };
        if start == goal {
            return Some(vec![goal_point]);
        }
        // A* (octile heuristic).
        let n = self.width * self.rows();
        let mut g = vec![f32::INFINITY; n];
        let mut came = vec![usize::MAX; n];
        #[derive(PartialEq)]
        struct Node(f32, usize);
        impl Eq for Node {}
        impl PartialOrd for Node {
            fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(o))
            }
        }
        impl Ord for Node {
            fn cmp(&self, o: &Self) -> std::cmp::Ordering {
                o.0.total_cmp(&self.0)
            }
        }
        let gp = self.planar(goal);
        let h = |c: Cell| {
            let cp = self.planar(c);
            let dx = (cp.0 as f32 - gp.0 as f32).abs();
            let dz = (cp.1 as f32 - gp.1 as f32).abs();
            (dx.max(dz) + (std::f32::consts::SQRT_2 - 1.0) * dx.min(dz)) * self.cell
        };
        let si = self.index(start);
        g[si] = 0.0;
        let mut open = BinaryHeap::new();
        open.push(Node(h(start), si));
        let gi = self.index(goal);
        while let Some(Node(_, i)) = open.pop() {
            if i == gi {
                break;
            }
            let c = (i % self.width, i / self.width);
            for (dx, dz) in [
                (-1i64, 0i64),
                (1, 0),
                (0, -1),
                (0, 1),
                (-1, -1),
                (1, -1),
                (-1, 1),
                (1, 1),
            ] {
                let Some(nc) = self.neighbour(c, dx, dz) else {
                    continue;
                };
                if !self.passable(c, nc) {
                    continue;
                }
                if dx != 0
                    && dz != 0
                    && !(self
                        .neighbour(c, dx, 0)
                        .is_some_and(|s| self.passable(c, s))
                        && self
                            .neighbour(c, 0, dz)
                            .is_some_and(|s| self.passable(c, s)))
                {
                    continue;
                }
                let step = if dx != 0 && dz != 0 {
                    std::f32::consts::SQRT_2
                } else {
                    1.0
                } * self.cell;
                let dh = (self.height(c).unwrap() - self.height(nc).unwrap()).abs();
                let ng = g[i] + (step + dh) * 0.5 * (self.cost(c) + self.cost(nc));
                let ni = self.index(nc);
                if ng < g[ni] {
                    g[ni] = ng;
                    came[ni] = i;
                    open.push(Node(ng + h(nc), ni));
                }
            }
            // Off-mesh links leaving this cell.
            for (from, to, extra, a, b) in &self.links {
                if *from == i && !self.blocked.get(*to).copied().unwrap_or(false) {
                    let ng = g[i] + a.distance(*b) + extra;
                    if ng < g[*to] {
                        g[*to] = ng;
                        came[*to] = i;
                        open.push(Node(ng + h((*to % self.width, *to / self.width)), *to));
                    }
                }
            }
        }
        if came[gi] == usize::MAX {
            return None;
        }
        let mut cells = vec![gi];
        while *cells.last().unwrap() != si {
            cells.push(came[*cells.last().unwrap()]);
        }
        cells.reverse();
        let mut points: Vec<Vec3> = cells
            .iter()
            .map(|i| self.center((i % self.width, i / self.width)))
            .collect();
        *points.first_mut().unwrap() = from.with_y(points[0].y);
        *points.last_mut().unwrap() = goal_point;
        // Smooth each walking stretch separately; link hops are kept as is.
        let mut out = Vec::new();
        let mut seg = vec![points[0]];
        for w in 1..cells.len() {
            let (pi, ci) = (cells[w - 1], cells[w]);
            let is_link = self.links.iter().any(|(f, t, ..)| *f == pi && *t == ci)
                && !self.is_neighbour(pi, ci);
            if is_link {
                out.extend(self.smooth(&seg));
                out.push(points[w]);
                seg = vec![points[w]];
            } else {
                seg.push(points[w]);
            }
        }
        out.extend(self.smooth(&seg));
        Some(out)
    }

    fn is_neighbour(&self, a: usize, b: usize) -> bool {
        let pa = self.planar((a % self.width, a / self.width));
        let pb = self.planar((b % self.width, b / self.width));
        (pa.0 as i64 - pb.0 as i64).abs() <= 1 && (pa.1 as i64 - pb.1 as i64).abs() <= 1
    }

    /// Highest cell cost on the straight line from `a` to `b`.
    fn max_cost_along(&self, a: Vec3, b: Vec3) -> f32 {
        let d = b - a;
        let steps = ((d.x.abs().max(d.z.abs())) / (self.cell * 0.25))
            .ceil()
            .max(1.0) as usize;
        (0..=steps)
            .filter_map(|i| self.cell_of(a + d * (i as f32 / steps as f32)))
            .map(|c| self.cost(c))
            .fold(0.0, f32::max)
    }
    /// Highest cell cost under a list of points.
    fn max_cost_of(&self, points: &[Vec3]) -> f32 {
        points
            .iter()
            .filter_map(|p| self.cell_of(*p))
            .map(|c| self.cost(c))
            .fold(0.0, f32::max)
    }

    /// String pulling: keep only corners the agent can't see past.
    pub fn smooth(&self, points: &[Vec3]) -> Vec<Vec3> {
        if points.len() <= 2 {
            return points.iter().skip(1).copied().collect();
        }
        let mut out = Vec::new();
        let mut i = 0;
        while i < points.len() - 1 {
            let mut j = points.len() - 1;
            // A shortcut must be walkable and no costlier (NavArea) than
            // the cells of the path it replaces.
            while j > i + 1
                && !(self.line_of_sight(points[i], points[j])
                    && self.max_cost_along(points[i], points[j])
                        <= self.max_cost_of(&points[i..=j]) + 1e-4)
            {
                j -= 1;
            }
            out.push(points[j]);
            i = j;
        }
        out
    }
}

// ============================================================ baking

/// Most walkable levels stacked in one column.
pub const MAX_LEVELS: usize = 8;

/// Triangles to bake from: world-space positions of scene meshes.
pub struct BakeInput {
    pub triangles: Vec<[Vec3; 3]>,
    /// Cost areas: (transform, area).
    pub areas: Vec<(GlobalTransform, NavArea)>,
    /// Off-mesh links: (start, end, bidirectional, cost), world space.
    pub links: Vec<(Vec3, Vec3, bool, f32)>,
}

/// Bake a surface from triangles.
pub fn bake(surface: &NavMeshSurface, center: Vec3, input: &BakeInput) -> NavMesh {
    let t0 = std::time::Instant::now();
    let cell = surface.cell_size.max(0.02);
    let half = surface.size.abs() * 0.5;
    let origin = Vec2::new(center.x - half.x, center.z - half.z);
    let width = ((half.x * 2.0) / cell).ceil().max(1.0) as usize;
    let depth = ((half.z * 2.0) / cell).ceil().max(1.0) as usize;
    let (ymin, ymax) = (center.y - half.y, center.y + half.y);
    // Surfaces per cell: (height, normal.y).
    let mut spans: Vec<Vec<(f32, f32)>> = vec![Vec::new(); width * depth];
    let mut used = 0;
    for tri in &input.triangles {
        let n = (tri[1] - tri[0]).cross(tri[2] - tri[0]);
        let len = n.length();
        if len < 1e-8 || n.y.abs() < 1e-5 {
            continue; // degenerate or vertical (no area from above)
        }
        let n = n / len;
        let (lo, hi) = (
            tri[0].min(tri[1]).min(tri[2]),
            tri[0].max(tri[1]).max(tri[2]),
        );
        if hi.y < ymin || lo.y > ymax || hi.x < origin.x || hi.z < origin.y {
            continue;
        }
        used += 1;
        let x0 = (((lo.x - origin.x) / cell).floor().max(0.0)) as usize;
        let z0 = (((lo.z - origin.y) / cell).floor().max(0.0)) as usize;
        let x1 = (((hi.x - origin.x) / cell).ceil() as usize).min(width);
        let z1 = (((hi.z - origin.y) / cell).ceil() as usize).min(depth);
        let (a, b, c) = (
            Vec2::new(tri[0].x, tri[0].z),
            Vec2::new(tri[1].x, tri[1].z),
            Vec2::new(tri[2].x, tri[2].z),
        );
        let area = (b - a).perp_dot(c - a);
        for z in z0..z1 {
            for x in x0..x1 {
                let p = Vec2::new(
                    origin.x + (x as f32 + 0.5) * cell,
                    origin.y + (z as f32 + 0.5) * cell,
                );
                let w0 = (b - p).perp_dot(c - p) / area;
                let w1 = (c - p).perp_dot(a - p) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }
                let y = tri[0].y * w0 + tri[1].y * w1 + tri[2].y * w2;
                if y >= ymin && y <= ymax {
                    spans[z * width + x].push((y, n.y));
                }
            }
        }
    }
    // Walkable: every flat, upward surface with head room, top first. Each
    // column can hold several (a bridge over a road): levels of the grid.
    let min_ny = surface
        .max_slope_degrees
        .clamp(0.0, 89.9)
        .to_radians()
        .cos();
    let columns: Vec<Vec<f32>> = spans
        .iter()
        .map(|s| {
            let mut ups: Vec<(f32, f32)> = s.iter().copied().filter(|(_, ny)| *ny > 0.0).collect();
            ups.sort_by(|a, b| b.0.total_cmp(&a.0));
            let mut floors: Vec<f32> = Vec::new();
            for (y, ny) in ups {
                if ny < min_ny
                    || floors
                        .iter()
                        .any(|f| (f - y).abs() < surface.agent_height.max(0.1))
                {
                    continue;
                }
                // Head room, and not inside a solid: the first surface above
                // must face down (a ceiling, a bridge's underside) or not exist
                // (an upward face first means we're under the top of a solid).
                let above = s
                    .iter()
                    .filter(|(oy, _)| *oy > y + 0.05)
                    .min_by(|a, b| a.0.total_cmp(&b.0));
                let open = match above {
                    None => true,
                    Some((oy, ony)) => *ony < 0.0 && *oy >= y + surface.agent_height,
                };
                if open {
                    floors.push(y);
                }
            }
            floors.truncate(MAX_LEVELS);
            // Lowest first, so level 0 is the ground.
            floors.reverse();
            floors
        })
        .collect();
    let layers = columns.iter().map(|c| c.len()).max().unwrap_or(1).max(1);
    let plane = width * depth;
    let mut heights: Vec<Option<f32>> = vec![None; plane * layers];
    for (i, col) in columns.iter().enumerate() {
        for (l, h) in col.iter().enumerate() {
            heights[l * plane + i] = Some(*h);
        }
    }
    let step = surface.step_height.max(0.0);
    // Keep the agent radius away from edges, walls and too-high steps.
    let r = (surface.agent_radius / cell + 0.5).ceil() as i64;
    if r > 0 {
        let src = heights.clone();
        // Is there a floor at planar (x, z) within `tol` of height `h`?
        let floor_near = |x: i64, z: i64, h: f32, tol: f32| -> bool {
            if x < 0 || z < 0 || x as usize >= width || z as usize >= depth {
                return false;
            }
            (0..layers).any(|l| {
                src[l * plane + z as usize * width + x as usize]
                    .is_some_and(|nh| (nh - h).abs() <= tol)
            })
        };
        for l in 0..layers {
            for z in 0..depth {
                for x in 0..width {
                    let Some(h) = src[l * plane + z * width + x] else {
                        continue;
                    };
                    'scan: for dz in -r..=r {
                        for dx in -r..=r {
                            // Blocked cells count from their nearest edge (half a cell closer).
                            if (dx * dx + dz * dz) as f32
                                > (surface.agent_radius / cell + 0.5).powi(2)
                            {
                                continue;
                            }
                            if !floor_near(
                                x as i64 + dx,
                                z as i64 + dz,
                                h,
                                step * (1.0 + dx.abs().max(dz.abs()) as f32),
                            ) {
                                heights[l * plane + z * width + x] = None;
                                break 'scan;
                            }
                        }
                    }
                }
            }
        }
    }
    // Cost areas (and no-go zones).
    let mut costs = vec![1.0f32; plane * layers];
    for (gt, area) in &input.areas {
        let inv = gt.affine().inverse();
        let half = area.size.abs() * 0.5;
        for l in 0..layers {
            for z in 0..depth {
                for x in 0..width {
                    let i = l * plane + z * width + x;
                    let Some(h) = heights[i] else { continue };
                    let lp = inv.transform_point3(Vec3::new(
                        origin.x + (x as f32 + 0.5) * cell,
                        h,
                        origin.y + (z as f32 + 0.5) * cell,
                    ));
                    if lp.x.abs() <= half.x && lp.y.abs() <= half.y && lp.z.abs() <= half.z {
                        if area.blocked {
                            heights[i] = None;
                        } else {
                            costs[i] = area.cost.max(0.05);
                        }
                    }
                }
            }
        }
    }
    let n = plane * layers;
    let mut mesh = NavMesh {
        origin,
        cell,
        width,
        depth,
        layers,
        heights,
        regions: vec![u32::MAX; n],
        step,
        costs,
        blocked: vec![false; n],
        links: Vec::new(),
        stats: (0, used, 0.0),
    };
    // Connected regions (flood fill).
    let mut next = 0;
    for start in 0..n {
        if mesh.heights[start].is_none() || mesh.regions[start] != u32::MAX {
            continue;
        }
        let mut stack = vec![start];
        mesh.regions[start] = next;
        while let Some(i) = stack.pop() {
            let c = (i % width, i / width);
            for (dx, dz) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
                let Some(nc) = mesh.neighbour(c, dx, dz) else {
                    continue;
                };
                let ni = mesh.index(nc);
                if mesh.regions[ni] == u32::MAX && mesh.passable(c, nc) {
                    mesh.regions[ni] = next;
                    stack.push(ni);
                }
            }
        }
        next += 1;
    }
    // Off-mesh links: snap both ends to walkable cells; join their regions.
    let snap = (1.5 / cell).ceil() as usize;
    for (a, b, both, extra) in &input.links {
        let (Some(ca), Some(cb)) = (
            mesh.nearest_walkable(*a, snap),
            mesh.nearest_walkable(*b, snap),
        ) else {
            continue;
        };
        let (ia, ib) = (mesh.index(ca), mesh.index(cb));
        if ia == ib {
            continue;
        }
        let (pa, pb) = (mesh.center(ca), mesh.center(cb));
        mesh.links.push((ia, ib, *extra, pa, pb));
        if *both {
            mesh.links.push((ib, ia, *extra, pb, pa));
        }
        let (ra, rb) = (mesh.regions[ia], mesh.regions[ib]);
        if ra != rb {
            // Merge region rb into ra (one-way links still make b reachable from a).
            for r in mesh.regions.iter_mut() {
                if *r == rb {
                    *r = ra;
                }
            }
        }
    }
    mesh.stats = (
        mesh.walkable_count(),
        used,
        t0.elapsed().as_secs_f32() * 1000.0,
    );
    mesh
}

/// Gather world-space triangles of static scene meshes (not agents,
/// not `NavIgnore`, not dynamic bodies or characters).
pub fn gather_triangles(world: &mut World) -> BakeInput {
    let mut skip: std::collections::HashSet<Entity> = std::collections::HashSet::new();
    let roots: Vec<Entity> = world
        .query_filtered::<Entity, Or<(
            With<NavIgnore>,
            With<NavAgent>,
            With<crate::physics::CharacterBody>,
            With<crate::vfx::ParticleMesh>,
        )>>()
        .iter(world)
        .collect();
    let dynamic: Vec<Entity> = world
        .query::<(Entity, &crate::physics::PhysicsBody)>()
        .iter(world)
        .filter(|(_, b)| b.body_type != crate::physics::BodyType::Static)
        .map(|(e, _)| e)
        .collect();
    for r in roots.into_iter().chain(dynamic) {
        let mut stack = vec![r];
        while let Some(e) = stack.pop() {
            if skip.insert(e) {
                if let Some(ch) = world.get::<Children>(e) {
                    stack.extend(ch.iter());
                }
            }
        }
    }
    let items: Vec<(Entity, Handle<Mesh>, GlobalTransform)> = world
        .query::<(Entity, &Mesh3d, &GlobalTransform)>()
        .iter(world)
        .filter(|(e, ..)| !skip.contains(e))
        .map(|(e, m, g)| (e, m.0.clone(), *g))
        .collect();
    // Only scene content: objects or their (model) descendants.
    let is_scene = |w: &World, mut e: Entity| loop {
        if w.get::<SceneObject>(e).is_some() {
            return true;
        }
        match w.get::<ChildOf>(e) {
            Some(p) => e = p.parent(),
            None => return false,
        }
    };
    let mut triangles = Vec::new();
    let areas: Vec<(GlobalTransform, NavArea)> = world
        .query::<(&GlobalTransform, &NavArea)>()
        .iter(world)
        .map(|(g, a)| (*g, a.clone()))
        .collect();
    let links: Vec<(Vec3, Vec3, bool, f32)> = world
        .query::<(&GlobalTransform, &NavLink)>()
        .iter(world)
        .map(|(g, l)| {
            (
                g.translation(),
                g.transform_point(l.end),
                l.bidirectional,
                l.cost,
            )
        })
        .collect();
    let Some(meshes) = world.get_resource::<Assets<Mesh>>() else {
        return BakeInput {
            triangles,
            areas,
            links,
        };
    };
    for (e, h, gt) in &items {
        if !is_scene(world, *e) {
            continue;
        }
        let Some(mesh) = meshes.get(h) else { continue };
        if mesh.primitive_topology() != bevy::mesh::PrimitiveTopology::TriangleList {
            continue;
        }
        let Some(pos) = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .and_then(|a| a.as_float3())
        else {
            continue;
        };
        let affine = gt.affine();
        let w: Vec<Vec3> = pos
            .iter()
            .map(|p| affine.transform_point3(Vec3::from(*p)))
            .collect();
        match mesh.indices() {
            Some(idx) => {
                let idx: Vec<usize> = idx.iter().collect();
                for t in idx.chunks_exact(3) {
                    triangles.push([w[t[0]], w[t[1]], w[t[2]]]);
                }
            }
            None => {
                for t in w.chunks_exact(3) {
                    triangles.push([t[0], t[1], t[2]]);
                }
            }
        }
    }
    BakeInput {
        triangles,
        areas,
        links,
    }
}

/// Bake every surface now (editor button, game start).
pub fn bake_all(world: &mut World) -> Vec<(Entity, (usize, usize, f32))> {
    let input = gather_triangles(world);
    let surfaces: Vec<(Entity, NavMeshSurface, Vec3)> = world
        .query::<(Entity, &NavMeshSurface, &GlobalTransform)>()
        .iter(world)
        .map(|(e, s, g)| (e, s.clone(), g.translation()))
        .collect();
    let mut out = Vec::new();
    for (e, s, c) in surfaces {
        let mesh = bake(&s, c, &input);
        out.push((e, mesh.stats));
        world.entity_mut(e).insert(mesh);
    }
    out
}

fn bake_on_start(world: &mut World) {
    let any = world
        .query::<&NavMeshSurface>()
        .iter(world)
        .any(|s| s.bake_on_start);
    if any {
        bake_all(world);
    }
}

/// The baked mesh covering `p` (first surface whose grid contains it).
pub fn mesh_at<'a>(meshes: impl Iterator<Item = &'a NavMesh>, p: Vec3) -> Option<&'a NavMesh> {
    meshes.into_iter().find(|m| m.cell_of(p).is_some())
}

// ============================================================ agents

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum NavStatus {
    #[default]
    Idle,
    Moving,
    Arrived,
    /// No path (blocked, off the mesh, or no mesh baked).
    Unreachable,
}

/// Live navigation state of an agent (runtime only). The scripting API.
#[derive(Component, Clone, Debug, Default)]
pub struct NavAgentState {
    pub destination: Option<Vec3>,
    /// Remaining corners (next first).
    pub path: Vec<Vec3>,
    pub status: NavStatus,
    /// Speed multiplier (the AI uses it for chasing).
    pub speed_scale: f32,
    repath: bool,
}

impl NavAgentState {
    /// Walk to `p` (re-plans the path).
    pub fn set_destination(&mut self, p: Vec3) {
        if self
            .destination
            .is_none_or(|d| d.distance_squared(p) > 1e-4)
            || matches!(
                self.status,
                NavStatus::Idle | NavStatus::Arrived | NavStatus::Unreachable
            )
        {
            self.destination = Some(p);
            self.repath = true;
        }
    }
    pub fn stop(&mut self) {
        self.destination = None;
        self.path.clear();
        self.status = NavStatus::Idle;
    }
    pub fn remaining_distance(&self, from: Vec3) -> f32 {
        let mut d = 0.0;
        let mut prev = from;
        for p in &self.path {
            d += prev.distance(*p);
            prev = *p;
        }
        d
    }
}

/// Carve dynamic obstacles into the baked meshes; agents whose path now
/// crosses a blocked cell re-plan.
fn update_obstacles(
    obstacles: Query<(&GlobalTransform, &NavObstacle)>,
    changed: Query<
        (),
        (
            With<NavObstacle>,
            Or<(Changed<GlobalTransform>, Changed<NavObstacle>)>,
        ),
    >,
    mut removed: RemovedComponents<NavObstacle>,
    mut meshes: Query<&mut NavMesh>,
    mut agents: Query<&mut NavAgentState>,
) {
    let any_changed = !changed.is_empty();
    let removed_any = removed.read().next().is_some();
    // (Newly baked meshes count too.)
    if !any_changed && !removed_any && !meshes.iter_mut().any(|m| m.is_added()) {
        return;
    }
    let list: Vec<(GlobalTransform, Vec3)> = obstacles
        .iter()
        .map(|(g, o)| (*g, o.half_extents.abs()))
        .collect();
    let mut any = false;
    for mut m in &mut meshes {
        if m.apply_obstacles(&list) {
            any = true;
        }
    }
    if any {
        for mut st in &mut agents {
            if st.status == NavStatus::Moving && st.destination.is_some() {
                st.repath = true;
            }
        }
    }
}

fn init_agents(
    mut commands: Commands,
    agents: Query<Entity, (With<NavAgent>, Without<NavAgentState>)>,
) {
    for e in &agents {
        commands.entity(e).insert(NavAgentState {
            speed_scale: 1.0,
            ..default()
        });
    }
}

#[allow(clippy::type_complexity)]
fn move_agents(
    time: Res<Time>,
    meshes: Query<&NavMesh>,
    mut agents: Query<
        (
            &NavAgent,
            &mut NavAgentState,
            &mut Transform,
            &GlobalTransform,
            Option<&mut crate::physics::CharacterBody>,
        ),
        Without<ChildOf>,
    >,
) {
    let dt = time.delta_secs();
    // Positions for avoidance (agents keep their distance).
    let others: Vec<(Vec3, f32)> = agents
        .iter()
        .map(|(a, _, _, gt, _)| (gt.translation(), a.avoidance_radius))
        .collect();
    for (agent, mut st, mut tf, gt, character) in &mut agents {
        let pos = gt.translation() - Vec3::Y * agent.base_offset;
        if st.repath {
            st.repath = false;
            let dest = st.destination.unwrap_or(pos);
            match mesh_at(meshes.iter(), pos).and_then(|m| m.find_path(pos, dest)) {
                Some(path) => {
                    st.path = path;
                    st.status = NavStatus::Moving;
                }
                None => {
                    st.path.clear();
                    st.status = NavStatus::Unreachable;
                }
            }
        }
        let mut want = Vec3::ZERO;
        if st.status == NavStatus::Moving {
            // Advance through corners.
            while let Some(next) = st.path.first().copied() {
                let last = st.path.len() == 1;
                let d = Vec2::new(next.x - pos.x, next.z - pos.z).length();
                let reach = if last {
                    agent.stopping_distance.max(0.05)
                } else {
                    0.1
                };
                if d <= reach {
                    st.path.remove(0);
                } else {
                    break;
                }
            }
            match st.path.first().copied() {
                None => st.status = NavStatus::Arrived,
                Some(next) => {
                    let flat = Vec3::new(next.x - pos.x, 0.0, next.z - pos.z);
                    let dist = flat.length();
                    let speed = agent.speed
                        * if st.speed_scale > 0.0 {
                            st.speed_scale
                        } else {
                            1.0
                        };
                    want = flat / dist.max(1e-5)
                        * speed.min(if st.path.len() == 1 {
                            dist / dt.max(1e-4)
                        } else {
                            f32::MAX
                        });
                }
            }
        }
        // Avoidance: push away from agents inside the combined radius.
        if agent.avoidance_radius > 0.0 && want.length_squared() > 1e-6 {
            let me = gt.translation();
            let mut push = Vec3::ZERO;
            for (p, r) in &others {
                let d = Vec3::new(me.x - p.x, 0.0, me.z - p.z);
                let len = d.length();
                let min = agent.avoidance_radius + r;
                if len > 1e-4 && len < min {
                    push += d / len * (min - len) / min;
                }
            }
            if push != Vec3::ZERO {
                let speed = want.length();
                want = (want + push * speed * 1.5).clamp_length_max(speed);
            }
        }
        if let Some(mut c) = character {
            // Physics moves characters; steer them.
            c.input = if agent.speed > 0.0 {
                want / (agent.speed * st.speed_scale.max(0.01))
            } else {
                Vec3::ZERO
            };
        } else if dt > 0.0 {
            let mut p = pos + want * dt;
            if let Some(h) = mesh_at(meshes.iter(), p).and_then(|m| m.sample_height(p)) {
                p.y = h;
            }
            tf.translation = p + Vec3::Y * agent.base_offset;
        }
        // Face the walking direction.
        if agent.turn_speed > 0.0 && want.length_squared() > 1e-6 && dt > 0.0 {
            let target =
                Quat::from_rotation_arc(Vec3::NEG_Z, Vec3::new(want.x, 0.0, want.z).normalize());
            let max = agent.turn_speed.to_radians() * dt;
            let angle = tf.rotation.angle_between(target);
            tf.rotation = if angle <= max {
                target
            } else {
                tf.rotation.slerp(target, max / angle)
            };
        }
    }
}

// ============================================================ AI

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AiMode {
    #[default]
    Idle,
    Patrol,
    Chase,
    Attack,
    /// Lost the target: going back to where it was patrolling.
    Return,
}

/// Live AI state (runtime only): what it is doing and why.
#[derive(Component, Clone, Debug, Default)]
pub struct AiState {
    pub mode: AiMode,
    pub target: Option<Entity>,
    pub last_seen: Option<Vec3>,
    /// Seconds since the target was last seen.
    pub unseen: f32,
    pub waypoint: usize,
    forward: bool,
    wait: f32,
    cooldown: f32,
    home: Option<Vec3>,
    /// Human-readable reason for the current decision (debug views).
    pub decision: String,
}

/// AI decisions for game code (`MessageReader<AiEvent>`).
#[derive(Message, Clone, Debug, PartialEq)]
pub enum AiEvent {
    Spotted { ai: Entity, target: Entity },
    Lost { ai: Entity },
    Attack { ai: Entity, target: Entity },
}

fn init_ai(mut commands: Commands, ais: Query<Entity, (With<AiController>, Without<AiState>)>) {
    for e in &ais {
        commands.entity(e).insert(AiState {
            forward: true,
            ..default()
        });
    }
}

/// Can `ai` (at `from`, facing `forward`) see `to`?
pub fn can_see(
    ai: &AiController,
    from: Vec3,
    forward: Vec3,
    to: Vec3,
    mesh: Option<&NavMesh>,
) -> bool {
    let d = to - from;
    let flat = Vec3::new(d.x, 0.0, d.z);
    if flat.length() > ai.detection_radius {
        return false;
    }
    if ai.field_of_view < 360.0 && flat.length() > 0.3 {
        let f = Vec3::new(forward.x, 0.0, forward.z).normalize_or_zero();
        if f.angle_between(flat.normalize()).to_degrees() > ai.field_of_view * 0.5 {
            return false;
        }
    }
    // Line of sight across the walkable surface (walls block).
    mesh.is_none_or(|m| m.line_of_sight(from, to) || flat.length() < m.cell * 2.0)
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn think(
    time: Res<Time>,
    mut ais: Query<(
        Entity,
        &AiController,
        &mut AiState,
        &mut NavAgentState,
        &GlobalTransform,
        Option<&PatrolRoute>,
    )>,
    targets: Query<(Entity, &crate::Tags, &GlobalTransform)>,
    transforms: Query<&GlobalTransform>,
    meshes: Query<&NavMesh>,
    index: Res<EntityIndex>,
    mut events: MessageWriter<AiEvent>,
) {
    let dt = time.delta_secs();
    for (e, ai, mut st, mut nav, gt, route) in &mut ais {
        let pos = gt.translation();
        let mesh = mesh_at(meshes.iter(), pos);
        if st.home.is_none() {
            st.home = Some(pos);
        }
        st.cooldown = (st.cooldown - dt).max(0.0);
        // Senses: nearest visible target.
        let seen = targets
            .iter()
            .filter(|(t, tags, _)| *t != e && tags.0.iter().any(|x| *x == ai.target_tag))
            .filter(|(_, _, tg)| can_see(ai, pos, *gt.forward(), tg.translation(), mesh))
            .min_by(|a, b| {
                a.2.translation()
                    .distance_squared(pos)
                    .total_cmp(&b.2.translation().distance_squared(pos))
            })
            .map(|(t, _, tg)| (t, tg.translation()));
        match seen {
            Some((t, at)) => {
                if st.target != Some(t) {
                    events.write(AiEvent::Spotted { ai: e, target: t });
                }
                st.target = Some(t);
                st.last_seen = Some(at);
                st.unseen = 0.0;
            }
            None => st.unseen += dt,
        }
        let target_pos = st
            .target
            .and_then(|t| transforms.get(t).ok())
            .map(|g| g.translation());
        // Decide.
        let chasing = st.target.is_some() && target_pos.is_some();
        if chasing {
            let tp = target_pos.unwrap();
            let dist = Vec3::new(tp.x - pos.x, 0.0, tp.z - pos.z).length();
            let lost = dist > ai.lose_radius || st.unseen > ai.forget_after;
            if lost {
                events.write(AiEvent::Lost { ai: e });
                st.target = None;
                st.mode = AiMode::Return;
                st.decision = format!(
                    "lost target ({dist:.1} m, unseen {:.1} s): returning",
                    st.unseen
                );
            } else if dist <= ai.attack_range {
                st.mode = AiMode::Attack;
                nav.stop();
                if st.cooldown <= 0.0 {
                    events.write(AiEvent::Attack {
                        ai: e,
                        target: st.target.unwrap(),
                    });
                    st.cooldown = ai.attack_cooldown;
                }
                st.decision = format!("target in range ({dist:.1} m): attacking");
            } else {
                st.mode = AiMode::Chase;
                nav.speed_scale = ai.chase_speed;
                // Chase towards where it was last seen.
                let goal = st.last_seen.unwrap_or(tp);
                nav.set_destination(goal);
                st.decision = format!(
                    "chasing ({dist:.1} m{})",
                    if st.unseen > 0.0 {
                        ", out of sight"
                    } else {
                        ""
                    }
                );
                continue;
            }
        }
        if st.mode == AiMode::Attack && !chasing {
            st.mode = AiMode::Return;
        }
        nav.speed_scale = 1.0;
        let waypoints: Vec<Vec3> = route
            .map(|r| {
                r.waypoints
                    .iter()
                    .filter_map(|w| w.resolve(&index))
                    .filter_map(|w| transforms.get(w).ok())
                    .map(|g| g.translation())
                    .collect()
            })
            .unwrap_or_default();
        match st.mode {
            AiMode::Attack => {}
            AiMode::Return => {
                let back = waypoints
                    .get(st.waypoint)
                    .copied()
                    .or(st.home)
                    .unwrap_or(pos);
                nav.set_destination(back);
                if nav.status == NavStatus::Arrived || nav.status == NavStatus::Unreachable {
                    st.mode = if waypoints.is_empty() {
                        AiMode::Idle
                    } else {
                        AiMode::Patrol
                    };
                }
                st.decision = "returning to post".into();
            }
            _ if !waypoints.is_empty() => {
                st.mode = AiMode::Patrol;
                let i = st.waypoint.min(waypoints.len() - 1);
                nav.set_destination(waypoints[i]);
                if matches!(nav.status, NavStatus::Arrived | NavStatus::Unreachable) {
                    st.wait += dt;
                    if st.wait >= route.map(|r| r.wait).unwrap_or(0.0) {
                        st.wait = 0.0;
                        let n = waypoints.len();
                        let ping = route.is_some_and(|r| r.ping_pong);
                        st.waypoint = if !ping {
                            (i + 1) % n
                        } else {
                            if (st.forward && i + 1 >= n) || (!st.forward && i == 0) {
                                st.forward = !st.forward;
                            }
                            if st.forward {
                                (i + 1).min(n - 1)
                            } else {
                                i.saturating_sub(1)
                            }
                        };
                        let next = waypoints[st.waypoint];
                        nav.set_destination(next);
                    }
                }
                st.decision = format!(
                    "patrolling: waypoint {} of {}",
                    st.waypoint + 1,
                    waypoints.len()
                );
            }
            _ => {
                st.mode = AiMode::Idle;
                st.decision = "idle: nothing to do".into();
            }
        }
    }
}

pub(crate) fn plugin(app: &mut App) {
    app.register_type::<NavMeshSurface>()
        .register_type::<NavIgnore>()
        .register_type::<NavAgent>()
        .register_type::<NavArea>()
        .register_type::<NavLink>()
        .register_type::<NavObstacle>()
        .register_type::<PatrolRoute>()
        .register_type::<AiController>()
        .add_message::<AiEvent>()
        .add_systems(crate::GameStart, bake_on_start)
        .add_systems(Update, (init_agents, init_ai, update_obstacles))
        .add_systems(
            Update,
            (think, move_agents)
                .chain()
                .after(crate::GameplaySet)
                .run_if(crate::gameplay_should_run),
        );
}
