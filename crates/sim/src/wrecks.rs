//! Dense wreck storage with generational handles.
//!
//! A unit that dies leaves a wreck holding part of its mass cost. Wrecks
//! need no per-tick update: they do not block movement or fire, and only
//! engineers' reclaim (M5) will change them. As for units, only phase 6
//! inserts or removes them, in sorted event order.

use crate::hash::StateHasher;
use crate::math::Vec3;
use crate::slots::SlotTable;
use crate::unit_types::UnitTypeId;
use crate::units::{EntityId, write_vec3};

/// Fraction of a unit's mass cost its wreck holds. Provisional.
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
    slot: Vec<u32>,
    /// On the ground, where the unit died.
    pub(crate) pos: Vec<Vec3>,
    pub(crate) heading: Vec<f32>,
    /// The type of the unit that died, for its look.
    pub(crate) unit_type: Vec<UnitTypeId>,
    /// Mass left to reclaim.
    pub(crate) mass: Vec<f32>,
    slots: SlotTable,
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

    pub fn types(&self) -> &[UnitTypeId] {
        &self.unit_type
    }

    pub fn mass(&self) -> &[f32] {
        &self.mass
    }

    pub(crate) fn insert(
        &mut self,
        id: EntityId,
        pos: Vec3,
        heading: f32,
        unit_type: UnitTypeId,
    ) -> WreckHandle {
        let (index, generation) = self.slots.insert(self.len());
        self.id.push(id);
        self.slot.push(index);
        self.pos.push(pos);
        self.heading.push(heading);
        self.unit_type.push(unit_type);
        self.mass.push(unit_type.def().mass * WRECK_MASS_FRACTION);
        WreckHandle { index, generation }
    }

    pub(crate) fn hash_into(&self, h: &mut StateHasher) {
        h.write_column(&self.id, |h, id| h.write_u64(id.0));
        h.write_column(&self.slot, |h, &s| h.write_u32(s));
        h.write_column(&self.pos, write_vec3);
        h.write_column(&self.heading, |h, &v| h.write_f32(v));
        h.write_column(&self.unit_type, |h, t| h.write_u8(t.0));
        h.write_column(&self.mass, |h, &v| h.write_f32(v));
        self.slots.hash_into(h);
    }

    pub fn check_invariants(&self) -> Result<(), String> {
        let n = self.len();
        let lens = [
            self.slot.len(),
            self.pos.len(),
            self.heading.len(),
            self.unit_type.len(),
            self.mass.len(),
        ];
        if lens.iter().any(|&l| l != n) {
            return Err(format!("wreck column lengths {lens:?} differ from {n}"));
        }
        for i in 0..n {
            let Some(t) = self.unit_type[i].get() else {
                return Err(format!("wreck {i} has unknown type"));
            };
            let m = self.mass[i];
            if !(0.0..=t.mass).contains(&m) {
                return Err(format!("wreck {i} holds {m} mass, outside 0..={}", t.mass));
            }
            if !self.pos[i].is_finite() {
                return Err(format!("wreck {i} at {:?}", self.pos[i]));
            }
        }
        self.slots.check(&self.slot)
    }
}
