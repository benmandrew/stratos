//! Intel: what each player knows of the others.
//!
//! Each player has a visibility grid of [`INTEL_CELL_M`] cells, one byte
//! per cell, with a flag for vision and one for radar. Every
//! [`INTEL_PERIOD`] ticks, in phase 2, each grid is cleared and its
//! player's units and structures stamp their vision and radar circles
//! into it. Circles are centred on the centre of the cell holding their
//! source, and a cell is covered when its own centre lies within one.
//! Centring on cells makes each circle's shape depend only on its
//! radius, and lets many sources in one cell stamp once: a crowd of
//! units costs little more than one unit per cell.
//! The grids are rebuilt in parallel, one player per task, and within a
//! grid one strip of rows per task, so no two tasks write to the same
//! cells.
//!
//! Three levels follow from the flags: an enemy in a vision cell is seen
//! and identified; one in a radar cell without vision is a blip, a
//! position without identity; anything else is hidden.
//!
//! An enemy structure, once seen, stays on its viewer's map as a
//! [`Ghost`]: its last-known type, place and health. Each rebuild
//! refreshes the ghosts of structures in vision, and drops those whose
//! structure vision shows gone.
//!
//! The grids depend on the positions at the last rebuild, not only on the
//! current state, and the ghosts on the whole history. Both are state:
//! the hash covers each grid through a digest, and every ghost. A save must
//! store them. A tick without a hash leaves the digest until a save or a
//! later hash asks for it, so a run without hashes never pays for it.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use rayon::prelude::*;

use crate::economy::MAX_PLAYERS;
use crate::hash::StateHasher;
use crate::math::Vec2;
use crate::nav::CELL_M;
use crate::sim::Sim;
use crate::structure_types::{STRUCTURE_TYPES, StructureTypeId};
use crate::structures::{Footprint, StructureHandle, Structures};
use crate::unit_types::UNIT_TYPES;
use crate::units::EntityId;

/// Side of a visibility cell, in metres.
pub const INTEL_CELL_M: f32 = 40.0;

/// Navigation cells, which footprints are counted in, along the side of a
/// visibility cell.
const NAV_CELLS: u32 = (INTEL_CELL_M / CELL_M) as u32;
const _: () = assert!(NAV_CELLS as f32 * CELL_M == INTEL_CELL_M);

/// The grids are rebuilt on ticks that are a multiple of this.
pub const INTEL_PERIOD: u32 = 5;

/// Artillery and missiles fired at a target seen only on radar spread
/// this many times as much as usual.
pub const RADAR_SPREAD: f32 = 3.0;

/// Rows per strip: grids are stamped and digested in strips, in parallel.
const STRIP_ROWS: u32 = 64;

/// Bits of a visibility cell.
pub mod flags {
    /// The player sees the cell: enemies there are identified.
    pub const VISION: u8 = 1;
    /// The player's radar covers the cell: enemies there are blips.
    pub const RADAR: u8 = 2;
}

/// A vision or radar circle, centred on the centre of cell (`x`, `y`):
/// every cell whose centre lies within `radius` of it gets `flag`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Circle {
    pub x: u32,
    pub y: u32,
    pub radius: f32,
    pub flag: u8,
}

/// The shape of a circle of `radius` centred on a cell: for each row
/// offset `dy` from 0, the largest column offset `dx` whose cell centre
/// is within reach, `(40 dx)² + (40 dy)² <= radius²` in `f32`. Empty for
/// a negative or non-finite radius.
pub fn stencil(radius: f32, out: &mut Vec<i32>) {
    out.clear();
    if !radius.is_finite() || radius < 0.0 {
        return;
    }
    let r2 = radius * radius;
    let sq = |d: i64| {
        let m = d as f32 * INTEL_CELL_M;
        m * m
    };
    let mut dy = 0;
    while sq(dy) <= r2 {
        let dy2 = sq(dy);
        let inside = |dx: i64| sq(dx) + dy2 <= r2;
        // A guess from the square root, then corrected cell by cell.
        let mut dx = libm::floorf((r2 - dy2).sqrt() / INTEL_CELL_M) as i64;
        while dx > 0 && !inside(dx) {
            dx -= 1;
        }
        while inside(dx + 1) {
            dx += 1;
        }
        out.push(dx as i32);
        dy += 1;
    }
}

/// Stamps a circle into a grid of `cols` × `rows` cells, row 0 to the
/// south: one run of cells per row, from its [`stencil`].
pub fn stamp(cells: &mut [u8], cols: u32, rows: u32, c: Circle) {
    let mut half = Vec::new();
    stencil(c.radius, &mut half);
    stamp_rows(cells, cols, 0, rows, c, &half);
}

/// [`stamp`] on a strip of the grid, with the circle's stencil: `cells`
/// holds rows `row0` to `row0 + rows - 1`, and only those are written.
fn stamp_rows(cells: &mut [u8], cols: u32, row0: u32, rows: u32, c: Circle, half: &[i32]) {
    let reach = half.len() as i64 - 1;
    if reach < 0 || cols == 0 {
        return;
    }
    let (cx, cy) = (i64::from(c.x), i64::from(c.y));
    let first = i64::from(row0);
    let y0 = (cy - reach).max(first);
    let y1 = (cy + reach).min(first + i64::from(rows) - 1);
    for y in y0..=y1 {
        let h = i64::from(half[(y - cy).unsigned_abs() as usize]);
        let x0 = (cx - h).max(0);
        let x1 = (cx + h).min(i64::from(cols) - 1);
        if x0 > x1 {
            continue;
        }
        let base = (y - first) as usize * cols as usize;
        for cell in &mut cells[base + x0 as usize..=base + x1 as usize] {
            *cell |= c.flag;
        }
    }
}

/// Sorts a player's circles and drops those another covers: of the
/// circles of one flag on one cell, only the widest is kept. Then orders
/// them by flag and radius, so equal stencils come together.
fn prune(circles: &mut Vec<Circle>) {
    // Each order as one number. The bits of radii of zero and more sort as
    // the radii do.
    let cell = |c: &Circle| u128::from(c.y) << 32 | u128::from(c.x);
    circles.sort_unstable_by_key(|c| {
        u128::from(c.flag) << 96 | cell(c) << 32 | u128::from(!c.radius.to_bits())
    });
    circles.dedup_by(|b, a| (a.flag, a.y, a.x) == (b.flag, b.y, b.x));
    circles.sort_unstable_by_key(|c| {
        u128::from(c.flag) << 96 | u128::from(c.radius.to_bits()) << 64 | cell(c)
    });
}

/// The last-known state of an enemy structure, as its viewer remembers
/// it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ghost {
    pub id: EntityId,
    /// The structure, for attack orders. It may no longer resolve.
    pub structure: StructureHandle,
    pub owner: u8,
    pub stype: StructureTypeId,
    pub footprint: Footprint,
    /// Ground height under the structure.
    pub z: f32,
    pub health: f32,
    /// Build progress, 0 to 1.
    pub build: f32,
}

/// One player's visibility grid and remembered structures.
#[derive(Clone, Debug, Default)]
pub struct PlayerIntel {
    /// Flags per cell, row by row from the south. Empty until the player
    /// first has something on the map.
    pub(crate) cells: Vec<u8>,
    /// Remembered enemy structures, sorted by ID.
    pub(crate) ghosts: Vec<Ghost>,
    /// Digest of `cells`, once something has asked for it since the last
    /// rebuild.
    pub(crate) digest: OnceLock<u64>,
}

/// Every player's intel.
#[derive(Clone, Debug)]
pub struct Intel {
    pub(crate) cols: u32,
    pub(crate) rows: u32,
    pub(crate) players: Vec<PlayerIntel>,
    /// Scratch: this rebuild's circles, by player.
    pub(crate) sources: Vec<Vec<Circle>>,
    /// The [`stencil`] of every radius that a type has, by its bits.
    pub(crate) stencils: Arc<BTreeMap<u32, Vec<i32>>>,
}

/// The [`stencil`]s of the vision and radar radii of every unit and
/// structure type, by the radius's bits.
pub(crate) fn stencils() -> Arc<BTreeMap<u32, Vec<i32>>> {
    let units = UNIT_TYPES.iter().flat_map(|t| [t.vision, t.radar]);
    let structures = STRUCTURE_TYPES.iter().flat_map(|t| [t.vision, t.radar]);
    let shape = |radius: f32| {
        let mut half = Vec::new();
        stencil(radius, &mut half);
        (radius.to_bits(), half)
    };
    Arc::new(units.chain(structures).map(shape).collect())
}

impl Intel {
    /// Empty grids covering `[0, extent]` on both axes.
    pub fn new(extent: Vec2) -> Self {
        let cols = libm::ceilf(extent.x / INTEL_CELL_M).max(1.0) as u32;
        let rows = libm::ceilf(extent.y / INTEL_CELL_M).max(1.0) as u32;
        Self {
            cols,
            rows,
            players: vec![PlayerIntel::default(); MAX_PLAYERS],
            sources: vec![Vec::new(); MAX_PLAYERS],
            stencils: stencils(),
        }
    }

    pub fn cols(&self) -> u32 {
        self.cols
    }

    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// The cell holding a point, clamped to the grid.
    #[inline]
    pub fn cell_of(&self, p: Vec2) -> usize {
        cell_index(self.cols, self.rows, p)
    }

    /// A player's flags per cell, row by row from the south: all zero
    /// before the player has had anything on the map.
    pub fn cells(&self, player: u8) -> Option<&[u8]> {
        let p = self.players.get(usize::from(player))?;
        (!p.cells.is_empty()).then_some(&p.cells[..])
    }

    /// What `player` has at a point: [`flags`] bits.
    #[inline]
    pub fn flags(&self, player: u8, p: Vec2) -> u8 {
        match self.players.get(usize::from(player)) {
            Some(pi) if !pi.cells.is_empty() => pi.cells[self.cell_of(p)],
            _ => 0,
        }
    }

    /// What `player` has anywhere over a footprint: the flags of every
    /// cell it overlaps, combined.
    pub fn footprint_flags(&self, player: u8, fp: Footprint) -> u8 {
        match self.players.get(usize::from(player)) {
            Some(pi) if !pi.cells.is_empty() => {
                footprint_flags(&pi.cells, self.cols, self.rows, fp)
            }
            _ => 0,
        }
    }

    /// Whether `player` remembers the structure with this ID.
    pub fn remembers(&self, player: u8, id: EntityId) -> bool {
        self.ghosts(player)
            .binary_search_by_key(&id, |g| g.id)
            .is_ok()
    }

    /// The enemy structures `player` remembers, sorted by ID, seen now or
    /// not.
    pub fn ghosts(&self, player: u8) -> &[Ghost] {
        self.players
            .get(usize::from(player))
            .map_or(&[], |p| &p.ghosts[..])
    }

    pub(crate) fn hash_into(&self, h: &mut StateHasher) {
        for p in &self.players {
            h.write_u8(u8::from(!p.cells.is_empty()));
            h.write_u64(p.digest(self.cols));
            h.write_u64(p.ghosts.len() as u64);
            for g in &p.ghosts {
                h.write_u64(g.id.0);
                h.write_u32x2(g.structure.index, g.structure.generation);
                h.write_u32x2(u32::from(g.owner), u32::from(g.stype.0));
                h.write_u32x2(g.footprint.x0, g.footprint.y0);
                h.write_u32x2(g.footprint.w, g.footprint.h);
                h.write_f32x2(g.z, g.health);
                h.write_f32(g.build);
            }
        }
    }

    pub fn check_invariants(&self) -> Result<(), String> {
        let n = self.cols as usize * self.rows as usize;
        for (k, p) in self.players.iter().enumerate() {
            if !p.cells.is_empty() {
                if p.cells.len() != n {
                    return Err(format!(
                        "player {k} grid has {} cells of {n}",
                        p.cells.len()
                    ));
                }
                if p.cells
                    .iter()
                    .any(|&c| c & !(flags::VISION | flags::RADAR) != 0)
                {
                    return Err(format!("player {k} grid has unknown flags"));
                }
                if grid_digest(&p.cells, self.cols) != p.digest(self.cols) {
                    return Err(format!("player {k} grid changed since its rebuild"));
                }
            }
            if !p.ghosts.windows(2).all(|w| w[0].id < w[1].id) {
                return Err(format!("player {k} ghosts are not sorted and unique"));
            }
            for g in &p.ghosts {
                if usize::from(g.owner) == k
                    || g.stype == StructureTypeId::BLOCK
                    || g.stype.get().is_none()
                {
                    return Err(format!("player {k} remembers {g:?}"));
                }
                if p.cells.is_empty() {
                    return Err(format!("player {k} remembers without a grid"));
                }
            }
        }
        Ok(())
    }
}

/// The combined flags of the cells a footprint overlaps.
fn footprint_flags(cells: &[u8], cols: u32, rows: u32, fp: Footprint) -> u8 {
    let c0 = (fp.x0 / NAV_CELLS).min(cols - 1);
    let r0 = (fp.y0 / NAV_CELLS).min(rows - 1);
    // The far edge is exclusive: a footprint ending on a cell boundary
    // does not reach into the next cell.
    let last =
        |end: u32, first: u32, n: u32| (end.div_ceil(NAV_CELLS).max(first + 1) - 1).min(n - 1);
    let c1 = last(fp.x0 + fp.w, c0, cols);
    let r1 = last(fp.y0 + fp.h, r0, rows);
    let mut f = 0;
    for r in r0..=r1 {
        let base = r as usize * cols as usize;
        for &c in &cells[base + c0 as usize..=base + c1 as usize] {
            f |= c;
        }
    }
    f
}

/// The cell holding a point, clamped to a grid of `cols` × `rows`.
#[inline]
fn cell_index(cols: u32, rows: u32, p: Vec2) -> usize {
    // `as` saturates, so negative and NaN coordinates give 0.
    let c = ((p.x / INTEL_CELL_M) as u32).min(cols - 1);
    let r = ((p.y / INTEL_CELL_M) as u32).min(rows - 1);
    r as usize * cols as usize + c as usize
}

/// A digest of a grid: of each strip, then of those in order.
pub(crate) fn grid_digest(cells: &[u8], cols: u32) -> u64 {
    let strips: Vec<u64> = cells.par_chunks(strip_len(cols)).map(digest).collect();
    let mut h = StateHasher::new();
    h.write_u64(cells.len() as u64);
    for d in strips {
        h.write_u64(d);
    }
    h.finish()
}

/// Cells in one strip of [`STRIP_ROWS`] rows.
fn strip_len(cols: u32) -> usize {
    STRIP_ROWS as usize * cols as usize
}

/// A digest of a run of cells, eight to a word.
fn digest(cells: &[u8]) -> u64 {
    let mut h = StateHasher::new();
    h.write_u64(cells.len() as u64);
    let (words, rest) = cells.as_chunks::<8>();
    for w in words {
        h.write_u64(u64::from_le_bytes(*w));
    }
    for &b in rest {
        h.write_u8(b);
    }
    h.finish()
}

impl PlayerIntel {
    /// The digest of the grid, of `cols` columns. Zero before there is one.
    pub(crate) fn digest(&self, cols: u32) -> u64 {
        if let Some(&d) = self.digest.get() {
            return d;
        }
        // Not inside `get_or_init`: the work runs in parallel, and a thread
        // that waits for it may pick up another task that wants the same
        // digest.
        let d = if self.cells.is_empty() {
            0
        } else {
            grid_digest(&self.cells, cols)
        };
        *self.digest.get_or_init(|| d)
    }

    /// Refreshes the ghosts of enemy structures in vision, adds those seen
    /// for the first time, and drops those whose place is in vision but
    /// whose structure is gone.
    fn update_ghosts(&mut self, me: u8, s: &Structures, cols: u32, rows: u32) {
        let seen = |cells: &[u8], fp: Footprint| {
            footprint_flags(cells, cols, rows, fp) & flags::VISION != 0
        };
        for j in 0..s.len() {
            let stype = s.stype[j];
            if s.owner[j] == me
                || stype == StructureTypeId::BLOCK
                || !seen(&self.cells, s.footprint[j])
            {
                continue;
            }
            let g = Ghost {
                id: s.id[j],
                structure: s.handle_at(j),
                owner: s.owner[j],
                stype,
                footprint: s.footprint[j],
                z: s.z[j],
                health: s.health[j],
                build: s.build[j],
            };
            match self.ghosts.binary_search_by_key(&g.id, |g| g.id) {
                Ok(k) => self.ghosts[k] = g,
                Err(k) => self.ghosts.insert(k, g),
            }
        }
        let cells = &self.cells;
        self.ghosts
            .retain(|g| s.dense_index(g.structure).is_some() || !seen(cells, g.footprint));
    }
}

impl Sim {
    /// Phase 2, every [`INTEL_PERIOD`] ticks: rebuilds every player's
    /// visibility grid from the positions at the start of the tick, then
    /// their ghosts. One player per task. A tick that will be `hashed` takes
    /// the digests here, so that the invariant checks notice a grid that
    /// changes before the next rebuild.
    pub(crate) fn update_intel(&mut self, hashed: bool) {
        let intel = &mut self.intel;
        for s in &mut intel.sources {
            s.clear();
        }
        let (cols, rows) = (intel.cols, intel.rows);
        let cell = |p: Vec2| {
            let k = cell_index(cols, rows, p) as u32;
            (k % cols, k / cols)
        };
        let u = &self.units;
        for i in 0..u.len() {
            let Some(src) = intel.sources.get_mut(usize::from(u.owner[i])) else {
                continue;
            };
            let t = u.unit_type[i].def();
            let (x, y) = cell(u.pos[i].xy());
            src.push(Circle {
                x,
                y,
                radius: t.vision,
                flag: flags::VISION,
            });
            if t.radar > 0.0 {
                src.push(Circle {
                    x,
                    y,
                    radius: t.radar,
                    flag: flags::RADAR,
                });
            }
        }
        let s = &self.structures;
        for j in 0..s.len() {
            let p = usize::from(s.owner[j]);
            let Some(src) = intel.sources.get_mut(p) else {
                continue;
            };
            let t = s.stype[j].def();
            let (x, y) = cell(s.footprint[j].centre());
            if t.vision > 0.0 {
                src.push(Circle {
                    x,
                    y,
                    radius: t.vision,
                    flag: flags::VISION,
                });
            }
            if t.radar > 0.0 && s.is_complete(j) && self.economy.players[p].upkeep_paid {
                src.push(Circle {
                    x,
                    y,
                    radius: t.radar,
                    flag: flags::RADAR,
                });
            }
        }
        let n = cols as usize * rows as usize;
        let stencils = &*intel.stencils;
        intel
            .players
            .par_iter_mut()
            .zip(intel.sources.par_iter_mut())
            .enumerate()
            .with_max_len(1)
            .for_each(|(p, (pi, src))| {
                if pi.cells.is_empty() {
                    if src.is_empty() {
                        return;
                    }
                    pi.cells = vec![0; n];
                }
                prune(src);
                let src = &*src;
                pi.digest.take();
                // Strips of rows in parallel, each cleared and stamped on its
                // own.
                pi.cells
                    .par_chunks_mut(strip_len(cols))
                    .enumerate()
                    .for_each(|(k, strip)| {
                        strip.fill(0);
                        let row0 = k as u32 * STRIP_ROWS;
                        let here = (strip.len() / cols as usize) as u32;
                        // Circles come sorted by radius: one stencil for
                        // each run.
                        for run in src.chunk_by(|a, b| a.radius.to_bits() == b.radius.to_bits()) {
                            let half = &stencils[&run[0].radius.to_bits()];
                            for &c in run {
                                stamp_rows(strip, cols, row0, here, c, half);
                            }
                        }
                    });
                if hashed {
                    pi.digest(cols);
                }
                pi.update_ghosts(p as u8, s, cols, rows);
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::rand_f32;

    /// The reference: every cell tested on its own.
    fn naive(cols: u32, rows: u32, circles: &[Circle]) -> Vec<u8> {
        let mut cells = vec![0u8; (cols * rows) as usize];
        let centre = |k: u32| (k as f32 + 0.5) * INTEL_CELL_M;
        for c in circles {
            for y in 0..rows {
                for x in 0..cols {
                    let dx = centre(x) - centre(c.x);
                    let dy = centre(y) - centre(c.y);
                    if dx * dx + dy * dy <= c.radius * c.radius {
                        cells[(y * cols + x) as usize] |= c.flag;
                    }
                }
            }
        }
        cells
    }

    /// Random circles of every size, some reaching off the grid, give
    /// exactly the reference grid, stamped whole or in strips, pruned or
    /// not.
    #[test]
    fn stamping_matches_the_naive_reference() {
        let (cols, rows) = (37, 23);
        for case in 0..400u32 {
            let rf = |k: u64| rand_f32(9, case, k, 0);
            let mut circles = Vec::new();
            for k in 0..8u64 {
                let radius = match case % 3 {
                    0 => rf(3 * k + 2) * 100.0,
                    1 => rf(3 * k + 2) * 900.0,
                    // Whole multiples of the half cell, where rounding
                    // matters.
                    _ => libm::floorf(rf(3 * k + 2) * 30.0) * 20.0,
                };
                circles.push(Circle {
                    x: (rf(3 * k) * cols as f32) as u32,
                    // Some share a cell.
                    y: (rf(3 * k + 1) * rows as f32) as u32 % (1 + case % 5 * 6),
                    radius,
                    flag: if k % 3 == 0 {
                        flags::RADAR
                    } else {
                        flags::VISION
                    },
                });
            }
            let expect = naive(cols, rows, &circles);
            let mut cells = vec![0u8; (cols * rows) as usize];
            for &c in &circles {
                stamp(&mut cells, cols, rows, c);
            }
            assert_eq!(cells, expect, "case {case}: {circles:?}");
            let mut pruned = circles.clone();
            prune(&mut pruned);
            let mut strips = vec![0u8; (cols * rows) as usize];
            let strip = 5;
            for (k, chunk) in strips.chunks_mut((strip * cols) as usize).enumerate() {
                let here = (chunk.len() / cols as usize) as u32;
                let mut half = Vec::new();
                for &c in &pruned {
                    stencil(c.radius, &mut half);
                    stamp_rows(chunk, cols, k as u32 * strip, here, c, &half);
                }
            }
            assert_eq!(strips, expect, "case {case} pruned, in strips");
        }
    }

    #[test]
    fn stamping_covers_inside_and_nothing_outside() {
        let (cols, rows) = (20, 20);
        let mut cells = vec![0u8; 400];
        // Centred on (380, 380).
        let c = Circle {
            x: 9,
            y: 9,
            radius: 100.0,
            flag: flags::VISION,
        };
        stamp(&mut cells, cols, rows, c);
        // Two cells east is 80 m away, three is 120 m; diagonally, (11,
        // 11) is 113 m away.
        assert_eq!(cells[9 * 20 + 11], flags::VISION);
        assert_eq!(cells[9 * 20 + 12], 0);
        assert_eq!(cells[11 * 20 + 11], 0);
        assert_eq!(cells[10 * 20 + 11], flags::VISION);
        assert_eq!(cells.iter().filter(|&&c| c != 0).count(), 21);
        // A zero radius covers its own cell; negative and NaN radii
        // nothing.
        let mut one = vec![0u8; 400];
        for radius in [0.0, -5.0, f32::NAN, f32::INFINITY] {
            stamp(&mut one, cols, rows, Circle { radius, ..c });
        }
        assert_eq!(one.iter().filter(|&&c| c != 0).count(), 1);
        assert_eq!(one[9 * 20 + 9], flags::VISION);
    }

    #[test]
    fn footprints_cover_the_cells_they_overlap() {
        let (cols, rows) = (10, 10);
        let mut cells = vec![0u8; 100];
        cells[3 * 10 + 4] = flags::RADAR;
        // 20 m square from (40, 120) to (60, 140): cell (1, 3) only.
        let fp = Footprint {
            x0: 4,
            y0: 12,
            w: 2,
            h: 2,
        };
        assert_eq!(footprint_flags(&cells, cols, rows, fp), 0);
        // From (160, 120) to (200, 160) ends on cell boundaries: cell (4, 3)
        // only.
        let fp = Footprint {
            x0: 16,
            y0: 12,
            w: 4,
            h: 4,
        };
        assert_eq!(footprint_flags(&cells, cols, rows, fp), flags::RADAR);
        let fp = Footprint {
            x0: 20,
            y0: 12,
            w: 4,
            h: 4,
        };
        assert_eq!(footprint_flags(&cells, cols, rows, fp), 0);
    }
}
