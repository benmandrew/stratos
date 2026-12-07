//! Dense wreck storage with generational handles.
//!
//! A unit or structure that is destroyed leaves a wreck holding part of
//! the mass spent on it. Wrecks do not block movement or fire. Engineers
//! reclaim them in phase 7; a wreck with no mass left is removed in the
//! next phase 6. As for units, only phase 6 inserts or removes them, in
//! sorted event order.

use crate::hash::StateHasher;
use crate::math::{Vec2, Vec3};
use crate::sim::Sim;
use crate::slots::SlotTable;
use crate::structure_types::StructureTypeId;
use crate::unit_types::UnitTypeId;
use crate::units::{EntityId, write_vec3};

/// What a wreck was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WreckSource {
    Unit(UnitTypeId),
    Structure(StructureTypeId),
}

impl WreckSource {
    /// The mass the wreck can hold at most.
    pub fn max_mass(self) -> Option<f32> {
        match self {
            Self::Unit(t) => t.get().map(|d| d.mass * WRECK_MASS_FRACTION),
            Self::Structure(t) => t.get().map(|_| t.total_mass() * WRECK_MASS_FRACTION),
        }
    }

    /// Radius of the wreck on the ground, in metres, for reclaim range.
    pub fn radius(self) -> f32 {
        match self {
            Self::Unit(t) => t.def().radius,
            Self::Structure(t) => 0.5 * t.def().size_m(),
        }
    }

    fn hash_key(self) -> u32 {
        match self {
            Self::Unit(t) => u32::from(t.0),
            Self::Structure(t) => 0x100 | u32::from(t.0),
        }
    }
}

/// Fraction of a unit's or structure's mass cost its wreck holds.
pub const WRECK_MASS_FRACTION: f32 = 0.8;

/// A generational handle to a wreck. Any value is valid in a command; one
/// that does not resolve is ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct WreckHandle {
    pub index: u32,
    pub generation: u32,
}

/// Structure-of-arrays wreck storage.
#[derive(Clone, Debug, Default)]
pub struct Wrecks {
    pub(crate) id: Vec<EntityId>,
    pub(crate) slot: Vec<u32>,
    /// On the ground, where the unit died.
    pub(crate) pos: Vec<Vec3>,
    pub(crate) heading: Vec<f32>,
    /// What was destroyed, for its look.
    pub(crate) source: Vec<WreckSource>,
    /// Mass left to reclaim.
    pub(crate) mass: Vec<f32>,
    pub(crate) slots: SlotTable,
}

impl Wrecks {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.id.is_empty()
    }

    pub fn dense_index(&self, h: WreckHandle) -> Option<usize> {
        self.slots.resolve(h.index, h.generation)
    }

    /// The handle of the wreck in dense row `i`.
    ///
    /// # Panics
    ///
    /// If `i` is out of range.
    pub fn handle_at(&self, i: usize) -> WreckHandle {
        let index = self.slot[i];
        WreckHandle {
            index,
            generation: self.slots.generation(index),
        }
    }

    pub fn ids(&self) -> &[EntityId] {
        &self.id
    }

    pub fn positions(&self) -> &[Vec3] {
        &self.pos
    }

    pub fn headings(&self) -> &[f32] {
        &self.heading
    }

    pub fn sources(&self) -> &[WreckSource] {
        &self.source
    }

    pub fn mass(&self) -> &[f32] {
        &self.mass
    }

    /// Adds a wreck holding `mass`, which the caller keeps within the
    /// source's maximum.
    pub(crate) fn insert(
        &mut self,
        id: EntityId,
        pos: Vec3,
        heading: f32,
        source: WreckSource,
        mass: f32,
    ) -> WreckHandle {
        let (index, generation) = self.slots.insert(self.len());
        self.id.push(id);
        self.slot.push(index);
        self.pos.push(pos);
        self.heading.push(heading);
        self.source.push(source);
        self.mass.push(mass);
        WreckHandle { index, generation }
    }

    /// Removes a wreck by swap-remove. Returns whether it was there.
    pub(crate) fn remove(&mut self, h: WreckHandle) -> bool {
        let Some(i) = self.dense_index(h) else {
            return false;
        };
        self.slots.remove(h.index);
        self.id.swap_remove(i);
        self.slot.swap_remove(i);
        self.pos.swap_remove(i);
        self.heading.swap_remove(i);
        self.source.swap_remove(i);
        self.mass.swap_remove(i);
        if i < self.len() {
            self.slots.repoint(self.slot[i], i);
        }
        true
    }

    pub(crate) fn hash_into(&self, h: &mut StateHasher) {
        h.write_column(&self.id, |h, id| h.write_u64(id.0));
        h.write_column(&self.slot, |h, &s| h.write_u32(s));
        h.write_column(&self.pos, write_vec3);
        h.write_column(&self.heading, |h, &v| h.write_f32(v));
        h.write_column(&self.source, |h, s| h.write_u32(s.hash_key()));
        h.write_column(&self.mass, |h, &v| h.write_f32(v));
        self.slots.hash_into(h);
    }

    pub fn check_invariants(&self) -> Result<(), String> {
        let n = self.len();
        let lens = [
            self.slot.len(),
            self.pos.len(),
            self.heading.len(),
            self.source.len(),
            self.mass.len(),
        ];
        if lens.iter().any(|&l| l != n) {
            return Err(format!("wreck column lengths {lens:?} differ from {n}"));
        }
        for i in 0..n {
            let Some(max) = self.source[i].max_mass() else {
                return Err(format!("wreck {i} has unknown type"));
            };
            let m = self.mass[i];
            if !(0.0..=max).contains(&m) {
                return Err(format!("wreck {i} holds {m} mass, outside 0..={max}"));
            }
            if !self.pos[i].is_finite() {
                return Err(format!("wreck {i} at {:?}", self.pos[i]));
            }
        }
        self.slots.check(&self.slot)
    }
}

/// Side of a wreck-grid cell, in metres. A patrolling engineer's 80 m
/// search covers 2 or 3 cells a side.
pub const WRECK_CELL_M: f32 = 128.0;

/// "No wreck" in [`WreckGrid`]'s links.
const NO_SLOT: u32 = u32::MAX;

/// Wrecks by grid cell, for reclaim searches. Each cell holds a doubly
/// linked list of wreck slots, so phase 6 adds or removes a wreck in
/// constant time. Derived data, neither saved nor hashed: while it does
/// not hold every wreck, as after a load, it is left alone, and the next
/// search rebuilds it.
#[derive(Clone, Debug)]
pub struct WreckGrid {
    cols: u32,
    rows: u32,
    inv_cell: f32,
    /// First slot of each cell's list.
    head: Vec<u32>,
    /// Per slot: the next and previous slots in its cell, and the cell.
    next: Vec<u32>,
    prev: Vec<u32>,
    cell: Vec<u32>,
    /// Wrecks listed.
    len: usize,
}

impl WreckGrid {
    /// An empty grid covering `[0, extent]` on both axes.
    pub fn new(extent: Vec2) -> Self {
        let cols = (extent.x / WRECK_CELL_M) as u32 + 1;
        let rows = (extent.y / WRECK_CELL_M) as u32 + 1;
        Self {
            cols,
            rows,
            inv_cell: 1.0 / WRECK_CELL_M,
            head: vec![NO_SLOT; cols as usize * rows as usize],
            next: Vec::new(),
            prev: Vec::new(),
            cell: Vec::new(),
            len: 0,
        }
    }

    fn col_row(&self, p: Vec2) -> (u32, u32) {
        let c = ((p.x.max(0.0) * self.inv_cell) as u32).min(self.cols - 1);
        let r = ((p.y.max(0.0) * self.inv_cell) as u32).min(self.rows - 1);
        (c, r)
    }

    fn link(&mut self, slot: u32, p: Vec2) {
        let s = slot as usize;
        if s >= self.next.len() {
            self.next.resize(s + 1, NO_SLOT);
            self.prev.resize(s + 1, NO_SLOT);
            self.cell.resize(s + 1, 0);
        }
        let (c, r) = self.col_row(p);
        let k = r * self.cols + c;
        let first = self.head[k as usize];
        self.next[s] = first;
        self.prev[s] = NO_SLOT;
        if first != NO_SLOT {
            self.prev[first as usize] = slot;
        }
        self.head[k as usize] = slot;
        self.cell[s] = k;
        self.len += 1;
    }

    fn unlink(&mut self, slot: u32) {
        let s = slot as usize;
        let (next, prev) = (self.next[s], self.prev[s]);
        if prev == NO_SLOT {
            self.head[self.cell[s] as usize] = next;
        } else {
            self.next[prev as usize] = next;
        }
        if next != NO_SLOT {
            self.prev[next as usize] = prev;
        }
        self.len -= 1;
    }

    /// Whether the grid lists every one of `wrecks`.
    fn in_step(&self, wrecks: &Wrecks) -> bool {
        self.len == wrecks.len()
    }

    /// Lists every wreck afresh.
    fn rebuild(&mut self, wrecks: &Wrecks) {
        self.head.fill(NO_SLOT);
        self.len = 0;
        for k in 0..wrecks.len() {
            self.link(wrecks.slot[k], wrecks.pos[k].xy());
        }
    }

    /// Calls `f(slot)` for every wreck in the cells overlapping the square
    /// of half-side `reach` around `p`.
    fn for_each_near(&self, p: Vec2, reach: f32, mut f: impl FnMut(u32)) {
        let (c0, r0) = self.col_row(p - Vec2::new(reach, reach));
        let (c1, r1) = self.col_row(p + Vec2::new(reach, reach));
        for r in r0..=r1 {
            for c in c0..=c1 {
                let mut s = self.head[(r * self.cols + c) as usize];
                while s != NO_SLOT {
                    f(s);
                    s = self.next[s as usize];
                }
            }
        }
    }

    /// Checks, if the grid is in step with `wrecks`, that each cell lists
    /// exactly the wrecks inside it.
    pub fn check(&self, wrecks: &Wrecks) -> Result<(), String> {
        if !self.in_step(wrecks) {
            return Ok(());
        }
        let mut listed = 0;
        for (k, &first) in self.head.iter().enumerate() {
            let (mut s, mut prev) = (first, NO_SLOT);
            while s != NO_SLOT {
                let Some(i) = wrecks.slots.resolve(s, wrecks.slots.generation(s)) else {
                    return Err(format!("wreck grid lists free slot {s}"));
                };
                let (c, r) = self.col_row(wrecks.pos[i].xy());
                if (r * self.cols + c) as usize != k || self.prev[s as usize] != prev {
                    return Err(format!("wreck grid lists slot {s} in cell {k}"));
                }
                listed += 1;
                if listed > wrecks.len() {
                    return Err("wreck grid has a loop".into());
                }
                (prev, s) = (s, self.next[s as usize]);
            }
        }
        if listed != wrecks.len() {
            return Err(format!("wreck grid lists {listed} of {}", wrecks.len()));
        }
        Ok(())
    }
}

impl Sim {
    /// Adds a wreck holding `mass`, which the caller keeps within the
    /// source's maximum, and lists it in the wreck grid.
    pub(crate) fn add_wreck(
        &mut self,
        id: EntityId,
        pos: Vec3,
        heading: f32,
        source: WreckSource,
        mass: f32,
    ) {
        let in_step = self.wreck_grid.in_step(&self.wrecks);
        let h = self.wrecks.insert(id, pos, heading, source, mass);
        if in_step {
            self.wreck_grid.link(h.index, pos.xy());
        }
        self.stats.wrecks_created += 1;
    }

    /// Removes a wreck, if it is there, from the wrecks and the grid.
    pub(crate) fn remove_wreck(&mut self, h: WreckHandle) {
        let in_step = self.wreck_grid.in_step(&self.wrecks);
        if self.wrecks.remove(h) {
            if in_step {
                self.wreck_grid.unlink(h.index);
            }
            self.stats.wrecks_removed += 1;
        }
    }

    /// The wreck with mass nearest `p` within `radius`, ties to the lower
    /// entity ID. Rebuilds the wreck grid first if it is out of step.
    pub(crate) fn nearest_wreck(&mut self, p: Vec2, radius: f32) -> Option<WreckHandle> {
        let w = &self.wrecks;
        if !self.wreck_grid.in_step(w) {
            self.wreck_grid.rebuild(w);
        }
        let mut best: Option<(f32, EntityId, usize)> = None;
        self.wreck_grid.for_each_near(p, radius, |s| {
            let Some(k) = w.slots.resolve(s, w.slots.generation(s)) else {
                return;
            };
            if w.mass[k] <= 0.0 {
                return;
            }
            let d2 = (w.pos[k].xy() - p).length_squared();
            if d2 <= radius * radius && best.is_none_or(|(bd, bid, _)| (d2, w.id[k]) < (bd, bid)) {
                best = Some((d2, w.id[k], k));
            }
        });
        best.map(|(_, _, k)| w.handle_at(k))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::heightmap::Heightmap;
    use std::sync::Arc;

    /// The wreck the old linear scan picked: mass left, within `radius`,
    /// nearest, ties to the lower entity ID.
    fn linear(w: &Wrecks, p: Vec2, radius: f32) -> Option<WreckHandle> {
        (0..w.len())
            .filter(|&k| w.mass[k] > 0.0)
            .map(|k| ((w.pos[k].xy() - p).length_squared(), w.id[k], k))
            .filter(|&(d2, _, _)| d2 <= radius * radius)
            .min_by(|a, b| (a.0, a.1).partial_cmp(&(b.0, b.1)).unwrap())
            .map(|(_, _, k)| w.handle_at(k))
    }

    /// A small deterministic generator, so the test needs no seed.
    fn next(state: &mut u64) -> f32 {
        *state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (*state >> 40) as f32 / (1u64 << 24) as f32
    }

    /// The grid search picks the same wreck as a linear scan, through
    /// inserts, removals, wrecks with no mass, ties at equal distance,
    /// searches past the map edge, and a rebuild after the grid fell out
    /// of step.
    #[test]
    fn grid_search_matches_a_linear_scan() {
        let mut sim = Sim::new(1, Arc::new(Heightmap::flat(101, 101)));
        let mut rng = 7;
        let source = WreckSource::Unit(UnitTypeId::LIGHT_TANK);
        let mut queries = 0;
        let mut found = 0;
        for round in 0..6 {
            for n in 0..400 {
                // Every fourth wreck shares a spot with an earlier one.
                let pos = if n % 4 == 3 && !sim.wrecks.is_empty() {
                    sim.wrecks.pos[(next(&mut rng) * sim.wrecks.len() as f32) as usize]
                } else {
                    Vec3::new(next(&mut rng) * 1000.0, next(&mut rng) * 1000.0, 0.0)
                };
                let mass = if n % 7 == 0 {
                    0.0
                } else {
                    1.0 + next(&mut rng)
                };
                let id = EntityId(sim.next_entity_id);
                sim.next_entity_id += 1;
                sim.add_wreck(id, pos, 0.0, source, mass);
            }
            for _ in 0..250 {
                let k = (next(&mut rng) * sim.wrecks.len() as f32) as usize;
                let h = sim.wrecks.handle_at(k);
                sim.remove_wreck(h);
                sim.remove_wreck(h);
            }
            if round == 3 {
                // As after a load: the wrecks change behind the grid.
                let wrecks = sim.wrecks.clone();
                sim = Sim::new(1, Arc::new(Heightmap::flat(101, 101)));
                sim.wrecks = wrecks;
                sim.next_entity_id = 1 << 20;
            }
            for _ in 0..300 {
                let p = Vec2::new(
                    next(&mut rng) * 1200.0 - 100.0,
                    next(&mut rng) * 1200.0 - 100.0,
                );
                let radius = [0.0, 10.0, 80.0, 300.0][queries % 4];
                let want = linear(&sim.wrecks, p, radius);
                assert_eq!(
                    sim.nearest_wreck(p, radius),
                    want,
                    "at {p:?} within {radius}"
                );
                queries += 1;
                found += usize::from(want.is_some());
            }
            sim.wreck_grid.check(&sim.wrecks).unwrap();
            assert!(sim.wreck_grid.in_step(&sim.wrecks));
        }
        assert!(found > 600, "{found} of {queries} searches found a wreck");
    }
}
