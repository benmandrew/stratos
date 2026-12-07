//! Scouting. Land scouts roam deposits and enemy starts. The first air
//! scout watches the nearest enemy base, where the commander stays, from a
//! point clear of known anti-air, and reaches it round the anti-air on a
//! wide ring. The others roam enemy starts and the map, avoiding known
//! anti-air.

use std::f32::consts::TAU;

use sim::rng::unit_f32;
use sim::{CommandKind, Layer, UnitTypeId as U, Vec2, Weapon};

use super::army::{Role, role};
use super::{Brain, stream};

/// The watcher looks from one of these distances round the point it
/// watches, on one of [`WATCH_BEARINGS`] bearings: the nearest clear of
/// known anti-air. An air scout sees 700 m.
const WATCH_RADII_M: [f32; 6] = [250.0, 450.0, 620.0, 800.0, 1_000.0, 1_300.0];
const WATCH_BEARINGS: usize = 16;
/// Known anti-air is given this much room beyond its reach.
const AA_MARGIN_M: f32 = 150.0;
/// Air scouts go round known anti-air on a ring this far from the point
/// they watch, from one of [`DETOUR_STEPS`] bearings to the next.
const DETOUR_RADIUS_M: f32 = 2_000.0;
const DETOUR_STEPS: usize = 8;
/// A blip this close to the enemy start may be the commander.
const BLIP_WATCH_M: f32 = 700.0;
/// An air scout's order is changed only when the point it should head for
/// moves this far.
const RETARGET_M: f32 = 60.0;

/// The furthest reach of a weapon list against aircraft.
pub(super) fn air_reach(weapons: &[Weapon]) -> f32 {
    weapons
        .iter()
        .filter(|w| w.targets.hits(Layer::Air))
        .map(|w| w.range)
        .fold(0.0, f32::max)
}

fn bearing(v: Vec2) -> f32 {
    libm::atan2f(v.y, v.x)
}

fn unit_at(angle: f32) -> Vec2 {
    Vec2::new(libm::cosf(angle), libm::sinf(angle))
}

/// Distance from `p` to the segment from `a` to `b`.
pub(super) fn segment_distance(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_squared();
    let t = if len2 > 1e-6 {
        ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (a + ab * t - p).length()
}

impl Brain<'_> {
    /// Known enemy anti-air on the ground: turrets seen or remembered,
    /// and land units in vision. Each is a position and its reach with a
    /// margin.
    pub(super) fn known_anti_air(&self) -> Vec<(Vec2, f32)> {
        let s = self.s;
        let mut out = Vec::new();
        for x in &s.enemy_structures {
            let r = air_reach(x.stype.def().weapons);
            if r > 0.0 && x.owner != self.me {
                out.push((x.footprint.centre(), r + AA_MARGIN_M));
            }
        }
        for g in &s.ghosts {
            let r = air_reach(g.stype.def().weapons);
            if r > 0.0 && g.owner != self.me {
                out.push((g.footprint.centre(), r + AA_MARGIN_M));
            }
        }
        for u in &s.enemy_units {
            let d = u.unit_type.def();
            let r = air_reach(d.weapons);
            if r > 0.0 && d.layer == Layer::Land {
                out.push((u.pos.xy(), r + AA_MARGIN_M));
            }
        }
        out
    }

    /// The point the watcher watches: the enemy commander if seen; else
    /// the blip nearest the enemy start, if one is close to it; else the
    /// enemy start itself.
    pub(super) fn watch_centre(&self) -> Vec2 {
        let s = self.s;
        let start = self.enemy_base;
        if let Some(c) = s
            .enemy_units
            .iter()
            .filter(|u| u.unit_type.is_commander() && self.standing_enemy(u.owner))
            .map(|u| u.pos.xy())
            .min_by(|a, b| {
                (*a - start)
                    .length_squared()
                    .total_cmp(&(*b - start).length_squared())
            })
        {
            return c;
        }
        s.blips
            .iter()
            .map(|b| b.pos)
            .filter(|&p| (p - start).length() < BLIP_WATCH_M)
            .min_by(|a, b| {
                (*a - start)
                    .length_squared()
                    .total_cmp(&(*b - start).length_squared())
                    .then(a.x.total_cmp(&b.x))
                    .then(a.y.total_cmp(&b.y))
            })
            .unwrap_or(start)
    }

    /// Where an air scout at `from` should head to watch `centre`: the
    /// nearest watch point clear of known anti-air, straight if the way
    /// there is clear, else the next point round a wide ring towards it.
    fn watch_route(&self, from: Vec2, centre: Vec2, aa: &[(Vec2, f32)]) -> Vec2 {
        let exposure = |p: Vec2| aa.iter().filter(|(at, r)| (p - *at).length() < *r).count();
        let mut best: Option<(usize, usize, f32, Vec2)> = None;
        for (ring, &r) in WATCH_RADII_M.iter().enumerate() {
            for k in 0..WATCH_BEARINGS {
                let p = self.clamp(centre + unit_at(k as f32 * TAU / WATCH_BEARINGS as f32) * r);
                let key = (exposure(p), ring, (p - from).length(), p);
                if best.is_none_or(|b| (key.0, key.1, key.2) < (b.0, b.1, b.2)) {
                    best = Some(key);
                }
            }
        }
        let goal = best.map_or(centre, |b| b.3);
        let clear = |a: Vec2, b: Vec2| aa.iter().all(|(at, r)| segment_distance(*at, a, b) >= *r);
        if clear(from, goal) {
            return goal;
        }
        // Round the ring, one step at a time, the short way towards the
        // goal's bearing; straight in once on it.
        let step = TAU / DETOUR_STEPS as f32;
        let sector = |p: Vec2| {
            let b = bearing(p - centre).rem_euclid(TAU);
            (libm::roundf(b / step) as usize) % DETOUR_STEPS
        };
        let (here, there) = (sector(from), sector(goal));
        if here == there {
            return goal;
        }
        let ahead = (there + DETOUR_STEPS - here) % DETOUR_STEPS;
        let next = if ahead <= DETOUR_STEPS / 2 {
            (here + 1) % DETOUR_STEPS
        } else {
            (here + DETOUR_STEPS - 1) % DETOUR_STEPS
        };
        self.clamp(centre + unit_at(next as f32 * step) * DETOUR_RADIUS_M)
    }

    /// Idle scouts head for a random deposit or enemy start; air scouts
    /// for a random enemy start or point on the map clear of known
    /// anti-air. The first air scout watches the nearest enemy base, so
    /// that bombers, gunships and armies can find the commander.
    pub(super) fn scout(&mut self) {
        let s = self.s;
        let info = &s.map.info;
        let enemy_starts: Vec<Vec2> = s
            .match_state
            .standing()
            .filter(|&p| p != self.me)
            .filter_map(|p| info.starts.get(usize::from(p)).copied())
            .collect();
        let aa = self.known_anti_air();
        let mut orders = Vec::new();
        let watcher = s
            .units
            .iter()
            .find(|u| u.info.unit_type == U::AIR_SCOUT)
            .map(|u| u.info.handle);
        if let Some(u) = watcher.and_then(|h| self.free_units().find(|u| u.info.handle == h)) {
            let here = u.info.pos.xy();
            let to = self.watch_route(here, self.watch_centre(), &aa);
            let stale = match u.move_target {
                Some(t) => (t - to).length() > RETARGET_M,
                None => (here - to).length() > 2.0 * RETARGET_M,
            };
            if stale {
                orders.push((u.info.handle, to));
            }
        }
        for u in self.free_units() {
            let r = role(u.info.unit_type);
            if !matches!(r, Role::Scout | Role::AirScout)
                || u.move_target.is_some()
                || Some(u.info.handle) == watcher
            {
                continue;
            }
            let key = u.info.id.0;
            let pick = self.rand(key, stream::SCOUT);
            let target = if r == Role::Scout && !info.deposits.is_empty() && !pick.is_multiple_of(3)
            {
                info.deposits[(pick >> 8) as usize % info.deposits.len()]
            } else if !enemy_starts.is_empty() && pick.is_multiple_of(2) {
                enemy_starts[(pick >> 8) as usize % enemy_starts.len()]
            } else {
                let r = self.rand(key, stream::JITTER);
                Vec2::new(
                    unit_f32(r) * self.extent.x,
                    unit_f32(r << 24) * self.extent.y,
                )
            };
            let target = self.clamp(target);
            // Air scouts keep out of known anti-air.
            if r == Role::AirScout
                && aa
                    .iter()
                    .any(|(at, reach)| (target - *at).length() < *reach)
            {
                continue;
            }
            orders.push((u.info.handle, target));
        }
        for (h, target) in orders {
            self.push(CommandKind::Move {
                units: vec![h],
                target,
            });
        }
    }
}
