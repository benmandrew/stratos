//! Phase 3 for aircraft: two flight models, with momentum.
//!
//! A *fixed-wing* aircraft always flies along its heading, between its
//! stall speed and its top speed. Its speed changes at a set acceleration,
//! and it turns as fast as its sideways force allows, so its turn radius
//! grows with the square of its speed. A roll rate limits how fast its
//! turn rate changes, and a hard turn bleeds speed. It attacks in passes:
//! it flies through, flies on, and turns back. Idle, it circles at a
//! loiter radius of a few hundred metres.
//!
//! A *hovering* aircraft (gunships and transports) accelerates and brakes
//! in any direction, can stop, and turns to face apart from its course.
//! It holds off a target at its weapon's range and circles it slowly,
//! facing it. Transports set down through it.
//!
//! Each aircraft cruises at its type's height above the terrain, and
//! looks ahead along its course to climb before rising ground. Its
//! vertical speed changes at a set acceleration.
//!
//! Every aircraft reads only the state at the start of the tick and
//! writes only its own row, as land units do.

use super::{AIR_SEPARATION_WEIGHT, MoveCtx, Row, heading_vec, wrap_angle};
use crate::combat::centre;
use crate::math::{Vec2, Vec3};
use crate::sim::TICK_SECONDS;
use crate::transports::HOVER_M;
use crate::unit_types::{G, STALL_SHARE, UnitType, WeaponKind};
use crate::units::{Order, Target, move_flags};

/// Fastest climb or descent of an aircraft, in metres per second.
pub(crate) const CLIMB_RATE: f32 = 25.0;
/// How fast an aircraft's climb rate changes, in m/s².
const VERTICAL_ACCEL: f32 = 10.0;
/// Near its goal or its height, an aircraft closes the gap at this rate,
/// per second, so that it settles without bobbing.
const STOP_GAIN: f32 = 2.0;
/// Aircraft never fly lower than this above the terrain, in metres.
pub(super) const MIN_AIR_CLEARANCE_M: f32 = 20.0;
/// An aircraft looks at the ground this many times along its course, this
/// many seconds of flight apart, and keeps its height above the highest.
const LOOK_SAMPLES: u32 = 4;
const LOOK_STEP_S: f32 = 1.0;

/// A fixed-wing aircraft circles at this share of its top speed, on a
/// circle at least [`LOITER_MIN_M`] across and [`LOITER_TURNS`] times its
/// turn radius at that speed.
const LOITER_SHARE: f32 = 0.6;
const LOITER_MIN_M: f32 = 300.0;
const LOITER_TURNS: f32 = 1.2;
/// A fixed-wing aircraft reaches its slot within this many turn radii of
/// it, and at least [`ARRIVE_MIN_M`].
const ARRIVE_TURNS: f32 = 1.2;
const ARRIVE_MIN_M: f32 = 100.0;
/// The share of its speed a fixed-wing aircraft loses in its tightest
/// turn; less in gentler ones, with the square of the turn.
const BLEED: f32 = 0.25;
/// Away from its target, a fixed-wing aircraft's turn rate closes on the
/// rate that points it at its goal at this rate, per second.
const TURN_GAIN: f32 = 3.0;
/// After a pass, a fighter flies on until it is this many turn radii from
/// its target, and at least [`EXTEND_MIN_M`], then turns back.
const EXTEND_TURNS: f32 = 1.2;
const EXTEND_MIN_M: f32 = 200.0;
/// A bomber flies on until it is its bomb carry and this far from its
/// target. An aircraft that turns back towards a point straight behind it
/// is as far from the point once it has turned as when it began, so the
/// bomber then has this long a straight run to line up its drop.
const LINE_UP_M: f32 = 40.0;
/// A bomber closer to its target than its bombs carry, and pointing
/// further off it than this, runs out to turn and line up again.
const LINE_UP_RAD: f32 = 0.1;
/// A target behind a fixed-wing aircraft and nearer than its turn radius,
/// or this, has been passed.
const PASS_MIN_M: f32 = 60.0;
/// A fighter leads an aircraft by up to this many seconds of its flight.
const LEAD_MAX_S: f32 = 1.5;
/// Fixed-wing aircraft at least this many times faster than their group
/// circle round the group's slowest members instead of flying with them,
/// until those are within [`ESCORT_NEAR`] loiter radii of the goal.
const ESCORT_RATIO: f32 = 1.3;
const ESCORT_NEAR: f32 = 2.0;

/// A hovering aircraft reaches its top yaw rate in this many seconds.
const HOVER_YAW_S: f32 = 0.5;
/// A hovering aircraft holds off its target at this share of its weapon's
/// range, and circles it at [`ORBIT_SPEED`] m/s.
const HOLD_SHARE: f32 = 0.6;
const ORBIT_SPEED: f32 = 6.0;
/// Beyond this many weapon ranges from its target, a hovering aircraft
/// faces the way it flies.
const FACE_RANGES: f32 = 2.0;
/// A hovering aircraft reaches its slot within this, in metres, at less
/// than [`HOVER_STILL`] m/s.
const HOVER_ARRIVE_M: f32 = 2.0;
const HOVER_STILL: f32 = 2.0;
/// Separation pushes a hovering aircraft at this many m/s per metre of
/// overlap.
const HOVER_PUSH_GAIN: f32 = 1.0;
/// A hovering aircraft brakes at this share of its acceleration, so it
/// has some to spare for steering.
const BRAKE_SHARE: f32 = 0.8;
/// A transport setting down descends once within this of its slot, in
/// metres, and snaps onto the slot within [`SNAP_M`] below
/// [`HOVER_STILL`] m/s.
const SETTLE_M: f32 = 20.0;
const SNAP_M: f32 = 0.5;

/// What an armed aircraft closes on.
#[derive(Clone, Copy)]
struct Chase {
    pos: Vec2,
    vel: Vec2,
    /// Whether the target flies.
    air: bool,
}

impl MoveCtx<'_> {
    pub(super) fn move_air(&self, mut row: Row) {
        let t = self.types[row.i].def();
        if t.wing().is_some() {
            self.fly_wing(&mut row, t);
        } else {
            self.fly_hover(&mut row, t);
        }
    }

    /// Where an armed aircraft heads to engage, if anywhere: the target
    /// of its attack order; on an attack-move, a patrol or guarding, what
    /// it fights on the way; idle, its first weapon's target; and nothing
    /// on a plain move. The first two count even out of weapon range, so
    /// an aircraft flying on to turn back keeps its target.
    fn chase(&self, i: usize, row: &Row) -> Option<Chase> {
        let armed = !self.types[i].def().weapons.is_empty();
        let weapon = || self.combat[i].weapons.iter().find_map(|w| w.target);
        let target = match *row.order {
            Order::Move if row.target.is_some() => None,
            Order::Attack(t) if armed => Some(t),
            Order::Move | Order::Attack(_) => weapon(),
            Order::AttackMove | Order::Guard(_) => self.fight[i].and_then(|f| f.target),
        };
        match target? {
            Target::Unit(h) => {
                let j = self.slots.resolve(h.index, h.generation)?;
                let def = self.types[j].def();
                Some(Chase {
                    pos: centre(self.prev[j], def).xy(),
                    vel: self.scratch.vel0[j].xy(),
                    air: def.layer == crate::unit_types::Layer::Air,
                })
            }
            Target::Structure(h) => {
                let j = self.structures.dense_index(h)?;
                Some(Chase {
                    pos: self.structures.footprint[j].centre(),
                    vel: Vec2::ZERO,
                    air: false,
                })
            }
        }
    }

    /// The point a fast fixed-wing aircraft circles while it escorts its
    /// group's slowest members: their centre, offset as its slot is from
    /// the goal. `None` when it flies to its slot as usual.
    fn escort(&self, row: &Row, t: &UnitType, loiter: f32) -> Option<Vec2> {
        row.target.as_ref()?;
        let g = self.group(row.mv)?;
        if t.max_speed < ESCORT_RATIO * g.speed {
            return None;
        }
        let pace = self
            .scratch
            .pace
            .binary_search_by_key(&g.id, |p| p.0)
            .ok()?;
        let pace = self.scratch.pace[pace].1;
        let near = ESCORT_NEAR * loiter;
        ((pace - g.goal).length_squared() > near * near).then(|| pace + (self.dest[row.i] - g.goal))
    }

    fn fly_wing(&self, row: &mut Row, t: &UnitType) {
        let (lateral, accel, roll) = t.wing().expect("a fixed-wing type");
        let i = row.i;
        let prev = self.prev[i];
        let p = prev.xy();
        let top = t.max_speed;
        let stall = STALL_SHARE * top;
        let speed0 = row.vel.xy().length().clamp(stall, top);
        let fwd = heading_vec(*row.heading);
        let r_turn = speed0 * speed0 / lateral;
        let loiter_speed = LOITER_SHARE * top;
        let loiter = (LOITER_TURNS * loiter_speed * loiter_speed / lateral).max(LOITER_MIN_M);

        let mut want_speed = top;
        let mut lead_on = false;
        let desired = if let Some(c) = self.chase(i, row) {
            let to = c.pos - p;
            let dist = to.length();
            let m = &mut *row.mv;
            let carry = bomb_carry(t, speed0);
            // A bomber makes its run at its stall speed, so that it turns
            // tightly and keeps its target in sight while it turns.
            if carry > 0.0 {
                want_speed = stall;
            }
            // No aircraft runs out past the map edge.
            let ahead = p + fwd * r_turn.max(PASS_MIN_M);
            let edge = self.map.clamp(ahead) != ahead;
            if m.has(move_flags::EXTEND) {
                // Run out far enough to turn and line up again.
                let far = if carry > 0.0 {
                    carry + LINE_UP_M
                } else {
                    (EXTEND_TURNS * r_turn).max(EXTEND_MIN_M)
                };
                if dist >= far || edge {
                    m.flags &= !move_flags::EXTEND;
                }
            } else if !edge {
                // Overshot, or a bomber too close to line up its drop.
                let off = wrap_angle(libm::atan2f(to.y, to.x) - *row.heading).abs();
                let passed = to.dot(fwd) < 0.0 && dist < r_turn.max(PASS_MIN_M);
                let cramped = carry > 0.0 && dist < carry && off > LINE_UP_RAD;
                if passed || cramped {
                    m.flags |= move_flags::EXTEND;
                }
            }
            if m.has(move_flags::EXTEND) {
                fwd
            } else {
                // Lead a flying target by its flight over the time to
                // close on it; bombers aim at the target itself.
                let lead = if c.air {
                    c.vel * (dist / speed0).min(LEAD_MAX_S)
                } else {
                    Vec2::ZERO
                };
                lead_on = true;
                c.pos + lead - p
            }
        } else {
            row.mv.flags &= !move_flags::EXTEND;
            if let Some(at) = self.escort(row, t, loiter) {
                want_speed = loiter_speed;
                orbit(p, at, loiter, fwd)
            } else if row.target.is_some() {
                let to = self.dest[i] - p;
                let reach = (ARRIVE_TURNS * r_turn).max(ARRIVE_MIN_M);
                if to.length_squared() <= reach * reach {
                    let wait = self.waits(row.mv);
                    row.arrive(wait);
                    want_speed = loiter_speed;
                    orbit(p, self.dest[i], loiter, fwd)
                } else {
                    want_speed = self.group(row.mv).map_or(top, |g| g.speed);
                    to
                }
            } else {
                want_speed = loiter_speed;
                orbit(p, self.dest[i], loiter, fwd)
            }
        };
        let push = self.separation(i, crate::unit_types::Layer::Air, p, t.radius);
        let desired = desired / desired.length().max(1e-6) + push * AIR_SEPARATION_WEIGHT;

        // Roll towards the turn rate that points the aircraft at its goal,
        // easing off in time to roll out on it.
        let w_max = lateral / speed0;
        let yaw_accel = w_max / roll;
        let err = wrap_angle(libm::atan2f(desired.y, desired.x) - *row.heading);
        let gain = if lead_on { TURN_GAIN * 2.0 } else { TURN_GAIN };
        let w_want = err.signum()
            * (2.0 * yaw_accel * err.abs())
                .sqrt()
                .min(gain * err.abs())
                .min(w_max);
        let dw = yaw_accel * TICK_SECONDS;
        let w = (*row.yaw_rate + (w_want - *row.yaw_rate).clamp(-dw, dw)).clamp(-w_max, w_max);
        let h = wrap_angle(*row.heading + w * TICK_SECONDS);

        // A hard turn bleeds speed.
        let load = w / w_max;
        let target = (want_speed.clamp(stall, top) * (1.0 - BLEED * load * load)).max(stall);
        let dv = accel * TICK_SECONDS;
        let speed = (speed0 + (target - speed0).clamp(-dv, dv)).clamp(stall, top);

        // The velocity kept is the aircraft's own, even where the map
        // edge stops it, so its speed never drops below the stall.
        let v = heading_vec(h) * speed;
        let next = self.map.clamp(p + v * TICK_SECONDS);
        let z = self.height(prev, row.vel.z, next, v, t.altitude, Floor::Clearance);
        *row.heading = h;
        *row.yaw_rate = w;
        *row.vel = v.extend(climb(prev.z, z));
        *row.pos = next.extend(z);
    }

    fn fly_hover(&self, row: &mut Row, t: &UnitType) {
        let crate::unit_types::Flight::Hover { accel } = t.flight else {
            unreachable!("a hovering type");
        };
        let i = row.i;
        let prev = self.prev[i];
        let p = prev.xy();
        let v0 = row.vel.xy();
        let top = t.max_speed;
        let brake = BRAKE_SHARE * accel;
        // The velocity that stops on `to` from here, at most `cap`.
        let stop_on = |to: Vec2, cap: f32| {
            let dist = to.length();
            if dist < 1e-3 {
                return Vec2::ZERO;
            }
            to * ((2.0 * brake * dist).sqrt().min(STOP_GAIN * dist).min(cap) / dist)
        };

        let landing = row.target.is_some() && row.mv.has(move_flags::LAND);
        let mut face = None;
        let mut settle = false;
        let v_want = if landing {
            // A transport sets down on its slot and keeps clear of no one.
            let to = self.dest[i] - p;
            settle = to.length_squared() <= SETTLE_M * SETTLE_M;
            stop_on(to, top)
        } else {
            let push = self.separation(i, crate::unit_types::Layer::Air, p, t.radius);
            let mut v_want = if let Some(c) = self.chase(i, row) {
                let to = c.pos - p;
                let dist = to.length().max(1e-3);
                let n = to / dist;
                let range = t.weapons.first().map_or(0.0, |w| w.range);
                let err = dist - HOLD_SHARE * range;
                let radial =
                    err.signum() * (2.0 * brake * err.abs()).sqrt().min(STOP_GAIN * err.abs());
                let v = c.vel + n * radial.min(top) + Vec2::new(-n.y, n.x) * ORBIT_SPEED;
                face = Some(if dist > FACE_RANGES * range { v } else { to });
                v
            } else if row.target.is_some() {
                let to = self.dest[i] - p;
                // Near its slot, or held off it by a neighbour on it.
                let there =
                    to.length_squared() <= HOVER_ARRIVE_M * HOVER_ARRIVE_M || push.dot(to) < 0.0;
                if there && v0.length_squared() <= HOVER_STILL * HOVER_STILL {
                    let wait = self.waits(row.mv);
                    row.arrive(wait);
                    Vec2::ZERO
                } else {
                    let cap = self.group(row.mv).map_or(top, |g| g.speed);
                    stop_on(to, cap)
                }
            } else {
                stop_on(self.dest[i] - p, top)
            };
            v_want += push * HOVER_PUSH_GAIN;
            v_want
        };

        let dv = accel * TICK_SECONDS;
        let mut v = v0 + clamp_length(v_want - v0, dv);
        v = clamp_length(v, top);
        // A landing transport near enough and slow enough snaps onto its
        // slot and stays there, still: the snap is not kept as velocity,
        // or it would carry the transport past the slot on the next tick.
        let snap = landing
            && (self.dest[i] - p).length_squared() <= SNAP_M * SNAP_M
            && v.length_squared() <= HOVER_STILL * HOVER_STILL;
        let (next, v) = if snap {
            (self.dest[i], Vec2::ZERO)
        } else {
            let next = self.map.clamp(p + v * TICK_SECONDS);
            (next, (next - p) / TICK_SECONDS)
        };

        // Face the target, or the way it flies when it moves with purpose.
        let face = face
            .or_else(|| (v_want.length_squared() > HOVER_STILL * HOVER_STILL).then_some(v_want));
        let w_max = t.turn_rate;
        let yaw_accel = w_max / HOVER_YAW_S;
        let w_want = face.map_or(0.0, |f| {
            let err = wrap_angle(libm::atan2f(f.y, f.x) - *row.heading);
            err.signum()
                * (2.0 * yaw_accel * err.abs())
                    .sqrt()
                    .min(TURN_GAIN * err.abs())
                    .min(w_max)
        });
        let dw = yaw_accel * TICK_SECONDS;
        let w = (*row.yaw_rate + (w_want - *row.yaw_rate).clamp(-dw, dw)).clamp(-w_max, w_max);

        let (height, floor) = if settle {
            (HOVER_M, Floor::Hover)
        } else if landing {
            (t.altitude, Floor::Hover)
        } else {
            (t.altitude, Floor::Clearance)
        };
        let z = self.height(prev, row.vel.z, next, v, height, floor);
        *row.heading = wrap_angle(*row.heading + w * TICK_SECONDS);
        *row.yaw_rate = w;
        *row.vel = v.extend(climb(prev.z, z));
        *row.pos = next.extend(z);
    }

    /// The aircraft's height after flying from `prev` to `next` at ground
    /// velocity `v`, climbing at `vz0` at the start of the tick: `above`
    /// over the highest ground under it and ahead of it, approached at a
    /// climb rate that changes at [`VERTICAL_ACCEL`].
    fn height(&self, prev: Vec3, vz0: f32, next: Vec2, v: Vec2, above: f32, floor: Floor) -> f32 {
        let ground = self.map.sample(next);
        let mut highest = ground;
        let speed = v.length();
        if floor == Floor::Clearance && speed > 1.0 {
            let dir = v / speed;
            for k in 1..=LOOK_SAMPLES {
                let q = self
                    .map
                    .clamp(next + dir * (speed * LOOK_STEP_S * k as f32));
                highest = highest.max(self.map.sample(q));
            }
        }
        let err = highest + above - prev.z;
        let vz_want = err.signum()
            * (2.0 * BRAKE_SHARE * VERTICAL_ACCEL * err.abs())
                .sqrt()
                .min(STOP_GAIN * err.abs())
                .min(CLIMB_RATE);
        let dvz = VERTICAL_ACCEL * TICK_SECONDS;
        let vz = vz0 + (vz_want - vz0).clamp(-dvz, dvz);
        let z = prev.z + vz * TICK_SECONDS;
        let least = match floor {
            Floor::Hover => HOVER_M,
            // An aircraft taking off from low down climbs to its
            // clearance at the climb rate instead of jumping there.
            Floor::Clearance => {
                let low = prev.z - self.map.sample(prev.xy()) + CLIMB_RATE * TICK_SECONDS;
                MIN_AIR_CLEARANCE_M.min(low)
            }
        };
        z.max(ground + least)
    }
}

/// The lowest an aircraft may fly this tick.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Floor {
    /// [`MIN_AIR_CLEARANCE_M`], climbed to at the climb rate.
    Clearance,
    /// [`HOVER_M`]: a transport setting down.
    Hover,
}

/// The way to fly to circle `centre` counter-clockwise at radius `r`,
/// from `p`: straight at it from afar, else along the circle, pulled back
/// onto it.
fn orbit(p: Vec2, centre: Vec2, r: f32, fwd: Vec2) -> Vec2 {
    let to = centre - p;
    let dist = to.length();
    if dist > 2.0 * r {
        to
    } else if dist > 1e-3 {
        let out = -to / dist;
        let tangent = Vec2::new(-out.y, out.x);
        tangent + out * ((r - dist) / r)
    } else {
        fwd
    }
}

/// The climb rate kept after a tick from height `z0` to `z`. A jump up
/// to the clearance floor over steep ground is not kept: at most the
/// climb rate is, so the aircraft does not carry on upwards.
pub(crate) fn climb(z0: f32, z: f32) -> f32 {
    ((z - z0) / TICK_SECONDS).clamp(-CLIMB_RATE, CLIMB_RATE)
}

/// How far ahead of a bomber its bombs land, at `speed`: zero for other
/// types.
fn bomb_carry(t: &UnitType, speed: f32) -> f32 {
    if t.weapons.iter().any(|w| w.kind == WeaponKind::Bomb) {
        speed * (2.0 * t.altitude / G).sqrt()
    } else {
        0.0
    }
}

fn clamp_length(v: Vec2, max: f32) -> Vec2 {
    let len_sq = v.length_squared();
    if len_sq > max * max {
        v * (max / len_sq.sqrt())
    } else {
        v
    }
}
