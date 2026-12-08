//! Aircraft that die fall in an arc and leave their wreck where they
//! land.
//!
//! When an aircraft dies, phase 6 works out its whole fall at once: the
//! hull keeps its velocity, less any climb, with a little random slowing,
//! drift and lift from the counter-based generator, and falls under
//! gravity until the arc meets the terrain. The fall is stored with its
//! landing point and landing tick, and in that tick's phase 6 the wreck
//! appears there. A falling hull needs no per-tick update, and its
//! position at any time is a pure function of the stored fall, so the
//! client draws it from the same numbers.
//!
//! An aircraft's hull deals a small blast where it lands, to units of
//! every side; a transport's passengers falling with it do not. The blast
//! has no shooter, so it sets off no return fire and no guard response.

use crate::combat::{Impact, centre};
use crate::events::{Event, EventKind};
use crate::hash::StateHasher;
use crate::heightmap::Heightmap;
use crate::math::{Vec2, Vec3};
use crate::rng::{rand_f32, stream};
use crate::sim::{Sim, TICK_SECONDS};
use crate::spatial::max_step;
use crate::unit_types::{GRAVITY, Layer, MAX_RADIUS, UnitTypeId};
use crate::units::{EntityId, write_vec3};

/// The longest fall, in ticks. From the highest terrain an aircraft
/// reaches the ground in about 15 s; the cap only bounds crafted saves.
pub const MAX_FALL_TICKS: u32 = 300;

/// An aircraft this close to the ground when it dies leaves its wreck at
/// once, in metres.
pub const MIN_FALL_M: f32 = 1.0;

/// A dying hull keeps between this fraction and all of its horizontal
/// speed.
pub const FALL_KEEP_SPEED: f32 = 0.7;
/// Sideways drift at most, as a fraction of the horizontal speed.
pub const FALL_DRIFT: f32 = 0.2;
/// Upward kick at most, in metres per second.
pub const FALL_LIFT: f32 = 3.0;
/// Yaw rate at most while falling, in radians per second.
pub const FALL_SPIN: f32 = 1.5;

/// A crash's blast radius, as a multiple of the aircraft's footprint
/// radius.
pub const CRASH_RADIUS: f32 = 1.5;
/// A crash's damage to each unit in its blast, as a fraction of the
/// aircraft's full health.
pub const CRASH_DAMAGE: f32 = 0.1;

/// Steps of halving the last tick of the fall, to place the landing
/// point within a few centimetres of where the arc meets the terrain.
const REFINE_STEPS: u32 = 12;

/// An aircraft falling after its death.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fall {
    /// The dead unit's ID. Its wreck gets a new ID when it lands.
    pub id: EntityId,
    pub owner: u8,
    pub unit_type: UnitTypeId,
    /// The tick the unit died in. The fall starts at the end of it.
    pub tick: u32,
    /// Where the unit died.
    pub start: Vec3,
    /// Velocity at the start, in metres per second.
    pub vel: Vec3,
    /// Heading at the start, in radians.
    pub heading: f32,
    /// Yaw rate while falling, in radians per second.
    pub spin: f32,
    /// Seconds from the start to the landing.
    pub land_time: f32,
    /// The tick in whose phase 6 the wreck appears.
    pub land_tick: u32,
    /// Where the arc meets the terrain.
    pub land: Vec3,
}

impl Fall {
    /// Works out the fall of a unit that died in `tick` at `start`,
    /// moving at `vel`. The arc is sampled each tick against the terrain,
    /// and the last tick is halved [`REFINE_STEPS`] times.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        seed: u64,
        tick: u32,
        id: EntityId,
        owner: u8,
        unit_type: UnitTypeId,
        start: Vec3,
        vel: Vec3,
        heading: f32,
        map: &Heightmap,
    ) -> Self {
        let r = |k: u64| rand_f32(seed, tick, id.0, stream::FALL + k);
        let flat = Vec2::new(vel.x, vel.y);
        let keep = FALL_KEEP_SPEED + (1.0 - FALL_KEEP_SPEED) * r(0);
        let drift = FALL_DRIFT * (2.0 * r(1) - 1.0);
        let side = Vec2::new(-flat.y, flat.x) * drift;
        let vel = Vec3::new(
            flat.x * keep + side.x,
            flat.y * keep + side.y,
            vel.z.min(0.0) + FALL_LIFT * r(2),
        );
        let spin = FALL_SPIN * (2.0 * r(3) - 1.0);
        let mut fall = Self {
            id,
            owner,
            unit_type,
            tick,
            start,
            vel,
            heading,
            spin,
            land_time: MAX_FALL_TICKS as f32 * TICK_SECONDS,
            land_tick: tick + 1,
            land: start,
        };
        let above = |t: f32| {
            let p = fall.arc(t, map);
            p.z > map.sample(p.xy())
        };
        let mut t = 0.0;
        let mut hit = None;
        for k in 1..=MAX_FALL_TICKS {
            let next = k as f32 * TICK_SECONDS;
            if !above(next) {
                hit = Some(next);
                break;
            }
            t = next;
        }
        let land_time = match hit {
            Some(mut hi) => {
                // `t` is above the terrain and `hi` is not.
                for _ in 0..REFINE_STEPS {
                    let mid = 0.5 * (t + hi);
                    if above(mid) {
                        t = mid;
                    } else {
                        hi = mid;
                    }
                }
                hi
            }
            None => fall.land_time,
        };
        let p = fall.arc(land_time, map);
        fall.land = p.xy().extend(map.sample(p.xy()));
        fall.land_time = land_time;
        // The first whole tick at or past the landing, counted as
        // `time_after` counts.
        let mut ticks = (land_time / TICK_SECONDS) as u32;
        while (ticks as f32 * TICK_SECONDS) < land_time {
            ticks += 1;
        }
        fall.land_tick = tick + ticks.clamp(1, MAX_FALL_TICKS);
        fall
    }

    /// The unbounded arc at `t` seconds after the start, kept over the
    /// map. Before the start it runs back along the velocity, without
    /// gravity, so a client can draw the last tick of flight too.
    fn arc(&self, t: f32, map: &Heightmap) -> Vec3 {
        let g = t.max(0.0);
        let p = self.start + self.vel * t;
        map.clamp(p.xy()).extend(p.z - 0.5 * GRAVITY * g * g)
    }

    /// Where the hull is `t` seconds after the start: on the arc until it
    /// lands, then at the landing point.
    pub fn pos_at(&self, t: f32, map: &Heightmap) -> Vec3 {
        if t >= self.land_time {
            self.land
        } else {
            self.arc(t, map)
        }
    }

    /// Velocity `t` seconds after the start, until the landing.
    pub fn vel_at(&self, t: f32) -> Vec3 {
        let t = t.clamp(0.0, self.land_time);
        self.vel - Vec3::new(0.0, 0.0, GRAVITY * t)
    }

    /// Heading `t` seconds after the start, unwrapped.
    pub fn heading_at(&self, t: f32) -> f32 {
        self.heading + self.spin * t.clamp(0.0, self.land_time)
    }

    /// Seconds from the start to the end of tick `tick`.
    pub fn time_after(&self, tick: u32) -> f32 {
        (i64::from(tick) - i64::from(self.tick)) as f32 * TICK_SECONDS
    }

    /// The blast where the hull lands, as radius and damage, or `None`
    /// for a unit that is not an aircraft: a transport's passenger.
    pub fn crash_blast(&self) -> Option<(f32, f32)> {
        let t = self.unit_type.def();
        (t.layer == Layer::Air).then_some((CRASH_RADIUS * t.radius, CRASH_DAMAGE * t.health))
    }

    /// The wreck's heading, in `[-π, π]`.
    pub(crate) fn wreck_heading(&self) -> f32 {
        use std::f32::consts::TAU;
        let h = self.heading_at(self.land_time);
        h - TAU * (h / TAU).round()
    }

    pub(crate) fn hash_into(&self, h: &mut StateHasher) {
        h.write_u64(self.id.0);
        h.write_u8(self.owner);
        h.write_u8(self.unit_type.0);
        h.write_u32x2(self.tick, self.land_tick);
        write_vec3(h, &self.start);
        write_vec3(h, &self.vel);
        h.write_f32x2(self.heading, self.spin);
        h.write_f32(self.land_time);
        write_vec3(h, &self.land);
    }

    /// Checks what landing assumes: a known type, finite numbers, and
    /// a landing tick after the death and within [`MAX_FALL_TICKS`].
    pub(crate) fn check(&self) -> Result<(), String> {
        let finite = self.start.is_finite()
            && self.vel.is_finite()
            && self.land.is_finite()
            && self.heading.is_finite()
            && self.spin.is_finite()
            && self.land_time.is_finite();
        let ticks = u64::from(self.land_tick).wrapping_sub(u64::from(self.tick));
        if self.unit_type.get().is_none()
            || !finite
            || !(0.0..=MAX_FALL_TICKS as f32 * TICK_SECONDS).contains(&self.land_time)
            || !(1..=u64::from(MAX_FALL_TICKS)).contains(&ticks)
        {
            return Err(format!("fall is not valid: {self:?}"));
        }
        Ok(())
    }
}

impl Sim {
    /// Phase 6, as `f` lands: queues crash damage for every unit of any
    /// side whose bounding sphere meets the blast, found through the
    /// spatial grid, and puts out an impact for the client. Structures
    /// are not hurt. Each event's source is the dead aircraft's ID, which
    /// queues nothing else this tick.
    pub(crate) fn crash(&mut self, f: &Fall) {
        let Some((radius, amount)) = f.crash_blast() else {
            return;
        };
        let p = f.land;
        // The grid holds start-of-tick positions.
        let reach = |layer| radius + MAX_RADIUS + max_step(layer);
        let u = &self.units;
        let mut seq = 0;
        for layer in [Layer::Land, Layer::Air] {
            let g = self.spatial.layer(layer);
            self.spatial
                .for_each_near(layer, p.xy(), reach(layer), |e| {
                    let j = g.rows[e] as usize;
                    let t = u.unit_type[j].def();
                    let r = radius + t.radius;
                    if (centre(u.pos[j], t) - p).length_squared() <= r * r {
                        self.events.push(Event {
                            target: u.id[j],
                            source: f.id,
                            seq,
                            kind: EventKind::Crash {
                                unit: u.handle_at(j),
                                amount,
                            },
                        });
                        seq += 1;
                    }
                });
        }
        self.impacts.push(Impact {
            pos: p,
            radius,
            source: f.id,
            seq: 0,
            shield: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unit_types::UnitTypeId;

    /// A ridge across the map at x = 500 m, 80 m high.
    fn ridge() -> Heightmap {
        let mut h = vec![0u16; 101 * 101];
        for row in 0..101 {
            for col in 48..53 {
                h[row * 101 + col] = (80.0 / crate::heightmap::METRES_PER_UNIT) as u16;
            }
        }
        Heightmap::from_raw(101, 101, h)
    }

    fn fall(map: &Heightmap, start: Vec3, vel: Vec3, id: u64) -> Fall {
        Fall::new(
            9,
            40,
            EntityId(id),
            1,
            UnitTypeId::INTERCEPTOR,
            start,
            vel,
            0.0,
            map,
        )
    }

    /// The landing point is where the arc meets the terrain: above it
    /// before, on it at the landing, on flat ground and against a ridge.
    #[test]
    fn lands_where_the_arc_meets_the_terrain() {
        for map in [Heightmap::flat(101, 101), ridge()] {
            for id in 0..50 {
                let f = fall(
                    &map,
                    Vec3::new(400.0, 500.0, 60.0),
                    Vec3::new(30.0, 0.0, 0.0),
                    id,
                );
                f.check().unwrap();
                assert_eq!(f.land.z, map.sample(f.land.xy()));
                let at = f.arc(f.land_time, &map);
                assert!((at - f.land).length() < 0.5, "{at:?} against {f:?}");
                for k in 0..100 {
                    let t = f.land_time * k as f32 / 100.0;
                    let p = f.pos_at(t, &map);
                    assert!(
                        p.z > map.sample(p.xy()) - 0.01,
                        "under ground at {t}: {f:?}"
                    );
                }
                assert_eq!(f.pos_at(f.land_time + 1.0, &map), f.land);
                let ticks = f.land_tick - f.tick;
                assert!(f.time_after(f.land_tick) >= f.land_time);
                assert!(f.time_after(f.land_tick - 1) < f.land_time);
                assert!(ticks >= 1);
                // It went on forwards, a little slower, and drifted.
                assert!(f.land.x > 400.0 && f.land.x < 400.0 + 30.0 * f.land_time + 1.0);
                assert!((f.land.y - 500.0).abs() <= 0.2 * 30.0 * f.land_time + 1.0);
            }
        }
        // Against the ridge it stops on the ridge's face or top.
        let f = fall(
            &ridge(),
            Vec3::new(400.0, 500.0, 60.0),
            Vec3::new(60.0, 0.0, 0.0),
            3,
        );
        assert!(f.land.x < 530.0 && f.land.z > 0.0, "{f:?}");
    }

    /// Variation comes from the counter-based generator: the same key
    /// gives the same fall, other IDs other falls.
    #[test]
    fn falls_vary_by_entity_and_repeat_by_key() {
        let map = Heightmap::flat(101, 101);
        let start = Vec3::new(500.0, 500.0, 60.0);
        let vel = Vec3::new(20.0, 10.0, 0.0);
        assert_eq!(fall(&map, start, vel, 1), fall(&map, start, vel, 1));
        let lands: Vec<Vec2> = (0..20)
            .map(|id| fall(&map, start, vel, id).land.xy())
            .collect();
        let mut distinct = lands.clone();
        distinct.dedup();
        assert_eq!(distinct.len(), lands.len());
    }

    /// An arc that leaves the map slides along its edge and lands there.
    #[test]
    fn falls_stay_on_the_map() {
        let map = Heightmap::flat(101, 101);
        let f = fall(
            &map,
            Vec3::new(990.0, 500.0, 60.0),
            Vec3::new(80.0, 0.0, 0.0),
            5,
        );
        assert_eq!(f.land.x, 1000.0);
        f.check().unwrap();
    }
}
