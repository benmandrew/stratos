//! Combat: target acquisition (phase 2), weapons fire (phase 4), and the
//! hit tests that weapons and projectiles share.
//!
//! Both passes run in parallel over units. Each unit writes only its own
//! combat row. Shots, hits and damage go out as events, numbered per
//! shooter, for phase 6 to apply in sorted order. Every unit is visible to
//! every player until intel lands in M6.

use rayon::prelude::*;

use crate::events::{Event, EventKind, NewProjectile};
use crate::heightmap::Heightmap;
use crate::math::Vec3;
use crate::rng::{rand_u64, stream, unit_f32};
use crate::sim::{Sim, TICK_SECONDS};
use crate::slots::SlotTable;
use crate::spatial::{MAX_STEP_M, SpatialGrid};
use crate::unit_types::{
    GRAVITY, Layer, MAX_RADIUS, Targets, UnitType, UnitTypeId, Weapon, WeaponKind,
};
use crate::units::{Combat, EntityId, Order, UnitHandle, Units};

/// Each unit looks for new targets once in this many ticks, on the tick
/// where `(tick + entity ID) % SCAN_PERIOD == 0`.
pub const SCAN_PERIOD: u64 = 5;

/// Terrain is sampled along shots at most this far apart, in metres.
const TERRAIN_STEP_M: f32 = 5.0;
/// Bisection steps that refine a terrain hit between two samples.
const TERRAIN_REFINE: u32 = 8;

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

/// Where a shot with area damage, or a beam, hit this tick, for the
/// client. Not part of the state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Impact {
    pub pos: Vec3,
    pub radius: f32,
    pub source: EntityId,
    pub seq: u32,
}

/// The centre of a unit's bounding sphere.
pub fn centre(pos: Vec3, t: &UnitType) -> Vec3 {
    Vec3::new(pos.x, pos.y, pos.z + t.centre_height())
}

/// Whether a target at squared distance `d2` lies within a weapon's band.
fn in_band(w: &Weapon, d2: f32) -> bool {
    d2 <= w.range * w.range && d2 >= w.min_range * w.min_range
}

/// The first thing a segment meets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// Fraction of the segment travelled, in `[0, 1]`.
    pub t: f32,
    pub point: Vec3,
    /// The dense row of the unit hit, or `None` for terrain.
    pub unit: Option<usize>,
}

/// Read-only view of the world for hit tests, after movement. The grid
/// holds positions from the start of the tick; tests widen their reach by
/// [`MAX_STEP_M`] and use the current positions.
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
}

impl World<'_> {
    pub fn resolve(&self, h: UnitHandle) -> Option<usize> {
        self.slots.resolve(h.index, h.generation)
    }

    pub fn centre(&self, j: usize) -> Vec3 {
        centre(self.pos[j], self.types[j].def())
    }

    /// The unit's velocity over the last tick.
    pub fn velocity(&self, j: usize) -> Vec3 {
        (self.pos[j] - self.prev[j]) / TICK_SECONDS
    }

    /// The first enemy of `owner`, in a layer `targets` covers, or terrain
    /// cell, that the segment from `a` to `b` meets. Friendly units are
    /// passed through. Aircraft count as hit within `fuse` metres of their
    /// bounding sphere: shells with a proximity fuse burst beside them.
    /// Ties between units go to the lower entity ID.
    pub fn cast(&self, a: Vec3, b: Vec3, targets: Targets, owner: u8, fuse: f32) -> Option<Hit> {
        let d = b - a;
        let len = d.length();
        let terrain = self.terrain_hit(a, b, len);
        let limit = terrain.unwrap_or(1.0);
        let mut best: Option<(f32, EntityId, usize)> = None;
        let mid = ((a + b) * 0.5).xy();
        let reach = len * 0.5 + MAX_RADIUS + MAX_STEP_M + fuse;
        for layer in [Layer::Land, Layer::Air] {
            if !targets.hits(layer) {
                continue;
            }
            let margin = match layer {
                Layer::Land => 0.0,
                Layer::Air => fuse,
            };
            let g = self.grid.layer(layer);
            self.grid.for_each_near(layer, mid, reach, |e| {
                if g.owner[e] == owner {
                    return;
                }
                let j = g.rows[e] as usize;
                let t = self.types[j].def();
                let Some(s) = segment_sphere(a, d, centre(self.pos[j], t), t.radius + margin)
                else {
                    return;
                };
                if s > limit {
                    return;
                }
                let key = (s, self.id[j]);
                if best.is_none_or(|(bs, bid, _)| key < (bs, bid)) {
                    best = Some((s, self.id[j], j));
                }
            });
        }
        match (best, terrain) {
            (Some((s, _, j)), _) => Some(Hit {
                t: s,
                point: a + d * s,
                unit: Some(j),
            }),
            (None, Some(s)) => Some(Hit {
                t: s,
                point: a + d * s,
                unit: None,
            }),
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

    /// Calls `f(row)` for every enemy of `owner`, in a layer `targets`
    /// covers, whose bounding sphere reaches within `radius` of `p`, in a
    /// fixed order.
    pub fn for_each_in_blast(
        &self,
        p: Vec3,
        radius: f32,
        targets: Targets,
        owner: u8,
        mut f: impl FnMut(usize),
    ) {
        let reach = radius + MAX_RADIUS + MAX_STEP_M;
        for layer in [Layer::Land, Layer::Air] {
            if !targets.hits(layer) {
                continue;
            }
            let g = self.grid.layer(layer);
            self.grid.for_each_near(layer, p.xy(), reach, |e| {
                if g.owner[e] == owner {
                    return;
                }
                let j = g.rows[e] as usize;
                let t = self.types[j].def();
                let r = radius + t.radius;
                if (centre(self.pos[j], t) - p).length_squared() <= r * r {
                    f(j);
                }
            });
        }
    }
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

impl Sim {
    /// Phase 2: checks each weapon's target and, on the unit's scan tick,
    /// looks for a new one. A weapon keeps its target while it is alive
    /// and in range. Under an attack order, weapons that can hit the
    /// ordered unit aim only at it.
    pub(crate) fn acquire_targets(&mut self) {
        let tick = u64::from(self.tick);
        let Units {
            id,
            slot,
            pos,
            owner,
            unit_type,
            order,
            combat,
            slots,
            ..
        } = &mut self.units;
        let grid = &self.spatial;
        let (id, slot, pos, owner, unit_type, order, slots) =
            (&*id, &*slot, &*pos, &*owner, &*unit_type, &*order, &*slots);
        combat
            .par_iter_mut()
            .enumerate()
            .with_min_len(MIN_LEN)
            .for_each(|(i, c)| {
                let t = unit_type[i].def();
                if t.weapons.is_empty() {
                    return;
                }
                let me = centre(pos[i], t);
                let mine = owner[i];
                let scan = (tick + id[i].0).is_multiple_of(SCAN_PERIOD);
                let forced = match order[i] {
                    Order::Attack(h) => slots.resolve(h.index, h.generation).map(|j| (h, j)),
                    _ => None,
                };
                // Whether row `j` is a target `w` may keep.
                let valid = |w: &Weapon, j: usize| {
                    let tj = unit_type[j].def();
                    owner[j] != mine
                        && w.targets.hits(tj.layer)
                        && in_band(w, (centre(pos[j], tj) - me).length_squared())
                };
                let mut engaged = false;
                for (w, ws) in t.weapons.iter().zip(&mut c.weapons) {
                    if let Some((h, j)) = forced
                        && w.targets.hits(unit_type[j].def().layer)
                    {
                        ws.target = valid(w, j).then_some(h);
                        engaged |= ws.target.is_some();
                        continue;
                    }
                    let kept = ws
                        .target
                        .and_then(|h| slots.resolve(h.index, h.generation))
                        .is_some_and(|j| valid(w, j));
                    if !kept {
                        ws.target = None;
                        if scan {
                            ws.target = nearest_target(grid, id, slot, slots, w, me, mine);
                        }
                    }
                    if forced.is_none() {
                        engaged |= ws.target.is_some();
                    }
                }
                c.engaged = engaged;
            });
    }

    /// Phase 4: each weapon counts down its reload and fires at its target
    /// if it is ready and the target is still in range after movement.
    /// Projectiles are queued for phase 6 to create; instant hits queue
    /// their damage at once.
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
            ..
        } = &mut self.units;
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
        };
        let out = combat
            .par_iter_mut()
            .enumerate()
            .with_min_len(MIN_LEN)
            .fold(Out::default, |mut out, (i, c)| {
                fire_unit(&world, seed, tick, i, c, &mut out);
                out
            })
            .reduce(Out::default, Out::merge);
        self.events.merge([out.events]);
        self.beams = out.beams;
        self.beams.sort_unstable_by_key(|b| (b.source, b.slot));
        self.impacts = out.impacts;
    }
}

/// The nearest enemy of `mine` that `w` can hit from `me`, by distance
/// and then entity ID.
fn nearest_target(
    grid: &SpatialGrid,
    id: &[EntityId],
    slot: &[u32],
    slots: &SlotTable,
    w: &Weapon,
    me: Vec3,
    mine: u8,
) -> Option<UnitHandle> {
    let mut best: Option<(f32, EntityId, u32)> = None;
    let r2 = w.range * w.range;
    let min2 = w.min_range * w.min_range;
    for layer in [Layer::Land, Layer::Air] {
        if !w.targets.hits(layer) {
            continue;
        }
        let g = grid.layer(layer);
        grid.for_each_ring(layer, me.xy(), w.range, |e| {
            let bound = best.map_or(r2, |b| b.0);
            if g.owner[e] == mine {
                return bound;
            }
            let row = g.rows[e];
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
            if d2 > r2 || d2 < min2 {
                return bound;
            }
            let key = (d2, id[row as usize]);
            if best.is_none_or(|(bd, bid, _)| key < (bd, bid)) {
                best = Some((d2, key.1, row));
            }
            best.map_or(r2, |b| b.0)
        });
    }
    Some(handle_of_row(slot, slots, best?.2 as usize))
}

fn fire_unit(world: &World, seed: u64, tick: u32, i: usize, c: &mut Combat, out: &mut Out) {
    let t = world.types[i].def();
    if t.weapons.is_empty() {
        return;
    }
    let me = centre(world.pos[i], t);
    let mine = world.owner[i];
    let source = world.id[i];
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
    for (slot, (w, ws)) in t.weapons.iter().zip(&mut c.weapons).enumerate() {
        ws.reload = ws.reload.saturating_sub(1);
        let in_range = ws.target.and_then(|h| {
            let j = world.resolve(h)?;
            in_band(w, (world.centre(j) - me).length_squared()).then_some((h, j))
        });
        if ws.beam > 0 {
            match in_range {
                Some((_, j)) => {
                    ws.beam -= 1;
                    fire_ray(world, seed, tick, i, slot, w, me, j, out, &mut push);
                }
                None => ws.beam = 0,
            }
            continue;
        }
        let Some((h, j)) = in_range else {
            continue;
        };
        if ws.reload > 0 {
            continue;
        }
        let r = rand_u64(seed, tick, source.0, stream::WEAPON_SPREAD + slot as u64);
        let aim = world.centre(j);
        let new = |origin: Vec3, vel: Vec3, target: Option<UnitHandle>| NewProjectile {
            owner: mine,
            unit_type: world.types[i],
            slot: slot as u8,
            origin,
            vel,
            target,
        };
        let shot = match w.kind {
            WeaponKind::Direct => {
                let v = world.velocity(j);
                let at = intercept_time(me, aim, v, w.speed).map_or(aim, |s| aim + v * s);
                let vel = (at - me).normalize_or_zero() * w.speed;
                Some(new(me, apply_spread(vel, w.spread, r), None))
            }
            WeaponKind::Ballistic => {
                let v = world.velocity(j);
                // Lead by the flight time, refined once.
                let mut at = aim;
                let mut vel = None;
                for _ in 0..2 {
                    vel = ballistic_velocity(me, at, w.speed);
                    if let Some((_, time)) = vel {
                        at = aim + Vec3::new(v.x, v.y, 0.0) * time;
                    }
                }
                vel.map(|(vel, _)| new(me, apply_spread(vel, w.spread, r), None))
            }
            WeaponKind::Homing { .. } => {
                let to = (aim - me).normalize_or_zero();
                let loft = match world.types[j].def().layer {
                    Layer::Land => MISSILE_LOFT,
                    Layer::Air => 0.0,
                };
                let dir = (to + Vec3::new(0.0, 0.0, loft)).normalize_or_zero() * w.speed;
                Some(new(me, apply_spread(dir, w.spread, r), Some(h)))
            }
            WeaponKind::Bomb => {
                let vel = world.velocity(i);
                let drop = me.z - aim.z;
                let fall = (2.0 * drop.max(0.0) / GRAVITY).sqrt();
                let landing = me.xy() + vel.xy() * fall;
                let target = aim.xy() + world.velocity(j).xy() * fall;
                let tolerance = (0.5 * w.damage_radius).max(3.0);
                ((landing - target).length_squared() <= tolerance * tolerance)
                    .then(|| new(me, vel, None))
            }
            WeaponKind::Instant { beam_ticks } => {
                ws.beam = beam_ticks - 1;
                fire_ray(world, seed, tick, i, slot, w, me, j, out, &mut push);
                None
            }
        };
        // A bomb only reloads once it drops.
        let fired = matches!(w.kind, WeaponKind::Instant { .. }) || shot.is_some();
        if let Some(p) = shot {
            push(out, EntityId::NONE, EventKind::SpawnProjectile(p));
        }
        if fired {
            ws.reload = w.reload_ticks();
        }
    }
}

/// Casts an instant-hit ray from `me` at row `j`, out to the weapon's
/// range, and queues damage for what it meets first.
#[allow(clippy::too_many_arguments)]
fn fire_ray(
    world: &World,
    seed: u64,
    tick: u32,
    i: usize,
    slot: usize,
    w: &Weapon,
    me: Vec3,
    j: usize,
    out: &mut Out,
    push: &mut impl FnMut(&mut Out, EntityId, EventKind),
) {
    let source = world.id[i];
    let r = rand_u64(seed, tick, source.0, stream::WEAPON_SPREAD + slot as u64);
    let dir = apply_spread((world.centre(j) - me).normalize_or_zero(), w.spread, r);
    let end = me + dir * w.range;
    let hit = world.cast(me, end, w.targets, world.owner[i], 0.0);
    let to = hit.map_or(end, |h| h.point);
    out.beams.push(Beam {
        from: me,
        to,
        owner: world.owner[i],
        source,
        slot: slot as u8,
    });
    let Some(hit) = hit else {
        return;
    };
    if let Some(k) = hit.unit {
        let unit = handle_of_row(world.slot, world.slots, k);
        push(
            out,
            world.id[k],
            EventKind::Damage {
                unit,
                amount: w.damage,
            },
        );
    }
    out.impacts.push(Impact {
        pos: to,
        radius: 0.0,
        source,
        seq: slot as u32,
    });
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
}
