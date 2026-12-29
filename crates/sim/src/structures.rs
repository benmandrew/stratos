//! Dense structure storage with generational handles.
//!
//! Each structure covers a rectangle of navigation cells and blocks it
//! from the moment it is placed, while it is still under construction.
//! Structures have a type, health, build progress, upgrade progress, and
//! for factories and turrets their production and weapon state. As for
//! units, only phase 6 inserts or removes them, in sorted event order.

use crate::hash::StateHasher;
use crate::math::{Vec2, Vec3};
use crate::nav::CELL_M;
use crate::sim::TICK_SECONDS;
use crate::slots::SlotTable;
use crate::structure_types::{ShieldStats, StructureTypeId};
use crate::unit_types::UnitTypeId;
use crate::units::{Combat, EntityId, NO_GROUP, write_combat};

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

    /// The distance from `p` to the nearest point of the rectangle, zero
    /// inside it.
    pub fn distance(&self, p: Vec2) -> f32 {
        let (lo, hi) = self.bounds();
        (p.clamp(lo, hi) - p).length()
    }

    /// Whether two rectangles share a cell.
    pub fn overlaps(&self, o: &Footprint) -> bool {
        self.x0 < o.x0 + o.w
            && o.x0 < self.x0 + self.w
            && self.y0 < o.y0 + o.h
            && o.y0 < self.y0 + self.h
    }
}

/// A factory's production state.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Factory {
    /// The factory group whose queue the factory takes work from, or
    /// [`NO_GROUP`] for structures that are not factories.
    pub group: u32,
    /// The unit being built, if any.
    pub current: Option<UnitTypeId>,
    /// Progress of the current unit, 0 to 1.
    pub progress: f32,
    /// Where new units go. `None`: just outside the factory.
    pub rally: Option<Vec2>,
    /// An upgrade was ordered while the factory was busy; it starts once
    /// the current unit is done.
    pub upgrade_pending: bool,
}

impl Factory {
    pub const NONE: Self = Self {
        group: NO_GROUP,
        current: None,
        progress: 0.0,
        rally: None,
        upgrade_pending: false,
    };
}

/// A shield generator's bubble, per structure, or a unit's personal
/// shield, per unit. Every other structure and unit keeps the default, a
/// shield that is down with no delay.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShieldState {
    /// Health left in the bubble; zero while it is down.
    pub hp: f32,
    /// Ticks until a dropped bubble comes back; zero while it is up or
    /// for structures without one.
    pub down: u16,
}

impl ShieldState {
    /// Whether the bubble absorbs shots.
    pub fn is_up(&self) -> bool {
        self.hp > 0.0
    }

    /// Takes `amount` from a bubble that is up; at zero it drops and
    /// starts to recharge.
    pub(crate) fn absorb(&mut self, amount: f32, def: &ShieldStats) {
        self.hp -= amount;
        if self.hp <= 0.0 {
            self.hp = 0.0;
            self.down = def.recharge_ticks();
        }
    }

    /// One tick of regeneration, or of the recharge while it is down.
    pub(crate) fn recover(&mut self, def: &ShieldStats) {
        if self.down > 0 {
            self.down -= 1;
            if self.down == 0 {
                self.hp = def.restore * def.health;
            }
        } else {
            self.hp = (self.hp + def.regen * TICK_SECONDS).min(def.health);
        }
    }

    /// Whether the state can occur under `def`.
    pub(crate) fn fits(&self, def: &ShieldStats) -> bool {
        self.hp.is_finite()
            && (0.0..=def.health).contains(&self.hp)
            && self.down <= def.recharge_ticks()
            && (self.down == 0 || self.hp == 0.0)
    }
}

/// Initial values for a new structure.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct NewStructure {
    pub id: EntityId,
    pub owner: u8,
    pub stype: StructureTypeId,
    pub footprint: Footprint,
    /// Ground height under the structure.
    pub z: f32,
    /// Build progress, 0 for a new construction site or 1 for a debug
    /// placement.
    pub build: f32,
    pub health: f32,
    pub group: u32,
}

/// Structure-of-arrays structure storage.
#[derive(Clone, Debug, Default)]
pub struct Structures {
    pub(crate) id: Vec<EntityId>,
    pub(crate) slot: Vec<u32>,
    pub(crate) owner: Vec<u8>,
    pub(crate) footprint: Vec<Footprint>,
    pub(crate) stype: Vec<StructureTypeId>,
    /// The highest ground under the footprint; the box sits on it.
    pub(crate) z: Vec<f32>,
    pub(crate) health: Vec<f32>,
    /// Build progress, 0 to 1. A structure works once it reaches 1.
    pub(crate) build: Vec<f32>,
    /// Progress of an upgrade under way, 0 to 1.
    pub(crate) upgrade: Vec<Option<f32>>,
    pub(crate) factory: Vec<Factory>,
    pub(crate) combat: Vec<Combat>,
    /// Shield generators' bubbles.
    pub(crate) shield: Vec<ShieldState>,
    pub(crate) slots: SlotTable,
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

    pub fn types(&self) -> &[StructureTypeId] {
        &self.stype
    }

    pub fn heights(&self) -> &[f32] {
        &self.z
    }

    pub fn health(&self) -> &[f32] {
        &self.health
    }

    /// Build progress of each structure, 0 to 1.
    pub fn build_progress(&self) -> &[f32] {
        &self.build
    }

    /// Upgrade progress of each structure, if one is under way.
    pub fn upgrades(&self) -> &[Option<f32>] {
        &self.upgrade
    }

    pub fn factories(&self) -> &[Factory] {
        &self.factory
    }

    pub fn combat(&self) -> &[Combat] {
        &self.combat
    }

    /// Each structure's shield bubble; the default for structures without
    /// one.
    pub fn shields(&self) -> &[ShieldState] {
        &self.shield
    }

    /// The centre of a shield generator's bubble: the footprint centre, at
    /// ground height.
    pub fn shield_centre(&self, i: usize) -> Vec3 {
        self.footprint[i].centre().extend(self.z[i])
    }

    /// Whether the structure in row `i` is built.
    pub fn is_complete(&self, i: usize) -> bool {
        self.build[i] >= 1.0
    }

    /// The structure's box: footprint by its height, on the ground.
    pub fn bounds3(&self, i: usize) -> (Vec3, Vec3) {
        let (lo, hi) = self.footprint[i].bounds();
        let z = self.z[i];
        (lo.extend(z), hi.extend(z + self.stype[i].def().height))
    }

    /// The point weapons aim at: the box centre.
    pub fn aim_point(&self, i: usize) -> Vec3 {
        let c = self.footprint[i].centre();
        c.extend(self.z[i] + 0.5 * self.stype[i].def().height)
    }

    pub(crate) fn insert(&mut self, s: NewStructure) -> StructureHandle {
        let (index, generation) = self.slots.insert(self.len());
        self.id.push(s.id);
        self.slot.push(index);
        self.owner.push(s.owner);
        self.footprint.push(s.footprint);
        self.stype.push(s.stype);
        self.z.push(s.z);
        self.health.push(s.health);
        self.build.push(s.build);
        self.upgrade.push(None);
        let mut f = Factory::NONE;
        f.group = s.group;
        self.factory.push(f);
        self.combat.push(Combat::default());
        // A new shield charges for its full delay before it comes up.
        let shield = match s.stype.def().shield {
            Some(sh) => ShieldState {
                hp: 0.0,
                down: sh.recharge_ticks(),
            },
            None => ShieldState::default(),
        };
        self.shield.push(shield);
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
        self.stype.swap_remove(i);
        self.z.swap_remove(i);
        self.health.swap_remove(i);
        self.build.swap_remove(i);
        self.upgrade.swap_remove(i);
        self.factory.swap_remove(i);
        self.combat.swap_remove(i);
        self.shield.swap_remove(i);
        if i < self.len() {
            self.slots.repoint(self.slot[i], i);
        }
        Some(fp)
    }

    pub(crate) fn hash_into(&self, h: &mut StateHasher) {
        h.write_column(&self.id, |h, id| h.write_u64(id.0));
        h.write_column(&self.slot, |h, &s| h.write_u32(s));
        h.write_column(&self.owner, |h, &o| h.write_u8(o));
        h.write_column(&self.footprint, |h, f| {
            h.write_u32x2(f.x0, f.y0);
            h.write_u32x2(f.w, f.h);
        });
        h.write_column(&self.stype, |h, t| h.write_u8(t.0));
        h.write_column(&self.z, |h, &v| h.write_f32(v));
        h.write_column(&self.health, |h, &v| h.write_f32(v));
        h.write_column(&self.build, |h, &v| h.write_f32(v));
        h.write_column(&self.upgrade, |h, u| match u {
            None => h.write_u64(u64::MAX),
            Some(p) => h.write_f32(*p),
        });
        h.write_column(&self.factory, |h, f| {
            h.write_u32x2(f.group, f.current.map_or(u32::MAX, |t| u32::from(t.0)));
            h.write_f32x2(f.progress, f32::from(u8::from(f.upgrade_pending)));
            match f.rally {
                None => h.write_u64(u64::MAX),
                Some(r) => h.write_f32x2(r.x, r.y),
            }
        });
        h.write_column(&self.combat, write_combat);
        h.write_column(&self.shield, |h, s| {
            h.write_u32x2(s.hp.to_bits(), u32::from(s.down));
        });
        self.slots.hash_into(h);
    }

    pub fn check_invariants(&self) -> Result<(), String> {
        let n = self.len();
        let lens = [
            self.slot.len(),
            self.owner.len(),
            self.footprint.len(),
            self.stype.len(),
            self.z.len(),
            self.health.len(),
            self.build.len(),
            self.upgrade.len(),
            self.factory.len(),
            self.combat.len(),
            self.shield.len(),
        ];
        if lens.iter().any(|&l| l != n) {
            return Err(format!("structure column lengths {lens:?} differ from {n}"));
        }
        for i in 0..n {
            let Some(t) = self.stype[i].get() else {
                return Err(format!("structure {i} has unknown type"));
            };
            let b = self.build[i];
            if !(0.0..=1.0).contains(&b) {
                return Err(format!("structure {i} has build progress {b}"));
            }
            let hp = self.health[i];
            if !(hp > 0.0 && hp <= t.health) {
                return Err(format!(
                    "structure {i} ({}) has health {hp} of {}",
                    t.name, t.health
                ));
            }
            if let Some(u) = self.upgrade[i]
                && (!(0.0..=1.0).contains(&u) || t.upgrade_to.is_none() || b < 1.0)
            {
                return Err(format!("structure {i} ({}) has upgrade {u}", t.name));
            }
            let f = &self.factory[i];
            if t.kind.is_factory() != (f.group != NO_GROUP) {
                return Err(format!(
                    "structure {i} ({}) has factory group {}",
                    t.name, f.group
                ));
            }
            if !(0.0..=1.0).contains(&f.progress) {
                return Err(format!("factory {i} progress {}", f.progress));
            }
            if let Some(u) = f.current {
                let ut = u.def();
                if t.kind.builds() != Some(ut.layer) || ut.tier > t.tier {
                    return Err(format!("factory {i} ({}) builds {}", t.name, ut.name));
                }
            }
            if t.weapons.is_empty() && self.combat[i] != Combat::default() {
                return Err(format!("structure {i} ({}) has weapon state", t.name));
            }
            let sh = self.shield[i];
            match t.shield {
                None if sh != ShieldState::default() => {
                    return Err(format!("structure {i} ({}) has a shield", t.name));
                }
                Some(def) if !sh.fits(&def) || (b < 1.0 && sh.is_up()) => {
                    return Err(format!("structure {i} ({}) has shield {sh:?}", t.name));
                }
                _ => {}
            }
            if !self.z[i].is_finite() {
                return Err(format!("structure {i} at height {}", self.z[i]));
            }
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
        let new = |id, owner, footprint| NewStructure {
            id: EntityId(id),
            owner,
            stype: StructureTypeId::BLOCK,
            footprint,
            z: 0.0,
            build: 1.0,
            health: 1.0,
            group: NO_GROUP,
        };
        let a = s.insert(new(0, 0, fp(0)));
        let b = s.insert(new(1, 1, fp(5)));
        assert_eq!(s.remove(a), Some(fp(0)));
        assert_eq!(s.remove(a), None);
        assert_eq!(s.dense_index(b), Some(0));
        let c = s.insert(new(2, 0, fp(9)));
        assert_eq!(c.index, a.index);
        assert_ne!(c.generation, a.generation);
        s.check_invariants().unwrap();
        assert!(fp(0).contains_cell(1, 2));
        assert!(!fp(0).contains_cell(2, 2));
        assert_eq!(fp(0).centre(), Vec2::new(10.0, 15.0));
        assert_eq!(fp(0).distance(Vec2::new(10.0, 10.0)), 0.0);
        assert_eq!(fp(0).distance(Vec2::new(23.0, 34.0)), 5.0);
        assert!(fp(0).overlaps(&fp(1)) && !fp(0).overlaps(&fp(2)));
    }
}
