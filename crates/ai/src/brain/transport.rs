//! Transports. All but one shuttle units from the rally point towards the
//! staging point: an idle transport loads a batch of units waiting at the
//! rally point, standing close together, and sets them down at a drop-off
//! point, so that they arrive together instead of strung out along the
//! way. The drop-off point is the staging point, or the first point back
//! from it towards the rally point, or to its side, that lies on the
//! player's side of the map, away from known enemy structures, and that a
//! flight reaches clear of known anti-air and enemy fighters. While no
//! drop-off point is clear the shuttles stop, and a transport whose
//! flight is no longer clear sets its passengers down elsewhere. The last
//! idle transport carries engineers to far deposits.
//!
//! The AI uses load and unload orders, not ferry routes: a ferry leaves
//! its pick-up point 5 s after the last unit boards, and its transports
//! set down spread round the point, so in trials most ferry trips carried
//! one or two units.

use sim::{CarryJob, CommandKind, Layer, OwnUnitInfo, UnitHandle, UnitTypeId as U, Vec2};

use super::army::{Role, role};
use super::scout::{air_reach, segment_distance};
use super::{Brain, normalised};

/// Transports wanted from each tick on, once the air factories reach
/// T2.
pub(super) const TRANSPORTS: [(usize, u32); 4] =
    [(2, 7_200), (4, 10_800), (6, 14_400), (8, 18_000)];
/// Transports kept off the shuttle, to carry engineers.
const CARRIERS: usize = 1;
/// A shuttle runs only over at least this distance from the rally point.
const SHUTTLE_MIN_M: f32 = 1_500.0;
/// Drop-off points tried, in order: this far back from the staging point
/// towards the rally point, and at each this far to either side.
const DROP_BACK_M: [f32; 10] = [
    0.0, 300.0, 600.0, 1_000.0, 1_500.0, 2_000.0, 2_500.0, 3_000.0, 3_500.0, 4_000.0,
];
const DROP_SIDE_M: [f32; 3] = [0.0, 400.0, -400.0];
/// A batch is units within this distance of its first, and takes at
/// least this many of a transport's slots.
const BATCH_RADIUS_M: f32 = 300.0;
const MIN_BATCH_SLOTS: u32 = 4;
/// A transport on its way to set down moves to a new drop-off point only
/// if it is this far from the old one.
const REROUTE_M: f32 = 200.0;
/// Enemy aircraft that hit aircraft are given this much room beyond their
/// reach: they move fast.
const FIGHTER_MARGIN_M: f32 = 600.0;
/// Transports set down only on the player's side of the map: at most
/// this share of the distance to the nearest enemy start from the base,
/// and this far from known enemy structures. Anti-air out of vision
/// cannot be avoided, so they keep out of ground the enemy may hold.
const SAFE_SHARE: f32 = 0.8;
const SAFE_FROM_STRUCTURES_M: f32 = 1_000.0;
/// Engineers are carried to sites at least this far from them.
pub(super) const LIFT_M: f32 = 1_500.0;
/// Idle transports wait this close to their park.
const PARK_RADIUS_M: f32 = 300.0;

/// Whether a flight from `a` to `b` keeps clear of every threat in `aa`.
fn clear_flight(aa: &[(Vec2, f32)], a: Vec2, b: Vec2) -> bool {
    aa.iter().all(|(at, r)| segment_distance(*at, a, b) >= *r)
}

fn is_transport(u: &OwnUnitInfo) -> bool {
    u.info.unit_type.def().is_transport()
}

fn slots(t: U) -> u32 {
    u32::from(t.def().cargo_slots())
}

fn idle_transport(u: &OwnUnitInfo) -> bool {
    u.carry_jobs.is_empty() && u.cargo.is_empty()
}

impl Brain<'_> {
    /// What threatens transports: known anti-air on the ground, and enemy
    /// aircraft in vision that hit aircraft, each with its reach and a
    /// margin.
    fn air_threats(&self) -> Vec<(Vec2, f32)> {
        let mut aa = self.known_anti_air();
        for u in &self.s.enemy_units {
            let d = u.unit_type.def();
            let r = air_reach(d.weapons);
            if r > 0.0 && d.layer == Layer::Air && self.standing_enemy(u.owner) {
                aa.push((u.pos.xy(), r + FIGHTER_MARGIN_M));
            }
        }
        aa
    }

    /// Whether transports may set down at `p`: see [`SAFE_SHARE`].
    fn safe_ground(&self, p: Vec2) -> bool {
        let s = self.s;
        let enemy = s
            .match_state
            .standing()
            .filter(|&q| q != self.me)
            .filter_map(|q| s.map.info.starts.get(usize::from(q)))
            .map(|&e| (e - p).length())
            .fold(f32::INFINITY, f32::min);
        let far = |q: Vec2| (q - p).length() >= SAFE_FROM_STRUCTURES_M;
        (p - self.base).length() <= SAFE_SHARE * enemy
            && s.enemy_structures
                .iter()
                .filter(|x| self.standing_enemy(x.owner))
                .all(|x| far(x.footprint.centre()))
            && s.ghosts
                .iter()
                .filter(|g| self.standing_enemy(g.owner))
                .all(|g| far(g.footprint.centre()))
    }

    /// Where idle transports wait: beside the air rally point, towards
    /// home.
    fn transport_park(&self) -> Vec2 {
        let side = Vec2::new(-self.forward.y, self.forward.x);
        self.clamp(self.rally + side * 150.0 - self.forward * 300.0)
    }

    /// The shuttles' drop-off point: the first of the points tried round
    /// the staging point that is open ground joined to the rally point,
    /// far enough from it, safe, and reached from it by a flight clear of
    /// `aa`.
    fn dropoff(&self, stage: Vec2, aa: &[(Vec2, f32)]) -> Option<Vec2> {
        let from = self.rally;
        let back = normalised(from - stage);
        let side = Vec2::new(-back.y, back.x);
        for b in DROP_BACK_M {
            for l in DROP_SIDE_M {
                let p = self.clamp(stage + back * b + side * l);
                if (p - from).length() < SHUTTLE_MIN_M || !self.safe_ground(p) {
                    continue;
                }
                let Some(p) = self.s.map.landing(p, from) else {
                    continue;
                };
                if clear_flight(aa, from, p) {
                    return Some(p);
                }
            }
        }
        None
    }

    /// Runs the shuttles and parks idle transports; see the module
    /// documentation.
    pub(super) fn transports(&mut self, stage: Vec2) {
        let s = self.s;
        let all: Vec<&OwnUnitInfo> = s.units.iter().filter(|u| is_transport(u)).collect();
        if all.is_empty() {
            return;
        }
        let aa = self.air_threats();
        let dropoff = self.dropoff(stage, &aa);
        let park = self.transport_park();
        let home = s.map.landing(self.rally, self.rally).unwrap_or(self.rally);
        let mut engaged = all
            .iter()
            .filter(|u| !idle_transport(u) || self.is_busy(u.info.handle))
            .count();
        let most = all.len().saturating_sub(CARRIERS);
        let mut to_park = Vec::new();
        for u in all {
            if self.is_busy(u.info.handle) {
                continue;
            }
            let here = u.info.pos.xy();
            let h = u.info.handle;
            // Where to set passengers down, from here: the drop-off
            // point, else home, else here, whichever the flight to is
            // clear; else home.
            let set_down = || {
                dropoff
                    .into_iter()
                    .chain([home])
                    .find(|&d| clear_flight(&aa, here, d))
                    .or_else(|| {
                        s.map
                            .landing(here, home)
                            .filter(|&d| clear_flight(&aa, d, d))
                    })
                    .unwrap_or(home)
            };
            match u.carry_jobs.first() {
                Some(CarryJob::Load { .. }) => {}
                Some(&CarryJob::Unload { at }) => {
                    let to = set_down();
                    let unsafe_now = !self.safe_ground(at) || !clear_flight(&aa, here, at);
                    if unsafe_now && (to - at).length() > REROUTE_M {
                        self.unload(h, to);
                    }
                }
                Some(CarryJob::Ferry { .. }) => to_park.push(h),
                None if !u.cargo.is_empty() => {
                    let to = set_down();
                    self.unload(h, to);
                }
                None => {
                    if engaged < most
                        && let Some(d) = dropoff
                        && self.shuttle(u, d, &aa)
                    {
                        engaged += 1;
                        continue;
                    }
                    let going = u
                        .move_target
                        .is_some_and(|t| (t - park).length() < PARK_RADIUS_M);
                    if (here - park).length() > PARK_RADIUS_M && !going {
                        to_park.push(h);
                    }
                }
            }
        }
        if !to_park.is_empty() {
            self.mark_busy(&to_park);
            self.push(CommandKind::Move {
                units: to_park,
                target: park,
            });
        }
    }

    /// Sends transport `t` to set its passengers down at `at`.
    fn unload(&mut self, t: UnitHandle, at: Vec2) {
        self.mark_busy(&[t]);
        self.push(CommandKind::Unload {
            transports: vec![t],
            pos: at,
            queue: false,
        });
    }

    /// Loads idle transport `t` with a batch of units waiting at the rally
    /// point, to set down at `dropoff`, if enough stand close together
    /// and the flights are clear of `aa`. Returns whether it did.
    fn shuttle(&mut self, t: &OwnUnitInfo, dropoff: Vec2, aa: &[(Vec2, f32)]) -> bool {
        let here = t.info.pos.xy();
        let reserve: Vec<&OwnUnitInfo> = self
            .free_units()
            .filter(|u| {
                role(u.info.unit_type) == Role::Land
                    && slots(u.info.unit_type) > 0
                    && self.waiting(u)
            })
            .collect();
        let near = |a: Vec2| {
            move |x: &&OwnUnitInfo, y: &&OwnUnitInfo| {
                (x.info.pos.xy() - a)
                    .length_squared()
                    .total_cmp(&(y.info.pos.xy() - a).length_squared())
                    .then(x.info.id.cmp(&y.info.id))
            }
        };
        let Some(first) = reserve.iter().copied().min_by(near(here)) else {
            return false;
        };
        let at = first.info.pos.xy();
        if !clear_flight(aa, here, at) || !clear_flight(aa, at, dropoff) {
            return false;
        }
        let mut close: Vec<&OwnUnitInfo> = reserve
            .into_iter()
            .filter(|u| (u.info.pos.xy() - at).length() < BATCH_RADIUS_M)
            .collect();
        close.sort_by(near(at));
        let mut room = u32::from(t.info.unit_type.def().capacity);
        let mut units = Vec::new();
        for u in close {
            let n = slots(u.info.unit_type);
            if n <= room {
                room -= n;
                units.push(u.info.handle);
            }
        }
        let used = u32::from(t.info.unit_type.def().capacity) - room;
        if used < MIN_BATCH_SLOTS {
            return false;
        }
        let transport = t.info.handle;
        self.mark_busy(&units);
        self.mark_busy(&[transport]);
        self.push(CommandKind::Load {
            units,
            transport,
            queue: false,
        });
        self.push(CommandKind::Unload {
            transports: vec![transport],
            pos: dropoff,
            queue: true,
        });
        true
    }

    /// Carries engineer `engineer` at `here` to `to` on an idle, empty
    /// transport, if one is free, `to` is safe ground and both flights
    /// are clear of known threats. Returns whether it did.
    pub(super) fn lift(&mut self, engineer: UnitHandle, here: Vec2, to: Vec2) -> bool {
        let s = self.s;
        let candidates: Vec<&OwnUnitInfo> = s
            .units
            .iter()
            .filter(|u| is_transport(u) && idle_transport(u) && !self.is_busy(u.info.handle))
            .collect();
        if candidates.is_empty() {
            return false;
        }
        let Some(drop) = s.map.landing(to, to).filter(|&d| self.safe_ground(d)) else {
            return false;
        };
        let aa = self.air_threats();
        if !clear_flight(&aa, here, drop) {
            return false;
        }
        let Some(t) = candidates
            .into_iter()
            .filter(|u| clear_flight(&aa, u.info.pos.xy(), here))
            .min_by(|a, b| {
                let d = |u: &OwnUnitInfo| (u.info.pos.xy() - here).length_squared();
                d(a).total_cmp(&d(b)).then(a.info.id.cmp(&b.info.id))
            })
        else {
            return false;
        };
        let transport = t.info.handle;
        self.mark_busy(&[engineer, transport]);
        self.push(CommandKind::Load {
            units: vec![engineer],
            transport,
            queue: false,
        });
        self.push(CommandKind::Unload {
            transports: vec![transport],
            pos: drop,
            queue: true,
        });
        true
    }
}
