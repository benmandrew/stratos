//! Skirmish maps: start positions and mass deposits on generated terrain.
//!
//! The generator places 2 to 8 starts evenly on a circle round the map
//! centre and gives every start the same deposits, rotated with it:
//!
//! - a base cluster of [`BASE_DEPOSITS`] deposits close to the start;
//! - [`EXPANSION_DEPOSITS`] expansion deposits further out, towards the
//!   neighbouring starts and the centre;
//! - [`CONTESTED_PER_ARC`] contested deposits on the arc between each pair
//!   of neighbouring starts.
//!
//! [`CENTRE_DEPOSITS`] more sit round the map centre. Bases are flattened
//! towards their mean height, and a disc under each deposit is flattened,
//! so every base has room to build and every deposit can take an
//! extractor. Deposits lie on multiples of the navigation cell size, so
//! the 2 × 2 extractor footprint centred on one is cell-aligned.

use crate::heightmap::{Heightmap, METRES_PER_UNIT, SAMPLE_SPACING_M};
use crate::landforms;
use crate::math::Vec2;
use crate::nav::CELL_M;
use crate::structure_types::StructureTypeId;
use crate::structures::Footprint;

/// Deposits per start, close to it.
pub const BASE_DEPOSITS: usize = 8;
/// Deposits per start, further out.
pub const EXPANSION_DEPOSITS: usize = 4;
/// Deposits on the arc between neighbouring starts.
pub const CONTESTED_PER_ARC: usize = 3;
/// Deposits round the map centre.
pub const CENTRE_DEPOSITS: usize = 4;

/// Bases are flat within this distance of the start, and blend into the
/// terrain by [`BASE_BLEND_M`].
const BASE_FLAT_M: f32 = 300.0;
const BASE_BLEND_M: f32 = 600.0;
/// Deposits sit on flat discs of this radius, blended out by
/// [`DEPOSIT_BLEND_M`].
const DEPOSIT_FLAT_M: f32 = 30.0;
const DEPOSIT_BLEND_M: f32 = 90.0;

/// Start positions and deposits of a skirmish map.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MapInfo {
    pub starts: Vec<Vec2>,
    /// Mass deposits, sorted by (y, x).
    pub deposits: Vec<Vec2>,
}

impl MapInfo {
    /// The footprint of an extractor on deposit `d`, or `None` if the
    /// deposit is too close to the map's low edges to hold one.
    pub fn deposit_footprint(d: Vec2) -> Option<Footprint> {
        let cells = StructureTypeId::MASS_EXTRACTOR_T1.def().cells;
        let start = |v: f32| ((v / CELL_M + 0.5) as u32).checked_sub(cells / 2);
        Some(Footprint {
            x0: start(d.x)?,
            y0: start(d.y)?,
            w: cells,
            h: cells,
        })
    }

    /// The deposit nearest `p` within `radius`, if any.
    pub fn deposit_near(&self, p: Vec2, radius: f32) -> Option<Vec2> {
        self.deposits
            .iter()
            .copied()
            .map(|d| ((d - p).length_squared(), d))
            .filter(|&(d2, _)| d2 <= radius * radius)
            .min_by(|a, b| {
                a.0.total_cmp(&b.0)
                    .then(a.1.y.total_cmp(&b.1.y))
                    .then(a.1.x.total_cmp(&b.1.x))
            })
            .map(|(_, d)| d)
    }
}

/// The angle of start `k` of `n`, in radians: the first start is at the
/// south-west, the rest follow anticlockwise.
fn start_angle(k: usize, n: usize) -> f32 {
    let deg = 225.0 + k as f32 * 360.0 / n as f32;
    deg * std::f32::consts::PI / 180.0
}

fn dir(angle: f32) -> Vec2 {
    Vec2::new(libm::cosf(angle), libm::sinf(angle))
}

/// Rounds a point to the nearest multiple of the cell size, at least two
/// cells inside the map.
fn snap(p: Vec2, extent: Vec2) -> Vec2 {
    let m = 2.0 * CELL_M;
    let p = p.clamp(Vec2::new(m, m), extent - Vec2::new(m, m));
    Vec2::new(
        libm::roundf(p.x / CELL_M) * CELL_M,
        libm::roundf(p.y / CELL_M) * CELL_M,
    )
}

/// Places `players` starts (clamped to 2 to 8) and the deposits, generates
/// terrain round them with [`landforms::generate`], and flattens the bases
/// and deposit sites.
pub fn generate_skirmish_map(seed: u64, samples: u32, players: usize) -> (Heightmap, MapInfo) {
    let players = players.clamp(2, 8);
    let side = (samples.max(2) - 1) as f32 * SAMPLE_SPACING_M;
    let extent = Vec2::new(side, side);
    let centre = extent * 0.5;
    let radius = side * 0.37;

    let mut starts = Vec::with_capacity(players);
    let mut deposits = Vec::new();
    let arc = std::f32::consts::TAU / players as f32;
    for k in 0..players {
        let a = start_angle(k, players);
        let start = snap(centre + dir(a) * radius, extent);
        starts.push(start);
        // Base cluster: a ring round the start, alternating near and far.
        for d in 0..BASE_DEPOSITS {
            let b = a + d as f32 * std::f32::consts::TAU / BASE_DEPOSITS as f32 + 0.2;
            let r = if d % 2 == 0 { 180.0 } else { 320.0 };
            deposits.push(snap(start + dir(b) * r, extent));
        }
        // Expansions: towards the neighbours and the centre.
        let far = side * 0.22;
        for (d, off) in [-0.6f32, -0.2, 0.2, 0.6]
            .into_iter()
            .enumerate()
            .take(EXPANSION_DEPOSITS)
        {
            let inward = a + std::f32::consts::PI + off * (1.0 + d as f32 * 0.0);
            deposits.push(snap(start + dir(inward) * far, extent));
        }
        // Contested: on the arc between this start and the next.
        for c in 0..CONTESTED_PER_ARC {
            let f = (c as f32 + 1.0) / (CONTESTED_PER_ARC as f32 + 1.0);
            let b = a + arc * f;
            let r = radius * if c % 2 == 0 { 0.85 } else { 1.0 };
            deposits.push(snap(centre + dir(b) * r, extent));
        }
    }
    for c in 0..CENTRE_DEPOSITS {
        let b = start_angle(0, players)
            + c as f32 * std::f32::consts::TAU / CENTRE_DEPOSITS as f32
            + 0.4;
        deposits.push(snap(centre + dir(b) * side * 0.06, extent));
    }
    deposits.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    deposits.dedup();

    let raw = landforms::generate(seed, samples, starts[0], players, &deposits);
    let map = flatten(&raw, &starts, &deposits);
    (map, MapInfo { starts, deposits })
}

/// Blends the terrain towards each base's mean height, then flattens a
/// disc under each deposit.
fn flatten(raw: &Heightmap, starts: &[Vec2], deposits: &[Vec2]) -> Heightmap {
    let (cols, rows) = (raw.cols(), raw.rows());
    let mut h: Vec<f32> = raw
        .heights()
        .iter()
        .map(|&v| f32::from(v) * METRES_PER_UNIT)
        .collect();
    let at = |c: u32, r: u32| Vec2::new(c as f32, r as f32) * SAMPLE_SPACING_M;
    // Mean height within the flat radius of a point.
    let mean = |h: &[f32], p: Vec2, radius: f32| {
        let (mut sum, mut n) = (0.0f32, 0u32);
        for_disc(cols, rows, p, radius, |c, r| {
            sum += h[(r * cols + c) as usize];
            n += 1;
        });
        if n == 0 { 0.0 } else { sum / n as f32 }
    };
    let blend = |h: &mut [f32], p: Vec2, flat: f32, outer: f32, level: f32| {
        for_disc(cols, rows, p, outer, |c, r| {
            let d = (at(c, r) - p).length();
            let w = if d <= flat {
                1.0
            } else {
                1.0 - (d - flat) / (outer - flat)
            };
            // Smoothstep, so the edge has no crease.
            let w = w * w * (3.0 - 2.0 * w);
            let k = (r * cols + c) as usize;
            h[k] += (level - h[k]) * w;
        });
    };
    for &s in starts {
        let level = mean(&h, s, BASE_FLAT_M);
        blend(&mut h, s, BASE_FLAT_M, BASE_BLEND_M, level);
    }
    for &d in deposits {
        let level = mean(&h, d, DEPOSIT_FLAT_M);
        blend(&mut h, d, DEPOSIT_FLAT_M, DEPOSIT_BLEND_M, level);
    }
    let heights = h
        .into_iter()
        .map(|m| (m.max(0.0) / METRES_PER_UNIT + 0.5).min(f32::from(u16::MAX)) as u16)
        .collect();
    Heightmap::from_raw(cols, rows, heights)
}

/// Calls `f(col, row)` for every sample within `radius` of `p`.
fn for_disc(cols: u32, rows: u32, p: Vec2, radius: f32, mut f: impl FnMut(u32, u32)) {
    let s = SAMPLE_SPACING_M;
    let c0 = ((p.x - radius) / s).max(0.0) as u32;
    let r0 = ((p.y - radius) / s).max(0.0) as u32;
    let c1 = (((p.x + radius) / s).max(0.0) as u32).min(cols - 1);
    let r1 = (((p.y + radius) / s).max(0.0) as u32).min(rows - 1);
    for r in r0..=r1 {
        for c in c0..=c1 {
            let q = Vec2::new(c as f32, r as f32) * s;
            if (q - p).length_squared() <= radius * radius {
                f(c, r);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nav::NavGrid;

    /// Found by fuzzing: the footprint used to wrap round to a huge cell.
    #[test]
    fn a_deposit_on_the_low_edge_takes_no_extractor() {
        let map = Heightmap::flat(33, 33);
        let nav = NavGrid::new(&map);
        let site = |d: Vec2| {
            let info = MapInfo {
                starts: Vec::new(),
                deposits: vec![d],
            };
            let extractor = StructureTypeId::MASS_EXTRACTOR_T1;
            crate::sim::site_footprint(&nav, &map, &info, extractor, d)
        };
        for d in [Vec2::new(96.0, 2.0), Vec2::new(2.0, 96.0)] {
            assert_eq!(MapInfo::deposit_footprint(d), None);
            assert_eq!(site(d), None);
        }
        let d = Vec2::new(CELL_M, CELL_M);
        assert_eq!(site(d), MapInfo::deposit_footprint(d));
        assert!(site(d).is_some());
    }

    #[test]
    fn starts_and_deposits_are_symmetric_and_usable() {
        for players in [2, 3, 4, 8] {
            let (map, info) = generate_skirmish_map(7, 401, players);
            assert_eq!(info.starts.len(), players);
            let per_start = BASE_DEPOSITS + EXPANSION_DEPOSITS + CONTESTED_PER_ARC;
            assert!(info.deposits.len() <= players * per_start + CENTRE_DEPOSITS);
            assert!(info.deposits.len() >= players * BASE_DEPOSITS);
            let nav = NavGrid::new(&map);
            let extent = map.extent();
            for &d in &info.deposits {
                assert_eq!(d.x % CELL_M, 0.0);
                assert_eq!(d.y % CELL_M, 0.0);
                assert!(d.x > 0.0 && d.y > 0.0 && d.x < extent.x && d.y < extent.y);
                let fp = MapInfo::deposit_footprint(d).unwrap();
                assert_eq!(fp.centre(), d);
                for y in fp.y0..fp.y0 + fp.h {
                    for x in fp.x0..fp.x0 + fp.w {
                        assert!(!nav.is_blocked(y * nav.cols() + x), "deposit {d:?} blocked");
                    }
                }
            }
            // Every start has its own base cluster within 400 m.
            for &s in &info.starts {
                let near = info
                    .deposits
                    .iter()
                    .filter(|&&d| (d - s).length() < 400.0)
                    .count();
                assert!(
                    near >= BASE_DEPOSITS,
                    "{players} players: {near} near {s:?}"
                );
                assert!(!nav.is_blocked(nav.cell_at(s)));
            }
        }
    }
}
