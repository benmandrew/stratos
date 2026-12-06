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

/// Cells per task in the parallel prefix sum.
const PREFIX_CHUNK: usize = 1 << 14;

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
    pub fn rebuild(&mut self, pos: &[Vec3], types: &[UnitTypeId]) {
        let (cols, rows, inv) = (self.cols, self.rows, self.inv_cell);
        pos.par_iter()
            .zip(types.par_iter())
            .map(|(p, t)| {
                let c = ((p.x * inv) as u32).min(cols - 1);
                let r = ((p.y * inv) as u32).min(rows - 1);
                (layer_index(t.def().layer) as u8, r * cols + c)
            })
            .collect_into_vec(&mut self.cell_of);

        for l in &mut self.layers {
            l.starts.fill(0);
        }
        for &(l, c) in &self.cell_of {
            self.layers[usize::from(l)].starts[c as usize + 1] += 1;
        }
        for l in &mut self.layers {
            prefix_sum(&mut l.starts);
            let n = *l.starts.last().expect("end entry") as usize;
            l.rows.resize(n, 0);
            l.pos.resize(n, Vec2::ZERO);
            l.radius.resize(n, 0.0);
        }
        // Scatter in row order, so each cell lists its units by row. The
        // cursor for each cell is its start, advanced in place; the starts
        // are restored by shifting afterwards.
        for (i, &(l, c)) in self.cell_of.iter().enumerate() {
            let layer = &mut self.layers[usize::from(l)];
            let slot = &mut layer.starts[c as usize];
            let at = *slot as usize;
            *slot += 1;
            layer.rows[at] = i as u32;
            layer.pos[at] = pos[i].xy();
            layer.radius[at] = types[i].def().radius;
        }
        for l in &mut self.layers {
            // Each start now holds the next cell's start; shift back.
            let n = l.starts.len();
            l.starts.copy_within(0..n - 1, 1);
            l.starts[0] = 0;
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

/// Turns counts into exclusive prefix sums in place, in parallel chunks.
fn prefix_sum(v: &mut [u32]) {
    let sums: Vec<u32> = v
        .par_chunks_mut(PREFIX_CHUNK)
        .map(|chunk| {
            let mut acc = 0u32;
            for x in chunk.iter_mut() {
                acc += *x;
                *x = acc;
            }
            acc
        })
        .collect();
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
            UnitTypeId::SMALL,
            UnitTypeId::LARGE,
            UnitTypeId::SMALL,
            UnitTypeId::MEDIUM,
            UnitTypeId::AIRCRAFT,
        ];
        g.rebuild(&pos, &types);
        let near = |g: &SpatialGrid, layer, p, reach| {
            let mut out = Vec::new();
            g.for_each_near(layer, p, reach, |e| out.push(g.layer(layer).rows[e]));
            out
        };
        assert_eq!(near(&g, Layer::Land, Vec2::new(20.0, 20.0), 30.0), [0, 1]);
        assert_eq!(near(&g, Layer::Air, Vec2::new(20.0, 20.0), 30.0), [4]);
        assert_eq!(near(&g, Layer::Land, Vec2::new(990.0, 990.0), 20.0), [3]);
        assert_eq!(g.layer(Layer::Land).radius[1], 12.0);
        // Rebuilding with fewer units shrinks the layers.
        g.rebuild(&pos[..1], &types[..1]);
        assert_eq!(
            near(&g, Layer::Land, Vec2::new(500.0, 500.0), 50.0),
            [] as [u32; 0]
        );
        assert_eq!(g.layer(Layer::Land).rows, [0]);
    }

    #[test]
    fn prefix_sum_matches_serial() {
        let mut v: Vec<u32> = (0..100_000u32).map(|i| i % 7).collect();
        let mut expect = v.clone();
        let mut acc = 0;
        for x in &mut expect {
            acc += *x;
            *x = acc;
        }
        prefix_sum(&mut v);
        assert_eq!(v, expect);
    }
}
