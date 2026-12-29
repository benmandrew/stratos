//! Factory groups: factories that share one production queue.
//!
//! Every factory belongs to exactly one group. A new factory starts in a
//! group of its own; the player can merge factories into one group, add
//! them to another group, or split them out again. Each tick, phase 7
//! hands the front items of each group's queue to the group's idle
//! factories: the lowest tier that can build the item, then the lowest
//! entity ID. A factory that is under construction, upgrading or busy
//! takes nothing. With `repeat` on, a taken item goes back on the end of
//! the queue. Groups that no factory refers to are dropped in phase 6.

use crate::hash::StateHasher;
use crate::unit_types::UnitTypeId;

/// Most items one group's queue holds.
pub const MAX_QUEUE: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FactoryGroup {
    pub id: u32,
    pub owner: u8,
    /// Units still to build, front first.
    pub queue: Vec<UnitTypeId>,
    /// Whether taken items go back on the end of the queue.
    pub repeat: bool,
    /// The highest tier the group's units fuse to at the rally point, or
    /// 0 if they do not; see [`crate::brood`].
    pub auto_fuse: u8,
}

/// All live factory groups, sorted by ID.
#[derive(Clone, Debug, Default)]
pub struct FactoryGroups {
    pub(crate) list: Vec<FactoryGroup>,
    pub(crate) next_id: u32,
}

impl FactoryGroups {
    pub fn as_slice(&self) -> &[FactoryGroup] {
        &self.list
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn get(&self, id: u32) -> Option<&FactoryGroup> {
        let i = self.list.binary_search_by_key(&id, |g| g.id).ok()?;
        Some(&self.list[i])
    }

    pub(crate) fn get_mut(&mut self, id: u32) -> Option<&mut FactoryGroup> {
        let i = self.list.binary_search_by_key(&id, |g| g.id).ok()?;
        Some(&mut self.list[i])
    }

    /// Adds an empty group with the next ID, which sorts after every
    /// other.
    pub(crate) fn push(&mut self, owner: u8) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.list.push(FactoryGroup {
            id,
            owner,
            queue: Vec::new(),
            repeat: false,
            auto_fuse: 0,
        });
        id
    }

    /// Keeps only the groups for which `live` holds, by position.
    pub(crate) fn retain_live(&mut self, live: &[bool]) {
        let mut k = 0;
        self.list.retain(|_| {
            k += 1;
            live[k - 1]
        });
    }

    pub(crate) fn hash_into(&self, h: &mut StateHasher) {
        h.write_u32(self.next_id);
        h.write_u64(self.list.len() as u64);
        for g in &self.list {
            h.write_u32x2(g.id, u32::from(g.owner));
            h.write_u32x2(
                g.queue.len() as u32,
                u32::from(g.repeat) | u32::from(g.auto_fuse) << 1,
            );
            h.write_column(&g.queue, |h, t| h.write_u8(t.0));
        }
    }

    pub fn check_invariants(&self) -> Result<(), String> {
        if self.list.windows(2).any(|w| w[0].id >= w[1].id) {
            return Err("factory groups are not sorted by ID".into());
        }
        for g in &self.list {
            if g.id >= self.next_id {
                return Err(format!("factory group {} not yet issued", g.id));
            }
            if g.queue.len() > MAX_QUEUE {
                return Err(format!("factory group {} queues {}", g.id, g.queue.len()));
            }
            if g.queue.iter().any(|t| t.get().is_none()) {
                return Err(format!("factory group {} queues an unknown type", g.id));
            }
        }
        Ok(())
    }
}
