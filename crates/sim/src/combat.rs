//! Combat: target acquisition (phase 2), weapons fire (phase 4), and the
//! hit tests that weapons and projectiles share.
//!
//! Both passes run in parallel over units, then over turrets. Each
//! shooter writes only its own combat row. Shots, hits and damage go out
//! as events, numbered per shooter, for phase 6 to apply in sorted order.
//!
//! Shooters see through their owner's intel. Direct fire, instant hits
//! and bombs need a target in vision; artillery and missiles also take
//! targets seen only on radar, with [`RADAR_SPREAD`] times their spread.
//! A weapon drops a target its owner can no longer detect well enough,
//! and one that needs vision holds its fire if the target has moved out
//! of vision since phase 2.
//!
//! Direct fire and instant hits also need a line of fire: the straight
//! line from the shooter to the target's aim point must clear the terrain
//! until it meets the target. A search skips blocked candidates, testing
//! at most [`LINE_CANDIDATES`]; a held target is rechecked on scan ticks;
//! and a weapon holds its fire, or ends its beam, while the line is
//! blocked. Shells, missiles and bombs fly over terrain and need none.
//!
//! Targets are units or structures. A structure is a box over its
//! footprint; shots hit the box, and ranges are measured to its nearest
//! point. Weapons prefer threats: the nearest enemy unit or armed
//! structure, and only when none is in range the nearest other
//! structure. Long-range artillery instead takes the nearest structure,
//! armed or not, and a unit only when no structure is in range.
//!
//! Enemy shield bubbles that are up stand in the way of every shot: a
//! shot, ray or beam that meets one from outside ends on its surface and
//! damages the bubble alone, area damage included. A shot launched inside
//! a bubble passes out through it, unless an aircraft fired it: the
//! bubble stops it at once. Friendly bubbles let shots through.
//! Area damage centred outside a bubble does not reach what is inside.

use rayon::prelude::*;

use crate::events::{Event, EventKind, NewProjectile, ShotFrom};
use crate::heightmap::Heightmap;
use crate::intel::{Intel, RADAR_SPREAD, flags};
use crate::math::{Vec2, Vec3};
use crate::orders::GUARD_LEASH_M;
use crate::projectiles::{WeaponRef, WeaponSource};
use crate::rng::{rand_u64, stream, unit_f32};
use crate::sim::{Sim, TICK_SECONDS};
use crate::slots::SlotTable;
use crate::spatial::{SpatialGrid, StructureGrid, max_step};
use crate::structure_types::StructureTypeId;
use crate::structures::{Footprint, ShieldState, StructureHandle, Structures};
use crate::unit_types::{GRAVITY, Layer, Targets, UnitType, UnitTypeId, Weapon, WeaponKind};
use crate::units::{Combat, EntityId, Fight, Order, Target, UnitHandle, Units, move_flags};

/// Each shooter looks for new targets once in this many ticks, on the tick
/// where `(tick + entity ID) % SCAN_PERIOD == 0`.
pub const SCAN_PERIOD: u64 = 5;

/// Weapons that reach past [`LONG_RANGE_M`](crate::unit_types::LONG_RANGE_M)
/// look for new targets once in this many ticks instead.
pub const LONG_SCAN_PERIOD: u64 = 10;

/// Terrain is sampled along shots at most this far apart, in metres.
const TERRAIN_STEP_M: f32 = 5.0;
/// Bisection steps that refine a terrain hit between two samples.
const TERRAIN_REFINE: u32 = 8;
/// Terrain is sampled along lines of fire at most this far apart, in
/// metres: the heightmap's spacing.
const LINE_STEP_M: f32 = crate::heightmap::SAMPLE_SPACING_M;

/// A search for a target tests a clear line of fire to at most this many
/// of the nearest candidates, and gives up until the next search if all
/// are blocked.
pub const LINE_CANDIDATES: usize = 8;

/// On an attack-move or a patrol, an aircraft fights a target no further
/// from where it left its route than it flies in this many seconds at its
/// top speed: 1.2 to 2.1 km for fixed-wing types, 600 to 750 m for
/// gunships. A bomber that a fighter meets head on is 1.5 to 2 km on by the
/// time the fighter has passed it, turned, and caught it up again.
pub const FIGHT_LEASH_S: f32 = 15.0;

/// Homing missiles aimed at ground targets leave the launcher this steeply:
/// the vertical part of their initial direction, before normalising.
const MISSILE_LOFT: f32 = 0.6;

/// Rows per `rayon` task in per-unit passes.
const MIN_LEN: usize = 256;

/// A beam drawn this tick, for the client. Not part of the state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beam {
    pub from: Vec3,
    pub to: Vec3,
    pub owner: u8,
    /// The shooter, for a stable order.
    pub source: EntityId,
    pub slot: u8,
}

/// Where a shot with area damage, a shot that a shield stopped, or a
/// beam, hit this tick, for the client. Not part of the state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Impact {
    pub pos: Vec3,
    pub radius: f32,
    pub source: EntityId,
    pub seq: u32,
    /// The centre of the shield bubble that stopped the shot, if one did;
    /// then `pos` is on the bubble and there was no blast.
    pub shield: Option<Vec3>,
}

/// The centre of a unit's bounding sphere.
pub fn centre(pos: Vec3, t: &UnitType) -> Vec3 {
    Vec3::new(pos.x, pos.y, pos.z + t.centre_height())
}

/// Whether a target at squared distance `d2` lies within a weapon's band.
fn in_band(w: &Weapon, d2: f32) -> bool {
    d2 <= w.range * w.range && d2 >= w.min_range * w.min_range
}

/// A unit or structure, by dense row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    Unit(usize),
    Structure(usize),
}

/// The first thing a segment meets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// Fraction of the segment travelled, in `[0, 1]`.
    pub t: f32,
    pub point: Vec3,
    /// The unit or structure hit, or `None` for terrain or a shield.
    pub(crate) row: Option<Row>,
    /// The structure row of the shield generator whose bubble was hit.
    pub(crate) shield: Option<usize>,
}

/// What a segment meets, before the terrain check.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Struck {
    Row(Row),
    Shield(usize),
}

/// Read-only view of the structures for hit tests and targeting.
pub(crate) struct StructView<'a> {
    pub grid: &'a StructureGrid,
    pub id: &'a [EntityId],
    pub slot: &'a [u32],
    pub slots: &'a SlotTable,
    pub owner: &'a [u8],
    pub footprint: &'a [Footprint],
    pub stype: &'a [StructureTypeId],
    pub z: &'a [f32],
    pub shield: &'a [ShieldState],
    /// Shield generators by the area of their bubbles.
    pub shields: &'a StructureGrid,
}

impl<'a> StructView<'a> {
    pub fn of(s: &'a Structures, grid: &'a StructureGrid, shields: &'a StructureGrid) -> Self {
        Self {
            grid,
            id: &s.id,
            slot: &s.slot,
            slots: &s.slots,
            owner: &s.owner,
            footprint: &s.footprint,
            stype: &s.stype,
            z: &s.z,
            shield: &s.shield,
            shields,
        }
    }

    /// The bubble of shield generator `j`, centre and radius, if it is up.
    pub fn bubble(&self, j: usize) -> Option<(Vec3, f32)> {
        let def = self.stype[j].def().shield?;
        self.shield[j]
            .is_up()
            .then(|| (self.footprint[j].centre().extend(self.z[j]), def.radius))
    }

    /// Calls `f(centre, radius, row)` for every bubble that is up, not
    /// `owner`'s, and may lie within `reach` of `p`, in a fixed order.
    pub fn for_each_enemy_bubble(
        &self,
        p: Vec2,
        reach: f32,
        owner: u8,
        mut f: impl FnMut(Vec3, f32, usize),
    ) {
        if self.shields.is_empty() {
            return;
        }
        self.shields.for_each_near(p, reach, |j| {
            if self.owner[j] != owner
                && let Some((c, r)) = self.bubble(j)
            {
                f(c, r, j);
            }
        });
    }

    pub fn resolve(&self, h: StructureHandle) -> Option<usize> {
        self.slots.resolve(h.index, h.generation)
    }

    pub fn handle(&self, j: usize) -> StructureHandle {
        let index = self.slot[j];
        StructureHandle {
            index,
            generation: self.slots.generation(index),
        }
    }

    pub fn bounds(&self, j: usize) -> (Vec3, Vec3) {
        let (lo, hi) = self.footprint[j].bounds();
        let z = self.z[j];
        (lo.extend(z), hi.extend(z + self.stype[j].def().height))
    }

    /// The box centre, where weapons aim.
    pub fn aim(&self, j: usize) -> Vec3 {
        let (lo, hi) = self.bounds(j);
        (lo + hi) * 0.5
    }

    /// Squared distance from `p` to the nearest point of the box.
    pub fn dist2(&self, j: usize, p: Vec3) -> f32 {
        let (lo, hi) = self.bounds(j);
        let q = Vec3::new(
            p.x.max(lo.x).min(hi.x),
            p.y.max(lo.y).min(hi.y),
            p.z.max(lo.z).min(hi.z),
        );
        (q - p).length_squared()
    }

    pub fn armed(&self, j: usize) -> bool {
        !self.stype[j].def().weapons.is_empty()
    }
}

/// Read-only view of the world for hit tests, after movement. The grid
/// holds positions from the start of the tick; tests widen their reach by
/// [`max_step`] for the layer and use the current positions.
pub(crate) struct World<'a> {
    pub grid: &'a SpatialGrid,
    pub map: &'a Heightmap,
    pub id: &'a [EntityId],
    /// Slot of each row, for handles.
    pub slot: &'a [u32],
    pub pos: &'a [Vec3],
    pub prev: &'a [Vec3],
    pub types: &'a [UnitTypeId],
    pub owner: &'a [u8],
    pub slots: &'a SlotTable,
    /// Each unit's personal shield.
    pub shield: &'a [ShieldState],
    pub st: StructView<'a>,
    pub intel: &'a Intel,
}

impl World<'_> {
    pub fn resolve(&self, h: UnitHandle) -> Option<usize> {
        self.slots.resolve(h.index, h.generation)
    }

    /// The row of a live target.
    pub fn resolve_target(&self, t: Target) -> Option<Row> {
        match t {
            Target::Unit(h) => self.resolve(h).map(Row::Unit),
            Target::Structure(h) => self.st.resolve(h).map(Row::Structure),
        }
    }

    pub fn centre(&self, j: usize) -> Vec3 {
        centre(self.pos[j], self.types[j].def())
    }

    /// The centre of a unit's personal shield, if `r` is a unit with one
    /// that is up. The shield is the unit's bounding sphere, so a shot
    /// that hits the unit stops on it.
    pub fn personal_shield(&self, r: Row) -> Option<Vec3> {
        match r {
            Row::Unit(j) if self.shield[j].is_up() => Some(self.centre(j)),
            _ => None,
        }
    }

    /// The unit's velocity over the last tick.
    pub fn velocity(&self, j: usize) -> Vec3 {
        (self.pos[j] - self.prev[j]) / TICK_SECONDS
    }

    /// Where weapons aim at a target.
    pub fn aim(&self, r: Row) -> Vec3 {
        match r {
            Row::Unit(j) => self.centre(j),
            Row::Structure(j) => self.st.aim(j),
        }
    }

    pub fn row_velocity(&self, r: Row) -> Vec3 {
        match r {
            Row::Unit(j) => self.velocity(j),
            Row::Structure(_) => Vec3::ZERO,
        }
    }

    pub fn row_layer(&self, r: Row) -> Layer {
        match r {
            Row::Unit(j) => self.types[j].def().layer,
            Row::Structure(_) => Layer::Land,
        }
    }

    pub fn row_owner(&self, r: Row) -> u8 {
        match r {
            Row::Unit(j) => self.owner[j],
            Row::Structure(j) => self.st.owner[j],
        }
    }

    pub fn row_target(&self, r: Row) -> Target {
        match r {
            Row::Unit(j) => Target::Unit(handle_of_row(self.slot, self.slots, j)),
            Row::Structure(j) => Target::Structure(self.st.handle(j)),
        }
    }

    /// Where a target stands: a structure's centre.
    fn at(&self, r: Row) -> Vec2 {
        match r {
            Row::Unit(j) => self.pos[j].xy(),
            Row::Structure(j) => self.st.footprint[j].centre(),
        }
    }

    /// What player `mine` has over a target: [`flags`] bits.
    pub fn detection(&self, r: Row, mine: u8) -> u8 {
        match r {
            Row::Unit(j) => self.intel.flags(mine, self.pos[j].xy()),
            Row::Structure(j) => self.intel.footprint_flags(mine, self.st.footprint[j]),
        }
    }

    /// Squared distance from `p` to a target, for range checks: to a
    /// unit's centre, or to the nearest point of a structure's box.
    pub fn dist2(&self, r: Row, p: Vec3) -> f32 {
        match r {
            Row::Unit(j) => (self.centre(j) - p).length_squared(),
            Row::Structure(j) => self.st.dist2(j, p),
        }
    }

    /// How far off a bomb may land and still hit: half the smaller side
    /// of a structure, zero for a unit.
    fn slack(&self, r: Row) -> f32 {
        match r {
            Row::Unit(_) => 0.0,
            Row::Structure(j) => {
                let f = self.st.footprint[j];
                0.5 * f.w.min(f.h) as f32 * crate::nav::CELL_M
            }
        }
    }

    /// The damage event for a hit on a target, by a shot fired as `by`.
    pub fn damage(&self, r: Row, amount: f32, by: ShotFrom) -> (EntityId, EventKind) {
        match r {
            Row::Unit(j) => (
                self.id[j],
                EventKind::Damage {
                    unit: handle_of_row(self.slot, self.slots, j),
                    amount,
                    by,
                },
            ),
            Row::Structure(j) => (
                self.st.id[j],
                EventKind::DamageStructure {
                    structure: self.st.handle(j),
                    amount,
                    by,
                },
            ),
        }
    }

    /// The damage event for a hit on the bubble of shield generator `j`.
    pub fn shield_damage(&self, j: usize, amount: f32) -> (EntityId, EventKind) {
        (
            self.st.id[j],
            EventKind::DamageShield {
                structure: self.st.handle(j),
                amount,
            },
        )
    }

    /// The first enemy of `owner`, in a layer `targets` covers, enemy
    /// structure, if `targets` covers land, enemy shield bubble, or
    /// terrain cell, that the segment from `a` to `b` meets. Friendly
    /// units, structures and bubbles are passed through, and so are
    /// bubbles round `origin`, where the shot was launched, unless the
    /// shooter is an aircraft (`from_air`): a bubble round an aircraft
    /// stops its shot at once, on the bubble's surface nearest the
    /// launch point. Aircraft count as hit within `fuse` metres of their
    /// bounding sphere: shells with a proximity fuse burst beside them.
    /// Ties go to the lower entity ID.
    #[allow(clippy::too_many_arguments)]
    pub fn cast(
        &self,
        a: Vec3,
        b: Vec3,
        targets: Targets,
        owner: u8,
        fuse: f32,
        origin: Vec3,
        from_air: bool,
    ) -> Option<Hit> {
        let d = b - a;
        let len = d.length();
        let terrain = self.terrain_hit(a, b, len);
        let limit = terrain.unwrap_or(1.0);
        let mut best: Option<(f32, EntityId, Struck)> = None;
        let mid = ((a + b) * 0.5).xy();
        let reach = |layer| len * 0.5 + self.grid.layer(layer).max_radius + max_step(layer) + fuse;
        let mut offer = |s: f32, id: EntityId, r: Struck| {
            if s <= limit && best.is_none_or(|(bs, bid, _)| (s, id) < (bs, bid)) {
                best = Some((s, id, r));
            }
        };
        self.st
            .for_each_enemy_bubble(mid, len * 0.5, owner, |c, r, j| {
                if (origin - c).length_squared() <= r * r {
                    if from_air {
                        offer(0.0, self.st.id[j], Struck::Shield(j));
                    }
                    return;
                }
                if let Some(s) = segment_sphere(a, d, c, r) {
                    offer(s, self.st.id[j], Struck::Shield(j));
                }
            });
        for layer in [Layer::Land, Layer::Air] {
            if !targets.hits(layer) {
                continue;
            }
            let margin = match layer {
                Layer::Land => 0.0,
                Layer::Air => fuse,
            };
            let g = self.grid.layer(layer);
            self.grid.for_each_near(layer, mid, reach(layer), |e| {
                if g.owner[e] == owner {
                    return;
                }
                let j = g.rows[e] as usize;
                let t = self.types[j].def();
                if let Some(s) = segment_sphere(a, d, centre(self.pos[j], t), t.radius + margin) {
                    offer(s, self.id[j], Struck::Row(Row::Unit(j)));
                }
            });
        }
        if targets.hits(Layer::Land) && !self.st.grid.is_empty() {
            self.st.grid.for_each_near(mid, len * 0.5, |j| {
                if self.st.owner[j] == owner {
                    return;
                }
                let (lo, hi) = self.st.bounds(j);
                if let Some(s) = segment_box(a, d, lo, hi) {
                    offer(s, self.st.id[j], Struck::Row(Row::Structure(j)));
                }
            });
        }
        let hit = |s: f32, row, shield| Hit {
            t: s,
            point: a + d * s,
            row,
            shield,
        };
        match (best, terrain) {
            (Some((s, _, Struck::Row(r))), _) => Some(hit(s, Some(r), None)),
            (Some((s, _, Struck::Shield(j))), _) => {
                let mut h = hit(s, None, Some(j));
                // An aircraft's shot stopped inside the bubble shows on
                // its surface.
                if let Some((c, r)) = self.st.bubble(j)
                    && (h.point - c).length_squared() < r * r
                {
                    h.point = c + (h.point - c).normalize_or_zero() * r;
                }
                Some(h)
            }
            (None, Some(s)) => Some(hit(s, None, None)),
            (None, None) => None,
        }
    }

    /// Where the segment first goes below the terrain, as a fraction of
    /// its length.
    fn terrain_hit(&self, a: Vec3, b: Vec3, len: f32) -> Option<f32> {
        let below = |s: f32| {
            let p = a + (b - a) * s;
            p.z < self.map.sample(p.xy())
        };
        let n = (len / TERRAIN_STEP_M) as u32 + 1;
        let mut prev = 0.0;
        for k in 1..=n {
            let s = k as f32 / n as f32;
            if below(s) {
                let (mut lo, mut hi) = (prev, s);
                for _ in 0..TERRAIN_REFINE {
                    let mid = 0.5 * (lo + hi);
                    if below(mid) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                return Some(hi);
            }
            prev = s;
        }
        None
    }

    /// Whether the straight line from `from` to where weapons aim at `r`
    /// is clear of terrain until it meets the target's bounding sphere, or
    /// box for a structure. The terrain is sampled at the heightmap's
    /// spacing, so a ridge narrower than that may be missed.
    pub fn line_of_fire(&self, from: Vec3, r: Row) -> bool {
        let aim = self.aim(r);
        let d = aim - from;
        let entry = match r {
            Row::Unit(j) => segment_sphere(from, d, aim, self.types[j].def().radius),
            Row::Structure(j) => {
                let (lo, hi) = self.st.bounds(j);
                segment_box(from, d, lo, hi)
            }
        }
        .unwrap_or(1.0);
        let d = d * entry;
        let n = (d.length() / LINE_STEP_M) as u32 + 1;
        let step = 1.0 / n as f32;
        (1..n).all(|k| {
            let p = from + d * (k as f32 * step);
            p.z >= self.map.sample(p.xy())
        })
    }

    /// Calls `f(row)` for every enemy of `owner`, in a layer `targets`
    /// covers, whose bounding sphere, or box for a structure, reaches
    /// within `radius` of `p`, in a fixed order. Targets whose centre lies
    /// inside a bubble that is up, not `owner`'s, and does not hold `p`
    /// are spared.
    pub fn for_each_in_blast(
        &self,
        p: Vec3,
        radius: f32,
        targets: Targets,
        owner: u8,
        mut f: impl FnMut(Row),
    ) {
        let reach = |layer| radius + self.grid.layer(layer).max_radius + max_step(layer);
        let mut cover: Vec<(Vec3, f32)> = Vec::new();
        self.st
            .for_each_enemy_bubble(p.xy(), reach(Layer::Air), owner, |c, r, _| {
                if (p - c).length_squared() > r * r {
                    cover.push((c, r));
                }
            });
        let sheltered = |q: Vec3| cover.iter().any(|&(c, r)| (q - c).length_squared() < r * r);
        for layer in [Layer::Land, Layer::Air] {
            if !targets.hits(layer) {
                continue;
            }
            let g = self.grid.layer(layer);
            self.grid.for_each_near(layer, p.xy(), reach(layer), |e| {
                if g.owner[e] == owner {
                    return;
                }
                let j = g.rows[e] as usize;
                let t = self.types[j].def();
                let r = radius + t.radius;
                let c = centre(self.pos[j], t);
                if (c - p).length_squared() <= r * r && !sheltered(c) {
                    f(Row::Unit(j));
                }
            });
        }
        if targets.hits(Layer::Land) && !self.st.grid.is_empty() {
            self.st.grid.for_each_near(p.xy(), radius, |j| {
                if self.st.owner[j] != owner
                    && self.st.dist2(j, p) <= radius * radius
                    && !sheltered(self.st.aim(j))
                {
                    f(Row::Structure(j));
                }
            });
        }
    }
}

/// Where the segment `a + d·s`, `s` in `[0, 1]`, enters a box, or 0 if
/// it starts inside.
pub fn segment_box(a: Vec3, d: Vec3, lo: Vec3, hi: Vec3) -> Option<f32> {
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (a, d, lo, hi) in [
        (a.x, d.x, lo.x, hi.x),
        (a.y, d.y, lo.y, hi.y),
        (a.z, d.z, lo.z, hi.z),
    ] {
        if d.abs() < 1e-9 {
            if a < lo || a > hi {
                return None;
            }
            continue;
        }
        let inv = 1.0 / d;
        let (mut ta, mut tb) = ((lo - a) * inv, (hi - a) * inv);
        if ta > tb {
            std::mem::swap(&mut ta, &mut tb);
        }
        t0 = t0.max(ta);
        t1 = t1.min(tb);
        if t0 > t1 {
            return None;
        }
    }
    Some(t0)
}

/// Where the segment `a + d·s`, `s` in `[0, 1]`, enters a sphere, or 0 if
/// it starts inside.
pub fn segment_sphere(a: Vec3, d: Vec3, c: Vec3, r: f32) -> Option<f32> {
    let m = a - c;
    let cc = m.dot(m) - r * r;
    if cc <= 0.0 {
        return Some(0.0);
    }
    let aa = d.dot(d);
    if aa <= 1e-12 {
        return None;
    }
    let b = m.dot(d);
    let disc = b * b - aa * cc;
    if b >= 0.0 || disc < 0.0 {
        return None;
    }
    let s = (-b - disc.sqrt()) / aa;
    (s <= 1.0).then_some(s)
}

/// The time at which a shot at `speed` from `from` meets a target now at
/// `p` moving at `v`, or `None` if it cannot.
pub fn intercept_time(from: Vec3, p: Vec3, v: Vec3, speed: f32) -> Option<f32> {
    let d = p - from;
    let a = v.dot(v) - speed * speed;
    let b = 2.0 * d.dot(v);
    let c = d.dot(d);
    if a.abs() < 1e-6 {
        return (b < 0.0).then(|| -c / b);
    }
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 {
        return None;
    }
    let sq = disc.sqrt();
    let (t1, t2) = ((-b - sq) / (2.0 * a), (-b + sq) / (2.0 * a));
    let (lo, hi) = (t1.min(t2), t1.max(t2));
    if lo > 0.0 {
        Some(lo)
    } else if hi > 0.0 {
        Some(hi)
    } else {
        None
    }
}

/// Turn rates below this, in radians per second, count as flying
/// straight.
const MIN_TURN: f32 = 1e-3;

/// Times the flight time is refined when leading an aircraft.
const LEAD_STEPS: u32 = 3;

/// Where a straight shot at `speed` from `from` should aim to meet an
/// aircraft now at `p` that moved at `v` over the last tick and turns at
/// `turn` radians per second. The aircraft is followed along its arc.
/// Phase 5 tests each step of a shot against where the target stands at
/// the end of the tick, so the flight time is rounded up to whole ticks:
/// the shot then passes the point the target will reach. The flight time
/// is refined a fixed number of times.
pub fn lead_aircraft(from: Vec3, p: Vec3, v: Vec3, turn: f32, speed: f32) -> Vec3 {
    let straight = turn.abs() < MIN_TURN;
    // Each tick the aircraft turns, then steps along its new heading, so
    // its path is closest to an arc that starts half a turn step ahead
    // of the last step's heading.
    let half = 0.5 * turn * TICK_SECONDS;
    let (s, c) = (libm::sinf(half), libm::cosf(half));
    let v0 = Vec2::new(c * v.x - s * v.y, s * v.x + c * v.y);
    let at = |t: f32| {
        if straight {
            return p + v * t;
        }
        let a = turn * t;
        let (k1, k2) = (libm::sinf(a) / turn, (1.0 - libm::cosf(a)) / turn);
        p + Vec3::new(k1 * v0.x - k2 * v0.y, k2 * v0.x + k1 * v0.y, v.z * t)
    };
    let step = speed * TICK_SECONDS;
    let ticks = |q: Vec3| libm::ceilf((q - from).length() / step).max(1.0) * TICK_SECONDS;
    let mut t = intercept_time(from, p, v, speed).map_or_else(|| ticks(p), |t| ticks(p + v * t));
    for _ in 0..LEAD_STEPS {
        t = ticks(at(t));
    }
    at(t)
}

/// The launch velocity of a shell at `speed` from `from` that lands on
/// `to` under gravity, on the low arc, and its flight time. Out of reach,
/// it fires at 45 degrees. `None` if `to` is straight above or below.
pub fn ballistic_velocity(from: Vec3, to: Vec3, speed: f32) -> Option<(Vec3, f32)> {
    let flat = (to - from).xy();
    let d = flat.length();
    if d < 1.0 {
        return None;
    }
    let h = to.z - from.z;
    let s2 = speed * speed;
    let disc = s2 * s2 - GRAVITY * (GRAVITY * d * d + 2.0 * h * s2);
    let tan = if disc >= 0.0 {
        (s2 - disc.sqrt()) / (GRAVITY * d)
    } else {
        1.0
    };
    let cos = 1.0 / (1.0 + tan * tan).sqrt();
    let sin = tan * cos;
    let dir = flat / d;
    let vel = Vec3::new(dir.x * cos, dir.y * cos, sin) * speed;
    Some((vel, d / (speed * cos)))
}

/// The launch velocity of a shell fired at `elevation` radians above the
/// horizontal from `from` that lands on `to` under gravity, and its flight
/// time. `None` if `to` is within a metre horizontally, or so high that a
/// shell at this angle passes below it.
pub fn lofted_velocity(from: Vec3, to: Vec3, elevation: f32) -> Option<(Vec3, f32)> {
    let flat = (to - from).xy();
    let d = flat.length();
    if d < 1.0 {
        return None;
    }
    let (sin, cos) = (libm::sinf(elevation), libm::cosf(elevation));
    if cos <= 0.0 {
        return None;
    }
    // Height the shell would gain over `d` without gravity, above `to`;
    // gravity takes exactly this back.
    let rise = d * sin / cos - (to.z - from.z);
    if rise <= 0.0 {
        return None;
    }
    let time = (2.0 * rise / GRAVITY).sqrt();
    let speed = d / (cos * time);
    let dir = flat / d;
    Some((Vec3::new(dir.x * cos, dir.y * cos, sin) * speed, time))
}

/// Bends a direction by up to `spread` radians, using two random numbers in
/// `[0, 1)` packed in `r`.
pub fn apply_spread(dir: Vec3, spread: f32, r: u64) -> Vec3 {
    if spread <= 0.0 {
        return dir;
    }
    let len = dir.length();
    let f = dir / len;
    let up = if f.z.abs() < 0.9 {
        Vec3::new(0.0, 0.0, 1.0)
    } else {
        Vec3::new(1.0, 0.0, 0.0)
    };
    let e1 = f.cross(up).normalize_or_zero();
    let e2 = e1.cross(f);
    // A uniform point in the unit disc.
    let radius = unit_f32(r).sqrt() * spread;
    let angle = unit_f32(r << 24) * std::f32::consts::TAU;
    let off = e1 * (libm::cosf(angle) * radius) + e2 * (libm::sinf(angle) * radius);
    (f + off).normalize_or_zero() * len
}

/// Fire-time output of one shooter, merged across threads.
#[derive(Default)]
struct Out {
    events: Vec<Event>,
    beams: Vec<Beam>,
    impacts: Vec<Impact>,
}

impl Out {
    fn merge(mut self, mut other: Self) -> Self {
        self.events.append(&mut other.events);
        self.beams.append(&mut other.beams);
        self.impacts.append(&mut other.impacts);
        self
    }
}

/// One shooter: a unit or a turret.
struct Shooter<'a> {
    id: EntityId,
    handle: Target,
    owner: u8,
    /// The centre of a unit's bounding sphere, or a turret's guns.
    me: Vec3,
    /// Velocity over the last tick.
    vel: Vec3,
    weapons: &'a [Weapon],
    source: WeaponSource,
}

/// Borrows the structure columns a [`StructView`] reads, leaving the
/// combat column free.
macro_rules! struct_view {
    ($s:expr, $grid:expr, $shields:expr) => {
        StructView {
            grid: $grid,
            id: &$s.id,
            slot: &$s.slot,
            slots: &$s.slots,
            owner: &$s.owner,
            footprint: &$s.footprint,
            stype: &$s.stype,
            z: &$s.z,
            shield: &$s.shield,
            shields: $shields,
        }
    };
}

impl Sim {
    /// Phase 2: checks each weapon's target and, on the shooter's scan
    /// tick, looks for a new one. A weapon keeps its target while it is
    /// alive and in range, and, if it needs one, while it has a line of
    /// fire on scan ticks. Under an attack order, weapons that can hit the
    /// ordered target aim only at it; a unit whose line to it is blocked
    /// is not engaged, so it moves on until it has one. Units first, then
    /// turrets.
    ///
    /// An aircraft on an attack-move, a patrol or guarding also picks what
    /// it fights on the way, which its weapons prefer while they can hit
    /// it; see [`fight_on_the_way`].
    pub(crate) fn acquire_targets(&mut self) {
        let tick = u64::from(self.tick);
        self.prev_heading.clone_from(&self.units.heading);
        let Units {
            id,
            slot,
            pos,
            prev_pos,
            owner,
            unit_type,
            order,
            combat,
            fight,
            dest,
            mv,
            slots,
            shield,
            ..
        } = &mut self.units;
        let s = &self.structures;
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
            st: struct_view!(s, &self.structure_grid, &self.shield_grid),
            intel: &self.intel,
        };
        let (order, mv, dest) = (&*order, &*mv, &*dest);
        combat
            .par_iter_mut()
            .zip(fight.par_iter_mut())
            .enumerate()
            .with_min_len(MIN_LEN)
            .for_each(|(i, (c, f))| {
                let t = world.types[i].def();
                if t.weapons.is_empty() {
                    return;
                }
                if mv[i].has(move_flags::FUSING) {
                    c.hold();
                    *f = None;
                    return;
                }
                let scan = |w: &Weapon| (tick + world.id[i].0).is_multiple_of(w.scan_period());
                *f = if t.layer == Layer::Air {
                    fight_on_the_way(&world, i, order[i], dest[i], scan(&t.weapons[0]), *f)
                } else {
                    None
                };
                let resolve = |h| world.resolve_target(h).map(|r| (h, r));
                let forced = match order[i] {
                    Order::Attack(h) => resolve(h),
                    _ => None,
                };
                let prefer = f.and_then(|f| f.target).and_then(resolve);
                acquire(
                    &world,
                    world.centre(i),
                    world.owner[i],
                    t.weapons,
                    forced,
                    prefer,
                    scan,
                    c,
                );
            });

        let u = &self.units;
        let s = &mut self.structures;
        let world = World {
            grid: &self.spatial,
            map: &self.heightmap,
            id: &u.id,
            slot: &u.slot,
            pos: &u.pos,
            prev: &u.prev_pos,
            types: &u.unit_type,
            owner: &u.owner,
            slots: &u.slots,
            shield: &u.shield,
            st: struct_view!(s, &self.structure_grid, &self.shield_grid),
            intel: &self.intel,
        };
        let build = &s.build;
        s.combat
            .par_iter_mut()
            .enumerate()
            .with_min_len(MIN_LEN)
            .for_each(|(j, c)| {
                let t = world.st.stype[j].def();
                if t.weapons.is_empty() || build[j] < 1.0 {
                    return;
                }
                let scan = |w: &Weapon| (tick + world.st.id[j].0).is_multiple_of(w.scan_period());
                let me = turret_guns(&world.st, j);
                acquire(
                    &world,
                    me,
                    world.st.owner[j],
                    t.weapons,
                    None,
                    None,
                    scan,
                    c,
                );
            });
    }

    /// Phase 4: each weapon counts down its reload and fires at its target
    /// if it is ready and the target is still in range after movement.
    /// Projectiles are queued for phase 6 to create; instant hits queue
    /// their damage at once. Units first, then turrets.
    pub(crate) fn fire_weapons(&mut self) {
        let seed = self.seed;
        let tick = self.tick;
        let Units {
            id,
            slot,
            pos,
            prev_pos,
            owner,
            unit_type,
            combat,
            slots,
            shield,
            heading,
            ..
        } = &mut self.units;
        let headings = [&heading[..], &self.prev_heading[..]];
        let s = &self.structures;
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
            st: struct_view!(s, &self.structure_grid, &self.shield_grid),
            intel: &self.intel,
        };
        let out = combat
            .par_iter_mut()
            .enumerate()
            .with_min_len(MIN_LEN)
            .fold(Out::default, |mut out, (i, c)| {
                let t = world.types[i].def();
                if !t.weapons.is_empty() {
                    let sh = Shooter {
                        id: world.id[i],
                        handle: Target::Unit(handle_of_row(world.slot, world.slots, i)),
                        owner: world.owner[i],
                        me: world.centre(i),
                        vel: world.velocity(i),
                        weapons: t.weapons,
                        source: WeaponSource::Unit(world.types[i]),
                    };
                    fire(&world, headings, seed, tick, &sh, c, &mut out);
                }
                out
            })
            .reduce(Out::default, Out::merge);

        let u = &self.units;
        let headings = [&u.heading[..], &self.prev_heading[..]];
        let s = &mut self.structures;
        let world = World {
            grid: &self.spatial,
            map: &self.heightmap,
            id: &u.id,
            slot: &u.slot,
            pos: &u.pos,
            prev: &u.prev_pos,
            types: &u.unit_type,
            owner: &u.owner,
            slots: &u.slots,
            shield: &u.shield,
            st: struct_view!(s, &self.structure_grid, &self.shield_grid),
            intel: &self.intel,
        };
        let build = &s.build;
        let turrets = s
            .combat
            .par_iter_mut()
            .enumerate()
            .with_min_len(MIN_LEN)
            .fold(Out::default, |mut out, (j, c)| {
                let st = world.st.stype[j];
                let t = st.def();
                if !t.weapons.is_empty() && build[j] >= 1.0 {
                    let sh = Shooter {
                        id: world.st.id[j],
                        handle: Target::Structure(world.st.handle(j)),
                        owner: world.st.owner[j],
                        me: turret_guns(&world.st, j),
                        vel: Vec3::ZERO,
                        weapons: t.weapons,
                        source: WeaponSource::Structure(st),
                    };
                    fire(&world, headings, seed, tick, &sh, c, &mut out);
                }
                out
            })
            .reduce(Out::default, Out::merge);
        let out = out.merge(turrets);
        self.events.merge([out.events]);
        self.beams = out.beams;
        self.beams.sort_unstable_by_key(|b| (b.source, b.slot));
        self.impacts = out.impacts;
    }
}

/// Where a turret's guns sit: over its centre, near the top.
fn turret_guns(st: &StructView, j: usize) -> Vec3 {
    let c = st.footprint[j].centre();
    c.extend(st.z[j] + st.stype[j].def().gun_height())
}

/// What aircraft `i` fights on its way to `dest`, given what it fought
/// last tick. It starts on a target in its sight that its first weapon can
/// hit, and keeps it, out of range and sight too, until it dies, its owner
/// loses it, or it goes further than the leash from where the aircraft left
/// its route, or from what the aircraft guards. The aircraft then takes the
/// next target within the leash of the same point, or flies on. It has left
/// its route until it is as near to `dest` again as where it left.
fn fight_on_the_way(
    world: &World,
    i: usize,
    order: Order,
    dest: Vec2,
    scan: bool,
    was: Option<Fight>,
) -> Option<Fight> {
    let t = world.types[i].def();
    let w = &t.weapons[0];
    let (mine, p) = (world.owner[i], world.pos[i].xy());
    let from = was.map_or(p, |f| f.from);
    let (centre, leash) = match order {
        Order::AttackMove => (from, FIGHT_LEASH_S * t.max_speed),
        Order::Guard(h) => (world.at(world.resolve_target(h)?), GUARD_LEASH_M),
        Order::Move | Order::Attack(_) => return None,
    };
    let near = |r: Row| (world.at(r) - centre).length_squared() <= leash * leash;
    let known = |r: Row| {
        world.detection(r, mine) != 0
            || matches!(r, Row::Structure(j) if world.intel.remembers(mine, world.st.id[j]))
    };
    let kept = was.and_then(|f| f.target).filter(|&h| {
        world.resolve_target(h).is_some_and(|r| {
            world.row_owner(r) != mine && w.targets.hits(world.row_layer(r)) && near(r) && known(r)
        })
    });
    let me = world.centre(i);
    // Until a flying target is in range, the pick follows what comes into
    // sight, or a group would all go for the first enemy it saw.
    let settled = kept
        .and_then(|h| world.resolve_target(h))
        .is_some_and(|r| world.row_layer(r) != Layer::Air || in_band(w, world.dist2(r, me)));
    let mut target = kept;
    if scan && !settled {
        // As far as it sees: a fast aircraft that waits until a target is
        // in weapon range has flown past before it can turn.
        let reach = t.vision.max(w.range);
        target = shared_target(world, w, me, mine, reach, world.id[i], near).or(kept);
    }
    let away = was.is_some() && (p - dest).length_squared() > (from - dest).length_squared();
    (target.is_some() || away).then_some(Fight { target, from })
}

/// Checks and refreshes one shooter's weapon targets. A weapon aims at
/// `prefer` while it may hit it, else as usual.
#[allow(clippy::too_many_arguments)]
fn acquire(
    world: &World,
    me: Vec3,
    mine: u8,
    weapons: &[Weapon],
    forced: Option<(Target, Row)>,
    prefer: Option<(Target, Row)>,
    scan: impl Fn(&Weapon) -> bool,
    c: &mut Combat,
) {
    // Whether `r` is a target `w` may keep.
    let valid = |w: &Weapon, r: Row| {
        world.row_owner(r) != mine
            && w.targets.hits(world.row_layer(r))
            && in_band(w, world.dist2(r, me))
            && engages(w, world.detection(r, mine))
    };
    // Whether `w` has the line of fire it needs to `r`.
    let clear = |w: &Weapon, r: Row| !w.needs_line_of_fire() || world.line_of_fire(me, r);
    let mut engaged = false;
    for (w, ws) in weapons.iter().zip(&mut c.weapons) {
        if let Some((h, r)) = forced
            && w.targets.hits(world.row_layer(r))
        {
            // A held line of fire is rechecked on scan ticks; a new one
            // every tick, so an attacker stops as soon as it has one.
            let held = ws.target == Some(h) && !scan(w);
            ws.target = (valid(w, r) && (held || clear(w, r))).then_some(h);
            engaged |= ws.target.is_some();
            continue;
        }
        // As for a forced target, but others will do.
        if let Some((h, r)) = prefer
            && valid(w, r)
            && ((ws.target == Some(h) && !scan(w)) || clear(w, r))
        {
            ws.target = Some(h);
            engaged = true;
            continue;
        }
        // A weapon that puts structures first looks again on scan ticks
        // while it holds a unit, in case a structure has come in range.
        let kept = ws
            .target
            .and_then(|h| world.resolve_target(h))
            .is_some_and(|r| {
                valid(w, r)
                    && (!scan(w)
                        || (clear(w, r) && !(w.structures_first && matches!(r, Row::Unit(_)))))
            });
        if !kept {
            ws.target = None;
            if scan(w) {
                ws.target = nearest_target(world, w, me, mine);
            }
        }
        if forced.is_none() {
            engaged |= ws.target.is_some();
        }
    }
    c.engaged = engaged;
}

/// Whether `w` may fire at a target its owner has `detected` ([`flags`]):
/// in vision, or on radar for artillery and missiles.
pub fn engages(w: &Weapon, detected: u8) -> bool {
    detected & flags::VISION != 0 || (w.fires_on_radar() && detected & flags::RADAR != 0)
}

/// Order of target candidates: unarmed structures last (0 for units and
/// armed structures, 1 for the rest), then squared distance, then entity
/// ID.
type Key = (u8, f32, EntityId);

/// The nearest few target candidates, kept sorted by [`Key`].
struct Nearest {
    cap: usize,
    len: usize,
    items: [(Key, Row); LINE_CANDIDATES],
}

impl Nearest {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            len: 0,
            items: [((0, 0.0, EntityId::NONE), Row::Unit(0)); LINE_CANDIDATES],
        }
    }

    fn as_slice(&self) -> &[(Key, Row)] {
        &self.items[..self.len]
    }

    /// The squared distance past which no candidate can enter: the
    /// furthest held once full, otherwise `limit`.
    fn bound(&self, limit: f32) -> f32 {
        if self.len == self.cap {
            self.items[self.len - 1].0.1
        } else {
            limit
        }
    }

    fn offer(&mut self, key: Key, row: Row) {
        if self.len == self.cap {
            if key >= self.items[self.len - 1].0 {
                return;
            }
        } else {
            self.len += 1;
        }
        let mut k = self.len - 1;
        while k > 0 && key < self.items[k - 1].0 {
            self.items[k] = self.items[k - 1];
            k -= 1;
        }
        self.items[k] = (key, row);
    }
}

/// The enemy structures nearest `me` that `w` may engage, no further than
/// `reach` and at most `cap`: armed ones first, unless the weapon puts all
/// structures first.
fn near_structures(
    world: &World,
    w: &Weapon,
    me: Vec3,
    mine: u8,
    reach: f32,
    cap: usize,
) -> Nearest {
    let (r2, min2) = (reach * reach, w.min_range * w.min_range);
    let mut structures = Nearest::new(cap);
    if w.targets.hits(Layer::Land) && world.st.grid.others_near(me.xy(), reach, mine) {
        world.st.grid.for_each_near_by_row(me.xy(), reach, |j| {
            if world.st.owner[j] == mine {
                return;
            }
            let d2 = world.st.dist2(j, me);
            if d2 > r2 || d2 < min2 {
                return;
            }
            if !engages(w, world.intel.footprint_flags(mine, world.st.footprint[j])) {
                return;
            }
            let last = !w.structures_first && !world.st.armed(j);
            structures.offer((u8::from(last), d2, world.st.id[j]), Row::Structure(j));
        });
    }
    structures
}

/// The enemy units nearest `me` that `w` may engage, no further than
/// `reach` and at most `cap`.
fn near_units(world: &World, w: &Weapon, me: Vec3, mine: u8, reach: f32, cap: usize) -> Nearest {
    let grid = world.grid;
    let (r2, min2) = (reach * reach, w.min_range * w.min_range);
    let mut units = Nearest::new(cap);
    for layer in [Layer::Land, Layer::Air] {
        if !w.targets.hits(layer) {
            continue;
        }
        let g = grid.layer(layer);
        grid.for_each_ring_other(layer, me.xy(), reach, mine, |e| {
            if g.owner[e] == mine {
                return units.bound(r2);
            }
            let row = g.rows[e] as usize;
            // The grid holds this tick's start positions, which phase 2
            // reads.
            let r = g.radius[e];
            let z = g.z[e]
                + match layer {
                    Layer::Land => 0.5 * r,
                    Layer::Air => 0.0,
                };
            let d = Vec3::new(g.pos[e].x, g.pos[e].y, z) - me;
            let d2 = d.length_squared();
            if d2 > r2 || d2 < min2 || !engages(w, world.intel.flags(mine, g.pos[e])) {
                return units.bound(r2);
            }
            units.offer((0, d2, world.id[row]), Row::Unit(row));
            units.bound(r2)
        });
    }
    units
}

/// The target aircraft `id` starts a fight with: one of the up to
/// [`LINE_CANDIDATES`] nearest within `reach` of `me` that `w` can hit and
/// `near` accepts, picked by the ID, so that a group shares its targets
/// out.
/// Unarmed structures count only if there is nothing else.
#[allow(clippy::too_many_arguments)]
fn shared_target(
    world: &World,
    w: &Weapon,
    me: Vec3,
    mine: u8,
    reach: f32,
    id: EntityId,
    near: impl Fn(Row) -> bool,
) -> Option<Target> {
    let units = near_units(world, w, me, mine, reach, LINE_CANDIDATES);
    let mut all = near_structures(world, w, me, mine, reach, LINE_CANDIDATES);
    for &(key, row) in units.as_slice() {
        all.offer(key, row);
    }
    let all = all.as_slice();
    let class = all.first()?.0.0;
    let n = all.partition_point(|c| c.0.0 == class);
    let first = (id.0 % n as u64) as usize;
    (0..n)
        .map(|k| all[(first + k) % n].1)
        .find(|&r| near(r) && (!w.needs_line_of_fire() || world.line_of_fire(me, r)))
        .map(|r| world.row_target(r))
}

/// The best target `w` can hit from `me` for player `mine`: the nearest
/// enemy unit or armed structure it may engage, by distance and then
/// entity ID; if there is none in range, the nearest other enemy
/// structure. A weapon that puts structures first takes the nearest
/// enemy structure, armed or not, and searches units only if it finds
/// none. A weapon that needs a line of fire takes the first of the
/// [`LINE_CANDIDATES`] nearest candidates it has one to, or none.
fn nearest_target(world: &World, w: &Weapon, me: Vec3, mine: u8) -> Option<Target> {
    let line = w.needs_line_of_fire();
    let cap = if line { LINE_CANDIDATES } else { 1 };
    // Armed structures compete with units; unarmed ones only win when
    // nothing armed is in range, unless the weapon puts structures first.
    let mut structures = near_structures(world, w, me, mine, w.range, cap);
    if w.structures_first {
        for &(_, row) in structures.as_slice() {
            if !line || world.line_of_fire(me, row) {
                return Some(world.row_target(row));
            }
        }
        structures = Nearest::new(cap);
    }
    let units = near_units(world, w, me, mine, w.range, cap);
    // Merge the two lists in key order and take the first candidate with
    // a line of fire, testing at most `cap`.
    let (mut a, mut b) = (units.as_slice(), structures.as_slice());
    for _ in 0..cap {
        let take_a = match (a.first(), b.first()) {
            (Some(x), Some(y)) => x.0 <= y.0,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => return None,
        };
        let row = if take_a {
            let row = a[0].1;
            a = &a[1..];
            row
        } else {
            let row = b[0].1;
            b = &b[1..];
            row
        };
        if !line || world.line_of_fire(me, row) {
            return Some(world.row_target(row));
        }
    }
    None
}

/// Fires one shooter's ready weapons. `headings` holds each unit's
/// heading now and before this tick's movement.
fn fire(
    world: &World,
    headings: [&[f32]; 2],
    seed: u64,
    tick: u32,
    sh: &Shooter,
    c: &mut Combat,
    out: &mut Out,
) {
    let me = sh.me;
    let mine = sh.owner;
    let source = sh.id;
    let mut seq = 0u32;
    let mut push = |out: &mut Out, target: EntityId, kind: EventKind| {
        out.events.push(Event {
            target,
            source,
            seq,
            kind,
        });
        seq += 1;
    };
    for (slot, (w, ws)) in sh.weapons.iter().zip(&mut c.weapons).enumerate() {
        ws.reload = ws.reload.saturating_sub(1);
        let in_range = ws.target.and_then(|h| {
            let r = world.resolve_target(h)?;
            in_band(w, world.dist2(r, me)).then_some((h, r))
        });
        // Checked only when about to fire, after movement.
        let clear = |r: Row| !w.needs_line_of_fire() || world.line_of_fire(me, r);
        if ws.beam > 0 {
            match in_range {
                Some((_, r)) if clear(r) && engages(w, world.detection(r, mine)) => {
                    ws.beam -= 1;
                    fire_ray(world, seed, tick, sh, slot, w, r, out, &mut push);
                }
                _ => ws.beam = 0,
            }
            continue;
        }
        let Some((h, r)) = in_range else {
            continue;
        };
        // A blocked weapon holds its fire and stays ready.
        if ws.reload > 0 || !clear(r) {
            continue;
        }
        // A target may have moved out of vision since phase 2: a weapon
        // that needs vision holds its fire and stays ready.
        let detected = world.detection(r, mine);
        if !engages(w, detected) {
            continue;
        }
        let rnd = rand_u64(seed, tick, source.0, stream::WEAPON_SPREAD + slot as u64);
        let aim = world.aim(r);
        // Targets seen only on radar get a wider spread.
        let spread = if detected & flags::VISION != 0 {
            w.spread
        } else {
            w.spread * RADAR_SPREAD
        };
        let new = |origin: Vec3, vel: Vec3, target: Option<Target>| NewProjectile {
            owner: mine,
            weapon: WeaponRef {
                source: sh.source,
                slot: slot as u8,
            },
            origin,
            vel,
            target,
            shooter: sh.handle,
        };
        let shot = match w.kind {
            WeaponKind::Direct => {
                let v = world.row_velocity(r);
                let at = match r {
                    // A fixed-wing aircraft flies along its heading, so it
                    // is led along its turn; a hovering one, which faces
                    // apart from its course, linearly.
                    Row::Unit(j) if world.types[j].def().wing().is_some() => {
                        let d = headings[0][j] - headings[1][j];
                        let turn = libm::remainderf(d, std::f32::consts::TAU) / TICK_SECONDS;
                        lead_aircraft(me, aim, v, turn, w.speed)
                    }
                    _ => intercept_time(me, aim, v, w.speed).map_or(aim, |s| aim + v * s),
                };
                let vel = (at - me).normalize_or_zero() * w.speed;
                Some(new(me, apply_spread(vel, spread, rnd), None))
            }
            WeaponKind::Ballistic => {
                let v = world.row_velocity(r);
                // Lead by the flight time, refined once.
                let mut at = aim;
                let mut vel = None;
                for _ in 0..2 {
                    vel = (w.elevation > 0.0)
                        .then(|| lofted_velocity(me, at, w.elevation))
                        .flatten()
                        .or_else(|| ballistic_velocity(me, at, w.speed));
                    if let Some((_, time)) = vel {
                        at = aim + Vec3::new(v.x, v.y, 0.0) * time;
                    }
                }
                vel.map(|(vel, _)| new(me, apply_spread(vel, spread, rnd), None))
            }
            WeaponKind::Homing { .. } => {
                let to = (aim - me).normalize_or_zero();
                let loft = match world.row_layer(r) {
                    Layer::Land => MISSILE_LOFT,
                    Layer::Air => 0.0,
                };
                let dir = (to + Vec3::new(0.0, 0.0, loft)).normalize_or_zero() * w.speed;
                Some(new(me, apply_spread(dir, spread, rnd), Some(h)))
            }
            WeaponKind::Bomb => {
                let vel = sh.vel;
                let drop = me.z - aim.z;
                let fall = (2.0 * drop.max(0.0) / GRAVITY).sqrt();
                let landing = me.xy() + vel.xy() * fall;
                let target: Vec2 = aim.xy() + world.row_velocity(r).xy() * fall;
                let tolerance = (0.5 * w.damage_radius).max(3.0) + world.slack(r);
                ((landing - target).length_squared() <= tolerance * tolerance)
                    .then(|| new(me, vel, None))
            }
            WeaponKind::Instant { beam_ticks } => {
                ws.beam = beam_ticks - 1;
                fire_ray(world, seed, tick, sh, slot, w, r, out, &mut push);
                None
            }
            WeaponKind::Slug => {
                fire_slug(world, sh, slot, w, r, out, &mut push);
                None
            }
        };
        // A bomb only reloads once it drops.
        let fired =
            matches!(w.kind, WeaponKind::Instant { .. } | WeaponKind::Slug) || shot.is_some();
        if let Some(p) = shot {
            push(out, EntityId::NONE, EventKind::SpawnProjectile(p));
        }
        if fired {
            ws.reload = w.reload_ticks();
        }
    }
}

/// Casts an instant-hit ray from the shooter at a target, out to the
/// weapon's range, and queues damage for what it meets first.
#[allow(clippy::too_many_arguments)]
fn fire_ray(
    world: &World,
    seed: u64,
    tick: u32,
    sh: &Shooter,
    slot: usize,
    w: &Weapon,
    r: Row,
    out: &mut Out,
    push: &mut impl FnMut(&mut Out, EntityId, EventKind),
) {
    let me = sh.me;
    let source = sh.id;
    let rnd = rand_u64(seed, tick, source.0, stream::WEAPON_SPREAD + slot as u64);
    let dir = apply_spread((world.aim(r) - me).normalize_or_zero(), w.spread, rnd);
    let end = me + dir * w.range;
    let hit = world.cast(me, end, w.targets, sh.owner, 0.0, me, sh.source.in_air());
    let to = hit.map_or(end, |h| h.point);
    out.beams.push(Beam {
        from: me,
        to,
        owner: sh.owner,
        source,
        slot: slot as u8,
    });
    let Some(hit) = hit else {
        return;
    };
    if let Some(row) = hit.row {
        let by = ShotFrom {
            attacker: sh.handle,
            from: me.xy(),
        };
        let (target, kind) = world.damage(row, w.damage, by);
        push(out, target, kind);
    } else if let Some(j) = hit.shield {
        let (target, kind) = world.shield_damage(j, w.damage);
        push(out, target, kind);
    }
    out.impacts.push(Impact {
        pos: to,
        radius: 0.0,
        source,
        seq: slot as u32,
        shield: match hit.row {
            Some(r) => world.personal_shield(r),
            None => (hit.shield.and_then(|j| world.st.bubble(j))).map(|(c, _)| c),
        },
    });
}

/// Fires a slug from the shooter through a target, out to the weapon's
/// range or to the terrain or enemy bubble that stops it, and queues
/// damage for every enemy on its line. A target lower than the gun is
/// aimed at as high as the slug still hits it, so that the slug flies on
/// over level ground.
fn fire_slug(
    world: &World,
    sh: &Shooter,
    slot: usize,
    w: &Weapon,
    r: Row,
    out: &mut Out,
    push: &mut impl FnMut(&mut Out, EntityId, EventKind),
) {
    let me = sh.me;
    let mut aim = world.aim(r);
    let top = match r {
        Row::Unit(j) => aim.z + world.types[j].def().radius,
        Row::Structure(j) => world.st.bounds(j).1.z,
    };
    aim.z = aim.z.max(me.z.min(top + w.damage_radius - 1.0));
    let d = (aim - me).normalize_or_zero() * w.range;
    let ground = world.terrain_hit(me, me + d, w.range);
    let mut stop = ground.unwrap_or(1.0);
    let mut shield: Option<usize> = None;
    let mid = (me + d * 0.5).xy();
    let half = w.range * 0.5;
    world
        .st
        .for_each_enemy_bubble(mid, half, sh.owner, |c, radius, j| {
            if (me - c).length_squared() > radius * radius
                && let Some(s) = segment_sphere(me, d, c, radius)
                && s < stop
            {
                stop = s;
                shield = Some(j);
            }
        });
    // Each with where the slug meets it. A personal shield stops the slug
    // as a bubble does.
    let mut struck: Vec<(f32, Row)> = Vec::new();
    let mut stopper: Option<Row> = None;
    for layer in [Layer::Land, Layer::Air] {
        if !w.targets.hits(layer) {
            continue;
        }
        let g = world.grid.layer(layer);
        let reach = half + g.max_radius + max_step(layer) + w.damage_radius;
        world.grid.for_each_near(layer, mid, reach, |e| {
            let j = g.rows[e] as usize;
            let radius = world.types[j].def().radius + w.damage_radius;
            if g.owner[e] == sh.owner {
                return;
            }
            if let Some(s) = segment_sphere(me, d, world.centre(j), radius) {
                struck.push((s, Row::Unit(j)));
                if s < stop && world.personal_shield(Row::Unit(j)).is_some() {
                    stop = s;
                    shield = None;
                    stopper = Some(Row::Unit(j));
                }
            }
        });
    }
    if w.targets.hits(Layer::Land) && !world.st.grid.is_empty() {
        let wide = Vec3::new(w.damage_radius, w.damage_radius, w.damage_radius);
        world
            .st
            .grid
            .for_each_near(mid, half + w.damage_radius, |j| {
                let (lo, hi) = world.st.bounds(j);
                if world.st.owner[j] != sh.owner
                    && let Some(s) = segment_box(me, d, lo - wide, hi + wide)
                {
                    struck.push((s, Row::Structure(j)));
                }
            });
    }
    let by = ShotFrom {
        attacker: sh.handle,
        from: me.xy(),
    };
    for &(_, row) in struck.iter().filter(|x| x.0 <= stop) {
        let (target, kind) = world.damage(row, w.damage, by);
        push(out, target, kind);
    }
    if let Some(j) = shield {
        let (target, kind) = world.shield_damage(j, w.damage);
        push(out, target, kind);
    }
    let to = me + d * stop;
    out.beams.push(Beam {
        from: me,
        to,
        owner: sh.owner,
        source: sh.id,
        slot: slot as u8,
    });
    if stop < 1.0 {
        out.impacts.push(Impact {
            pos: to,
            radius: 0.0,
            source: sh.id,
            seq: slot as u32,
            shield: match stopper {
                Some(r) if shield.is_none() => world.personal_shield(r),
                _ => (shield.and_then(|j| world.st.bubble(j))).map(|(c, _)| c),
            },
        });
    }
}

/// The handle of the unit in dense row `row`.
pub(crate) fn handle_of_row(slot: &[u32], slots: &SlotTable, row: usize) -> UnitHandle {
    let index = slot[row];
    UnitHandle {
        index,
        generation: slots.generation(index),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shell from [`lofted_velocity`] leaves at its elevation and passes
    /// through the aim point at the flight time it returns, uphill and
    /// downhill, and a target too high for the angle has no solution.
    #[test]
    fn lofted_path_meets_the_aim_point() {
        let from = Vec3::new(0.0, 0.0, 2.0);
        let up = std::f32::consts::FRAC_PI_4;
        for to in [
            Vec3::new(900.0, 100.0, 2.0),
            Vec3::new(-4_000.0, 500.0, 600.0),
            Vec3::new(800.0, -11_900.0, -900.0),
        ] {
            let (vel, time) = lofted_velocity(from, to, up).unwrap();
            let angle = libm::atan2f(vel.z, vel.xy().length());
            assert!((angle - up).abs() < 1e-5, "{angle}");
            let at = from + vel * time - Vec3::new(0.0, 0.0, 0.5 * GRAVITY * time * time);
            assert!((at - to).length() < 0.5, "{at:?}");
        }
        assert!(lofted_velocity(from, Vec3::new(500.0, 0.0, 600.0), up).is_none());
        assert!(lofted_velocity(from, from + Vec3::new(0.0, 0.0, 50.0), up).is_none());
    }

    /// Long-range shells land before their lifetime ends, even at full
    /// range onto ground a kilometre below the gun.
    #[test]
    fn long_range_shells_land_within_their_lifetime() {
        use crate::projectiles::lifetime_ticks;
        let w = &StructureTypeId::ARTILLERY_T3.def().weapons[0];
        assert!(w.elevation > 0.0 && w.structures_first);
        let to = Vec3::new(w.range, 0.0, -1_024.0);
        let (_, time) = lofted_velocity(Vec3::ZERO, to, w.elevation).unwrap();
        assert!(
            time / TICK_SECONDS < f32::from(lifetime_ticks(w)),
            "{time} s"
        );
    }

    /// The analytic shell path from [`ballistic_velocity`] passes through
    /// the aim point at the flight time it returns, uphill and downhill.
    #[test]
    fn ballistic_path_meets_the_aim_point() {
        let from = Vec3::new(0.0, 0.0, 2.0);
        for to in [
            Vec3::new(300.0, 100.0, 2.0),
            Vec3::new(-400.0, 50.0, 60.0),
            Vec3::new(80.0, -700.0, -40.0),
        ] {
            let (vel, time) = ballistic_velocity(from, to, 105.0).unwrap();
            assert!((vel.length() - 105.0).abs() < 1e-3);
            let at = from + vel * time - Vec3::new(0.0, 0.0, 0.5 * GRAVITY * time * time);
            assert!((at - to).length() < 0.05, "{at:?} vs {to:?}");
        }
        // Out of reach, the shell goes at 45 degrees.
        let (vel, _) = ballistic_velocity(from, Vec3::new(5000.0, 0.0, 0.0), 50.0).unwrap();
        assert!((vel.x - vel.z).abs() < 1e-3);
        assert!(ballistic_velocity(from, from + Vec3::new(0.0, 0.0, 50.0), 50.0).is_none());
    }

    /// A shot aimed by [`intercept_time`] reaches the moving target at the
    /// time it returns.
    #[test]
    fn intercept_meets_a_moving_target() {
        let from = Vec3::new(0.0, 0.0, 0.0);
        let p = Vec3::new(120.0, 0.0, 0.0);
        let v = Vec3::new(0.0, 9.0, 0.0);
        let t = intercept_time(from, p, v, 120.0).unwrap();
        let at = p + v * t;
        let shot = at.normalize_or_zero() * 120.0 * t;
        assert!((shot - at).length() < 1e-3);
        // A target outrunning the shot, straight away, cannot be met.
        assert!(intercept_time(from, p, Vec3::new(200.0, 0.0, 0.0), 120.0).is_none());
    }

    /// A shot aimed by [`lead_aircraft`] passes close to an aircraft that
    /// turns steadily as phase 3 moves it, tick by tick; aimed as if the
    /// aircraft flew straight, it misses by more than an aircraft's
    /// radius.
    #[test]
    fn lead_meets_a_turning_target() {
        let from = Vec3::new(0.0, 0.0, 10.0);
        for (turn, speed, start) in [
            (0.92, 55.0, Vec2::new(120.0, 40.0)),
            (-1.1, 45.0, Vec2::new(-60.0, 110.0)),
            (0.5, 35.0, Vec2::new(30.0, -130.0)),
        ] {
            let step = |h: f32| Vec2::new(libm::cosf(h), libm::sinf(h)) * (speed * TICK_SECONDS);
            let theta = turn * TICK_SECONDS;
            let h = 1.0;
            let p = (start + step(h)).extend(60.0);
            let v = (p - start.extend(60.0)) / TICK_SECONDS;
            let miss = |turn: f32| {
                let vel =
                    (lead_aircraft(from, p, v, turn, 300.0) - from).normalize_or_zero() * 300.0;
                let (mut q, mut h, mut best) = (p, h, f32::INFINITY);
                for k in 1..20 {
                    h += theta;
                    q += step(h).extend(0.0);
                    let a = from + vel * ((k - 1) as f32 * TICK_SECONDS);
                    let d = vel * TICK_SECONDS;
                    let s = ((q - a).dot(d) / d.dot(d)).clamp(0.0, 1.0);
                    best = best.min((a + d * s - q).length());
                }
                best
            };
            let (turning, linear) = (miss(turn), miss(0.0));
            assert!(turning < 0.1, "turning lead misses by {turning} m");
            assert!(linear > 1.5, "straight lead misses by only {linear} m");
        }
    }

    #[test]
    fn segment_meets_sphere_where_it_enters() {
        let a = Vec3::new(0.0, 0.0, 0.0);
        let d = Vec3::new(10.0, 0.0, 0.0);
        let s = segment_sphere(a, d, Vec3::new(5.0, 0.0, 0.0), 1.0).unwrap();
        assert!((s - 0.4).abs() < 1e-6);
        assert_eq!(
            segment_sphere(a, d, Vec3::new(0.5, 0.0, 0.0), 1.0),
            Some(0.0)
        );
        assert_eq!(segment_sphere(a, d, Vec3::new(5.0, 2.0, 0.0), 1.0), None);
        assert_eq!(segment_sphere(a, d, Vec3::new(12.0, 0.0, 0.0), 1.0), None);
    }

    #[test]
    fn spread_stays_within_its_cone() {
        let dir = Vec3::new(3.0, 4.0, 0.0);
        for k in 0..200 {
            let r = crate::rng::rand_u64(1, k, 0, 0);
            let out = apply_spread(dir, 0.05, r);
            assert!((out.length() - 5.0).abs() < 1e-4);
            let angle = libm::acosf((out.dot(dir) / 25.0).min(1.0));
            assert!(angle <= 0.0501, "{angle}");
        }
    }

    /// A target that leaves vision between phase 2 and phase 4, but stays
    /// on radar, is not shot at by weapons that need vision: direct fire
    /// and beams hold their fire and stay ready. Artillery still fires.
    #[test]
    fn weapons_that_need_vision_hold_fire_when_it_is_lost() {
        use crate::commands::{Command, CommandKind};
        use crate::unit_types::UnitTypeId as U;
        use std::sync::Arc;
        let mut sim = Sim::new(1, Arc::new(Heightmap::flat(101, 101)));
        let spawns = [
            (0, U::LIGHT_TANK, Vec2::new(300.0, 500.0)),
            (0, U::LIGHT_ARTILLERY, Vec2::new(300.0, 530.0)),
            (0, U::ASSAULT_WALKER, Vec2::new(300.0, 470.0)),
            (1, U::COMMANDER, Vec2::new(400.0, 500.0)),
        ];
        for (seq, &(player, unit_type, pos)) in spawns.iter().enumerate() {
            let kind = CommandKind::DebugSpawn { pos, unit_type };
            let cmd = Command {
                tick: 0,
                player,
                seq: seq as u32,
                kind,
            };
            sim.insert_command(cmd).unwrap();
        }
        for _ in 0..20 {
            sim.tick();
        }
        // Player 0's shooters; the enemy commander fires back.
        let u = &sim.units;
        let mine: Vec<usize> = (0..u.len()).filter(|&i| u.owner[i] == 0).collect();
        for &i in &mine {
            let n = sim.units.unit_type[i].def().weapons.len();
            for ws in &mut sim.units.combat[i].weapons[..n] {
                assert!(ws.target.is_some(), "{:?}", sim.units.unit_type[i]);
                ws.reload = 0;
                ws.beam = 0;
            }
        }
        // The target is now on radar only.
        sim.intel.players[0].cells.fill(flags::RADAR);
        sim.fire_weapons();
        let shots: Vec<EntityId> = sim
            .events
            .events
            .iter()
            .filter(|e| matches!(e.kind, EventKind::SpawnProjectile(p) if p.owner == 0))
            .map(|e| e.source)
            .collect();
        let id_of = |t: UnitTypeId| {
            let u = &sim.units;
            u.id[(0..u.len()).find(|&i| u.unit_type[i] == t).unwrap()]
        };
        assert_eq!(shots, [id_of(U::LIGHT_ARTILLERY)]);
        assert!(sim.beams.iter().all(|b| b.owner != 0));
        for &i in &mine {
            let t = sim.units.unit_type[i];
            if t != U::LIGHT_ARTILLERY {
                assert!(sim.units.combat[i].weapons.iter().all(|w| w.reload == 0));
            }
        }
    }
}
