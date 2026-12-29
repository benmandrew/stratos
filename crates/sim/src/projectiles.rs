//! Projectiles: dense storage and phase 5, flight and hit tests.
//!
//! Projectiles are created in phase 6 from the shots of phase 4, so a shot
//! first moves in the next tick's phase 5. Direct shots, shells and bombs
//! follow analytic paths from their launch point, `origin + vel·t` plus
//! gravity for shells and bombs, so no error builds up. Homing missiles
//! integrate their velocity each tick, turning at most their turn rate
//! towards their target. Each tick a projectile's path segment is swept
//! against enemy units' bounding spheres and structures' boxes, through
//! the spatial grids, and against the terrain. The first hit ends the
//! projectile and queues its damage: on what it hit, or on every enemy in
//! its blast radius.
//! Projectiles that leave the map or outlive their weapon's reach vanish.
//!
//! Nothing refers to a projectile, so the storage has no handles. Phase 5
//! lists the rows that finished; phase 6 removes them with an
//! order-keeping compaction, then appends new projectiles in event order.

use rayon::prelude::*;

use crate::combat::{Impact, StructView, World};
use crate::events::{Event, NewProjectile, ShotFrom};
use crate::hash::StateHasher;
use crate::math::Vec3;
use crate::sim::{Sim, TICK_RATE_HZ, TICK_SECONDS};
use crate::structure_types::StructureTypeId;
use crate::unit_types::{GRAVITY, Layer, UnitTypeId, Weapon, WeaponKind};
use crate::units::{EntityId, Target, Units, write_target, write_vec3};

/// Shells and bombs vanish after this many ticks, if they have hit
/// nothing.
pub const MAX_FALL_TICKS: u16 = 60 * TICK_RATE_HZ as u16;

/// Direct shots fly this multiple of their range before they vanish;
/// missiles, which turn, twice that.
const DIRECT_REACH: f32 = 1.3;
const HOMING_REACH: f32 = 2.0;

/// Rows per `rayon` task.
const MIN_LEN: usize = 512;

/// The kind of shooter whose weapon table holds a weapon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeaponSource {
    Unit(UnitTypeId),
    Structure(StructureTypeId),
}

impl WeaponSource {
    /// The shooter's weapons, or `None` for an unknown type.
    pub fn weapons(self) -> Option<&'static [Weapon]> {
        match self {
            Self::Unit(t) => t.get().map(|d| d.weapons),
            Self::Structure(t) => t.get().map(|d| d.weapons),
        }
    }

    /// Whether the shooter is an aircraft.
    pub fn in_air(self) -> bool {
        matches!(self, Self::Unit(t) if t.get().is_some_and(|d| d.layer == Layer::Air))
    }

    fn hash_key(self) -> u32 {
        match self {
            Self::Unit(t) => u32::from(t.0),
            Self::Structure(t) => 0x100 | u32::from(t.0),
        }
    }
}

/// The weapon that fired a projectile: the shooter's type and the slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WeaponRef {
    pub source: WeaponSource,
    pub slot: u8,
}

impl WeaponRef {
    pub fn get(self) -> Option<&'static Weapon> {
        self.source.weapons()?.get(usize::from(self.slot))
    }

    pub fn def(self) -> &'static Weapon {
        self.get().expect("unknown weapon")
    }
}

/// How many ticks a weapon's projectiles live at most.
pub fn lifetime_ticks(w: &Weapon) -> u16 {
    let reach = match w.kind {
        WeaponKind::Direct => DIRECT_REACH,
        WeaponKind::Homing { .. } => HOMING_REACH,
        _ => return MAX_FALL_TICKS,
    };
    let secs = w.range * reach / w.speed;
    ((secs * TICK_RATE_HZ as f32) as u16 + 1).min(MAX_FALL_TICKS)
}

/// Structure-of-arrays projectile storage.
#[derive(Clone, Debug, Default)]
pub struct Projectiles {
    pub(crate) id: Vec<EntityId>,
    pub(crate) owner: Vec<u8>,
    pub(crate) weapon: Vec<WeaponRef>,
    /// Launch point.
    pub(crate) origin: Vec<Vec3>,
    /// Launch velocity; for homing missiles, the current velocity.
    pub(crate) vel: Vec<Vec3>,
    pub(crate) pos: Vec<Vec3>,
    /// Position at the start of the last tick, for client interpolation.
    pub(crate) prev_pos: Vec<Vec3>,
    /// Ticks flown.
    pub(crate) age: Vec<u16>,
    /// What a homing missile steers towards.
    pub(crate) target: Vec<Option<Target>>,
    /// The unit or structure that fired it; the handle goes stale if the
    /// shooter dies.
    pub(crate) shooter: Vec<Target>,
}

impl Projectiles {
    pub fn len(&self) -> usize {
        self.id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.id.is_empty()
    }

    pub fn ids(&self) -> &[EntityId] {
        &self.id
    }

    pub fn owners(&self) -> &[u8] {
        &self.owner
    }

    pub fn weapons(&self) -> &[WeaponRef] {
        &self.weapon
    }

    pub fn positions(&self) -> &[Vec3] {
        &self.pos
    }

    pub fn prev_positions(&self) -> &[Vec3] {
        &self.prev_pos
    }

    /// Launch velocities; for homing missiles, current velocities.
    pub fn velocities(&self) -> &[Vec3] {
        &self.vel
    }

    pub fn targets(&self) -> &[Option<Target>] {
        &self.target
    }

    pub fn ages(&self) -> &[u16] {
        &self.age
    }

    pub(crate) fn push(&mut self, id: EntityId, p: &NewProjectile) {
        self.id.push(id);
        self.owner.push(p.owner);
        self.weapon.push(p.weapon);
        self.origin.push(p.origin);
        self.vel.push(p.vel);
        self.pos.push(p.origin);
        self.prev_pos.push(p.origin);
        self.age.push(0);
        self.target.push(p.target);
        self.shooter.push(p.shooter);
    }

    /// Removes the given rows, which must be sorted and distinct, keeping
    /// the order of the rest.
    pub(crate) fn remove_sorted(&mut self, rows: &[u32]) {
        if rows.is_empty() {
            return;
        }
        let n = self.len();
        let mut keep = vec![true; n];
        for &r in rows {
            keep[r as usize] = false;
        }
        fn retain<T>(v: &mut Vec<T>, keep: &[bool]) {
            let mut k = 0;
            v.retain(|_| {
                k += 1;
                keep[k - 1]
            });
        }
        retain(&mut self.id, &keep);
        retain(&mut self.owner, &keep);
        retain(&mut self.weapon, &keep);
        retain(&mut self.origin, &keep);
        retain(&mut self.vel, &keep);
        retain(&mut self.pos, &keep);
        retain(&mut self.prev_pos, &keep);
        retain(&mut self.age, &keep);
        retain(&mut self.target, &keep);
        retain(&mut self.shooter, &keep);
    }

    pub(crate) fn hash_into(&self, h: &mut StateHasher) {
        h.write_column(&self.id, |h, id| h.write_u64(id.0));
        h.write_column(&self.owner, |h, &o| h.write_u8(o));
        h.write_column(&self.weapon, |h, w| {
            h.write_u32x2(w.source.hash_key(), u32::from(w.slot));
        });
        h.write_column(&self.origin, write_vec3);
        h.write_column(&self.vel, write_vec3);
        h.write_column(&self.pos, write_vec3);
        h.write_column(&self.prev_pos, write_vec3);
        h.write_column(&self.age, |h, &a| h.write_u16(a));
        h.write_column(&self.target, |h, &t| write_target(h, t));
        h.write_column(&self.shooter, |h, &t| write_target(h, Some(t)));
    }

    pub fn check_invariants(&self) -> Result<(), String> {
        let n = self.len();
        let lens = [
            self.owner.len(),
            self.weapon.len(),
            self.origin.len(),
            self.vel.len(),
            self.pos.len(),
            self.prev_pos.len(),
            self.age.len(),
            self.target.len(),
            self.shooter.len(),
        ];
        if lens.iter().any(|&l| l != n) {
            return Err(format!(
                "projectile column lengths {lens:?} differ from {n}"
            ));
        }
        for i in 0..n {
            let w = self.weapon[i];
            let Some(def) = w.get() else {
                return Err(format!("projectile {i} has unknown weapon {w:?}"));
            };
            if matches!(def.kind, WeaponKind::Instant { .. } | WeaponKind::Slug) {
                return Err(format!("projectile {i} is from an instant weapon"));
            }
            if self.age[i] > lifetime_ticks(def) {
                return Err(format!("projectile {i} outlived its weapon's reach"));
            }
            if !self.pos[i].is_finite() || !self.vel[i].is_finite() {
                return Err(format!("projectile {i} at {:?}", self.pos[i]));
            }
        }
        if self.id.windows(2).any(|w| w[0] >= w[1]) {
            return Err("projectile IDs are not increasing".into());
        }
        Ok(())
    }
}

/// Phase 5 output, merged across threads.
#[derive(Default)]
struct Out {
    events: Vec<Event>,
    impacts: Vec<Impact>,
    /// Rows that finished.
    done: Vec<u32>,
}

impl Out {
    fn merge(mut self, mut other: Self) -> Self {
        self.events.append(&mut other.events);
        self.impacts.append(&mut other.impacts);
        self.done.append(&mut other.done);
        self
    }
}

/// Turns `v` towards `want` by at most `max` radians, keeping its length.
pub fn turn_towards(v: Vec3, want: Vec3, max: f32) -> Vec3 {
    let speed = v.length();
    let a = v / speed;
    let b = want.normalize_or_zero();
    if b == Vec3::ZERO {
        return v;
    }
    let cos = a.dot(b).clamp(-1.0, 1.0);
    let angle = libm::acosf(cos);
    if angle <= max {
        return b * speed;
    }
    let sin = libm::sinf(angle);
    let dir = if sin < 1e-4 {
        // Straight away from the target: turn about any perpendicular.
        let side = a.cross(Vec3::new(0.0, 0.0, 1.0)).normalize_or_zero();
        let side = if side == Vec3::ZERO {
            Vec3::new(1.0, 0.0, 0.0)
        } else {
            side
        };
        a * libm::cosf(max) + side * libm::sinf(max)
    } else {
        (a * libm::sinf(angle - max) + b * libm::sinf(max)) / sin
    };
    dir.normalize_or_zero() * speed
}

impl Sim {
    /// Phase 5: moves every projectile and tests what its path met.
    pub(crate) fn fly_projectiles(&mut self) {
        let Units {
            id,
            slot,
            pos,
            prev_pos,
            owner,
            unit_type,
            slots,
            shield,
            ..
        } = &self.units;
        let world = World {
            grid: &self.spatial,
            map: &self.heightmap,
            id,
            slot,
            pos,
            prev: prev_pos,
            types: unit_type,
            owner,
            slots,
            shield,
            st: StructView::of(&self.structures, &self.structure_grid, &self.shield_grid),
            intel: &self.intel,
        };
        let extent = self.heightmap.extent();
        let p = &mut self.projectiles;
        let (pid, powner, pweapon, porigin, ptarget, pshooter) =
            (&p.id, &p.owner, &p.weapon, &p.origin, &p.target, &p.shooter);
        let out = (
            p.pos.par_iter_mut(),
            p.prev_pos.par_iter_mut(),
            p.vel.par_iter_mut(),
            p.age.par_iter_mut(),
        )
            .into_par_iter()
            .enumerate()
            .with_min_len(MIN_LEN)
            .fold(Out::default, |mut out, (k, (pos, prev, vel, age))| {
                let w = pweapon[k].def();
                *prev = *pos;
                *age += 1;
                let t = f32::from(*age) * TICK_SECONDS;
                let origin = porigin[k];
                *pos = match w.kind {
                    WeaponKind::Direct => origin + *vel * t,
                    WeaponKind::Ballistic | WeaponKind::Bomb => {
                        origin + *vel * t - Vec3::new(0.0, 0.0, 0.5 * GRAVITY * t * t)
                    }
                    WeaponKind::Homing { turn_rate } => {
                        if let Some(r) = ptarget[k].and_then(|h| world.resolve_target(h)) {
                            let want = world.aim(r) - *prev;
                            *vel = turn_towards(*vel, want, turn_rate * TICK_SECONDS);
                        }
                        *prev + *vel * TICK_SECONDS
                    }
                    WeaponKind::Instant { .. } | WeaponKind::Slug => {
                        unreachable!("instant weapons fire no projectiles")
                    }
                };
                let mine = powner[k];
                let source = pid[k];
                // Shells with a blast have proximity fuses against aircraft.
                let air = pweapon[k].source.in_air();
                if let Some(hit) =
                    world.cast(*prev, *pos, w.targets, mine, w.damage_radius, origin, air)
                {
                    *pos = hit.point;
                    let mut seq = 0;
                    let by = ShotFrom {
                        attacker: pshooter[k],
                        from: origin.xy(),
                    };
                    let mut damage = |out: &mut Out, r| {
                        let (target, kind) = world.damage(r, w.damage, by);
                        out.events.push(Event {
                            target,
                            source,
                            seq,
                            kind,
                        });
                        seq += 1;
                    };
                    if let Some(j) = hit.shield {
                        // The bubble takes the whole shot, blast and all.
                        let (target, kind) = world.shield_damage(j, w.damage);
                        out.events.push(Event {
                            target,
                            source,
                            seq: 0,
                            kind,
                        });
                        out.impacts.push(Impact {
                            pos: hit.point,
                            radius: w.damage_radius,
                            source,
                            seq: 0,
                            shield: world.st.bubble(j).map(|(c, _)| c),
                        });
                    } else if let Some((r, c)) =
                        (hit.row).and_then(|r| world.personal_shield(r).map(|c| (r, c)))
                    {
                        // So does a unit's own, but a unit was hit, so the
                        // damage tells it who fired.
                        damage(&mut out, r);
                        out.impacts.push(Impact {
                            pos: hit.point,
                            radius: w.damage_radius,
                            source,
                            seq: 0,
                            shield: Some(c),
                        });
                    } else if w.damage_radius > 0.0 {
                        world.for_each_in_blast(hit.point, w.damage_radius, w.targets, mine, |j| {
                            damage(&mut out, j);
                        });
                        out.impacts.push(Impact {
                            pos: hit.point,
                            radius: w.damage_radius,
                            source,
                            seq: 0,
                            shield: None,
                        });
                    } else if let Some(r) = hit.row {
                        damage(&mut out, r);
                    }
                    out.done.push(k as u32);
                    return out;
                }
                let inside = (0.0..=extent.x).contains(&pos.x) && (0.0..=extent.y).contains(&pos.y);
                if !inside || *age >= lifetime_ticks(w) {
                    out.done.push(k as u32);
                }
                out
            })
            .reduce(Out::default, Out::merge);
        self.events.merge([out.events]);
        self.impacts.extend(out.impacts);
        self.impacts.sort_unstable_by_key(|i| (i.source, i.seq));
        self.finished_projectiles = out.done;
        self.finished_projectiles.sort_unstable();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_is_limited_and_keeps_speed() {
        let v = Vec3::new(10.0, 0.0, 0.0);
        let want = Vec3::new(0.0, 1.0, 0.0);
        let turned = turn_towards(v, want, 0.1);
        assert!((turned.length() - 10.0).abs() < 1e-4);
        let angle = libm::acosf(turned.dot(v) / 100.0);
        assert!((angle - 0.1).abs() < 1e-4, "{angle}");
        // Within reach, it points straight at the target.
        let near = turn_towards(v, Vec3::new(1.0, 0.05, 0.0), 0.1);
        assert!(
            (near.normalize_or_zero() - Vec3::new(1.0, 0.05, 0.0).normalize_or_zero()).length()
                < 1e-5
        );
        // Straight behind: still turns by the limit.
        let back = turn_towards(v, Vec3::new(-1.0, 0.0, 0.0), 0.1);
        assert!((libm::acosf(back.dot(v) / 100.0) - 0.1).abs() < 1e-3);
    }

    #[test]
    fn lifetimes() {
        let w = &UnitTypeId::LIGHT_TANK.def().weapons[0];
        // 140 m × 1.3 at 120 m/s is 1.52 s.
        assert_eq!(lifetime_ticks(w), 16);
        let w = &UnitTypeId::LIGHT_ARTILLERY.def().weapons[0];
        assert_eq!(lifetime_ticks(w), MAX_FALL_TICKS);
    }
}
