//! The navigation grid, hierarchical pathfinding and flow fields.
//!
//! The grid has one cell per heightmap quad, 10 m square. A cell is blocked
//! when its terrain is too steep for land units ([`MAX_SLOPE`]) or when a
//! structure covers it. Each cell's *clearance* is its Chebyshev distance,
//! in cells, to the nearest blocked cell, capped at 6. A
//! land unit of clearance class `k` may stand in a cell whose clearance is
//! at least `k`, so one field serves every footprint size. Cells outside
//! the map do not count as blocked.
//!
//! The grid splits into sectors of [`SECTOR`] × [`SECTOR`] cells. Per class,
//! each sector's passable cells form *regions* (4-connected components
//! within the sector), and each shared sector edge carries *portals*: runs
//! of cell pairs that are passable on both sides. A* runs over the portal
//! graph, whose edge costs are shortest-path distances within each sector.
//! Within each sector of the route, a *flow field* leads to the next portal,
//! or to the goal in the last sector. A flow field depends only on the cells
//! of its sector, its target and its class, so callers may cache it freely.
//!
//! Every result here is a pure function of the grid. Ties break on cell and
//! portal positions, never on storage order or hash order.
//!
//! The grid is derived data: it is rebuilt from the heightmap and the
//! structures, so it is not part of the state hash.

use std::cmp::Reverse;
use std::collections::hash_map::Entry;
use std::collections::{BinaryHeap, HashMap};
use std::hash::{BuildHasherDefault, Hasher};

use rayon::prelude::*;

use crate::heightmap::{Heightmap, METRES_PER_UNIT, SAMPLE_SPACING_M};
use crate::math::Vec2;
use crate::structures::Footprint;

/// Side of a navigation cell, in metres. Equal to the heightmap spacing,
/// so each cell is one heightmap quad.
pub const CELL_M: f32 = SAMPLE_SPACING_M;

/// Side of a sector, in cells.
pub const SECTOR: u32 = 32;
const SECTOR_LEN: usize = (SECTOR * SECTOR) as usize;

/// The steepest terrain land units can cross: rise over run across a cell,
/// taken as the height range of its four corners over the cell side. 0.5 is
/// about 27°. Rolling test-map terrain stays below it; ridges and cliffs
/// exceed it.
pub const MAX_SLOPE: f32 = 0.5;
/// [`MAX_SLOPE`] as a height range in `u16` steps across one cell.
const MAX_RISE: u16 = (MAX_SLOPE * CELL_M / METRES_PER_UNIT) as u16;

/// Clearance is capped here; it is also the largest clearance class.
pub const MAX_CLEARANCE: u8 = 3;
/// Number of clearance classes, 1 to [`MAX_CLEARANCE`].
pub const CLASSES: usize = MAX_CLEARANCE as usize;
/// The clearance field is capped here, further out than the classes need,
/// so that routes can keep off cliffs and walls.
const CLEARANCE_CAP: u8 = 6;
/// What it costs to cross a cell of each clearance, in tenths of an open
/// one: a route goes round by open ground when that is not much longer.
/// None is below 10, so straight-line distance never overestimates.
const WEIGHTS: [u8; CLEARANCE_CAP as usize + 1] = [0, 26, 20, 15, 12, 11, OPEN];
const OPEN: u8 = 10;
/// Portals at least this wide, in cells, are never crowded.
const WIDE_PORTAL: u32 = 16;
/// Ground a unit takes up in a crowd, in square metres. A crowd's queue at
/// a portal is this for each unit, over the portal's width.
const CROWD_M2: u32 = 144;

/// The region label of a cell that is not passable for the class.
pub const NO_REGION: u8 = u8::MAX;
/// Labels past this are merged into it. A sector would need more than 254
/// separate pockets to reach it.
const MAX_REGION: u8 = NO_REGION - 1;

/// Path costs: 10 per orthogonal step, 14 per diagonal step.
const ORTHO: u32 = 10;
const DIAG: u32 = 14;
const INF: u32 = u32::MAX;

/// Portal node IDs are `edge * PORTAL_SLOTS + k`, where `k` numbers the
/// portals along the edge. Portals are separated by at least one closed
/// pair, so an edge of 32 cells has at most 16.
const PORTAL_SLOTS: u32 = 16;
const START: u32 = u32::MAX - 1;
const GOAL: u32 = u32::MAX;

/// How far to look for a passable cell near a blocked one, in cells.
pub const SNAP_RADIUS: u32 = 32;
/// How far from an unreachable goal to look for a reachable cell, in cells.
const REACH_RADIUS: u32 = 400;

/// Bits of a cell's flags.
pub mod cell_flags {
    /// Terrain steeper than [`super::MAX_SLOPE`].
    pub const TERRAIN: u8 = 1;
    /// Covered by a structure.
    pub const STRUCTURE: u8 = 2;
}

/// Flow-field direction codes. Codes 0 to 7 are the eight neighbours,
/// counter-clockwise from east; see [`DIR_STEPS`].
pub mod dir {
    /// The cell is the goal.
    pub const ARRIVED: u8 = 8;
    /// The cell is blocked, or cannot reach the target within the sector.
    pub const NONE: u8 = u8::MAX;
}

/// Cell steps for direction codes 0 to 7.
pub const DIR_STEPS: [(i32, i32); 8] = [
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
    (0, -1),
    (1, -1),
];

const D: f32 = std::f32::consts::FRAC_1_SQRT_2;
/// Unit vectors for direction codes 0 to 7.
pub const DIR_VECTORS: [Vec2; 8] = [
    Vec2::new(1.0, 0.0),
    Vec2::new(D, D),
    Vec2::new(0.0, 1.0),
    Vec2::new(-D, D),
    Vec2::new(-1.0, 0.0),
    Vec2::new(-D, -D),
    Vec2::new(0.0, -1.0),
    Vec2::new(D, -D),
];

/// What a flow field leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FlowTarget {
    /// The cells `lo..hi` along a sector edge, on the field's side. Units
    /// that reach them step across the edge.
    Span { edge: u32, lo: u8, hi: u8 },
    /// One cell, by local index (`y * 32 + x`) within the sector.
    Cell(u16),
}

/// Identifies a flow field. The field is a pure function of the key and
/// the cells of the sector.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FlowKey {
    pub sector: u32,
    pub class: u8,
    pub target: FlowTarget,
    /// For a span target: the cell the route heads for after crossing
    /// (the next step's target, or the goal), or [`NO_TOWARD`]. Each span
    /// cell starts with its octile distance to this cell, so units cross
    /// where the whole route is shortest, not at the nearest point of the
    /// span. Without it, routes that cross sectors diagonally turn into
    /// staircases along the sector edges.
    pub toward: u32,
}

/// [`FlowKey::toward`] when there is no cell to head for.
pub const NO_TOWARD: u32 = u32::MAX;

/// One step of a route: cross `sector` towards `target`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RouteStep {
    pub sector: u32,
    pub target: FlowTarget,
}

/// A planned route.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    /// The point the route ends at: the requested goal if it is reachable,
    /// otherwise the centre of the nearest reachable cell.
    pub goal: Vec2,
    pub steps: Vec<RouteStep>,
}

/// A run of open cell pairs along a sector edge, `lo..hi`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Portal {
    pub lo: u8,
    pub hi: u8,
}

impl Portal {
    fn mid(&self) -> u32 {
        (u32::from(self.lo) + u32::from(self.hi) - 1) / 2
    }
}

/// A shared edge between sector `a` and sector `b`, which lies east of or
/// north of `a`.
#[derive(Clone, Copy, Debug)]
struct Edge {
    a: u32,
    b: u32,
    /// `b` is east of `a`; otherwise north.
    east: bool,
    /// Cells along the edge.
    len: u32,
    /// The first cell on `a`'s side.
    ax: u32,
    ay: u32,
}

impl Edge {
    /// The cell `i` along the edge, on `a`'s side or on `b`'s.
    fn cell(&self, i: u32, a_side: bool) -> (u32, u32) {
        let off = u32::from(!a_side);
        if self.east {
            (self.ax + off, self.ay + i)
        } else {
            (self.ax + i, self.ay + off)
        }
    }

    /// The direction code that crosses the edge from the given side.
    fn exit_dir(&self, a_side: bool) -> u8 {
        match (self.east, a_side) {
            (true, true) => 0,
            (true, false) => 4,
            (false, true) => 2,
            (false, false) => 6,
        }
    }
}

/// A sector's cell range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SectorRect {
    pub x0: u32,
    pub y0: u32,
    pub w: u32,
    pub h: u32,
}

/// Per sector and class: regions, portal nodes and distances between them.
#[derive(Clone, Debug, Default, PartialEq)]
struct SectorClass {
    /// Every cell is passable, so there is one region and `regions` is
    /// empty.
    full: bool,
    region_count: u8,
    /// Region of each local cell, stride 32, unless `full`.
    regions: Vec<u8>,
    /// Global component of each region.
    components: Vec<u32>,
    /// Portal nodes on the sector's edges, in a fixed order.
    nodes: Vec<u32>,
    /// Local cell of each node, on this sector's side.
    node_cell: Vec<u16>,
    /// Shortest distances between nodes within the sector, `n × n`, or
    /// [`INF`].
    dist: Vec<u32>,
}

impl SectorClass {
    fn region(&self, local: usize) -> u8 {
        if self.full { 0 } else { self.regions[local] }
    }
}

/// The navigation grid for land units.
#[derive(Clone, Debug, PartialEq)]
pub struct NavGrid {
    cols: u32,
    rows: u32,
    flags: Vec<u8>,
    clearance: Vec<u8>,
    scols: u32,
    srows: u32,
    sectors: Vec<[SectorClass; CLASSES]>,
    /// Portals per class, per edge.
    portals: [Vec<Vec<Portal>>; CLASSES],
}

impl NavGrid {
    /// A grid of no cells, for a load to replace once it knows the
    /// structures; building one for the bare terrain first would double
    /// the cost of a load.
    pub(crate) fn placeholder() -> Self {
        Self {
            cols: 0,
            rows: 0,
            flags: Vec::new(),
            clearance: Vec::new(),
            scols: 0,
            srows: 0,
            sectors: Vec::new(),
            portals: Default::default(),
        }
    }

    /// Builds the grid for a heightmap with no structures.
    pub fn new(map: &Heightmap) -> Self {
        Self::with_structures(map, &[])
    }

    /// Builds the grid for a heightmap with structures on these
    /// footprints, in one pass: the same grid as marking them one by one
    /// and refreshing after each.
    pub fn with_structures(map: &Heightmap, footprints: &[Footprint]) -> Self {
        let cols = map.cols() - 1;
        let rows = map.rows() - 1;
        let mut flags = vec![0u8; cols as usize * rows as usize];
        flags
            .par_chunks_mut(cols as usize)
            .enumerate()
            .for_each(|(y, row)| {
                let y = y as u32;
                for (x, f) in row.iter_mut().enumerate() {
                    let x = x as u32;
                    let h = [
                        map.raw(x, y),
                        map.raw(x + 1, y),
                        map.raw(x, y + 1),
                        map.raw(x + 1, y + 1),
                    ];
                    let lo = h.iter().min().expect("four corners");
                    let hi = h.iter().max().expect("four corners");
                    if hi - lo > MAX_RISE {
                        *f = cell_flags::TERRAIN;
                    }
                }
            });
        let mut nav = Self {
            cols,
            rows,
            flags,
            clearance: Vec::new(),
            scols: cols.div_ceil(SECTOR),
            srows: rows.div_ceil(SECTOR),
            sectors: Vec::new(),
            portals: Default::default(),
        };
        for &fp in footprints {
            nav.mark_structure(fp, true);
        }
        nav.rebuild_all();
        nav
    }

    /// Recomputes everything derived from the flags.
    fn rebuild_all(&mut self) {
        self.clearance = self.full_clearance();
        let edges = self.edge_count();
        for c in 0..CLASSES {
            let class = c as u8 + 1;
            self.portals[c] = (0..edges)
                .into_par_iter()
                .map(|e| self.compute_portals(e, class))
                .collect();
        }
        self.sectors = (0..self.sector_count())
            .into_par_iter()
            .map(|s| std::array::from_fn(|c| self.build_sector_class(s, c as u8 + 1)))
            .collect();
        self.compute_components();
    }

    // ---- Cells -------------------------------------------------------

    /// Cells across the map.
    pub fn cols(&self) -> u32 {
        self.cols
    }

    /// Cells up the map.
    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// The cell containing a point, clamped into the grid.
    pub fn cell_at(&self, p: Vec2) -> u32 {
        let (x, y) = self.cell_xy(p);
        y * self.cols + x
    }

    /// The column and row containing a point, clamped into the grid.
    pub fn cell_xy(&self, p: Vec2) -> (u32, u32) {
        // `as` saturates: negative and NaN give 0.
        let x = ((p.x / CELL_M) as u32).min(self.cols - 1);
        let y = ((p.y / CELL_M) as u32).min(self.rows - 1);
        (x, y)
    }

    pub fn cell_centre(&self, cell: u32) -> Vec2 {
        let (x, y) = (cell % self.cols, cell / self.cols);
        Vec2::new(x as f32 + 0.5, y as f32 + 0.5) * CELL_M
    }

    /// [`cell_flags`] bits of a cell.
    pub fn flags(&self, cell: u32) -> u8 {
        self.flags[cell as usize]
    }

    pub fn is_blocked(&self, cell: u32) -> bool {
        self.flags[cell as usize] != 0
    }

    pub fn clearance(&self, cell: u32) -> u8 {
        self.clearance[cell as usize]
    }

    /// Whether a unit of clearance class `class` may stand in the cell.
    pub fn passable(&self, cell: u32, class: u8) -> bool {
        self.clearance[cell as usize] >= class
    }

    fn passable_xy(&self, x: u32, y: u32, class: u8) -> bool {
        x < self.cols && y < self.rows && self.passable(y * self.cols + x, class)
    }

    /// The passable cell nearest to `cell` (by centre distance), searching
    /// out to `radius` cells. Ties go to the lowest cell index.
    pub fn nearest_passable(&self, cell: u32, class: u8, radius: u32) -> Option<u32> {
        let centre = self.cell_centre(cell);
        self.ring_search(centre, radius, |c| self.passable(c, class))
    }

    /// Searches rings of cells around the cell containing `p`, out to
    /// `radius`, for the cell nearest `p` that passes `ok`.
    fn ring_search(&self, p: Vec2, radius: u32, ok: impl Fn(u32) -> bool) -> Option<u32> {
        let (cx, cy) = self.cell_xy(p);
        let mut best: Option<(f32, u32)> = None;
        let consider = |x: i64, y: i64, best: &mut Option<(f32, u32)>| {
            if x < 0 || y < 0 || x >= i64::from(self.cols) || y >= i64::from(self.rows) {
                return;
            }
            let c = y as u32 * self.cols + x as u32;
            if !ok(c) {
                return;
            }
            let d = (self.cell_centre(c) - p).length_squared();
            if best.is_none_or(|(bd, bc)| d < bd || (d == bd && c < bc)) {
                *best = Some((d, c));
            }
        };
        for r in 0..=i64::from(radius) {
            // Every cell in ring `r` is at least `(r - 1) * CELL_M` from `p`.
            if let Some((d, _)) = best {
                let reach = (r - 1).max(0) as f32 * CELL_M;
                if reach * reach > d {
                    break;
                }
            }
            let (x, y) = (i64::from(cx), i64::from(cy));
            if r == 0 {
                consider(x, y, &mut best);
                continue;
            }
            for dx in -r..=r {
                consider(x + dx, y - r, &mut best);
                consider(x + dx, y + r, &mut best);
            }
            for dy in 1 - r..r {
                consider(x - r, y + dy, &mut best);
                consider(x + r, y + dy, &mut best);
            }
        }
        best.map(|(_, c)| c)
    }

    /// Whether the straight segment from `a` to `b` crosses only cells
    /// passable for `class`. Where it passes exactly through a cell corner,
    /// both side cells must be passable, as for a diagonal step.
    pub fn line_clear(&self, a: Vec2, b: Vec2, class: u8) -> bool {
        let (mut x, mut y) = self.cell_xy(a);
        let (ex, ey) = self.cell_xy(b);
        if !self.passable_xy(x, y, class) {
            return false;
        }
        let ga = a / CELL_M;
        let d = (b - a) / CELL_M;
        let sx: i32 = if ex > x { 1 } else { -1 };
        let sy: i32 = if ey > y { 1 } else { -1 };
        let boundary_t = |pos: f32, cell: u32, delta: f32, step: i32| {
            if delta == 0.0 {
                return f32::INFINITY;
            }
            let edge = if step > 0 {
                cell as f32 + 1.0
            } else {
                cell as f32
            };
            ((edge - pos) / delta).max(0.0)
        };
        let mut tx = boundary_t(ga.x, x, d.x, sx);
        let mut ty = boundary_t(ga.y, y, d.y, sy);
        let dtx = if d.x == 0.0 {
            f32::INFINITY
        } else {
            1.0 / d.x.abs()
        };
        let dty = if d.y == 0.0 {
            f32::INFINITY
        } else {
            1.0 / d.y.abs()
        };
        let step = |v: u32, s: i32| v.wrapping_add_signed(s);
        while (x, y) != (ex, ey) {
            let move_x = y == ey || (x != ex && tx < ty);
            let move_y = x == ex || (y != ey && ty < tx);
            if move_x {
                x = step(x, sx);
                tx += dtx;
            } else if move_y {
                y = step(y, sy);
                ty += dty;
            } else {
                // Through a corner: both side cells must be open.
                if !self.passable_xy(step(x, sx), y, class)
                    || !self.passable_xy(x, step(y, sy), class)
                {
                    return false;
                }
                x = step(x, sx);
                y = step(y, sy);
                tx += dtx;
                ty += dty;
            }
            if !self.passable_xy(x, y, class) {
                return false;
            }
        }
        true
    }

    // ---- Clearance ---------------------------------------------------

    fn full_clearance(&self) -> Vec<u8> {
        let cols = self.cols as usize;
        let cap = CLEARANCE_CAP;
        // Distance along each row to the nearest blocked cell.
        let mut hd = vec![0u8; self.flags.len()];
        hd.par_chunks_mut(cols)
            .zip(self.flags.par_chunks(cols))
            .for_each(|(out, flags)| {
                let mut d = cap;
                for (o, &f) in out.iter_mut().zip(flags) {
                    d = if f != 0 { 0 } else { (d + 1).min(cap) };
                    *o = d;
                }
                let mut d = cap;
                for (o, &f) in out.iter_mut().zip(flags).rev() {
                    d = if f != 0 { 0 } else { (d + 1).min(cap) };
                    *o = (*o).min(d);
                }
            });
        let rows = self.rows as i64;
        let mut clearance = vec![0u8; self.flags.len()];
        clearance
            .par_chunks_mut(cols)
            .enumerate()
            .for_each(|(y, out)| {
                let y = y as i64;
                out.fill(cap);
                for dy in 1 - i64::from(cap)..i64::from(cap) {
                    let yy = y + dy;
                    if !(0..rows).contains(&yy) {
                        continue;
                    }
                    let row = &hd[yy as usize * cols..][..cols];
                    let ady = dy.unsigned_abs() as u8;
                    for (o, &h) in out.iter_mut().zip(row) {
                        *o = (*o).min(h.max(ady));
                    }
                }
            });
        clearance
    }

    /// The clearance of one cell, from the flags around it.
    fn cell_clearance(&self, x: u32, y: u32) -> u8 {
        let cap = i64::from(CLEARANCE_CAP);
        let (x, y) = (i64::from(x), i64::from(y));
        let mut best = CLEARANCE_CAP;
        for yy in (y - cap + 1).max(0)..(y + cap).min(i64::from(self.rows)) {
            for xx in (x - cap + 1).max(0)..(x + cap).min(i64::from(self.cols)) {
                if self.flags[yy as usize * self.cols as usize + xx as usize] != 0 {
                    let d = (xx - x).abs().max((yy - y).abs()) as u8;
                    best = best.min(d);
                }
            }
        }
        best
    }

    // ---- Sectors -----------------------------------------------------

    pub fn sector_cols(&self) -> u32 {
        self.scols
    }

    pub fn sector_rows(&self) -> u32 {
        self.srows
    }

    pub fn sector_count(&self) -> u32 {
        self.scols * self.srows
    }

    pub fn sector_of_cell(&self, cell: u32) -> u32 {
        let (x, y) = (cell % self.cols, cell / self.cols);
        (y / SECTOR) * self.scols + x / SECTOR
    }

    pub fn sector_rect(&self, s: u32) -> SectorRect {
        let x0 = (s % self.scols) * SECTOR;
        let y0 = (s / self.scols) * SECTOR;
        SectorRect {
            x0,
            y0,
            w: SECTOR.min(self.cols - x0),
            h: SECTOR.min(self.rows - y0),
        }
    }

    /// Whether a route step is one the planner could make: its sector on
    /// the grid, and a target cell inside the sector or a span along one
    /// of the sector's own edges. Loading checks every stored step.
    pub(crate) fn step_is_valid(&self, step: &RouteStep) -> bool {
        if step.sector >= self.sector_count() {
            return false;
        }
        match step.target {
            FlowTarget::Cell(c) => {
                let r = self.sector_rect(step.sector);
                u32::from(c) % SECTOR < r.w && u32::from(c) / SECTOR < r.h
            }
            FlowTarget::Span { edge, lo, hi } => {
                lo <= hi
                    && u32::from(hi) <= SECTOR
                    && self.sector_edges(step.sector).any(|(e, _)| e == edge)
            }
        }
    }

    /// A cell's index within its sector, `y * 32 + x`.
    fn local(&self, cell: u32) -> usize {
        let (x, y) = (cell % self.cols, cell / self.cols);
        ((y % SECTOR) * SECTOR + x % SECTOR) as usize
    }

    /// The cost of each local cell, stride 32, from [`WEIGHTS`]; 0 if it is
    /// not passable, as are cells past the edge of a partial sector.
    fn mask(&self, s: u32, class: u8) -> [u8; SECTOR_LEN] {
        let r = self.sector_rect(s);
        let mut m = [0; SECTOR_LEN];
        for ly in 0..r.h {
            let row = ((r.y0 + ly) * self.cols + r.x0) as usize;
            for lx in 0..r.w {
                let c = self.clearance[row + lx as usize];
                if c >= class {
                    m[(ly * SECTOR + lx) as usize] = WEIGHTS[usize::from(c)];
                }
            }
        }
        m
    }

    /// The region of a cell within its sector, for a class.
    pub fn region(&self, cell: u32, class: u8) -> u8 {
        if !self.passable(cell, class) {
            return NO_REGION;
        }
        let sc = &self.sectors[self.sector_of_cell(cell) as usize][usize::from(class - 1)];
        sc.region(self.local(cell))
    }

    /// The connected component of a cell over the whole map, for a class.
    /// Two cells with the same component are reachable from each other.
    pub fn component(&self, cell: u32, class: u8) -> Option<u32> {
        let r = self.region(cell, class);
        if r == NO_REGION {
            return None;
        }
        let sc = &self.sectors[self.sector_of_cell(cell) as usize][usize::from(class - 1)];
        Some(sc.components[usize::from(r)])
    }

    // ---- Edges and portals -------------------------------------------

    fn east_edges(&self) -> u32 {
        (self.scols - 1) * self.srows
    }

    fn edge_count(&self) -> u32 {
        self.east_edges() + self.scols * (self.srows - 1)
    }

    fn edge(&self, e: u32) -> Edge {
        let east = self.east_edges();
        if e < east {
            let (sx, sy) = (e % (self.scols - 1), e / (self.scols - 1));
            let a = sy * self.scols + sx;
            Edge {
                a,
                b: a + 1,
                east: true,
                len: self.sector_rect(a).h,
                ax: sx * SECTOR + SECTOR - 1,
                ay: sy * SECTOR,
            }
        } else {
            let e = e - east;
            let (sx, sy) = (e % self.scols, e / self.scols);
            let a = sy * self.scols + sx;
            Edge {
                a,
                b: a + self.scols,
                east: false,
                len: self.sector_rect(a).w,
                ax: sx * SECTOR,
                ay: sy * SECTOR + SECTOR - 1,
            }
        }
    }

    /// The edges of a sector, with whether the sector is the edge's `a`
    /// side, in the order east, north, west, south.
    fn sector_edges(&self, s: u32) -> impl Iterator<Item = (u32, bool)> {
        let (sx, sy) = (s % self.scols, s / self.scols);
        let east = self.east_edges();
        let e = (sx + 1 < self.scols).then(|| (sy * (self.scols - 1) + sx, true));
        let n = (sy + 1 < self.srows).then(|| (east + sy * self.scols + sx, true));
        let w = (sx > 0).then(|| (sy * (self.scols - 1) + sx - 1, false));
        let so = (sy > 0).then(|| (east + (sy - 1) * self.scols + sx, false));
        [e, n, w, so].into_iter().flatten()
    }

    fn compute_portals(&self, e: u32, class: u8) -> Vec<Portal> {
        let edge = self.edge(e);
        let open = |i: u32| {
            let (ax, ay) = edge.cell(i, true);
            let (bx, by) = edge.cell(i, false);
            self.passable_xy(ax, ay, class) && self.passable_xy(bx, by, class)
        };
        let mut out = Vec::new();
        let mut i = 0;
        while i < edge.len {
            if !open(i) {
                i += 1;
                continue;
            }
            let lo = i;
            while i < edge.len && open(i) {
                i += 1;
            }
            out.push(Portal {
                lo: lo as u8,
                hi: i as u8,
            });
        }
        debug_assert!(out.len() as u32 <= PORTAL_SLOTS);
        out
    }

    /// Portals per edge for a class, with the world segment each spans
    /// along its sector boundary. For overlays and tests.
    pub fn portal_segments(&self, class: u8) -> Vec<(Vec2, Vec2)> {
        let mut out = Vec::new();
        for (e, portals) in self.portals[usize::from(class - 1)].iter().enumerate() {
            let edge = self.edge(e as u32);
            for p in portals {
                let (lo, hi) = (u32::from(p.lo), u32::from(p.hi));
                let seg = if edge.east {
                    let x = (edge.ax + 1) as f32 * CELL_M;
                    (
                        Vec2::new(x, (edge.ay + lo) as f32 * CELL_M),
                        Vec2::new(x, (edge.ay + hi) as f32 * CELL_M),
                    )
                } else {
                    let y = (edge.ay + 1) as f32 * CELL_M;
                    (
                        Vec2::new((edge.ax + lo) as f32 * CELL_M, y),
                        Vec2::new((edge.ax + hi) as f32 * CELL_M, y),
                    )
                };
                out.push(seg);
            }
        }
        out
    }

    /// The flow field key for step `k` of a route, for units of `class`.
    pub fn step_key(&self, steps: &[RouteStep], k: usize, class: u8) -> FlowKey {
        let toward = match steps.get(k + 1) {
            Some(next) => self.cell_at(self.target_point(next.sector, next.target)),
            None => NO_TOWARD,
        };
        FlowKey {
            sector: steps[k].sector,
            class,
            target: steps[k].target,
            toward,
        }
    }

    /// The world point a route step leads to: the middle of a span, on the
    /// sector boundary, or the centre of a cell. For overlays.
    pub fn target_point(&self, sector: u32, target: FlowTarget) -> Vec2 {
        match target {
            FlowTarget::Cell(c) => {
                let r = self.sector_rect(sector);
                let x = r.x0 + u32::from(c) % SECTOR;
                let y = r.y0 + u32::from(c) / SECTOR;
                Vec2::new(x as f32 + 0.5, y as f32 + 0.5) * CELL_M
            }
            FlowTarget::Span { edge, lo, hi } => {
                let e = self.edge(edge);
                let mid = (f32::from(lo) + f32::from(hi)) * 0.5;
                if e.east {
                    Vec2::new((e.ax + 1) as f32, e.ay as f32 + mid) * CELL_M
                } else {
                    Vec2::new(e.ax as f32 + mid, (e.ay + 1) as f32) * CELL_M
                }
            }
        }
    }

    fn node_portal(&self, node: u32, class: u8) -> (Edge, Portal) {
        let e = node / PORTAL_SLOTS;
        let k = (node % PORTAL_SLOTS) as usize;
        (
            self.edge(e),
            self.portals[usize::from(class - 1)][e as usize][k],
        )
    }

    /// The node's middle cell on its `a` side.
    fn node_xy(&self, node: u32, class: u8) -> (u32, u32) {
        let (edge, p) = self.node_portal(node, class);
        edge.cell(p.mid(), true)
    }

    // ---- Sector graph ------------------------------------------------

    fn build_sector_class(&self, s: u32, class: u8) -> SectorClass {
        let mask = self.mask(s, class);
        let r = self.sector_rect(s);
        let mut sc = SectorClass::default();
        let in_rect = |i: usize| (i as u32 % SECTOR) < r.w && (i as u32 / SECTOR) < r.h;
        if (0..SECTOR_LEN).all(|i| !in_rect(i) || mask[i] != 0) {
            sc.full = true;
            sc.region_count = 1;
        } else {
            sc.regions = vec![NO_REGION; SECTOR_LEN];
            let mut stack = Vec::new();
            for start in 0..SECTOR_LEN {
                if mask[start] == 0 || sc.regions[start] != NO_REGION {
                    continue;
                }
                let label = sc.region_count.min(MAX_REGION);
                // Stops at 255: regions past the 254th share the last label.
                sc.region_count = sc.region_count.saturating_add(1);
                sc.regions[start] = label;
                stack.push(start);
                while let Some(i) = stack.pop() {
                    let (x, y) = (i as u32 % SECTOR, i as u32 / SECTOR);
                    let mut visit = |n: usize| {
                        if mask[n] != 0 && sc.regions[n] == NO_REGION {
                            sc.regions[n] = label;
                            stack.push(n);
                        }
                    };
                    if x > 0 {
                        visit(i - 1);
                    }
                    if x + 1 < SECTOR {
                        visit(i + 1);
                    }
                    if y > 0 {
                        visit(i - SECTOR as usize);
                    }
                    if y + 1 < SECTOR {
                        visit(i + SECTOR as usize);
                    }
                }
            }
        }

        for (e, a_side) in self.sector_edges(s) {
            let edge = self.edge(e);
            for (k, p) in self.portals[usize::from(class - 1)][e as usize]
                .iter()
                .enumerate()
            {
                let (x, y) = edge.cell(p.mid(), a_side);
                sc.nodes.push(e * PORTAL_SLOTS + k as u32);
                sc.node_cell.push(((y - r.y0) * SECTOR + (x - r.x0)) as u16);
            }
        }
        let open = (0..SECTOR_LEN).all(|i| !in_rect(i) || mask[i] == OPEN);
        let n = sc.nodes.len();
        sc.dist = vec![INF; n * n];
        let mut cost = [INF; SECTOR_LEN];
        for i in 0..n {
            sc.dist[i * n + i] = 0;
            let ci = usize::from(sc.node_cell[i]);
            if open {
                let (xi, yi) = (ci as u32 % SECTOR, ci as u32 / SECTOR);
                for j in i + 1..n {
                    let cj = u32::from(sc.node_cell[j]);
                    let d = octile(xi, yi, cj % SECTOR, cj / SECTOR);
                    sc.dist[i * n + j] = d;
                    sc.dist[j * n + i] = d;
                }
                continue;
            }
            let ri = sc.region(ci);
            if !(i + 1..n).any(|j| sc.region(usize::from(sc.node_cell[j])) == ri) {
                continue;
            }
            dijkstra(&mask, &[ci as u16], &mut cost);
            for j in i + 1..n {
                let d = cost[usize::from(sc.node_cell[j])];
                sc.dist[i * n + j] = d;
                sc.dist[j * n + i] = d;
            }
        }
        sc
    }

    /// Labels every (sector, region) with a map-wide component, per class.
    /// Each component takes the lowest index among its members, so labels
    /// do not depend on the order of unions.
    fn compute_components(&mut self) {
        for c in 0..CLASSES {
            let mut base = Vec::with_capacity(self.sectors.len() + 1);
            let mut total = 0u32;
            for s in &self.sectors {
                base.push(total);
                total += u32::from(s[c].region_count);
            }
            let mut parent: Vec<u32> = (0..total).collect();
            fn find(parent: &mut [u32], mut x: u32) -> u32 {
                while parent[x as usize] != x {
                    let p = parent[parent[x as usize] as usize];
                    parent[x as usize] = p;
                    x = p;
                }
                x
            }
            for (e, portals) in self.portals[c].iter().enumerate() {
                let edge = self.edge(e as u32);
                for p in portals {
                    let region_on = |s: u32, a_side: bool| {
                        let (x, y) = edge.cell(p.mid(), a_side);
                        let r = self.sector_rect(s);
                        let local = ((y - r.y0) * SECTOR + (x - r.x0)) as usize;
                        base[s as usize] + u32::from(self.sectors[s as usize][c].region(local))
                    };
                    let ra = find(&mut parent, region_on(edge.a, true));
                    let rb = find(&mut parent, region_on(edge.b, false));
                    if ra != rb {
                        let (lo, hi) = (ra.min(rb), ra.max(rb));
                        parent[hi as usize] = lo;
                    }
                }
            }
            for (s, sector) in self.sectors.iter_mut().enumerate() {
                let sc = &mut sector[c];
                sc.components = (0..u32::from(sc.region_count))
                    .map(|r| find(&mut parent, base[s] + r))
                    .collect();
            }
        }
    }

    // ---- Structures --------------------------------------------------

    /// Sets or clears the structure flag over a footprint. Call
    /// [`Self::refresh`] afterwards.
    pub(crate) fn mark_structure(&mut self, fp: Footprint, present: bool) {
        for y in fp.y0..fp.y0 + fp.h {
            let row = (y * self.cols) as usize;
            for x in fp.x0..fp.x0 + fp.w {
                let f = &mut self.flags[row + x as usize];
                if present {
                    *f |= cell_flags::STRUCTURE;
                } else {
                    *f &= !cell_flags::STRUCTURE;
                }
            }
        }
    }

    /// Whether any cell of a footprint carries a structure.
    pub fn has_structure(&self, fp: Footprint) -> bool {
        (fp.y0..fp.y0 + fp.h).any(|y| {
            let row = (y * self.cols) as usize;
            (fp.x0..fp.x0 + fp.w).any(|x| self.flags[row + x as usize] & cell_flags::STRUCTURE != 0)
        })
    }

    /// Updates clearance, regions, portals and components after the flags
    /// changed inside `dirty` footprints. Returns the sectors whose cells
    /// changed, sorted, so cached flow fields over them can be dropped.
    #[cfg(test)]
    pub(crate) fn refresh(&mut self, dirty: &[Footprint]) -> Vec<u32> {
        let mut touched = Vec::new();
        for &fp in dirty {
            self.refresh_clearance(fp, &mut touched);
        }
        touched.sort_unstable();
        touched.dedup();
        self.rebuild_sectors(&touched);
        touched
    }

    /// The cheap first half of [`Self::refresh`]: updates clearance round
    /// one changed footprint, so [`Self::passable`] is right at once, and
    /// adds the sectors whose cells changed to `touched`. Regions, portals
    /// and components stay stale until [`Self::rebuild_sectors`] runs.
    pub(crate) fn refresh_clearance(&mut self, fp: Footprint, touched: &mut Vec<u32>) {
        let cap = u32::from(CLEARANCE_CAP);
        {
            let x0 = fp.x0.saturating_sub(cap);
            let y0 = fp.y0.saturating_sub(cap);
            let x1 = (fp.x0 + fp.w + cap).min(self.cols);
            let y1 = (fp.y0 + fp.h + cap).min(self.rows);
            for y in y0..y1 {
                for x in x0..x1 {
                    let c = self.cell_clearance(x, y);
                    self.clearance[(y * self.cols + x) as usize] = c;
                }
            }
            for sy in y0 / SECTOR..=(y1 - 1) / SECTOR {
                for sx in x0 / SECTOR..=(x1 - 1) / SECTOR {
                    touched.push(sy * self.scols + sx);
                }
            }
        }
    }

    /// The second half of [`Self::refresh`]: rebuilds portals, regions and
    /// distances for the `touched` sectors (sorted, without repeats) and
    /// their neighbours, then the map-wide components.
    pub(crate) fn rebuild_sectors(&mut self, touched: &[u32]) {
        if touched.is_empty() {
            return;
        }
        // Portals on every edge of a touched sector.
        let mut edges: Vec<u32> = touched
            .iter()
            .flat_map(|&s| self.sector_edges(s).map(|(e, _)| e))
            .collect();
        edges.sort_unstable();
        edges.dedup();
        for c in 0..CLASSES {
            let fresh: Vec<_> = edges
                .par_iter()
                .map(|&e| self.compute_portals(e, c as u8 + 1))
                .collect();
            for (&e, p) in edges.iter().zip(fresh) {
                self.portals[c][e as usize] = p;
            }
        }

        // Touched sectors and their neighbours, whose node lists share the
        // changed edges.
        let mut rebuild: Vec<u32> = touched.to_vec();
        for &e in &edges {
            let edge = self.edge(e);
            rebuild.push(edge.a);
            rebuild.push(edge.b);
        }
        rebuild.sort_unstable();
        rebuild.dedup();
        let fresh: Vec<_> = rebuild
            .par_iter()
            .map(|&s| std::array::from_fn(|c| self.build_sector_class(s, c as u8 + 1)))
            .collect();
        for (&s, sc) in rebuild.iter().zip(fresh) {
            self.sectors[s as usize] = sc;
        }
        self.compute_components();
    }

    // ---- Pathfinding -------------------------------------------------

    /// Plans a route for a unit of class `class` from `start` to `goal`.
    ///
    /// A blocked start moves to the nearest passable cell. If the goal is
    /// blocked or cannot be reached, the route ends at the reachable cell
    /// nearest to it instead. Returns `None` only if no passable cell is
    /// near the start, or no reachable cell is near the goal.
    pub fn find_path(&self, start: Vec2, goal: Vec2, class: u8) -> Option<Path> {
        self.find_path_in_crowd(start, goal, class, |_| 0)
    }

    /// As [`find_path`](Self::find_path), for one of many: `crowd` gives
    /// the units that will cross each sector edge, by its number. A narrow
    /// portal costs what its queue is long, so a large army spreads over
    /// more than one gap.
    pub fn find_path_in_crowd(
        &self,
        start: Vec2,
        goal: Vec2,
        class: u8,
        crowd: impl Fn(u32) -> u32,
    ) -> Option<Path> {
        let mut sc = self.cell_at(start);
        if !self.passable(sc, class) {
            sc = self.nearest_passable(sc, class, SNAP_RADIUS)?;
        }
        let comp = self.component(sc, class)?;
        let mut gc = self.cell_at(goal);
        let mut goal_pt = goal;
        if self.component(gc, class) != Some(comp) {
            gc = self.ring_search(goal, REACH_RADIUS, |c| {
                self.component(c, class) == Some(comp)
            })?;
            goal_pt = self.cell_centre(gc);
        }
        let steps = self.astar(sc, gc, class, crowd)?;
        Some(Path {
            goal: goal_pt,
            steps,
        })
    }

    fn astar(
        &self,
        sc: u32,
        gc: u32,
        class: u8,
        crowd: impl Fn(u32) -> u32,
    ) -> Option<Vec<RouteStep>> {
        let ci = usize::from(class - 1);
        let s_sec = self.sector_of_cell(sc);
        let t_sec = self.sector_of_cell(gc);
        let g_local = self.local(gc);
        let (gx, gy) = (gc % self.cols, gc / self.cols);

        let mut start_cost = [INF; SECTOR_LEN];
        dijkstra(
            &self.mask(s_sec, class),
            &[self.local(sc) as u16],
            &mut start_cost,
        );
        let mut goal_cost = [INF; SECTOR_LEN];
        dijkstra(&self.mask(t_sec, class), &[g_local as u16], &mut goal_cost);

        let h = |node: u32| {
            if node == GOAL {
                return 0;
            }
            let (x, y) = self.node_xy(node, class);
            octile(x, y, gx, gy)
        };
        let queue = |node: u32| {
            if node == GOAL {
                return 0;
            }
            let (edge, p) = self.node_portal(node, class);
            let width = u32::from(p.hi - p.lo);
            // The far side may go on as open ground past the sector's end.
            let cut = (p.lo == 0) != (u32::from(p.hi) == edge.len);
            if width >= WIDE_PORTAL || cut {
                return 0;
            }
            let units = crowd(node / PORTAL_SLOTS).min(10_000);
            units * CROWD_M2 / (width.max(1) * CELL_M as u32)
        };
        // Node → (cost so far, parent, sector crossed from the parent,
        // closed).
        let mut seen: FastMap<u32, (u32, u32, u32, bool)> = FastMap::default();
        let mut open = BinaryHeap::new();
        let relax = |seen: &mut FastMap<u32, (u32, u32, u32, bool)>,
                     open: &mut BinaryHeap<Reverse<(u32, u32)>>,
                     node: u32,
                     g: u32,
                     parent: u32,
                     via: u32| {
            let g = g.saturating_add(queue(node));
            match seen.entry(node) {
                Entry::Occupied(mut o) => {
                    let (og, _, _, closed) = *o.get();
                    if closed || g >= og {
                        return;
                    }
                    *o.get_mut() = (g, parent, via, false);
                }
                Entry::Vacant(v) => {
                    v.insert((g, parent, via, false));
                }
            }
            open.push(Reverse((g.saturating_add(h(node)), node)));
        };

        let s_data = &self.sectors[s_sec as usize][ci];
        for (i, &node) in s_data.nodes.iter().enumerate() {
            let c = start_cost[usize::from(s_data.node_cell[i])];
            if c != INF {
                relax(&mut seen, &mut open, node, c, START, s_sec);
            }
        }
        if s_sec == t_sec && start_cost[g_local] != INF {
            relax(
                &mut seen,
                &mut open,
                GOAL,
                start_cost[g_local],
                START,
                s_sec,
            );
        }

        let mut found = false;
        while let Some(Reverse((f, node))) = open.pop() {
            let (g, _, _, closed) = seen[&node];
            if closed || f != g.saturating_add(h(node)) {
                continue;
            }
            if node == GOAL {
                found = true;
                break;
            }
            seen.get_mut(&node).expect("seen").3 = true;
            let edge = self.edge(node / PORTAL_SLOTS);
            for via in [edge.a, edge.b] {
                let sd = &self.sectors[via as usize][ci];
                let Some(idx) = sd.nodes.iter().position(|&n| n == node) else {
                    continue;
                };
                let n = sd.nodes.len();
                for j in 0..n {
                    let d = sd.dist[idx * n + j];
                    if j != idx && d != INF {
                        relax(&mut seen, &mut open, sd.nodes[j], g + d + ORTHO, node, via);
                    }
                }
                if via == t_sec {
                    let c = goal_cost[usize::from(sd.node_cell[idx])];
                    if c != INF {
                        relax(&mut seen, &mut open, GOAL, g + c, node, via);
                    }
                }
            }
        }
        if !found {
            return None;
        }

        let mut steps = Vec::new();
        let mut cur = GOAL;
        while cur != START {
            let (_, parent, via, _) = seen[&cur];
            let target = if cur == GOAL {
                FlowTarget::Cell(g_local as u16)
            } else {
                let (_, p) = self.node_portal(cur, class);
                FlowTarget::Span {
                    edge: cur / PORTAL_SLOTS,
                    lo: p.lo,
                    hi: p.hi,
                }
            };
            steps.push(RouteStep {
                sector: via,
                target,
            });
            cur = parent;
        }
        steps.reverse();
        Some(steps)
    }

    // ---- Flow fields -------------------------------------------------

    /// Computes a flow field: for each cell of the sector, the first step
    /// of a shortest path within the sector to the target.
    pub fn flow_field(&self, key: FlowKey) -> FlowField {
        let s = key.sector;
        let r = self.sector_rect(s);
        let mask = self.mask(s, key.class);
        let mut seeds: Vec<(u16, u32)> = Vec::new();
        let mut exit = dir::ARRIVED;
        match key.target {
            FlowTarget::Span { edge, lo, hi } => {
                let edge = self.edge(edge);
                let a_side = edge.a == s;
                exit = edge.exit_dir(a_side);
                let toward = (key.toward < self.cols * self.rows)
                    .then(|| (key.toward % self.cols, key.toward / self.cols));
                for i in u32::from(lo)..u32::from(hi).min(edge.len) {
                    let (x, y) = edge.cell(i, a_side);
                    if x >= r.x0 && y >= r.y0 {
                        let start = toward.map_or(0, |(tx, ty)| octile(x, y, tx, ty));
                        seeds.push((((y - r.y0) * SECTOR + (x - r.x0)) as u16, start));
                    }
                }
            }
            FlowTarget::Cell(local) => seeds.push((local, 0)),
        }
        let mut cost = [INF; SECTOR_LEN];
        dijkstra_seeded(&mask, &seeds, &mut cost);
        let mut dirs = vec![dir::NONE; SECTOR_LEN];
        // A seed whose cost was not beaten by a neighbour crosses here.
        for &(i, start) in &seeds {
            let i = usize::from(i);
            if i < SECTOR_LEN && cost[i] == start {
                dirs[i] = exit;
            }
        }
        for i in 0..SECTOR_LEN {
            if cost[i] == INF || dirs[i] != dir::NONE {
                continue;
            }
            let (x, y) = ((i as u32 % SECTOR) as i32, (i as u32 / SECTOR) as i32);
            let mut best = (INF, dir::NONE);
            for (k, &(dx, dy)) in DIR_STEPS.iter().enumerate() {
                let Some(n) = step_local(&mask, x, y, dx, dy) else {
                    continue;
                };
                let c = cost[n].saturating_add(step_cost(&mask, i, n, dx != 0 && dy != 0));
                if c < best.0 {
                    best = (c, k as u8);
                }
            }
            dirs[i] = best.1;
        }
        FlowField {
            key,
            x0: r.x0,
            y0: r.y0,
            w: r.w,
            h: r.h,
            dirs,
        }
    }
}

/// A flow field over one sector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowField {
    pub key: FlowKey,
    /// The sector's first cell and size.
    pub x0: u32,
    pub y0: u32,
    pub w: u32,
    pub h: u32,
    /// Direction code per local cell, stride 32.
    dirs: Vec<u8>,
}

/// What a flow field says at a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FlowSample {
    /// Head this way (a unit vector).
    Dir(Vec2),
    /// The point is in the goal cell.
    Arrived,
    /// The point is blocked or cut off from the target in this sector.
    Unreachable,
}

impl FlowField {
    /// The direction code of a cell, by global column and row.
    pub fn dir_at(&self, x: u32, y: u32) -> u8 {
        if x < self.x0 || y < self.y0 || x >= self.x0 + self.w || y >= self.y0 + self.h {
            return dir::NONE;
        }
        self.dirs[((y - self.y0) * SECTOR + (x - self.x0)) as usize]
    }

    /// The flow at a point, blended bilinearly between the four nearest
    /// cell centres so units turn smoothly. Cells that are blocked or lie
    /// outside the sector do not take part.
    pub fn sample(&self, p: Vec2) -> FlowSample {
        let gx = p.x / CELL_M;
        let gy = p.y / CELL_M;
        let own = self.dir_at(gx.max(0.0) as u32, gy.max(0.0) as u32);
        match own {
            dir::NONE => return FlowSample::Unreachable,
            dir::ARRIVED => return FlowSample::Arrived,
            _ => {}
        }
        let fx = (gx - 0.5).max(0.0);
        let fy = (gy - 0.5).max(0.0);
        let (ix, iy) = (fx as u32, fy as u32);
        let (tx, ty) = (fx - ix as f32, fy - iy as f32);
        let mut sum = Vec2::ZERO;
        for (cx, cy, w) in [
            (ix, iy, (1.0 - tx) * (1.0 - ty)),
            (ix + 1, iy, tx * (1.0 - ty)),
            (ix, iy + 1, (1.0 - tx) * ty),
            (ix + 1, iy + 1, tx * ty),
        ] {
            let d = self.dir_at(cx, cy);
            if d < 8 {
                sum += DIR_VECTORS[usize::from(d)] * w;
            }
        }
        let own_v = DIR_VECTORS[usize::from(own)];
        let len = sum.length();
        // Opposing neighbours can cancel; fall back to the cell's own
        // direction, and never turn more than 90° away from it.
        if len < 1e-3 || sum.dot(own_v) <= 0.0 {
            return FlowSample::Dir(own_v);
        }
        FlowSample::Dir(sum / len)
    }
}

/// The neighbour of local cell (x, y) one step along (dx, dy), if the
/// step is allowed: inside the sector, passable, and for a diagonal step,
/// with both side cells passable.
fn step_local(mask: &[u8; SECTOR_LEN], x: i32, y: i32, dx: i32, dy: i32) -> Option<usize> {
    let s = SECTOR as i32;
    let (nx, ny) = (x + dx, y + dy);
    if nx < 0 || ny < 0 || nx >= s || ny >= s {
        return None;
    }
    let n = (ny * s + nx) as usize;
    if mask[n] == 0 {
        return None;
    }
    if dx != 0 && dy != 0 && (mask[(y * s + nx) as usize] == 0 || mask[(ny * s + x) as usize] == 0)
    {
        return None;
    }
    Some(n)
}

/// Shortest distances within a sector from any seed, over passable cells,
/// with 8-neighbour steps and no corner cutting. Blocked seeds are skipped.
/// Distances are unique, so the result does not depend on queue order.
fn dijkstra(mask: &[u8; SECTOR_LEN], seeds: &[u16], cost: &mut [u32; SECTOR_LEN]) {
    let seeds: Vec<(u16, u32)> = seeds.iter().map(|&s| (s, 0)).collect();
    dijkstra_seeded(mask, &seeds, cost);
}

/// Costs the bucket queue holds at once: more than the dearest step.
const BUCKETS: usize = 64;
const _: () = assert!(
    BUCKETS == u64::BITS as usize
        && BUCKETS > (DIAG * WEIGHTS[1] as u32 / OPEN as u32) as usize
        && SECTOR == 32
);

/// Dijkstra from seeds that each start with their own cost.
///
/// A row of the sector is one 32-bit word, so a whole row of the frontier
/// steps at once. Steps cost 10 to 36, so every cell waiting in the queue
/// costs less than 64 more than the cells in hand, and 64 buckets indexed
/// by cost modulo 64 replace a heap.
fn dijkstra_seeded(mask: &[u8; SECTOR_LEN], seeds: &[(u16, u32)], cost: &mut [u32; SECTOR_LEN]) {
    const ROWS: usize = SECTOR as usize;
    cost.fill(INF);
    // Passable cells, with a blocked row above and below the sector.
    let mut open = [0u32; ROWS + 2];
    for (row, cells) in open[1..].iter_mut().zip(mask.as_chunks::<ROWS>().0) {
        *row = (cells.iter().rev()).fold(0, |bits, &m| bits << 1 | u32::from(m != 0));
    }
    // Cells whose cost is final, padded like `open`.
    let mut done = [0u32; ROWS + 2];
    // Each bucket's cells, its rows that hold any, and the buckets that do.
    let mut queue = [[0u32; ROWS]; BUCKETS];
    let mut rows = [0u32; BUCKETS];
    let mut waiting = 0u64;

    let mut seeds: Vec<(u32, usize)> = (seeds.iter())
        .map(|&(s, start)| (start, usize::from(s)))
        .filter(|&(start, s)| s < SECTOR_LEN && mask[s] != 0 && start != INF)
        .collect();
    seeds.sort_unstable();
    let mut seeds = seeds.into_iter().peekable();
    let mut c = 0u32;
    loop {
        // The next cost at which a cell waits or a seed starts.
        let queued =
            (waiting != 0).then(|| c + waiting.rotate_right(c % BUCKETS as u32).trailing_zeros());
        let seeded = seeds.peek().map(|s| s.0);
        c = match (queued, seeded) {
            (Some(q), Some(s)) => q.min(s),
            (Some(q), None) => q,
            (None, Some(s)) => s,
            (None, None) => break,
        };
        let b = c as usize % BUCKETS;
        while let Some((_, s)) = seeds.next_if(|s| s.0 == c) {
            if c < cost[s] {
                cost[s] = c;
                queue[b][s / ROWS] |= 1 << (s % ROWS);
                rows[b] |= 1 << (s / ROWS);
            }
        }
        waiting &= !(1 << b);
        // No step costs a multiple of 64, so none adds to this bucket.
        let mut left = std::mem::take(&mut rows[b]);
        while left != 0 {
            let y = left.trailing_zeros() as usize;
            left &= left - 1;
            // Cells reached more cheaply since they were queued are done.
            let from = std::mem::take(&mut queue[b][y]) & !done[y + 1];
            done[y + 1] |= from;
            let here = open[y + 1];
            // `cells` of a row, each reached from the cell `dx` before it.
            let mut reach = |row: usize, cells: u32, dx: i32| {
                let mut cells = cells & !done[row];
                while cells != 0 {
                    let x = cells.trailing_zeros();
                    cells &= cells - 1;
                    let n = (row - 1) * ROWS + x as usize;
                    let i = y * ROWS + x.wrapping_add_signed(-dx) as usize;
                    let nc = c + step_cost(mask, i, n, dx != 0 && row != y + 1);
                    let nb = nc as usize % BUCKETS;
                    if nc < cost[n] {
                        cost[n] = nc;
                        queue[nb][row - 1] |= 1 << x;
                        rows[nb] |= 1 << (row - 1);
                        waiting |= 1 << nb;
                    }
                }
            };
            reach(y + 1, from << 1 & here, 1);
            reach(y + 1, from >> 1 & here, -1);
            for row in [y, y + 2] {
                let beside = from & open[row];
                reach(row, beside, 0);
                // Both cells beside a diagonal step must be passable.
                let across = here & open[row];
                reach(row, beside << 1 & across, 1);
                reach(row, beside >> 1 & across, -1);
            }
        }
    }
}

/// The cost of a step between neighbouring cells `a` and `b`, the same
/// either way.
fn step_cost(mask: &[u8; SECTOR_LEN], a: usize, b: usize, diagonal: bool) -> u32 {
    let base = if diagonal { DIAG } else { ORTHO };
    base * (u32::from(mask[a]) + u32::from(mask[b])) / (2 * u32::from(OPEN))
}

/// Octile distance in path-cost units.
fn octile(x0: u32, y0: u32, x1: u32, y1: u32) -> u32 {
    let dx = x0.abs_diff(x1);
    let dy = y0.abs_diff(y1);
    DIAG * dx.min(dy) + ORTHO * dx.abs_diff(dy)
}

/// A cheap hasher for `u32` keys. Maps built with it are only looked up,
/// never iterated, so hash order cannot leak into results.
#[derive(Default)]
struct U32Hasher(u64);

impl Hasher for U32Hasher {
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3);
        }
    }

    fn write_u32(&mut self, v: u32) {
        self.0 = u64::from(v).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }

    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 29)
    }
}

type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<U32Hasher>>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::rand_u64;

    /// The search with a heap, cell by cell: the reference for the real one.
    fn dijkstra_by_heap(
        mask: &[u8; SECTOR_LEN],
        seeds: &[(u16, u32)],
        cost: &mut [u32; SECTOR_LEN],
    ) {
        cost.fill(INF);
        let mut open = BinaryHeap::new();
        for &(s, start) in seeds {
            let s = usize::from(s);
            if s < SECTOR_LEN && mask[s] != 0 && start < cost[s] {
                cost[s] = start;
                open.push(Reverse((start, s as u16)));
            }
        }
        while let Some(Reverse((c, i))) = open.pop() {
            let i = usize::from(i);
            if c > cost[i] {
                continue;
            }
            let (x, y) = ((i as u32 % SECTOR) as i32, (i as u32 / SECTOR) as i32);
            for &(dx, dy) in &DIR_STEPS {
                let Some(n) = step_local(mask, x, y, dx, dy) else {
                    continue;
                };
                let nc = c + step_cost(mask, i, n, dx != 0 && dy != 0);
                if nc < cost[n] {
                    cost[n] = nc;
                    open.push(Reverse((nc, n as u16)));
                }
            }
        }
    }

    #[test]
    fn sector_search_matches_the_heap() {
        for case in 0..2_000u64 {
            let r = |k: u64, n: u64| rand_u64(case, k as u32, 7, 0) % n;
            let blocked = [0, 5, 20, 40, 60][case as usize % 5];
            // Half of the sectors are open ground, half of every weight.
            let mask: [u8; SECTOR_LEN] = std::array::from_fn(|i| {
                if r(i as u64, 100) < blocked {
                    0
                } else if case % 2 == 0 {
                    OPEN
                } else {
                    WEIGHTS[1 + r(10_000 + i as u64, u64::from(CLEARANCE_CAP)) as usize]
                }
            });
            // Seeds may be blocked, repeated, out of range or far apart.
            let spread = [1, 12, 400, 100_000][case as usize / 5 % 4];
            let seeds: Vec<(u16, u32)> = (0..1 + r(5_000, 32))
                .map(|k| (r(6_000 + k, 1_030) as u16, r(7_000 + k, spread) as u32))
                .collect();
            let (mut want, mut got) = ([0; SECTOR_LEN], [0; SECTOR_LEN]);
            dijkstra_by_heap(&mask, &seeds, &mut want);
            dijkstra_seeded(&mask, &seeds, &mut got);
            assert_eq!(want, got, "case {case}");
        }
    }

    /// A flat map of `n × n` cells.
    fn flat(n: u32) -> NavGrid {
        NavGrid::new(&Heightmap::flat(n + 1, n + 1))
    }

    fn block(nav: &mut NavGrid, x0: u32, y0: u32, w: u32, h: u32) {
        let fp = Footprint { x0, y0, w, h };
        nav.mark_structure(fp, true);
        nav.refresh(&[fp]);
    }

    #[test]
    fn rise_threshold() {
        assert_eq!(MAX_RISE, 320);
    }

    #[test]
    fn clearance_matches_brute_force() {
        let mut nav = flat(70);
        // Scatter random blocked cells, then compare the row-wise transform
        // with a direct scan, and local refreshes with a full rebuild.
        for i in 0..400u64 {
            let r = rand_u64(1, 0, i, 0);
            let c = (r % (70 * 70)) as usize;
            nav.flags[c] = cell_flags::TERRAIN;
        }
        let full = nav.full_clearance();
        for y in 0..70 {
            for x in 0..70 {
                assert_eq!(full[(y * 70 + x) as usize], nav.cell_clearance(x, y));
            }
        }
        nav.rebuild_all();
        assert_eq!(nav.clearance, full);
        let fp = Footprint {
            x0: 30,
            y0: 40,
            w: 5,
            h: 3,
        };
        nav.mark_structure(fp, true);
        nav.refresh(&[fp]);
        assert_eq!(nav.clearance, nav.full_clearance());
        nav.mark_structure(fp, false);
        nav.refresh(&[fp]);
        assert_eq!(nav.clearance, nav.full_clearance());
    }

    #[test]
    fn local_refresh_matches_full_rebuild() {
        // Terrain with walls, then structures added and removed in batches
        // that span sector edges: the local update must give exactly what
        // a rebuild from scratch gives.
        let mut nav = flat(100);
        for y in 10..90 {
            nav.flags[(y * 100 + 45) as usize] = cell_flags::TERRAIN;
        }
        nav.rebuild_all();
        let fps = [
            Footprint {
                x0: 28,
                y0: 28,
                w: 8,
                h: 8,
            },
            Footprint {
                x0: 60,
                y0: 0,
                w: 4,
                h: 40,
            },
            Footprint {
                x0: 46,
                y0: 50,
                w: 20,
                h: 2,
            },
            Footprint {
                x0: 90,
                y0: 95,
                w: 10,
                h: 5,
            },
        ];
        let check = |nav: &NavGrid| {
            let mut fresh = nav.clone();
            fresh.rebuild_all();
            assert!(*nav == fresh);
        };
        let mut touched = Vec::new();
        for &fp in &fps[..3] {
            nav.mark_structure(fp, true);
            nav.refresh_clearance(fp, &mut touched);
        }
        touched.sort_unstable();
        touched.dedup();
        nav.rebuild_sectors(&touched);
        check(&nav);
        nav.mark_structure(fps[3], true);
        nav.refresh(&[fps[3]]);
        check(&nav);
        nav.mark_structure(fps[1], false);
        nav.mark_structure(fps[2], false);
        nav.refresh(&fps[1..3]);
        check(&nav);
    }

    #[test]
    fn clearance_values() {
        let mut nav = flat(40);
        block(&mut nav, 20, 20, 1, 1);
        let c = |x: u32, y: u32| nav.clearance(y * 40 + x);
        assert_eq!(c(20, 20), 0);
        assert_eq!(c(21, 21), 1);
        assert_eq!(c(22, 20), 2);
        assert_eq!(c(23, 18), 3);
        assert_eq!(
            c(0, 0),
            CLEARANCE_CAP,
            "the map edge does not count as blocked"
        );
        assert!(nav.passable(21 * 40 + 21, 1));
        assert!(!nav.passable(21 * 40 + 21, 2));
    }

    #[test]
    fn portals_split_by_walls() {
        // 64 × 32 cells: two sectors side by side. A wall along the shared
        // edge with two gaps gives two portals for small units. The narrow
        // gap is too tight for large units.
        let mut nav = flat(64);
        block(&mut nav, 31, 0, 2, 5);
        block(&mut nav, 31, 7, 2, 15);
        block(&mut nav, 31, 30, 2, 2);
        let east = nav.portals[0][0].clone();
        assert_eq!(
            east,
            [Portal { lo: 5, hi: 7 }, Portal { lo: 22, hi: 30 }],
            "class 1 portals on the first east edge"
        );
        // Class 3 needs two clear cells on each side of the wall.
        assert_eq!(nav.portals[2][0], [Portal { lo: 24, hi: 28 }]);
        // Sectors (0,0) and (1,0) still join through the portals.
        let a = nav.component(0, 1);
        assert!(a.is_some());
        assert_eq!(a, nav.component(63, 1));
    }

    #[test]
    fn path_around_a_wall() {
        // A wall across the middle of a 96 × 96 map with one gap at the
        // top: the route must go through the gap.
        let mut nav = flat(96);
        block(&mut nav, 47, 0, 2, 85);
        let start = Vec2::new(100.0, 100.0);
        let goal = Vec2::new(860.0, 100.0);
        for class in 1..=3 {
            let path = nav.find_path(start, goal, class).expect("reachable");
            assert_eq!(path.goal, goal);
            assert_eq!(
                path.steps.last().unwrap().target,
                FlowTarget::Cell(nav.local(nav.cell_at(goal)) as u16)
            );
            // Walk the flow fields cell by cell; never enter a blocked cell,
            // and arrive.
            let mut cell = nav.cell_at(start);
            let mut step = 0;
            let mut went_north = false;
            for _ in 0..1_000 {
                let s = nav.sector_of_cell(cell);
                while path.steps[step].sector != s {
                    step += 1;
                }
                let f = nav.flow_field(FlowKey {
                    sector: s,
                    class,
                    target: path.steps[step].target,
                    toward: NO_TOWARD,
                });
                let (x, y) = (cell % 96, cell / 96);
                let d = f.dir_at(x, y);
                if d == dir::ARRIVED {
                    break;
                }
                assert!(d < 8, "no direction at ({x}, {y})");
                let (dx, dy) = DIR_STEPS[usize::from(d)];
                cell = (y as i32 + dy) as u32 * 96 + (x as i32 + dx) as u32;
                assert!(nav.passable(cell, class), "stepped into a blocked cell");
                went_north |= cell / 96 >= 85;
            }
            assert_eq!(cell, nav.cell_at(goal), "class {class} did not arrive");
            assert!(went_north, "the route must pass the gap");
        }
    }

    #[test]
    fn crowds_take_the_other_gap() {
        // A wall between two sectors, with a gap 60 m wide straight ahead,
        // on the first edge, and another in the next sector to the north.
        let mut nav = flat(96);
        block(&mut nav, 31, 0, 2, 14);
        block(&mut nav, 31, 20, 2, 25);
        block(&mut nav, 31, 51, 2, 45);
        let (start, goal) = (Vec2::new(100.0, 170.0), Vec2::new(860.0, 170.0));
        let goes_north = |others: u32| {
            let path = nav
                .find_path_in_crowd(start, goal, 1, |e| 20 + if e == 0 { others } else { 0 })
                .expect("reachable");
            (path.steps.iter()).any(|s| nav.sector_rect(s.sector).y0 >= 32)
        };
        assert!(!goes_north(0));
        assert!(!goes_north(50), "a short queue is quicker");
        assert!(goes_north(500));
    }

    #[test]
    fn routes_keep_off_walls() {
        // Along a wall with open ground beside it, the way runs in the
        // open.
        let mut nav = flat(32);
        block(&mut nav, 4, 10, 24, 1);
        let f = nav.flow_field(FlowKey {
            sector: 0,
            class: 1,
            target: FlowTarget::Cell(11 * 32 + 30),
            toward: NO_TOWARD,
        });
        let (mut x, mut y) = (1u32, 11u32);
        let mut furthest = 0;
        for _ in 0..80 {
            let d = f.dir_at(x, y);
            if d == dir::ARRIVED {
                break;
            }
            let (dx, dy) = DIR_STEPS[usize::from(d)];
            x = x.saturating_add_signed(dx);
            y = y.saturating_add_signed(dy);
            if (12..20).contains(&x) {
                furthest = furthest.max(nav.clearance(y * 32 + x));
            }
        }
        assert!(furthest >= 3, "clearance {furthest} halfway");
    }

    #[test]
    fn unreachable_goal_ends_nearby() {
        // A closed box of structures; the goal is inside it.
        let mut nav = flat(64);
        block(&mut nav, 40, 40, 12, 1);
        block(&mut nav, 40, 51, 12, 1);
        block(&mut nav, 40, 41, 1, 10);
        block(&mut nav, 51, 41, 1, 10);
        let inside = Vec2::new(455.0, 455.0);
        let c_in = nav.component(nav.cell_at(inside), 1);
        let c_out = nav.component(0, 1);
        assert!(c_in.is_some() && c_in != c_out);
        let path = nav.find_path(Vec2::new(50.0, 50.0), inside, 1).unwrap();
        assert_ne!(path.goal, inside);
        let end = nav.cell_at(path.goal);
        assert_eq!(nav.component(end, 1), c_out);
        assert!((path.goal - inside).length() < 70.0, "{:?}", path.goal);
        // A goal on a blocked cell moves to the nearest open cell.
        let wall = Vec2::new(405.0, 455.0);
        let path = nav.find_path(Vec2::new(50.0, 50.0), wall, 1).unwrap();
        assert!((path.goal - wall).length() <= 15.0);
    }

    #[test]
    fn line_of_sight() {
        let mut nav = flat(64);
        block(&mut nav, 30, 0, 1, 50);
        assert!(nav.line_clear(Vec2::new(5.0, 5.0), Vec2::new(250.0, 600.0), 1));
        assert!(!nav.line_clear(Vec2::new(5.0, 5.0), Vec2::new(600.0, 5.0), 1));
        assert!(nav.line_clear(Vec2::new(5.0, 600.0), Vec2::new(600.0, 600.0), 1));
        // Class 2 keeps one more cell from the wall.
        assert!(!nav.line_clear(Vec2::new(5.0, 505.0), Vec2::new(600.0, 505.0), 2));
        assert!(nav.line_clear(Vec2::new(5.0, 515.0), Vec2::new(600.0, 515.0), 2));
        // Exact diagonal through a blocked corner.
        let mut nav = flat(8);
        block(&mut nav, 1, 0, 1, 1);
        assert!(!nav.line_clear(Vec2::new(5.0, 5.0), Vec2::new(25.0, 25.0), 1));
    }

    #[test]
    fn flow_field_is_pure() {
        let mut nav = flat(64);
        block(&mut nav, 10, 3, 3, 20);
        let key = FlowKey {
            sector: 0,
            class: 1,
            target: FlowTarget::Cell(5 * 32 + 20),
            toward: NO_TOWARD,
        };
        let a = nav.flow_field(key);
        let other = nav.clone();
        assert_eq!(a, other.flow_field(key));
        assert_eq!(a.dir_at(11, 5), dir::NONE);
        assert_eq!(a.dir_at(20, 5), dir::ARRIVED);
        assert_eq!(nav.region(11 * 64 + 11, 1), NO_REGION);
    }
}
