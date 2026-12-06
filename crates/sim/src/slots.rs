//! The sparse half of a generational dense storage.
//!
//! Each slot holds a generation and the dense row it points at. Handles are
//! (slot index, generation) pairs, and resolve only while the slot's
//! generation matches and the slot is live. Freed slots are reused
//! last-in first-out, with a bumped generation.

use crate::hash::StateHasher;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Slot {
    generation: u32,
    /// Dense row, or [`FREE`].
    dense: u32,
}

const FREE: u32 = u32::MAX;

#[derive(Clone, Debug, Default)]
pub(crate) struct SlotTable {
    slots: Vec<Slot>,
    /// Free slot indices, used last-in first-out.
    free: Vec<u32>,
}

impl SlotTable {
    /// The dense row of a live handle.
    pub fn resolve(&self, index: u32, generation: u32) -> Option<usize> {
        let slot = self.slots.get(index as usize)?;
        (slot.generation == generation && slot.dense != FREE).then_some(slot.dense as usize)
    }

    pub fn generation(&self, index: u32) -> u32 {
        self.slots[index as usize].generation
    }

    /// Takes a slot for a new row and returns (index, generation).
    pub fn insert(&mut self, dense: usize) -> (u32, u32) {
        let dense = u32::try_from(dense).expect("row count fits in u32");
        assert!(dense != FREE, "row count fits in u32");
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
        (index, self.slots[index as usize].generation)
    }

    /// Frees a live slot and bumps its generation.
    pub fn remove(&mut self, index: u32) {
        let slot = &mut self.slots[index as usize];
        slot.generation = slot.generation.wrapping_add(1);
        slot.dense = FREE;
        self.free.push(index);
    }

    /// Points a live slot at a new row, after a swap-remove moved it.
    pub fn repoint(&mut self, index: u32, dense: usize) {
        self.slots[index as usize].dense = dense as u32;
    }

    /// Writes the slot table, then the free list.
    pub fn hash_into(&self, h: &mut StateHasher) {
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

    /// Checks that the table agrees with the dense `slot` column.
    pub fn check(&self, row_slots: &[u32]) -> Result<(), String> {
        let n = row_slots.len();
        for (i, &s) in row_slots.iter().enumerate() {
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
            if slot.dense as usize >= n || row_slots[slot.dense as usize] as usize != s {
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
        Ok(())
    }
}
