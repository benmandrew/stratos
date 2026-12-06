//! Dense structure storage with generational handles.
//!
//! Structures are static obstacles on the navigation grid. Each covers a
//! rectangle of navigation cells. They gain types, hit points and build
//! progress in M5. As for units, only phase 6 inserts or removes them, in
//! sorted event order.

use crate::hash::StateHasher;
use crate::math::Vec2;
use crate::nav::CELL_M;
use crate::slots::SlotTable;
use crate::units::EntityId;

/// A generational handle to a structure. Any value is valid in a command;
/// one that does not resolve is ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct StructureHandle {
    pub index: u32,
    pub generation: u32,
}

/// A rectangle of navigation cells: columns `x0..x0 + w`, rows
/// `y0..y0 + h`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Footprint {
    pub x0: u32,
    pub y0: u32,
    pub w: u32,
    pub h: u32,
}

impl Footprint {
    /// The rectangle's corners in metres.
    pub fn bounds(&self) -> (Vec2, Vec2) {
        let lo = Vec2::new(self.x0 as f32, self.y0 as f32) * CELL_M;
        let hi = Vec2::new((self.x0 + self.w) as f32, (self.y0 + self.h) as f32) * CELL_M;
        (lo, hi)
    }

    pub fn centre(&self) -> Vec2 {
        let (lo, hi) = self.bounds();
        (lo + hi) * 0.5
    }

    pub fn contains_cell(&self, x: u32, y: u32) -> bool {
        (self.x0..self.x0 + self.w).contains(&x) && (self.y0..self.y0 + self.h).contains(&y)
    }
}

/// Structure-of-arrays structure storage.
#[derive(Clone, Debug, Default)]
pub struct Structures {
    pub(crate) id: Vec<EntityId>,
    slot: Vec<u32>,
    pub(crate) owner: Vec<u8>,
    pub(crate) footprint: Vec<Footprint>,
    slots: SlotTable,
}

impl Structures {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.id.is_empty()
    }

    pub fn dense_index(&self, h: StructureHandle) -> Option<usize> {
        self.slots.resolve(h.index, h.generation)
    }

    /// The handle of the structure in dense row `i`.
    ///
    /// # Panics
    ///
    /// If `i` is out of range.
    pub fn handle_at(&self, i: usize) -> StructureHandle {
        let index = self.slot[i];
        StructureHandle {
            index,
            generation: self.slots.generation(index),
        }
    }

    pub fn ids(&self) -> &[EntityId] {
        &self.id
    }

    pub fn owners(&self) -> &[u8] {
        &self.owner
    }

    pub fn footprints(&self) -> &[Footprint] {
        &self.footprint
    }

    pub(crate) fn insert(&mut self, id: EntityId, owner: u8, fp: Footprint) -> StructureHandle {
        let (index, generation) = self.slots.insert(self.len());
        self.id.push(id);
        self.slot.push(index);
        self.owner.push(owner);
        self.footprint.push(fp);
        StructureHandle { index, generation }
    }

    /// Removes a structure by swap-remove and returns its footprint, or
    /// `None` if the handle does not resolve.
    pub(crate) fn remove(&mut self, h: StructureHandle) -> Option<Footprint> {
        let i = self.dense_index(h)?;
        self.slots.remove(h.index);
        self.id.swap_remove(i);
        self.slot.swap_remove(i);
        self.owner.swap_remove(i);
        let fp = self.footprint.swap_remove(i);
        if i < self.len() {
            self.slots.repoint(self.slot[i], i);
        }
        Some(fp)
    }

    pub(crate) fn hash_into(&self, h: &mut StateHasher) {
        h.write_u64(self.len() as u64);
        for i in 0..self.len() {
            h.write_u64(self.id[i].0);
            h.write_u32(self.slot[i]);
            h.write_u8(self.owner[i]);
            let f = &self.footprint[i];
            for v in [f.x0, f.y0, f.w, f.h] {
                h.write_u32(v);
            }
        }
        self.slots.hash_into(h);
    }

    pub fn check_invariants(&self) -> Result<(), String> {
        let n = self.len();
        let lens = [self.slot.len(), self.owner.len(), self.footprint.len()];
        if lens.iter().any(|&l| l != n) {
            return Err(format!("structure column lengths {lens:?} differ from {n}"));
        }
        self.slots.check(&self.slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_remove_reuse() {
        let mut s = Structures::new();
        let fp = |x| Footprint {
            x0: x,
            y0: 0,
            w: 2,
            h: 3,
        };
        let a = s.insert(EntityId(0), 0, fp(0));
        let b = s.insert(EntityId(1), 1, fp(5));
        assert_eq!(s.remove(a), Some(fp(0)));
        assert_eq!(s.remove(a), None);
        assert_eq!(s.dense_index(b), Some(0));
        let c = s.insert(EntityId(2), 0, fp(9));
        assert_eq!(c.index, a.index);
        assert_ne!(c.generation, a.generation);
        s.check_invariants().unwrap();
        assert!(fp(0).contains_cell(1, 2));
        assert!(!fp(0).contains_cell(2, 2));
        assert_eq!(fp(0).centre(), Vec2::new(10.0, 15.0));
    }
}
