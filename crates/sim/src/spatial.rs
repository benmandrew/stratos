//! A uniform grid over the map for neighbour queries, with one layer per
//! movement layer.
//!
//! The grid is rebuilt every tick by a counting sort over cell index, so
//! each cell's units sit together, in dense-row order. Queries visit cells
//! row by row and units in that order, so a query's result order, and any
//! float sum over it, does not depend on thread count. The grid is derived
//! from unit positions, so it is not part of the state hash.

use std::sync::OnceLock;

use rayon::prelude::*;

use crate::math::{Vec2, Vec3};
use crate::unit_types::{Layer, UnitTypeId};

/// Side of a grid cell, in metres. Picked by profiling the 16,000-unit
/// benchmark on a 40 km map: smaller cells cost more to clear and
/// prefix-sum each tick, larger ones return more candidates per query.
/// Mean rebuild time was 2.9 ms at 24 m, 2.0 ms at 32 m, 1.1 ms at 48 m,
/// 0.8 ms at 64 m and 0.6 ms at 96 m, while movement stayed near 0.65 ms
/// from 24 m to 96 m. 64 m keeps a separation query (reach under 30 m)
/// to at most four cells.
pub const SPATIAL_CELL_M: f32 = 64.0;

/// The furthest any land unit moves in one tick, in metres. The grid
/// holds positions from the start of the tick; queries made after
/// movement widen their reach by [`max_step`] for the layer and test the
/// units' current positions.
pub const MAX_STEP_M: f32 = 6.0;
/// The furthest any aircraft moves in one tick, in metres: 160 m/s.
pub const MAX_AIR_STEP_M: f32 = 16.0;

/// The furthest a unit of `layer` moves in one tick, in metres.
pub const fn max_step(layer: Layer) -> f32 {
    match layer {
        Layer::Land => MAX_STEP_M,
        Layer::Air => MAX_AIR_STEP_M,
    }
}

/// Cells counted together when the grid is rebuilt: the bits of one word.
const SPAN: usize = 64;

/// Fewest units per task when finding cells.
const MIN_LEN: usize = 256;

/// Cells per side of a block in the coarse owner masks, so a block is
/// 1,024 m across. Long searches skip blocks that hold only their own
/// side's units.
const BLOCK_CELLS: u32 = 16;

/// Cells per side of the smaller blocks that a short search looks at before
/// it visits any cell, so a block is 256 m across. Most searches find no
/// enemy near.
const NEAR_CELLS: u32 = 4;

/// One layer's units, sorted by cell.
#[derive(Clone, Debug, Default)]
pub struct LayerGrid {
    /// Start of each cell's run in the arrays below, plus one end entry.
    starts: Vec<u32>,
    /// Scratch, all zero between rebuilds: each cell's count of units, and a
    /// bit for each cell that has any.
    counts: Vec<u32>,
    held: Vec<u64>,
    /// Dense unit row of each entry.
    pub rows: Vec<u32>,
    /// Ground position of each entry.
    pub pos: Vec<Vec2>,
    /// Footprint radius of each entry.
    pub radius: Vec<f32>,
    /// The largest radius in the layer, or zero if it is empty: how much
    /// further than its own reach a query for footprints must look.
    pub max_radius: f32,
    /// Height of each entry's position.
    pub z: Vec<f32>,
    /// Owner of each entry.
    pub owner: Vec<u8>,
}

impl LayerGrid {
    /// Turns the counts into the end of each cell's run, clears them, and
    /// returns the total. Few cells hold units, and the cells between two
    /// that do share one value. Values never fall from one cell to the next,
    /// so such a stretch needs no writing if its ends are right already.
    fn sum_counts(&mut self) -> u32 {
        let mut acc = 0;
        let mut next = 0;
        let fill = |gap: &mut [u32], v: u32| {
            if let (Some(&a), Some(&b)) = (gap.first(), gap.last())
                && (a != v || b != v)
            {
                gap.fill(v);
            }
        };
        for (k, held) in self.held.iter_mut().enumerate() {
            let mut held = std::mem::take(held);
            while held != 0 {
                let c = k * SPAN + held.trailing_zeros() as usize;
                held &= held - 1;
                fill(&mut self.starts[next..c], acc);
                acc += std::mem::take(&mut self.counts[c]);
                self.starts[c] = acc;
                next = c + 1;
            }
        }
        fill(&mut self.starts[next..], acc);
        acc
    }
}

/// Each block's owner mask, with bit `owner % 32` set when a unit of that
/// owner stands in it.
type Masks = OnceLock<Vec<u32>>;

#[derive(Clone, Debug)]
pub struct SpatialGrid {
    cols: u32,
    rows: u32,
    inv_cell: f32,
    layers: [LayerGrid; 2],
    /// Blocks of [`BLOCK_CELLS`] × [`BLOCK_CELLS`] cells across and down.
    block_cols: u32,
    block_rows: u32,
    /// Per layer, the masks of the blocks, and of the smaller blocks of
    /// [`NEAR_CELLS`] a side. Built on first use after each rebuild, by
    /// whichever search needs them first; their content does not depend on
    /// which.
    blocks: [Masks; 2],
    near: [Masks; 2],
    /// Scratch: (layer, cell) of each unit.
    cell_of: Vec<(u8, u32)>,
}

fn layer_index(l: Layer) -> usize {
    match l {
        Layer::Land => 0,
        Layer::Air => 1,
    }
}

impl SpatialGrid {
    /// A grid covering `[0, extent]` on both axes.
    pub fn new(extent: Vec2) -> Self {
        let cols = (extent.x / SPATIAL_CELL_M) as u32 + 1;
        let rows = (extent.y / SPATIAL_CELL_M) as u32 + 1;
        let n = cols as usize * rows as usize + 1;
        let layer = || LayerGrid {
            starts: vec![0; n],
            counts: vec![0; n],
            held: vec![0; n.div_ceil(SPAN)],
            ..LayerGrid::default()
        };
        Self {
            cols,
            rows,
            inv_cell: 1.0 / SPATIAL_CELL_M,
            layers: [layer(), layer()],
            block_cols: cols.div_ceil(BLOCK_CELLS),
            block_rows: rows.div_ceil(BLOCK_CELLS),
            blocks: [OnceLock::new(), OnceLock::new()],
            near: [OnceLock::new(), OnceLock::new()],
            cell_of: Vec::new(),
        }
    }

    pub fn layer(&self, l: Layer) -> &LayerGrid {
        &self.layers[layer_index(l)]
    }

    fn col_row(&self, p: Vec2) -> (u32, u32) {
        let c = ((p.x * self.inv_cell) as u32).min(self.cols - 1);
        let r = ((p.y * self.inv_cell) as u32).min(self.rows - 1);
        (c, r)
    }

    /// Sorts the units into cells.
    pub fn rebuild(&mut self, pos: &[Vec3], types: &[UnitTypeId], owners: &[u8]) {
        let (cols, rows, inv) = (self.cols, self.rows, self.inv_cell);
        pos.par_iter()
            .zip(types.par_iter())
            .with_min_len(MIN_LEN)
            .map(|(p, t)| {
                let c = ((p.x * inv) as u32).min(cols - 1);
                let r = ((p.y * inv) as u32).min(rows - 1);
                (layer_index(t.def().layer) as u8, r * cols + c)
            })
            .collect_into_vec(&mut self.cell_of);
        for b in self.blocks.iter_mut().chain(&mut self.near) {
            b.take();
        }

        for &(l, c) in &self.cell_of {
            let layer = &mut self.layers[usize::from(l)];
            layer.counts[c as usize] += 1;
            layer.held[c as usize / SPAN] |= 1 << (c as usize % SPAN);
        }
        for l in &mut self.layers {
            // The end entry, which counts nothing, becomes the total.
            let n = l.sum_counts() as usize;
            l.rows.resize(n, 0);
            l.pos.resize(n, Vec2::ZERO);
            l.radius.resize(n, 0.0);
            l.z.resize(n, 0.0);
            l.owner.resize(n, 0);
            l.max_radius = 0.0;
        }
        // Scatter in reverse row order, moving each cell's cursor down
        // from its end. Each cursor ends at its cell's start, and each
        // cell lists its units by row.
        for (i, &(l, c)) in self.cell_of.iter().enumerate().rev() {
            let layer = &mut self.layers[usize::from(l)];
            let slot = &mut layer.starts[c as usize];
            *slot -= 1;
            let at = *slot as usize;
            layer.rows[at] = i as u32;
            layer.pos[at] = pos[i].xy();
            let radius = types[i].def().radius;
            layer.radius[at] = radius;
            layer.max_radius = layer.max_radius.max(radius);
            layer.z[at] = pos[i].z;
            layer.owner[at] = owners[i];
        }
    }

    /// Calls `f(entry)` for every unit of a layer in the cells overlapping
    /// the square of half-side `reach` around `p`, in a fixed order. The
    /// entry indexes [`LayerGrid::rows`], [`LayerGrid::pos`] and
    /// [`LayerGrid::radius`].
    #[inline]
    pub fn for_each_near(&self, layer: Layer, p: Vec2, reach: f32, mut f: impl FnMut(usize)) {
        let g = &self.layers[layer_index(layer)];
        let (c0, r0) = self.col_row(Vec2::new((p.x - reach).max(0.0), (p.y - reach).max(0.0)));
        let (c1, r1) = self.col_row(p + Vec2::new(reach, reach));
        for r in r0..=r1 {
            let base = (r * self.cols) as usize;
            let a = g.starts[base + c0 as usize] as usize;
            let b = g.starts[base + c1 as usize + 1] as usize;
            for e in a..b {
                f(e);
            }
        }
    }
}

impl SpatialGrid {
    /// Visits a layer's cells in square rings of growing Chebyshev
    /// distance round the cell of `p`, out to `reach`, calling `f(entry)`
    /// for each unit, for nearest-first searches. `f` returns the squared
    /// distance of its best candidate so far, or infinity. The search stops
    /// before a ring whose every point is further than that, so the caller
    /// sees every unit strictly nearer than its final best. The visiting
    /// order is fixed, so ties resolve the same way on every run.
    pub fn for_each_ring(
        &self,
        layer: Layer,
        p: Vec2,
        reach: f32,
        mut f: impl FnMut(usize) -> f32,
    ) {
        let g = &self.layers[layer_index(layer)];
        let (cc, cr) = self.col_row(p);
        let (cc, cr) = (cc as i64, cr as i64);
        let rings = (reach * self.inv_cell) as i64 + 1;
        let cell = 1.0 / self.inv_cell;
        let mut best = f32::INFINITY;
        let visit = |c: i64, r: i64, f: &mut dyn FnMut(usize) -> f32, best: &mut f32| {
            if c < 0 || r < 0 || c >= self.cols as i64 || r >= self.rows as i64 {
                return;
            }
            let k = r as usize * self.cols as usize + c as usize;
            for e in g.starts[k] as usize..g.starts[k + 1] as usize {
                *best = f(e);
            }
        };
        for ring in 0..=rings {
            // Points in this ring lie at least (ring - 1) cells away.
            let near = (ring - 1).max(0) as f32 * cell;
            if near * near > best {
                break;
            }
            if ring == 0 {
                visit(cc, cr, &mut f, &mut best);
                continue;
            }
            for c in cc - ring..=cc + ring {
                visit(c, cr - ring, &mut f, &mut best);
                visit(c, cr + ring, &mut f, &mut best);
            }
            for r in cr - ring + 1..cr + ring {
                visit(cc - ring, r, &mut f, &mut best);
                visit(cc + ring, r, &mut f, &mut best);
            }
        }
    }
}

impl SpatialGrid {
    /// A layer's owner masks, for blocks of `side` × `side` cells.
    fn masks(&self, li: usize, side: u32) -> Vec<u32> {
        let g = &self.layers[li];
        let cols = self.cols.div_ceil(side);
        let mut masks = vec![0u32; (cols * self.rows.div_ceil(side)) as usize];
        for (&p, &owner) in g.pos.iter().zip(&g.owner) {
            let (c, r) = self.col_row(p);
            masks[(r / side * cols + c / side) as usize] |= 1 << (owner % 32);
        }
        masks
    }

    /// Whether a unit of a layer that is not `mine`'s may stand within
    /// `reach` of `p`.
    fn others_near(&self, li: usize, p: Vec2, reach: f32, mine: u8) -> bool {
        let masks = self.near[li].get_or_init(|| self.masks(li, NEAR_CELLS));
        let others = !(1u32 << (mine % 32));
        let cols = self.cols.div_ceil(NEAR_CELLS);
        let (c0, r0) = self.col_row(Vec2::new((p.x - reach).max(0.0), (p.y - reach).max(0.0)));
        let (c1, r1) = self.col_row(p + Vec2::new(reach, reach));
        let (c0, c1) = (c0 / NEAR_CELLS, c1 / NEAR_CELLS);
        (r0 / NEAR_CELLS..=r1 / NEAR_CELLS).any(|r| {
            let row = &masks[(r * cols + c0) as usize..=(r * cols + c1) as usize];
            row.iter().fold(0, |a, m| a | m) & others != 0
        })
    }

    /// As [`for_each_ring`](Self::for_each_ring), for a caller that ignores
    /// the units of owner `mine`. A short search first makes sure that some
    /// other unit may be in reach. A long search visits rings of blocks
    /// instead of cells, and skips each block that holds only `mine`'s
    /// units. It still visits every other unit strictly nearer than the
    /// final best, so a nearest-first search finds the same result; only
    /// the visiting order differs, and it is fixed.
    pub fn for_each_ring_other(
        &self,
        layer: Layer,
        p: Vec2,
        reach: f32,
        mine: u8,
        mut f: impl FnMut(usize) -> f32,
    ) {
        let block = BLOCK_CELLS as f32 / self.inv_cell;
        let li = layer_index(layer);
        if reach < 2.0 * block {
            if self.others_near(li, p, reach, mine) {
                self.for_each_ring(layer, p, reach, f);
            }
            return;
        }
        let g = &self.layers[li];
        let masks = self.blocks[li].get_or_init(|| self.masks(li, BLOCK_CELLS));
        let others = !(1u32 << (mine % 32));
        let (cc, cr) = self.col_row(p);
        let (bc, br) = ((cc / BLOCK_CELLS) as i64, (cr / BLOCK_CELLS) as i64);
        let rings = (reach / block) as i64 + 1;
        let mut best = f32::INFINITY;
        let visit = |c: i64, r: i64, f: &mut dyn FnMut(usize) -> f32, best: &mut f32| {
            if c < 0 || r < 0 || c >= self.block_cols as i64 || r >= self.block_rows as i64 {
                return;
            }
            if masks[r as usize * self.block_cols as usize + c as usize] & others == 0 {
                return;
            }
            let c0 = c as u32 * BLOCK_CELLS;
            let c1 = (c0 + BLOCK_CELLS).min(self.cols) - 1;
            let r0 = r as u32 * BLOCK_CELLS;
            let r1 = (r0 + BLOCK_CELLS).min(self.rows) - 1;
            for row in r0..=r1 {
                let base = (row * self.cols) as usize;
                let a = g.starts[base + c0 as usize] as usize;
                let b = g.starts[base + c1 as usize + 1] as usize;
                for e in a..b {
                    *best = f(e);
                }
            }
        };
        for ring in 0..=rings {
            // Points in this ring lie at least (ring - 1) blocks away.
            let near = (ring - 1).max(0) as f32 * block;
            if near * near > best {
                break;
            }
            if ring == 0 {
                visit(bc, br, &mut f, &mut best);
                continue;
            }
            for c in bc - ring..=bc + ring {
                visit(c, br - ring, &mut f, &mut best);
                visit(c, br + ring, &mut f, &mut best);
            }
            for r in br - ring + 1..br + ring {
                visit(bc - ring, r, &mut f, &mut best);
                visit(bc + ring, r, &mut f, &mut best);
            }
        }
    }
}

/// Side of a structure-grid cell, in metres. Structures are few and up to
/// 320 m across, and weapon ranges reach 1 km, so cells are coarser than
/// the unit grid's.
pub const STRUCTURE_CELL_M: f32 = 128.0;

/// Targetable structures by grid cell, for target searches and hit tests.
/// A structure is listed in every cell its footprint overlaps. Rebuilt
/// every tick from the structure columns, in dense-row order, so queries
/// visit structures in a fixed order. Derived data, not hashed.
#[derive(Clone, Debug)]
pub struct StructureGrid {
    cols: u32,
    rows: u32,
    inv_cell: f32,
    starts: Vec<u32>,
    /// Dense structure row of each entry.
    pub entries: Vec<u32>,
    /// The first grid cell (column, row) each entry's structure covers,
    /// for visiting each structure once per query.
    first: Vec<(u32, u32)>,
    /// The cell range (first column, first row, last column, last row)
    /// of each structure row, or `None` for one not listed.
    spans: Vec<Option<(u32, u32, u32, u32)>>,
    /// Each cell's owner mask, with bit `owner % 32` set when a structure
    /// of that owner is listed in it.
    masks: Vec<u32>,
}

impl StructureGrid {
    pub fn new(extent: Vec2) -> Self {
        let cols = (extent.x / STRUCTURE_CELL_M) as u32 + 1;
        let rows = (extent.y / STRUCTURE_CELL_M) as u32 + 1;
        Self {
            cols,
            rows,
            inv_cell: 1.0 / STRUCTURE_CELL_M,
            starts: vec![0; cols as usize * rows as usize + 1],
            entries: Vec::new(),
            first: Vec::new(),
            spans: Vec::new(),
            masks: vec![0; cols as usize * rows as usize],
        }
    }

    fn col_row(&self, p: Vec2) -> (u32, u32) {
        let c = ((p.x.max(0.0) * self.inv_cell) as u32).min(self.cols - 1);
        let r = ((p.y.max(0.0) * self.inv_cell) as u32).min(self.rows - 1);
        (c, r)
    }

    /// Lists every structure for which `include(row)` holds, by the cells
    /// its rectangle `bounds(row)` overlaps.
    pub fn rebuild(
        &mut self,
        owners: &[u8],
        bounds: impl Fn(usize) -> (Vec2, Vec2),
        include: impl Fn(usize) -> bool,
    ) {
        self.spans.clear();
        self.starts.fill(0);
        self.masks.fill(0);
        for (i, owner) in owners.iter().enumerate() {
            if !include(i) {
                self.spans.push(None);
                continue;
            }
            let (lo, hi) = bounds(i);
            let (c0, r0) = self.col_row(lo);
            let (c1, r1) = self.col_row(hi);
            self.spans.push(Some((c0, r0, c1, r1)));
            for r in r0..=r1 {
                for c in c0..=c1 {
                    let k = (r * self.cols + c) as usize;
                    self.starts[k + 1] += 1;
                    self.masks[k] |= 1 << (owner % 32);
                }
            }
        }
        let mut acc = 0;
        for s in &mut self.starts {
            acc += *s;
            *s = acc;
        }
        let total = acc as usize;
        self.entries.resize(total, 0);
        self.first.resize(total, (0, 0));
        for (i, span) in self.spans.iter().enumerate() {
            let Some((c0, r0, c1, r1)) = *span else {
                continue;
            };
            for r in r0..=r1 {
                for c in c0..=c1 {
                    let k = (r * self.cols + c) as usize;
                    let at = self.starts[k] as usize;
                    self.starts[k] += 1;
                    self.entries[at] = i as u32;
                    self.first[at] = (c0, r0);
                }
            }
        }
        let n = self.starts.len();
        self.starts.copy_within(0..n - 1, 1);
        self.starts[0] = 0;
    }

    /// Calls `f(row)` once for each listed structure whose rectangle may
    /// lie within `reach` of `p` (every structure in the cells overlapping
    /// the square of half-side `reach`), in a fixed order.
    pub fn for_each_near(&self, p: Vec2, reach: f32, mut f: impl FnMut(usize)) {
        let (c0, r0) = self.col_row(p - Vec2::new(reach, reach));
        let (c1, r1) = self.col_row(p + Vec2::new(reach, reach));
        for r in r0..=r1 {
            for c in c0..=c1 {
                let k = (r * self.cols + c) as usize;
                for e in self.starts[k] as usize..self.starts[k + 1] as usize {
                    // A structure spanning several cells is visited from
                    // the first cell of the query it covers.
                    let (fc, fr) = self.first[e];
                    if fc.max(c0) == c && fr.max(r0) == r {
                        f(self.entries[e] as usize);
                    }
                }
            }
        }
    }

    /// As [`for_each_near`](Self::for_each_near), visiting the same
    /// structures in a fixed order, but for a query over more cells than
    /// there are structure rows, by walking the rows instead of the cells.
    pub fn for_each_near_by_row(&self, p: Vec2, reach: f32, mut f: impl FnMut(usize)) {
        let (c0, r0) = self.col_row(p - Vec2::new(reach, reach));
        let (c1, r1) = self.col_row(p + Vec2::new(reach, reach));
        let cells = (c1 - c0 + 1) as usize * (r1 - r0 + 1) as usize;
        if cells <= self.spans.len() {
            return self.for_each_near(p, reach, f);
        }
        for (i, span) in self.spans.iter().enumerate() {
            if let Some((a0, b0, a1, b1)) = *span
                && a0 <= c1
                && a1 >= c0
                && b0 <= r1
                && b1 >= r0
            {
                f(i);
            }
        }
    }

    /// Whether a structure that is not `mine`'s may lie within `reach` of
    /// `p`.
    pub fn others_near(&self, p: Vec2, reach: f32, mine: u8) -> bool {
        let others = !(1u32 << (mine % 32));
        let (c0, r0) = self.col_row(p - Vec2::new(reach, reach));
        let (c1, r1) = self.col_row(p + Vec2::new(reach, reach));
        (r0..=r1).any(|r| {
            let row = &self.masks[(r * self.cols + c0) as usize..=(r * self.cols + c1) as usize];
            row.iter().fold(0, |a, m| a | m) & others != 0
        })
    }

    /// Whether no structure is listed.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_neighbours_by_layer() {
        let mut g = SpatialGrid::new(Vec2::new(1000.0, 1000.0));
        let pos = [
            Vec3::new(10.0, 10.0, 0.0),
            Vec3::new(40.0, 10.0, 0.0),
            Vec3::new(500.0, 500.0, 0.0),
            Vec3::new(1000.0, 1000.0, 0.0),
            Vec3::new(15.0, 12.0, 50.0),
        ];
        let types = [
            UnitTypeId::LIGHT_TANK,
            UnitTypeId::ASSAULT_WALKER,
            UnitTypeId::LIGHT_TANK,
            UnitTypeId::MAIN_BATTLE_TANK,
            UnitTypeId::LIGHT_BOMBER,
        ];
        g.rebuild(&pos, &types, &[0, 1, 0, 1, 0]);
        let near = |g: &SpatialGrid, layer, p, reach| {
            let mut out = Vec::new();
            g.for_each_near(layer, p, reach, |e| out.push(g.layer(layer).rows[e]));
            out
        };
        assert_eq!(near(&g, Layer::Land, Vec2::new(20.0, 20.0), 30.0), [0, 1]);
        assert_eq!(near(&g, Layer::Air, Vec2::new(20.0, 20.0), 30.0), [4]);
        assert_eq!(near(&g, Layer::Land, Vec2::new(990.0, 990.0), 20.0), [3]);
        assert_eq!(g.layer(Layer::Land).radius[1], 11.0);
        // Rebuilding with fewer units shrinks the layers.
        g.rebuild(&pos[..1], &types[..1], &[0]);
        assert_eq!(
            near(&g, Layer::Land, Vec2::new(500.0, 500.0), 50.0),
            [] as [u32; 0]
        );
        assert_eq!(g.layer(Layer::Land).rows, [0]);
    }

    /// A ring search finds the same nearest unit as a scan of all units,
    /// visiting fewer of them.
    #[test]
    fn ring_search_finds_the_nearest() {
        let mut g = SpatialGrid::new(Vec2::new(2000.0, 2000.0));
        let pos: Vec<Vec3> = (0..2000u64)
            .map(|i| {
                let r = crate::rng::rand_u64(1, 0, i, 0);
                let p = Vec2::new(crate::rng::unit_f32(r), crate::rng::unit_f32(r << 24));
                (p * 2000.0).extend(0.0)
            })
            .collect();
        let types = vec![UnitTypeId::LIGHT_TANK; pos.len()];
        g.rebuild(&pos, &types, &vec![0; pos.len()]);
        let land = g.layer(Layer::Land);
        for q in [Vec2::new(10.0, 10.0), Vec2::new(1000.0, 1300.0)] {
            for reach in [50.0, 300.0, 3000.0] {
                let mut best = (f32::INFINITY, u32::MAX);
                let mut visited = 0;
                g.for_each_ring(Layer::Land, q, reach, |e| {
                    visited += 1;
                    let d2 = (land.pos[e] - q).length_squared();
                    if d2 <= reach * reach && (d2, land.rows[e]) < best {
                        best = (d2, land.rows[e]);
                    }
                    best.0
                });
                let expect = pos
                    .iter()
                    .enumerate()
                    .map(|(i, p)| ((p.xy() - q).length_squared(), i as u32))
                    .filter(|&(d2, _)| d2 <= reach * reach)
                    .fold((f32::INFINITY, u32::MAX), |a, b| if b < a { b } else { a });
                assert_eq!(best, expect, "at {q:?} within {reach}");
                assert!(visited < pos.len(), "visited {visited}");
            }
        }
    }

    /// A long search that skips blocks holding only its own side's units
    /// finds the same nearest few other units as a scan of all units.
    #[test]
    fn block_search_finds_the_nearest_others() {
        let extent = Vec2::new(9000.0, 7000.0);
        let mut g = SpatialGrid::new(extent);
        // Owner 0 fills the map; owners 1 to 3 hold a few clusters.
        let pos: Vec<Vec3> = (0..6000u64)
            .map(|i| {
                let r = crate::rng::rand_u64(3, 0, i, 0);
                let u = Vec2::new(crate::rng::unit_f32(r), crate::rng::unit_f32(r << 24));
                let p = if i % 10 == 0 {
                    let centre =
                        [Vec2::new(500.0, 6500.0), Vec2::new(8000.0, 900.0)][(i / 10 % 2) as usize];
                    centre + (u - Vec2::new(0.5, 0.5)) * 600.0
                } else {
                    Vec2::new(u.x * extent.x, u.y * extent.y)
                };
                p.extend(0.0)
            })
            .collect();
        let owners: Vec<u8> = (0..pos.len())
            .map(|i| {
                if i % 10 == 0 {
                    1 + (i / 20 % 3) as u8
                } else {
                    0
                }
            })
            .collect();
        let types = vec![UnitTypeId::LIGHT_TANK; pos.len()];
        for round in 0..2 {
            // A second rebuild must drop the first one's masks.
            let owners: Vec<u8> = owners.iter().map(|&o| (o + round) % 4).collect();
            g.rebuild(&pos, &types, &owners);
            let land = g.layer(Layer::Land);
            for q in [
                Vec2::new(10.0, 10.0),
                Vec2::new(4500.0, 3000.0),
                Vec2::new(9500.0, -50.0),
            ] {
                for reach in [500.0, 2500.0, 12_000.0] {
                    for mine in 0..4u8 {
                        // The three nearest others within reach.
                        let search = |ring: bool| {
                            let mut best: Vec<(f32, u32)> = Vec::new();
                            let f = |e: usize| {
                                let d2 = (land.pos[e] - q).length_squared();
                                if land.owner[e] != mine && d2 <= reach * reach {
                                    best.push((d2, land.rows[e]));
                                    best.sort_by(|a, b| a.partial_cmp(b).unwrap());
                                    best.truncate(3);
                                }
                                if best.len() == 3 {
                                    best[2].0
                                } else {
                                    f32::INFINITY
                                }
                            };
                            if ring {
                                g.for_each_ring(Layer::Land, q, reach, f);
                            } else {
                                g.for_each_ring_other(Layer::Land, q, reach, mine, f);
                            }
                            best
                        };
                        let plain = search(true);
                        let blocks = search(false);
                        let mut expect: Vec<(f32, u32)> = pos
                            .iter()
                            .enumerate()
                            .filter(|&(i, _)| owners[i] != mine)
                            .map(|(i, p)| ((p.xy() - q).length_squared(), i as u32))
                            .filter(|&(d2, _)| d2 <= reach * reach)
                            .collect();
                        expect.sort_by(|a, b| a.partial_cmp(b).unwrap());
                        expect.truncate(3);
                        assert_eq!(plain, expect, "at {q:?} within {reach} for {mine}");
                        assert_eq!(blocks, expect, "at {q:?} within {reach} for {mine}");
                    }
                }
            }
        }
    }

    /// Walking the structure rows visits the same structures as walking
    /// the cells.
    #[test]
    fn structure_search_by_row_matches_by_cell() {
        let extent = Vec2::new(6000.0, 4000.0);
        let mut g = StructureGrid::new(extent);
        let n = 300u64;
        let bounds = |i: usize| {
            let r = crate::rng::rand_u64(5, 0, i as u64, 0);
            let c = Vec2::new(
                crate::rng::unit_f32(r) * extent.x,
                crate::rng::unit_f32(r << 24) * extent.y,
            );
            let h = 10.0 + 150.0 * crate::rng::unit_f32(r << 12);
            (c - Vec2::new(h, h), c + Vec2::new(h, h))
        };
        let owners: Vec<u8> = (0..n).map(|i| u8::from(i % 40 == 0)).collect();
        g.rebuild(&owners, bounds, |i| i % 7 != 3);
        for (k, q) in [
            Vec2::new(0.0, 0.0),
            Vec2::new(3000.0, 2000.0),
            Vec2::new(7000.0, 100.0),
        ]
        .into_iter()
        .enumerate()
        {
            for reach in [50.0, 600.0, 1500.0, 9000.0] {
                let mut by_cell = Vec::new();
                g.for_each_near(q, reach, |i| by_cell.push(i));
                let mut by_row = Vec::new();
                g.for_each_near_by_row(q, reach, |i| by_row.push(i));
                by_cell.sort_unstable();
                by_row.sort_unstable();
                assert_eq!(by_row, by_cell, "query {k} within {reach}");
                assert!(reach < 1000.0 || !by_row.is_empty());
                for mine in 0..3 {
                    let others = by_row.iter().any(|&i| owners[i] != mine);
                    assert_eq!(g.others_near(q, reach, mine), others);
                }
            }
        }
    }

    /// Every cell lists exactly the units inside it, by row, through a run
    /// of rebuilds in which each layer fills, empties and fills again.
    #[test]
    fn rebuilds_match_a_scan_of_all_units() {
        let extent = Vec2::new(3000.0, 2000.0);
        let mut g = SpatialGrid::new(extent);
        let cells = (g.cols * g.rows) as usize;
        for round in 0..100u64 {
            // After the first rounds a few units at a time, so that long
            // stretches of empty cells keep or change their value.
            let n = match [300, 0, 40, 1, 0, 500, 2, 300].get(round as usize) {
                Some(&n) => n,
                None => crate::rng::rand_u64(8, round as u32, 0, 0) % 12,
            };
            let pos: Vec<Vec3> = (0..n)
                .map(|i| {
                    let r = crate::rng::rand_u64(7, round as u32, i, 0);
                    let p = Vec2::new(crate::rng::unit_f32(r), crate::rng::unit_f32(r << 24));
                    // Some units sit exactly on the far edges.
                    let p = if i % 50 == 0 { Vec2::new(1.0, 1.0) } else { p };
                    Vec2::new(p.x * extent.x, p.y * extent.y).extend(0.0)
                })
                .collect();
            // Odd rounds have no aircraft, round 4 no land units.
            let types: Vec<UnitTypeId> = (0..n)
                .map(|i| match (round % 2 == 1, round == 4) {
                    (_, true) => UnitTypeId::LIGHT_BOMBER,
                    (false, false) if i % 3 == 0 => UnitTypeId::LIGHT_BOMBER,
                    _ => UnitTypeId::LIGHT_TANK,
                })
                .collect();
            let owners: Vec<u8> = (0..n).map(|i| (i % 4) as u8).collect();
            g.rebuild(&pos, &types, &owners);
            for layer in [Layer::Land, Layer::Air] {
                let mut expect = vec![Vec::new(); cells];
                for (i, (p, t)) in pos.iter().zip(&types).enumerate() {
                    if t.def().layer == layer {
                        let (c, r) = g.col_row(p.xy());
                        expect[(r * g.cols + c) as usize].push(i as u32);
                    }
                }
                let l = g.layer(layer);
                assert_eq!(l.starts.len(), cells + 1);
                assert_eq!(l.starts[cells] as usize, l.rows.len());
                for (k, want) in expect.iter().enumerate() {
                    let run = l.starts[k] as usize..l.starts[k + 1] as usize;
                    assert_eq!(&l.rows[run.clone()], want, "round {round}, cell {k}");
                    for e in run {
                        let i = l.rows[e] as usize;
                        assert_eq!(l.pos[e], pos[i].xy());
                        assert_eq!(l.owner[e], owners[i]);
                    }
                }
            }
        }
    }
}
