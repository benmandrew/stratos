//! Dense wreck storage with generational handles.
//!
//! A unit or structure that is destroyed leaves a wreck holding part of
//! the mass spent on it. Wrecks do not block movement or fire. Engineers
//! reclaim them in phase 7; a wreck with no mass left is removed in the
//! next phase 6. As for units, only phase 6 inserts or removes them, in
//! sorted event order.

use crate::hash::StateHasher;
use crate::math::Vec3;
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
