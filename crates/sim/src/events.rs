//! Events: effects of one entity, or of a command, on the world.
//!
//! Parallel phases may not touch other entities' rows or change the set of
//! entities. They queue events instead, in per-thread buffers. Phase 6
//! merges the buffers, sorts them by (target ID, source ID, sequence) and
//! applies them in that order, so the result does not depend on how the
//! work was split across threads.
//!
//! Each source numbers its own events from zero every tick, which makes the
//! sort key unique. Commands use [`EntityId::NONE`] as their source and
//! share one sequence, counted in log order.

use crate::math::{Vec2, Vec3};
use crate::projectiles::WeaponRef;
use crate::structure_types::StructureTypeId;
use crate::structures::{Footprint, StructureHandle};
use crate::unit_types::UnitTypeId;
use crate::units::{EntityId, Target, UnitHandle};
use crate::wrecks::WreckHandle;

/// A projectile a weapon fired, for phase 6 to create.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NewProjectile {
    pub owner: u8,
    pub weapon: WeaponRef,
    pub origin: Vec3,
    pub vel: Vec3,
    /// What a homing missile steers towards.
    pub target: Option<Target>,
    /// The unit or structure that fired it.
    pub shooter: Target,
}

/// Who fired a shot that did damage, and where it was when it fired,
/// for return fire and guards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShotFrom {
    pub attacker: Target,
    pub from: Vec2,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EventKind {
    /// Create a unit. The target is [`EntityId::NONE`], so spawns apply
    /// after every event on an existing entity.
    Spawn {
        owner: u8,
        unit_type: UnitTypeId,
        pos: Vec2,
        /// Where the new unit walks to: a factory's rally point.
        rally: Option<Vec2>,
    },
    /// Remove a unit, leaving a wreck. Ignored if the unit is already
    /// gone.
    Death { unit: UnitHandle },
    /// Take health from a unit, or from its personal shield while that is
    /// up; at zero health it dies and leaves a wreck.
    /// Ignored if the unit is already gone. An idle unit that survives
    /// may answer the shot.
    Damage {
        unit: UnitHandle,
        amount: f32,
        by: ShotFrom,
    },
    /// Take health from a unit hit by a crashing aircraft, past any
    /// personal shield; at zero it
    /// dies and leaves a wreck. Ignored if the unit is already gone. A
    /// crash has no shooter, so no unit answers it and no guard responds.
    Crash { unit: UnitHandle, amount: f32 },
    /// Create a projectile. The target is [`EntityId::NONE`], as for
    /// spawns; the source is the shooter.
    SpawnProjectile(NewProjectile),
    /// Create a structure: a construction site, or a finished structure
    /// if `complete`. The target is [`EntityId::NONE`], as for spawns.
    /// Refused if it overlaps another structure or the owner is at the
    /// structure cap. A site placed by an engineer becomes its work.
    PlaceStructure {
        owner: u8,
        stype: StructureTypeId,
        footprint: Footprint,
        complete: bool,
        engineer: Option<UnitHandle>,
    },
    /// Remove a structure without a wreck. With `refund`, its owner gets
    /// back the resources spent on it, up to the storage caps. Ignored if
    /// it is already gone.
    RemoveStructure {
        structure: StructureHandle,
        refund: bool,
    },
    /// Take health from a structure; at zero it is destroyed and leaves a
    /// wreck. Ignored if it is already gone.
    DamageStructure {
        structure: StructureHandle,
        amount: f32,
        by: ShotFrom,
    },
    /// Destroy a structure, leaving a wreck, whatever its health: a
    /// defeated player's base going down. Ignored if it is already gone.
    DestroyStructure { structure: StructureHandle },
    /// Replace a finished site by the unit it assembles, standing in its
    /// middle. The target and the source are the site. Ignored if the site
    /// is already gone.
    Assemble { structure: StructureHandle },
    /// Take health from a shield generator's bubble; at zero the bubble
    /// drops. Ignored if the structure is gone or its bubble is down.
    DamageShield {
        structure: StructureHandle,
        amount: f32,
    },
    /// Remove a wreck whose mass has all been reclaimed.
    RemoveWreck { wreck: WreckHandle },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub target: EntityId,
    pub source: EntityId,
    pub seq: u32,
    pub kind: EventKind,
}

impl Event {
    pub fn sort_key(&self) -> (EntityId, EntityId, u32) {
        (self.target, self.source, self.seq)
    }
}

/// Events queued during a tick, waiting for phase 6.
#[derive(Clone, Debug, Default)]
pub struct EventQueue {
    pub(crate) events: Vec<Event>,
}

impl EventQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Queues one event, from a serial phase.
    pub fn push(&mut self, e: Event) {
        self.events.push(e);
    }

    /// Merges the per-thread buffers a parallel phase produced, in any
    /// order.
    pub fn merge<I: IntoIterator<Item = Vec<Event>>>(&mut self, buffers: I) {
        for mut b in buffers {
            self.events.append(&mut b);
        }
    }

    /// Sorts the queued events by (target, source, sequence) and moves them
    /// into `out`, which is cleared first. The queue keeps its capacity.
    pub fn drain_sorted_into(&mut self, out: &mut Vec<Event>) {
        out.clear();
        out.append(&mut self.events);
        // Keys are unique, so an unstable sort gives one order.
        out.sort_unstable_by_key(Event::sort_key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn death(target: u64, source: u64, seq: u32) -> Event {
        Event {
            target: EntityId(target),
            source: EntityId(source),
            seq,
            kind: EventKind::Death {
                unit: UnitHandle {
                    index: target as u32,
                    generation: 0,
                },
            },
        }
    }

    #[test]
    fn merge_order_does_not_matter() {
        let all = [
            death(3, 1, 0),
            death(1, 2, 1),
            death(1, 2, 0),
            death(1, 0, 5),
            death(2, 9, 0),
            death(3, 0, 0),
        ];
        let mut expected = None;
        // Split the events into buffers at every point, in both orders.
        for split in 0..=all.len() {
            for flip in [false, true] {
                let (a, b) = all.split_at(split);
                let (a, b) = if flip { (b, a) } else { (a, b) };
                let mut q = EventQueue::new();
                q.merge([a.to_vec(), b.to_vec()]);
                let mut out = Vec::new();
                q.drain_sorted_into(&mut out);
                assert!(q.is_empty());
                match &expected {
                    None => expected = Some(out),
                    Some(e) => assert_eq!(&out, e),
                }
            }
        }
        let keys: Vec<_> = expected
            .unwrap()
            .iter()
            .map(|e| (e.target.0, e.source.0, e.seq))
            .collect();
        assert_eq!(
            keys,
            [
                (1, 0, 5),
                (1, 2, 0),
                (1, 2, 1),
                (2, 9, 0),
                (3, 0, 0),
                (3, 1, 0)
            ]
        );
    }
}
