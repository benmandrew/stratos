//! Moving parts of unit models: running tracks, turning wheels and
//! stepping legs.
//!
//! A mesh marks each vertex with a joint and the part of the joint it
//! belongs to. The vertex shader (`instancing.wesl`) moves the vertex from
//! the joint and the unit's [`Motion`], so an animated unit costs the CPU
//! a few additions a tick and draws in the same call as before. Travel is
//! measured in metres driven, not in seconds, so tracks and feet hold the
//! ground, and the left and right sides move apart as a unit turns.
//!
//! [`Rig::pose`] is the shader's arithmetic in Rust, for tests.

use bevy::prelude::*;
use bevy::render::render_resource::ShaderType;

/// Joints a model may have, as the shader's uniform array holds them.
pub const JOINTS: usize = 24;

/// What a joint does to the vertices marked with it. The values go into
/// the vertex attribute, and the shader reads them; 0 moves with
/// the body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Part {
    /// A leg from hip to knee.
    Thigh = 1,
    /// A leg from knee to foot.
    Shin = 2,
    /// Keeps the foot's own attitude.
    Foot = 3,
    /// Turns about its axle.
    Wheel = 4,
    /// Its texture runs along V.
    Track = 5,
}

/// One joint, in the shader's layout. Points are in the model's frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType)]
pub struct Joint {
    /// A leg's hip and the share of the gait it is ahead by; a wheel's
    /// axle and radius; or, in w, a track's texture tiles per metre.
    pub a: Vec4,
    /// A leg's knee. w is 1 on the right side (+Z) and 0 on the left.
    pub b: Vec4,
    /// A leg's foot on the ground.
    pub c: Vec4,
}

fn side(z: f32) -> f32 {
    f32::from(u8::from(z > 0.0))
}

impl Joint {
    /// A leg at rest, `phase` of a cycle ahead.
    pub fn leg(hip: Vec3, knee: Vec3, foot: Vec3, phase: f32) -> Self {
        Self {
            a: hip.extend(phase),
            b: knee.extend(side(foot.z)),
            c: foot.extend(0.0),
        }
    }

    /// A wheel, or a row of coaxial ones, on the side of `axle`.
    pub fn wheel(axle: Vec3, radius: f32) -> Self {
        Self {
            a: axle.extend(radius),
            b: Vec4::new(0.0, 0.0, 0.0, side(axle.z)),
            c: Vec4::ZERO,
        }
    }

    /// A track on the side of `z`, its texture at `scale` tiles a metre.
    pub fn track(z: f32, scale: f32) -> Self {
        Self {
            a: Vec4::new(0.0, 0.0, 0.0, scale),
            b: Vec4::new(0.0, 0.0, 0.0, side(z)),
            c: Vec4::ZERO,
        }
    }
}

/// How a legged unit walks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gait {
    /// Metres a foot stays planted for while the body passes over it.
    pub stride: f32,
    /// The share of a cycle a foot is planted.
    pub duty: f32,
    /// Metres a foot lifts as it swings.
    pub lift: f32,
    /// Metres the body dips and rises.
    pub bob: f32,
    /// Dips in a cycle, one as each foot, or set of feet, lands.
    pub dips: f32,
}

impl Gait {
    /// Metres walked in one cycle.
    pub fn cycle(&self) -> f32 {
        self.stride / self.duty
    }

    /// How far the body stands above its rest height, `phase` cycles in,
    /// stepping at `amp` of the full stride.
    pub fn bob_at(&self, phase: f32, amp: f32) -> f32 {
        -self.bob * amp * (self.dips * std::f32::consts::TAU * phase).cos()
    }
}

/// A model's joints, and how it moves them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rig {
    pub joints: Vec<Joint>,
    /// Half the distance between the left and right tracks or feet.
    pub half: f32,
    /// `None` for wheels and tracks.
    pub gait: Option<Gait>,
}

/// Where a unit's moving parts are.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    /// Metres driven by the left and right sides; or, with legs, the
    /// share of a full stride each side takes, negative backwards.
    pub left: f32,
    pub right: f32,
    /// Cycles walked. Grows by less than one a tick, and is wrapped by
    /// [`Motion::pair`].
    pub phase: f32,
}

/// A legged unit moves this share of the way to its new stride each tick,
/// so that it settles onto its feet as it stops.
const EASE: f32 = 0.4;
/// Metres a side must move in a tick to count as walking.
const STILL_M: f32 = 0.02;

impl Motion {
    /// The motion after a tick in which the unit went `forward` metres
    /// and turned `turn` radians to its left.
    pub fn step(self, rig: &Rig, forward: f32, turn: f32) -> Self {
        let left = forward - turn * rig.half;
        let right = forward + turn * rig.half;
        let Some(gait) = &rig.gait else {
            return Self {
                left: self.left + left,
                right: self.right + right,
                phase: 0.0,
            };
        };
        let most = left.abs().max(right.abs());
        let (l, r) = if most > STILL_M {
            (left / most, right / most)
        } else {
            (0.0, 0.0)
        };
        Self {
            left: self.left + (l - self.left) * EASE,
            right: self.right + (r - self.right) * EASE,
            // Under one cycle a tick, or feet would seem to run back.
            phase: self.phase + (most / gait.cycle()).min(0.45),
        }
    }

    /// The motion before and after a tick with whole cycles taken off, so
    /// that phases stay small.
    pub fn pair(prev: Self, cur: Self) -> (Self, Self) {
        let whole = prev.phase.floor();
        let wrap = |m: Self| Self {
            phase: m.phase - whole,
            ..m
        };
        (wrap(prev), wrap(cur))
    }

    /// How large the steps are: the larger of the two sides' shares.
    pub fn amp(&self) -> f32 {
        self.left.abs().max(self.right.abs())
    }

    #[cfg(test)]
    fn lerp(a: Self, b: Self, t: f32) -> Self {
        let f = |a: f32, b: f32| a + (b - a) * t;
        Self {
            left: f(a.left, b.left),
            right: f(a.right, b.right),
            phase: f(a.phase, b.phase),
        }
    }
}

/// `v` turned by the shortest turn from the direction of `from` to that
/// of `to`.
#[cfg(test)]
fn turn_between(from: Vec3, to: Vec3, v: Vec3) -> Vec3 {
    Quat::from_rotation_arc(from.normalize(), to.normalize()) * v
}

#[cfg(test)]
impl Rig {
    /// Where the foot of leg `j` is, relative to its rest, in the body's
    /// frame. As the shader's `foot_offset`.
    pub fn foot_offset(&self, j: usize, m: Motion) -> Vec3 {
        let gait = self.gait.expect("a legged rig");
        let joint = &self.joints[j];
        let s = if joint.b.w > 0.5 { m.right } else { m.left };
        let phase = (m.phase + joint.a.w).fract();
        let bob = gait.bob_at(m.phase, m.amp());
        if phase < gait.duty {
            let u = phase / gait.duty;
            Vec3::new(s * gait.stride * (0.5 - u), -bob, 0.0)
        } else {
            let w = (phase - gait.duty) / (1.0 - gait.duty);
            let x = w * w * (3.0 - 2.0 * w) - 0.5;
            let y = (w * std::f32::consts::PI).sin() * gait.lift * m.amp();
            Vec3::new(s * gait.stride * x, y - bob, 0.0)
        }
    }

    /// Where a vertex at `v` lands in the body's frame, as the shader
    /// places it.
    pub fn pose(&self, v: Vec3, j: usize, part: Part, m: Motion) -> Vec3 {
        let joint = &self.joints[j];
        let s = if joint.b.w > 0.5 { m.right } else { m.left };
        let hip = joint.a.xyz();
        match part {
            Part::Track => v,
            Part::Wheel => hip + Quat::from_rotation_z(-s / joint.a.w) * (v - hip),
            Part::Thigh | Part::Shin | Part::Foot => {
                let offset = self.foot_offset(j, m);
                if part == Part::Foot {
                    return v + offset;
                }
                let (knee, foot) = (joint.b.xyz(), joint.c.xyz());
                let new_foot = foot + offset;
                let new_knee = knee_at(hip, knee, foot, new_foot);
                if part == Part::Thigh {
                    hip + turn_between(knee - hip, new_knee - hip, v - hip)
                } else {
                    new_knee + turn_between(foot - knee, new_foot - new_knee, v - knee)
                }
            }
        }
    }
}

/// Where the knee goes when the foot moves to `to`, keeping both bones'
/// lengths and bending the way the leg bends at rest.
#[cfg(test)]
fn knee_at(hip: Vec3, knee: Vec3, foot: Vec3, to: Vec3) -> Vec3 {
    let (l1, l2) = (knee.distance(hip), foot.distance(knee));
    let d = to - hip;
    let len = d
        .length()
        .clamp((l1 - l2).abs() * 1.001 + 1e-4, (l1 + l2) * 0.999);
    let dir = d.normalize();
    let along = (l1 * l1 - l2 * l2 + len * len) / (2.0 * len);
    let up = (l1 * l1 - along * along).max(0.0).sqrt();
    let bend = knee - hip;
    let pole = (bend - dir * bend.dot(dir)).normalize();
    hip + dir * along + pole * up
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walker() -> Rig {
        let leg = |z: f32, phase| {
            Joint::leg(
                Vec3::new(0.0, 2.0, z),
                Vec3::new(0.3, 2.6, z * 2.0),
                Vec3::new(0.0, 0.0, z * 3.0),
                phase,
            )
        };
        Rig {
            joints: vec![leg(-1.0, 0.0), leg(1.0, 0.5)],
            half: 3.0,
            gait: Some(Gait {
                stride: 2.0,
                duty: 0.6,
                lift: 0.5,
                bob: 0.1,
                dips: 2.0,
            }),
        }
    }

    #[test]
    fn planted_feet_hold_the_ground() {
        let rig = walker();
        let mut m = Motion::default();
        // Get up to a full stride first.
        for _ in 0..40 {
            m = m.step(&rig, 0.3, 0.0);
        }
        let mut x = 0.0;
        let mut planted = 0;
        for _ in 0..60 {
            let next = m.step(&rig, 0.3, 0.0);
            for j in 0..2 {
                let phase = |m: Motion| (m.phase + rig.joints[j].a.w).fract();
                if phase(m) < phase(next) && phase(next) < 0.6 {
                    let a = x + rig.foot_offset(j, m).x;
                    let b = x + 0.3 + rig.foot_offset(j, next).x;
                    assert!((a - b).abs() < 1e-3, "foot {j} slid {}", b - a);
                    planted += 1;
                }
            }
            x += 0.3;
            m = next;
        }
        assert!(planted > 50, "{planted} planted steps");
    }

    #[test]
    fn legs_keep_their_length_and_their_feet() {
        let rig = walker();
        let m = Motion {
            left: 1.0,
            right: 1.0,
            phase: 0.0,
        };
        for k in 0..50 {
            let m = Motion {
                phase: k as f32 / 50.0,
                ..m
            };
            for j in 0..2 {
                let joint = rig.joints[j];
                let (hip, knee, foot) = (joint.a.xyz(), joint.b.xyz(), joint.c.xyz());
                // The knee is one point, whichever bone moves it.
                let by_thigh = rig.pose(knee, j, Part::Thigh, m);
                let by_shin = rig.pose(knee, j, Part::Shin, m);
                assert!(by_thigh.distance(by_shin) < 1e-3);
                // The shin ends at the foot, and the thigh at the hip.
                let end = rig.pose(foot, j, Part::Shin, m);
                assert!(end.distance(rig.pose(foot, j, Part::Foot, m)) < 1e-2);
                assert!(rig.pose(hip, j, Part::Thigh, m).distance(hip) < 1e-4);
                assert!((by_thigh.distance(hip) - knee.distance(hip)).abs() < 1e-3);
            }
        }
    }

    #[test]
    fn a_resting_leg_is_as_it_was_built() {
        let rig = walker();
        for (part, p) in [
            (Part::Thigh, Vec3::new(0.1, 2.3, 1.4)),
            (Part::Shin, Vec3::new(0.2, 1.0, 2.2)),
            (Part::Foot, Vec3::new(0.4, 0.0, 3.0)),
        ] {
            let q = rig.pose(p, 1, part, Motion::default());
            assert!(p.distance(q) < 1e-3, "{part:?}: {p} moved to {q}");
        }
    }

    #[test]
    fn sides_move_apart_in_a_turn() {
        let rig = Rig {
            joints: vec![],
            half: 2.0,
            gait: None,
        };
        // On the spot, to the left: the right side runs forward.
        let m = Motion::default().step(&rig, 0.0, 0.5);
        assert_eq!((m.left, m.right), (-1.0, 1.0));
        let m = m.step(&rig, 3.0, 0.0);
        assert_eq!((m.left, m.right), (2.0, 4.0));
        // A wheel rolls forward over its top.
        let wheel = Rig {
            joints: vec![Joint::wheel(Vec3::new(0.0, 1.0, 1.0), 1.0)],
            ..rig
        };
        let quarter = Motion {
            right: std::f32::consts::FRAC_PI_2,
            ..Motion::default()
        };
        let top = wheel.pose(Vec3::new(0.0, 2.0, 1.0), 0, Part::Wheel, quarter);
        assert!(top.distance(Vec3::new(1.0, 1.0, 1.0)) < 1e-5, "{top}");
    }

    #[test]
    fn a_walker_settles_when_it_stops() {
        let rig = walker();
        let mut m = Motion::default();
        for _ in 0..20 {
            m = m.step(&rig, 0.5, 0.02);
        }
        assert!(m.amp() > 0.99);
        for _ in 0..20 {
            m = m.step(&rig, 0.0, 0.0);
        }
        assert!(m.amp() < 1e-3);
        assert!(rig.foot_offset(0, m).length() < 1e-2);
        let (a, b) = Motion::pair(m, m.step(&rig, 0.5, 0.0));
        assert!((0.0..1.0).contains(&a.phase) && b.phase > a.phase);
        let half = Motion::lerp(a, b, 0.5);
        assert!(half.phase > a.phase && half.phase < b.phase);
    }
}
