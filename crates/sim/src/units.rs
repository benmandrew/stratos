//! Dense unit storage with generational handles.
//!
//! Unit components live in parallel arrays (structure-of-arrays), one row per
//! live unit. Handles reach a row through a sparse slot table: each slot
//! holds a generation and the dense row it points at. Removal is
//! swap-remove, which moves the last row into the gap and repoints that
//! row's slot. Removing a unit bumps its slot's generation, so old handles
//! to it stop resolving. Only phase 6 inserts or removes units, in sorted
//! event order, so the dense order is deterministic.

use crate::engineers::Work;
use crate::hash::StateHasher;
use crate::math::{Vec2, Vec3};
use crate::slots::SlotTable;
use crate::structures::{ShieldState, StructureHandle};
use crate::transports::Passenger;
use crate::unit_types::{MAX_WEAPONS, STALL_SHARE, UnitTypeId};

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

/// Something weapons can aim at and engineers can repair: a unit or a
/// structure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target {
    Unit(UnitHandle),
    Structure(StructureHandle),
}

impl Target {
    pub fn unit(self) -> Option<UnitHandle> {
        match self {
            Self::Unit(h) => Some(h),
            Self::Structure(_) => None,
        }
    }

    pub fn structure(self) -> Option<StructureHandle> {
        match self {
            Self::Unit(_) => None,
            Self::Structure(h) => Some(h),
        }
    }
}

/// Initial values for a new unit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NewUnit {
    pub id: EntityId,
    pub owner: u8,
    pub unit_type: UnitTypeId,
    pub pos: Vec3,
    pub heading: f32,
}

/// "No group".
pub const NO_GROUP: u32 = u32::MAX;
/// "No route yet".
pub const NO_ROUTE: u16 = u16::MAX;

/// Movement bookkeeping for one unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveState {
    /// The group of the unit's current move order, or [`NO_GROUP`].
    pub group: u32,
    /// Index into the group's routes, or [`NO_ROUTE`].
    pub route: u16,
    /// The route step the unit is on.
    pub step: u16,
    /// [`move_flags`] bits.
    pub flags: u8,
    /// Ticks in a row with little movement.
    pub stuck: u16,
}

impl MoveState {
    pub const IDLE: Self = Self {
        group: NO_GROUP,
        route: NO_ROUTE,
        step: 0,
        flags: 0,
        stuck: 0,
    };

    pub fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }
}

/// What a unit does about enemies while it carries out its move order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    /// Move, firing at will on the way. Also the state of an idle unit.
    #[default]
    Move,
    /// Move, but stop to fight enemies met on the way, then go on.
    AttackMove,
    /// Close in on one enemy unit or structure and fire at it.
    Attack(Target),
    /// Stay by one of the player's own units or structures and fight
    /// enemies that come near it or attack it, as attack-move does.
    Guard(Target),
}

/// An aircraft's fight on an attack-move, a patrol or while it guards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fight {
    /// What it fights, or `None` while it flies back to its route.
    pub target: Option<Target>,
    /// Where it left its route.
    pub from: Vec2,
}

/// One weapon's state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WeaponState {
    /// The unit or structure the weapon aims at, if any.
    pub target: Option<Target>,
    /// Ticks until the weapon can fire again.
    pub reload: u16,
    /// Ticks of a sustained beam still to come.
    pub beam: u16,
}

/// A unit's combat state: one entry per weapon of its type, unused
/// entries left at their default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Combat {
    pub weapons: [WeaponState; MAX_WEAPONS],
    /// Set in phase 2 when the unit has something to shoot at: under an
    /// attack order, its ordered target in range and, for weapons that
    /// need one, with a line of fire; otherwise any target.
    /// Land units on attack-move or attack orders stop while engaged.
    pub engaged: bool,
}

impl Combat {
    /// Drops every target, so that the weapons only reload.
    pub(crate) fn hold(&mut self) {
        for w in &mut self.weapons {
            w.target = None;
            w.beam = 0;
        }
        self.engaged = false;
    }
}

/// Bits of [`MoveState::flags`].
pub mod move_flags {
    /// The unit needs a route from where it stands. Phase 2 plans one.
    pub const NEED_ROUTE: u8 = 1;
    /// The unit has a clear straight line to its slot and steers along it,
    /// without flow fields.
    pub const DIRECT: u8 = 2;
    /// Phase 2 checks the straight line to the slot.
    pub const CHECK_LINE: u8 = 4;
    /// The unit has reached its slot and waits there, still in its
    /// group, for the group's next waypoint or for what it guards. Its
    /// target is `None`, so it counts as standing still.
    pub const WAITING: u8 = 8;
    /// The aircraft sets down at its slot and hovers there, a transport
    /// loading or unloading. It does not arrive, so it stays in its
    /// group, and keeps its target while it is down.
    pub const LAND: u8 = 16;
    /// A fixed-wing aircraft has passed its target and flies on, straight,
    /// before it turns back for another pass.
    pub const EXTEND: u8 = 32;
    /// The unit is fusing: it holds its fire. Set with [`WAITING`].
    pub const FUSING: u8 = 64;
}

/// Structure-of-arrays unit storage.
#[derive(Clone, Debug, Default)]
pub struct Units {
    // Dense columns, one row per live unit.
    pub(crate) id: Vec<EntityId>,
    /// Slot index of each row, used to repoint slots on swap-remove.
    pub(crate) slot: Vec<u32>,
    pub(crate) pos: Vec<Vec3>,
    /// Position at the start of the last tick, for client interpolation.
    pub(crate) prev_pos: Vec<Vec3>,
    /// Facing, in radians counter-clockwise from +x (east).
    pub(crate) heading: Vec<f32>,
    /// Velocity over the last tick, in metres per second. An aircraft
    /// flies on from it: a fixed-wing aircraft along its heading, a
    /// hovering one in any direction.
    pub(crate) vel: Vec<Vec3>,
    /// How fast the heading turns, in radians per second, counter-
    /// clockwise. Only aircraft use it: a roll rate limits how fast it
    /// changes.
    pub(crate) yaw_rate: Vec<f32>,
    /// The point of the current move order, or `None` when idle.
    pub(crate) target: Vec<Option<Vec2>>,
    /// Where the unit is going: its formation slot while it has a move
    /// order. Idle aircraft circle round it.
    pub(crate) dest: Vec<Vec2>,
    pub(crate) owner: Vec<u8>,
    pub(crate) unit_type: Vec<UnitTypeId>,
    pub(crate) mv: Vec<MoveState>,
    pub(crate) health: Vec<f32>,
    pub(crate) order: Vec<Order>,
    pub(crate) combat: Vec<Combat>,
    /// Armed aircraft's fights on the way; `None` for other units.
    pub(crate) fight: Vec<Option<Fight>>,
    /// Engineers' jobs; empty for other types.
    pub(crate) work: Vec<Work>,
    /// Personal shields; the default for types without one.
    pub(crate) shield: Vec<ShieldState>,

    // Sparse indirection.
    pub(crate) slots: SlotTable,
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
        self.slots.resolve(h.index, h.generation)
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
            generation: self.slots.generation(index),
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

    /// Each unit's velocity over the last tick, in metres per second.
    pub fn velocities(&self) -> &[Vec3] {
        &self.vel
    }

    /// Each unit's turn rate, in radians per second, counter-clockwise;
    /// zero for land units.
    pub fn yaw_rates(&self) -> &[f32] {
        &self.yaw_rate
    }

    pub fn targets(&self) -> &[Option<Vec2>] {
        &self.target
    }

    /// Each unit's destination: its formation slot, or for an idle
    /// aircraft the point it circles.
    pub fn destinations(&self) -> &[Vec2] {
        &self.dest
    }

    pub fn owners(&self) -> &[u8] {
        &self.owner
    }

    pub fn types(&self) -> &[UnitTypeId] {
        &self.unit_type
    }

    pub fn move_states(&self) -> &[MoveState] {
        &self.mv
    }

    pub fn health(&self) -> &[f32] {
        &self.health
    }

    pub fn orders(&self) -> &[Order] {
        &self.order
    }

    pub fn combat(&self) -> &[Combat] {
        &self.combat
    }

    /// Aircraft's fights on an attack-move, a patrol or while they guard.
    pub fn fights(&self) -> &[Option<Fight>] {
        &self.fight
    }

    /// Personal shields; the default for types without one.
    pub fn shields(&self) -> &[ShieldState] {
        &self.shield
    }

    /// Engineers' job queues and current work.
    pub fn work(&self) -> &[Work] {
        &self.work
    }

    /// Appends a unit and returns its handle. Reuses the most recently
    /// freed slot, if any.
    pub(crate) fn insert(&mut self, u: NewUnit) -> UnitHandle {
        let (index, generation) = self.slots.insert(self.len());
        self.push_row(index, u);
        UnitHandle { index, generation }
    }

    /// Appends the columns of a new row whose slot is `index`.
    fn push_row(&mut self, index: u32, u: NewUnit) {
        self.id.push(u.id);
        self.slot.push(index);
        self.pos.push(u.pos);
        self.prev_pos.push(u.pos);
        self.heading.push(u.heading);
        // A fixed-wing aircraft leaves its factory at its stall speed.
        let t = u.unit_type.def();
        let speed = if t.wing().is_some() {
            t.max_speed * STALL_SHARE
        } else {
            0.0
        };
        let (s, c) = (libm::sinf(u.heading), libm::cosf(u.heading));
        self.vel.push(Vec3::new(c * speed, s * speed, 0.0));
        self.yaw_rate.push(0.0);
        self.target.push(None);
        self.dest.push(u.pos.xy());
        self.owner.push(u.owner);
        self.unit_type.push(u.unit_type);
        self.mv.push(MoveState::IDLE);
        self.health.push(u.unit_type.def().health);
        self.order.push(Order::Move);
        self.combat.push(Combat::default());
        self.fight.push(None);
        self.work.push(Work::default());
        // A personal shield starts up and full.
        self.shield.push(ShieldState {
            hp: t.shield.map_or(0.0, |s| s.health),
            down: 0,
        });
    }

    /// Takes a unit off the map into a transport: removes its row but
    /// parks its slot, so its handle stops resolving until
    /// [`unpark`](Self::unpark) brings it back. Its orders, jobs and
    /// weapon state are dropped. Returns `None` for a handle that does not
    /// resolve.
    pub(crate) fn park(&mut self, h: UnitHandle) -> Option<Passenger> {
        let i = self.dense_index(h)?;
        let p = Passenger {
            id: self.id[i],
            handle: h,
            unit_type: self.unit_type[i],
            health: self.health[i],
        };
        self.slots.park(h.index);
        self.remove_row(i);
        Some(p)
    }

    /// Puts a carried unit back on the map at `pos`, facing `heading`,
    /// idle, under its old handle and ID.
    pub(crate) fn unpark(&mut self, p: &Passenger, owner: u8, pos: Vec3, heading: f32) {
        let i = self.len();
        self.slots.unpark(p.handle.index, i);
        self.push_row(
            p.handle.index,
            NewUnit {
                id: p.id,
                owner,
                unit_type: p.unit_type,
                pos,
                heading,
            },
        );
        self.health[i] = p.health;
    }

    /// Frees the parked slot of a carried unit that died.
    pub(crate) fn free_parked(&mut self, h: UnitHandle) {
        if self.slots.is_parked(h.index, h.generation) {
            self.slots.remove(h.index);
        }
    }

    /// Whether a handle names a unit carried by a transport.
    pub fn is_parked(&self, h: UnitHandle) -> bool {
        self.slots.is_parked(h.index, h.generation)
    }

    /// Drops unit `i`'s move order, so it stands where it is: no target,
    /// no group and a plain move order. Aircraft circle round where they
    /// are.
    pub(crate) fn clear_order(&mut self, i: usize) {
        self.target[i] = None;
        self.mv[i] = MoveState::IDLE;
        self.order[i] = Order::Move;
        self.dest[i] = self.pos[i].xy();
        self.combat[i].engaged = false;
        self.fight[i] = None;
    }

    /// Removes a unit by swap-remove. Returns `false` if the handle does not
    /// resolve.
    pub(crate) fn remove(&mut self, h: UnitHandle) -> bool {
        let Some(i) = self.dense_index(h) else {
            return false;
        };
        self.slots.remove(h.index);
        self.remove_row(i);
        true
    }

    /// Swap-removes row `i`'s columns. Its slot was freed or parked.
    fn remove_row(&mut self, i: usize) {
        self.id.swap_remove(i);
        self.slot.swap_remove(i);
        self.pos.swap_remove(i);
        self.prev_pos.swap_remove(i);
        self.heading.swap_remove(i);
        self.vel.swap_remove(i);
        self.yaw_rate.swap_remove(i);
        self.target.swap_remove(i);
        self.dest.swap_remove(i);
        self.owner.swap_remove(i);
        self.unit_type.swap_remove(i);
        self.mv.swap_remove(i);
        self.health.swap_remove(i);
        self.order.swap_remove(i);
        self.combat.swap_remove(i);
        self.fight.swap_remove(i);
        self.work.swap_remove(i);
        self.shield.swap_remove(i);
        if i < self.len() {
            // The former last row now sits at `i`.
            self.slots.repoint(self.slot[i], i);
        }
    }

    /// Writes each column in chunks, then the slot table and free list.
    pub(crate) fn hash_into(&self, h: &mut StateHasher) {
        h.write_u64(self.len() as u64);
        h.write_column(&self.id, |h, id| h.write_u64(id.0));
        h.write_column(&self.slot, |h, &s| h.write_u32(s));
        h.write_column(&self.pos, write_vec3);
        h.write_column(&self.prev_pos, write_vec3);
        h.write_column(&self.heading, |h, &v| h.write_f32(v));
        h.write_column(&self.vel, write_vec3);
        h.write_column(&self.yaw_rate, |h, &v| h.write_f32(v));
        h.write_column(&self.target, |h, t| match t {
            None => h.write_u64(u64::MAX),
            Some(t) => h.write_f32x2(t.x, t.y),
        });
        h.write_column(&self.dest, |h, d| h.write_f32x2(d.x, d.y));
        h.write_column(&self.owner, |h, &o| h.write_u8(o));
        h.write_column(&self.unit_type, |h, t| h.write_u8(t.0));
        h.write_column(&self.mv, |h, m| {
            h.write_u32x2(m.group, u32::from(m.route) | u32::from(m.step) << 16);
            h.write_u32x2(u32::from(m.flags), u32::from(m.stuck));
        });
        h.write_column(&self.health, |h, &v| h.write_f32(v));
        h.write_column(&self.order, |h, o| match o {
            Order::Move => h.write_u8(0),
            Order::AttackMove => h.write_u8(1),
            Order::Attack(t) => {
                h.write_u8(2);
                write_target(h, Some(*t));
            }
            Order::Guard(t) => {
                h.write_u8(3);
                write_target(h, Some(*t));
            }
        });
        h.write_column(&self.combat, write_combat);
        h.write_column(&self.fight, |h, f| match f {
            None => h.write_u64(u64::MAX),
            Some(f) => {
                h.write_u8(1);
                write_target(h, f.target);
                h.write_f32x2(f.from.x, f.from.y);
            }
        });
        h.write_column(&self.work, |h, w| w.hash_into(h));
        h.write_column(&self.shield, |h, s| {
            h.write_u32x2(s.hp.to_bits(), u32::from(s.down));
        });
        self.slots.hash_into(h);
    }

    /// Checks that the columns and the slot table agree.
    pub fn check_invariants(&self) -> Result<(), String> {
        let n = self.len();
        let lens = [
            self.slot.len(),
            self.pos.len(),
            self.prev_pos.len(),
            self.heading.len(),
            self.vel.len(),
            self.yaw_rate.len(),
            self.target.len(),
            self.dest.len(),
            self.owner.len(),
            self.unit_type.len(),
            self.mv.len(),
            self.health.len(),
            self.order.len(),
            self.combat.len(),
            self.fight.len(),
            self.work.len(),
            self.shield.len(),
        ];
        if lens.iter().any(|&l| l != n) {
            return Err(format!("column lengths {lens:?} differ from {n}"));
        }
        self.slots.check(&self.slot)?;
        let mut ids = self.id.clone();
        ids.sort_unstable();
        if ids.windows(2).any(|w| w[0] == w[1]) {
            return Err("duplicate entity ID".into());
        }
        if let Some(i) = self.unit_type.iter().position(|t| t.get().is_none()) {
            return Err(format!("row {i} has unknown type {:?}", self.unit_type[i]));
        }
        for (i, sh) in self.shield.iter().enumerate() {
            let ok = match self.unit_type[i].def().shield {
                None => *sh == ShieldState::default(),
                Some(def) => sh.fits(&def),
            };
            if !ok {
                return Err(format!("row {i} has personal shield {sh:?}"));
            }
        }
        Ok(())
    }
}

pub(crate) fn write_vec3(h: &mut StateHasher, v: &Vec3) {
    h.write_f32x2(v.x, v.y);
    h.write_f32(v.z);
}

/// Writes an optional target: a tag word, then the handle.
pub(crate) fn write_target(h: &mut StateHasher, t: Option<Target>) {
    match t {
        None => h.write_u64(u64::MAX),
        Some(Target::Unit(u)) => {
            h.write_u8(0);
            h.write_u32x2(u.index, u.generation);
        }
        Some(Target::Structure(s)) => {
            h.write_u8(1);
            h.write_u32x2(s.index, s.generation);
        }
    }
}

pub(crate) fn write_combat(h: &mut StateHasher, c: &Combat) {
    for w in &c.weapons {
        write_target(h, w.target);
        h.write_u32x2(u32::from(w.reload), u32::from(w.beam));
    }
    h.write_u8(u8::from(c.engaged));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(id: u64) -> NewUnit {
        NewUnit {
            id: EntityId(id),
            owner: 0,
            unit_type: UnitTypeId::LIGHT_TANK,
            pos: Vec3::new(id as f32, 0.0, 0.0),
            heading: 0.0,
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
