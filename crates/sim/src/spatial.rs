//! A uniform grid over the map for neighbour queries, with one layer per
//! movement layer.
//!
//! The grid is rebuilt every tick by a counting sort over cell index, so
//! each cell's units sit together, in dense-row order. Queries visit cells
//! row by row and units in that order, so a query's result order, and any
//! float sum over it, does not depend on thread count. The grid is derived
//! from unit positions, so it is not part of the state hash.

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

/// The furthest any unit moves in one tick, in metres. The grid holds
/// positions from the start of the tick; queries made after movement
/// widen their reach by this and test the units' current positions.
pub const MAX_STEP_M: f32 = 6.0;

/// Cells per task in the parallel prefix sum.
const PREFIX_CHUNK: usize = 1 << 14;

/// The longest prefix sum done on one thread. Below this, splitting the
/// work costs more than it saves.
const SERIAL_PREFIX_MAX: usize = 1 << 16;

/// Fewest units per task when finding cells.
const MIN_LEN: usize = 256;

/// One layer's units, sorted by cell.
#[derive(Clone, Debug, Default)]
pub struct LayerGrid {
    /// Start of each cell's run in the arrays below, plus one end entry.
    starts: Vec<u32>,
    /// Dense unit row of each entry.
    pub rows: Vec<u32>,
    /// Ground position of each entry.
    pub pos: Vec<Vec2>,
    /// Footprint radius of each entry.
    pub radius: Vec<f32>,
    /// Height of each entry's position.
    pub z: Vec<f32>,
    /// Owner of each entry.
    pub owner: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct SpatialGrid {
    cols: u32,
    rows: u32,
    inv_cell: f32,
    layers: [LayerGrid; 2],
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
            ..LayerGrid::default()
        };
        Self {
            cols,
            rows,
            inv_cell: 1.0 / SPATIAL_CELL_M,
            layers: [layer(), layer()],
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

        // Count each cell's units at its own index. A layer that held no
        // units last tick still has every entry at zero.
        for l in &mut self.layers {
            if !l.rows.is_empty() {
                l.starts.fill(0);
            }
        }
        let mut counts = [0usize; 2];
        for &(l, c) in &self.cell_of {
            self.layers[usize::from(l)].starts[c as usize] += 1;
            counts[usize::from(l)] += 1;
        }
        for (l, &count) in self.layers.iter_mut().zip(&counts) {
            // Each entry becomes the end of its cell's run, and the end
            // entry, which counted nothing, the total.
            if count > 0 {
                prefix_sum(&mut l.starts);
            }
            let n = count;
            l.rows.resize(n, 0);
            l.pos.resize(n, Vec2::ZERO);
            l.radius.resize(n, 0.0);
            l.z.resize(n, 0.0);
            l.owner.resize(n, 0);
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
            layer.radius[at] = types[i].def().radius;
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
    /// Scratch: (cell range) per structure.
    spans: Vec<Option<(u32, u32, u32, u32)>>,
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
        n: usize,
        bounds: impl Fn(usize) -> (Vec2, Vec2),
        include: impl Fn(usize) -> bool,
    ) {
        self.spans.clear();
        self.starts.fill(0);
        for i in 0..n {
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
                    self.starts[(r * self.cols + c) as usize + 1] += 1;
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

    /// Whether no structure is listed.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Cells per block in [`scan`].
const SCAN_BLOCK: usize = 16;

/// Turns counts into inclusive prefix sums in place, and returns the
/// total. Most cells hold no unit, so a block of zero counts is filled
/// with the running total instead of summed cell by cell.
fn scan(v: &mut [u32]) -> u32 {
    let mut acc = 0u32;
    let (blocks, rest) = v.as_chunks_mut::<SCAN_BLOCK>();
    for block in blocks {
        if block.iter().fold(0, |a, &x| a | x) == 0 {
            block.fill(acc);
        } else {
            for x in block.iter_mut() {
                acc += *x;
                *x = acc;
            }
        }
    }
    for x in rest {
        acc += *x;
        *x = acc;
    }
    acc
}

/// Turns counts into inclusive prefix sums in place: in parallel chunks
/// for a long slice, on this thread for a short one.
fn prefix_sum(v: &mut [u32]) {
    if v.len() <= SERIAL_PREFIX_MAX {
        scan(v);
        return;
    }
    let sums: Vec<u32> = v.par_chunks_mut(PREFIX_CHUNK).map(scan).collect();
    let mut offsets = Vec::with_capacity(sums.len());
    let mut acc = 0u32;
    for s in sums {
        offsets.push(acc);
        acc += s;
    }
    v.par_chunks_mut(PREFIX_CHUNK)
        .zip(offsets)
        .for_each(|(chunk, off)| {
            if off != 0 {
                for x in chunk.iter_mut() {
                    *x += off;
                }
            }
        });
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

    #[test]
    fn prefix_sum_matches_serial() {
        // Dense and sparse counts, on both sides of the parallel cut-off
        // and with lengths that are not a whole number of scan blocks.
        let dense = |i: u32| i % 7;
        let sparse = |i: u32| u32::from(i % 997 == 3) * (i % 5 + 1);
        for len in [0, 1, 15, 17, 1_000, SERIAL_PREFIX_MAX as u32 + 9, 100_000] {
            for count in [&dense as &dyn Fn(u32) -> u32, &sparse] {
                let mut v: Vec<u32> = (0..len).map(count).collect();
                let mut expect = v.clone();
                let mut acc = 0;
                for x in &mut expect {
                    acc += *x;
                    *x = acc;
                }
                prefix_sum(&mut v);
                assert_eq!(v, expect, "length {len}");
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
        for round in 0..8u64 {
            let n = [300, 0, 40, 1, 0, 500, 2, 300][round as usize];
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
