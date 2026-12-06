//! Dense unit storage with generational handles.
//!
//! Unit components live in parallel arrays (structure-of-arrays), one row per
//! live unit. Handles reach a row through a sparse slot table: each slot
//! holds a generation and the dense row it points at. Removal is
//! swap-remove, which moves the last row into the gap and repoints that
//! row's slot. Removing a unit bumps its slot's generation, so old handles
//! to it stop resolving. Only phase 6 inserts or removes units, in sorted
//! event order, so the dense order is deterministic.

use crate::hash::StateHasher;
use crate::math::{Vec2, Vec3};

/// A stable entity ID, never reused within a match. Used as a sort key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct EntityId(pub u64);

impl EntityId {
    /// "No entity". Sorts after every real ID.
    pub const NONE: Self = Self(u64::MAX);
}

/// A generational handle to a unit.
///
/// A handle resolves only while the unit it was issued for is alive. Any
/// pair of numbers is a valid value: commands may carry stale or invented
/// handles, and the simulation ignores them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnitHandle {
    pub index: u32,
    pub generation: u32,
}

/// Initial values for a new unit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NewUnit {
    pub id: EntityId,
    pub owner: u8,
    pub pos: Vec3,
    pub heading: f32,
    pub speed: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Slot {
    generation: u32,
    /// Dense row, or [`FREE`].
    dense: u32,
}

const FREE: u32 = u32::MAX;

/// Structure-of-arrays unit storage.
#[derive(Clone, Debug, Default)]
pub struct Units {
    // Dense columns, one row per live unit.
    pub(crate) id: Vec<EntityId>,
    /// Slot index of each row, used to repoint slots on swap-remove.
    slot: Vec<u32>,
    pub(crate) pos: Vec<Vec3>,
    /// Position at the start of the last tick, for client interpolation.
    pub(crate) prev_pos: Vec<Vec3>,
    /// Facing, in radians counter-clockwise from +x (east).
    pub(crate) heading: Vec<f32>,
    /// Ground speed, in metres per second.
    pub(crate) speed: Vec<f32>,
    pub(crate) target: Vec<Option<Vec2>>,
    pub(crate) owner: Vec<u8>,

    // Sparse indirection.
    slots: Vec<Slot>,
    /// Free slot indices, used last-in first-out.
    free: Vec<u32>,
}

impl Units {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of live units.
    pub fn len(&self) -> usize {
        self.id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.id.is_empty()
    }

    /// The dense row of a live unit, or `None` for a stale or unknown handle.
    pub fn dense_index(&self, h: UnitHandle) -> Option<usize> {
        let slot = self.slots.get(h.index as usize)?;
        (slot.generation == h.generation && slot.dense != FREE).then_some(slot.dense as usize)
    }

    /// The handle of the unit in dense row `i`.
    ///
    /// # Panics
    ///
    /// If `i` is out of range.
    pub fn handle_at(&self, i: usize) -> UnitHandle {
        let index = self.slot[i];
        UnitHandle {
            index,
            generation: self.slots[index as usize].generation,
        }
    }

    pub fn ids(&self) -> &[EntityId] {
        &self.id
    }

    pub fn positions(&self) -> &[Vec3] {
        &self.pos
    }

    pub fn prev_positions(&self) -> &[Vec3] {
        &self.prev_pos
    }

    pub fn headings(&self) -> &[f32] {
        &self.heading
    }

    pub fn speeds(&self) -> &[f32] {
        &self.speed
    }

    pub fn targets(&self) -> &[Option<Vec2>] {
        &self.target
    }

    pub fn owners(&self) -> &[u8] {
        &self.owner
    }

    /// Appends a unit and returns its handle. Reuses the most recently
    /// freed slot, if any.
    pub(crate) fn insert(&mut self, u: NewUnit) -> UnitHandle {
        let dense = u32::try_from(self.len()).expect("unit count fits in u32");
        assert!(dense != FREE, "unit count fits in u32");
        let index = match self.free.pop() {
            Some(index) => {
                self.slots[index as usize].dense = dense;
                index
            }
            None => {
                let index = u32::try_from(self.slots.len()).expect("slot count fits in u32");
                self.slots.push(Slot {
                    generation: 0,
                    dense,
                });
                index
            }
        };
        self.id.push(u.id);
        self.slot.push(index);
        self.pos.push(u.pos);
        self.prev_pos.push(u.pos);
        self.heading.push(u.heading);
        self.speed.push(u.speed);
        self.target.push(None);
        self.owner.push(u.owner);
        UnitHandle {
            index,
            generation: self.slots[index as usize].generation,
        }
    }

    /// Removes a unit by swap-remove. Returns `false` if the handle does not
    /// resolve.
    pub(crate) fn remove(&mut self, h: UnitHandle) -> bool {
        let Some(i) = self.dense_index(h) else {
            return false;
        };
        let slot = &mut self.slots[h.index as usize];
        slot.generation = slot.generation.wrapping_add(1);
        slot.dense = FREE;
        self.free.push(h.index);

        self.id.swap_remove(i);
        self.slot.swap_remove(i);
        self.pos.swap_remove(i);
        self.prev_pos.swap_remove(i);
        self.heading.swap_remove(i);
        self.speed.swap_remove(i);
        self.target.swap_remove(i);
        self.owner.swap_remove(i);
        if i < self.len() {
            // The former last row now sits at `i`.
            let moved = self.slot[i];
            self.slots[moved as usize].dense = i as u32;
        }
        true
    }

    /// Writes every row in dense order, then the slot table and free list.
    pub(crate) fn hash_into(&self, h: &mut StateHasher) {
        h.write_u64(self.len() as u64);
        for i in 0..self.len() {
            h.write_u64(self.id[i].0);
            h.write_u32(self.slot[i]);
            write_vec3(h, self.pos[i]);
            write_vec3(h, self.prev_pos[i]);
            h.write_f32(self.heading[i]);
            h.write_f32(self.speed[i]);
            match self.target[i] {
                None => h.write_u8(0),
                Some(t) => {
                    h.write_u8(1);
                    h.write_f32(t.x);
                    h.write_f32(t.y);
                }
            }
            h.write_u8(self.owner[i]);
        }
        h.write_u64(self.slots.len() as u64);
        for s in &self.slots {
            h.write_u32(s.generation);
            h.write_u32(s.dense);
        }
        h.write_u64(self.free.len() as u64);
        for &f in &self.free {
            h.write_u32(f);
        }
    }

    /// Checks that the columns and the slot table agree.
    pub fn check_invariants(&self) -> Result<(), String> {
        let n = self.len();
        let lens = [
            self.slot.len(),
            self.pos.len(),
            self.prev_pos.len(),
            self.heading.len(),
            self.speed.len(),
            self.target.len(),
            self.owner.len(),
        ];
        if lens.iter().any(|&l| l != n) {
            return Err(format!("column lengths {lens:?} differ from {n}"));
        }
        for (i, &s) in self.slot.iter().enumerate() {
            match self.slots.get(s as usize) {
                Some(slot) if slot.dense as usize == i => {}
                other => return Err(format!("row {i} points at slot {s}, which is {other:?}")),
            }
        }
        let mut live = 0;
        for (s, slot) in self.slots.iter().enumerate() {
            if slot.dense == FREE {
                continue;
            }
            live += 1;
            if slot.dense as usize >= n || self.slot[slot.dense as usize] as usize != s {
                return Err(format!(
                    "slot {s} points at row {}, which does not point back",
                    slot.dense
                ));
            }
        }
        if live != n {
            return Err(format!("{live} live slots for {n} rows"));
        }
        let mut seen = vec![false; self.slots.len()];
        for &f in &self.free {
            let Some(slot) = self.slots.get(f as usize) else {
                return Err(format!("free slot {f} out of range"));
            };
            if slot.dense != FREE || std::mem::replace(&mut seen[f as usize], true) {
                return Err(format!("free slot {f} is live or listed twice"));
            }
        }
        if self.free.len() + n != self.slots.len() {
            return Err(format!(
                "{} free + {n} live != {} slots",
                self.free.len(),
                self.slots.len()
            ));
        }
        let mut ids = self.id.clone();
        ids.sort_unstable();
        if ids.windows(2).any(|w| w[0] == w[1]) {
            return Err("duplicate entity ID".into());
        }
        Ok(())
    }
}

fn write_vec3(h: &mut StateHasher, v: Vec3) {
    h.write_f32(v.x);
    h.write_f32(v.y);
    h.write_f32(v.z);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(id: u64) -> NewUnit {
        NewUnit {
            id: EntityId(id),
            owner: 0,
            pos: Vec3::new(id as f32, 0.0, 0.0),
            heading: 0.0,
            speed: 1.0,
        }
    }

    #[test]
    fn insert_remove_reuse() {
        let mut u = Units::new();
        let a = u.insert(unit(0));
        let b = u.insert(unit(1));
        let c = u.insert(unit(2));
        assert_eq!(u.len(), 3);

        // Removing the first row moves the last row into it.
        assert!(u.remove(a));
        u.check_invariants().unwrap();
        assert_eq!(u.dense_index(a), None);
        assert_eq!(u.dense_index(c), Some(0));
        assert_eq!(u.dense_index(b), Some(1));
        assert_eq!(u.positions()[0].x, 2.0);
        assert!(!u.remove(a), "stale handle must not remove anything");

        // The freed slot is reused with a new generation.
        let d = u.insert(unit(3));
        assert_eq!(d.index, a.index);
        assert_ne!(d.generation, a.generation);
        assert_eq!(u.dense_index(a), None);
        assert_eq!(u.dense_index(d), Some(2));
        assert_eq!(u.handle_at(2), d);
        u.check_invariants().unwrap();

        // Removing the last row moves nothing.
        assert!(u.remove(d));
        assert!(u.remove(b));
        assert!(u.remove(c));
        assert!(u.is_empty());
        u.check_invariants().unwrap();
    }

    #[test]
    fn unknown_handles() {
        let u = Units::new();
        let h = UnitHandle {
            index: 7,
            generation: 0,
        };
        assert_eq!(u.dense_index(h), None);
    }
}
