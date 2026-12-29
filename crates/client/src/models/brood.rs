//! Brood models: machines that build copies of themselves. Everything is
//! made of one part, a six-sided *cell* of faceted armour with a glowing
//! core, so a fused machine is a honeycomb of the machines it was made
//! from. Limbs are straight beams with drum joints and bare steel rams,
//! and the core's light shows through the gaps between plates.
//!
//! Lengths are in footprint radii `r`, as in [`super::units`].

pub mod structures;
pub mod units;

use std::f32::consts::{FRAC_PI_6, TAU};

use bevy::prelude::*;

use super::mesh::{MeshBuilder, Paint};
use super::rig::{Gait, Joint, Part};
use super::{Model, v3};

/// The direction `turn` radians round the vertical axis from the nose.
fn round(turn: f32) -> Vec3 {
    v3(turn.cos(), 0.0, -turn.sin())
}

/// Six points round the vertical axis at `at`, `radius` out. The first is
/// `turn` radians from the nose.
fn hexagon(at: Vec3, radius: f32, turn: f32) -> Vec<Vec3> {
    (0..6)
        .map(|k| at + round(turn + k as f32 / 6.0 * TAU) * radius)
        .collect()
}

/// A six-sided drum at `at` through `rings`, each a height and a radius
/// from the bottom up, closed on top.
fn drum(b: &mut MeshBuilder, at: Vec3, rings: &[(f32, f32)], turn: f32, paint: Paint) {
    let rings: Vec<Vec<Vec3>> = rings
        .iter()
        .map(|&(y, radius)| hexagon(at + Vec3::Y * y, radius, turn))
        .collect();
    b.hull(&rings, [false, true], paint);
}

/// A glowing six-sided core of radius `size` in an iron collar, on a flat
/// top at `at`.
fn core(b: &mut MeshBuilder, at: Vec3, size: f32, turn: f32) {
    let s = size;
    drum(
        b,
        at,
        &[(0.0, 1.6 * s), (0.35 * s, 1.35 * s)],
        turn,
        Paint::IRON,
    );
    let light = Paint::LIGHT.glowing(3.0);
    drum(b, at, &[(0.35 * s, s), (0.7 * s, 0.7 * s)], turn, light);
}

/// An axle: a six-sided drum across the fore-and-aft plane of a joint.
fn axle(b: &mut MeshBuilder, at: Vec3, across: Vec3, radius: f32, width: f32, paint: Paint) {
    let half = across * width * 0.5;
    b.barrel(at - half, at + half, radius, paint);
}

/// A leg of two straight beams, `thick` through, with a drum at the knee,
/// a ram over the thigh, and a blunt steel foot.
fn leg(b: &mut MeshBuilder, r: f32, hip: Vec3, knee: Vec3, foot: Vec3, thick: f32, phase: f32) {
    let (hip, knee, foot, t) = (hip * r, knee * r, foot * r, thick * r);
    let across = (knee - hip).cross(foot - knee).normalize();
    let joint = b.joint(Joint::leg(hip, knee, foot, phase));
    b.attach(joint, Part::Thigh);
    let thigh = Vec2::new(1.3, 1.7) * t;
    b.beam(hip, knee, thigh, 0.8, Paint::BRONZE.scaled(0.5));
    let above = Vec3::Y * t * 1.25;
    b.beam(
        hip.lerp(knee, 0.1) + above,
        hip.lerp(knee, 0.85) + above * 0.9,
        Vec2::splat(0.5 * t),
        1.0,
        Paint::STEEL,
    );
    b.attach(joint, Part::Shin);
    axle(b, knee, across, 1.05 * t, 2.3 * t, Paint::IRON);
    let ankle = knee.lerp(foot, 0.72);
    b.beam(knee, ankle, Vec2::new(1.1, 1.5) * t, 0.65, Paint::IRON);
    b.beam(ankle, foot, Vec2::splat(1.0) * t, 0.45, Paint::STEEL);
    b.detach();
}

/// A tool arm's grab at `wrist`: two straight steel jaws, hinged on a
/// drum, each a beam out and a beam back in. `s` is its side.
fn grab(b: &mut MeshBuilder, wrist: Vec3, size: f32, s: f32) {
    axle(b, wrist, Vec3::Y, 0.24 * size, 0.4 * size, Paint::IRON);
    for side in [-1.0, 1.0] {
        let at = |x: f32, z: f32| wrist + v3(x, -0.12 * x, side * z) * size;
        let paint = Paint::BRONZE.scaled(0.4);
        b.beam(
            at(0.0, 0.1),
            at(0.5, 0.36),
            Vec2::new(0.2, 0.26) * size,
            0.9,
            paint,
        );
        b.beam(
            at(0.46, 0.36),
            at(1.0, 0.08),
            Vec2::new(0.16, 0.22) * size,
            0.3,
            Paint::STEEL,
        );
    }
    b.cuboid(
        Transform::from_translation(wrist + v3(0.0, 0.24, 0.05 * s) * size),
        Vec3::new(0.24, 0.1, 0.24) * size,
        Paint::LIGHT.glowing(3.0),
    );
}

/// The nest, Brood's only factory: a stepped six-sided works round a large
/// core. A lit gate opens on every other side; on the rest a jointed arm
/// builds new cells on a pad. `r` is half its width.
pub fn nest(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let o = Vec3::ZERO;
    let turn = FRAC_PI_6;
    let armour = Paint::BRONZE.scaled(0.09);
    let iron = Paint::IRON.scaled(0.12);
    let light = Paint::LIGHT.glowing(1.4);
    let tier = |b: &mut MeshBuilder, rings: &[(f32, f32)], paint| {
        let rings: Vec<(f32, f32)> = rings.iter().map(|&(y, w)| (y * r, w * r)).collect();
        drum(b, o, &rings, turn, paint);
    };
    // A foundation, and three tiers with a band of light under each.
    tier(&mut b, &[(0.0, 1.06), (0.05, 1.03)], iron);
    tier(&mut b, &[(0.05, 0.8), (0.24, 0.8), (0.3, 0.72)], armour);
    tier(&mut b, &[(0.3, 0.6), (0.34, 0.6)], light);
    tier(&mut b, &[(0.34, 0.68), (0.46, 0.68), (0.54, 0.56)], armour);
    tier(&mut b, &[(0.54, 0.42), (0.58, 0.42)], light);
    tier(&mut b, &[(0.58, 0.5), (0.64, 0.5), (0.7, 0.42)], armour);
    core(&mut b, Vec3::Y * 0.7 * r, 0.22 * r, turn);
    for k in 0..6 {
        let a = k as f32 / 6.0 * TAU;
        let dir = round(a);
        let face = Transform::from_rotation(Quat::from_rotation_y(a));
        let at = |x: f32, y: f32, z: f32| face * (v3(x, y, z) * r);
        let boxed = |b: &mut MeshBuilder, centre: [f32; 3], size: [f32; 3], paint| {
            let [x, y, z] = centre;
            let xf = face.with_translation(at(x, y, z));
            b.cuboid(xf, Vec3::from_array(size) * r, paint);
        };
        // A cooling fin over each side, leaning on the core's collar.
        boxed(&mut b, [0.4, 0.78, 0.0], [0.05, 0.26, 0.16], iron);
        if k % 2 == 0 {
            // A gate: a square tunnel mouth, its posts and lintel proud.
            boxed(&mut b, [0.76, 0.2, 0.0], [0.24, 0.3, 0.46], armour);
            for z in [-0.25, 0.25] {
                boxed(&mut b, [0.84, 0.2, z], [0.16, 0.32, 0.08], iron);
            }
            boxed(&mut b, [0.84, 0.38, 0.0], [0.18, 0.08, 0.6], iron);
            boxed(
                &mut b,
                [0.97, 0.06, 0.0],
                [0.2, 0.03, 0.42],
                Paint::STEEL.shaded(0.3),
            );
            let mouth = [(-0.2, 0.07), (0.2, 0.07), (0.2, 0.33), (-0.2, 0.33)]
                .map(|(z, y)| at(0.885, y, z));
            b.face_outward(&mouth, dir, Paint::LIGHT.glowing(1.5));
        } else {
            // Two finished cells and one under construction, on the
            // foundation.
            for (x, z, high) in [(0.8, -0.26, 0.15), (0.8, 0.26, 0.15), (0.84, 0.0, 0.06)] {
                let rings = [(0.05, 0.1), (0.05 + high * 0.6, 0.12), (0.05 + high, 0.09)]
                    .map(|(y, w)| (y * r, w * r));
                let done = high > 0.1;
                let paint = if done { armour } else { iron };
                drum(&mut b, at(x, 0.0, z), &rings, a, paint);
                core(
                    &mut b,
                    at(x, 0.05 + high, z),
                    if done { 0.04 } else { 0.03 } * r,
                    a,
                );
            }
            // The arm that builds them: a post, two beams and a welder.
            let (hip, elbow) = (at(0.54, 0.56, 0.0), at(0.72, 0.86, 0.0));
            let wrist = at(0.86, 0.42, 0.0);
            let across = face.rotation * Vec3::Z;
            axle(&mut b, hip, across, 0.065 * r, 0.16 * r, iron);
            b.beam(hip, elbow, Vec2::new(0.08, 0.11) * r, 0.8, armour);
            axle(&mut b, elbow, across, 0.06 * r, 0.14 * r, Paint::STEEL);
            b.beam(elbow, wrist, Vec2::new(0.06, 0.09) * r, 0.7, iron);
            b.beam(
                wrist,
                at(0.86, 0.3, 0.0),
                Vec2::splat(0.05) * r,
                0.4,
                Paint::STEEL,
            );
        }
    }
    Model::body(b)
}

/// The colossus: twelve cells fused into one honeycomb, each with its core,
/// carried on a frame with eight legs. Two tool arms with grabs swing as it
/// walks, and launch tubes for its volley stand along both flanks.
pub fn colossus(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let armour = Paint::BRONZE.scaled(0.09);
    let iron = Paint::IRON.scaled(0.12);
    // The frame, and the light that shows between the cells.
    b.block(v3(-0.95, 0.72, -0.34) * r, v3(0.95, 0.94, 0.34) * r, iron);
    b.block(
        v3(-0.86, 0.94, -0.42) * r,
        v3(0.86, 1.1, 0.42) * r,
        Paint::LIGHT.glowing(1.2),
    );
    // Columns of 2, 3, 2, 3 and 2 cells, higher towards the middle.
    let c = 0.27;
    for col in 0..5 {
        let x = (col as f32 - 2.0) * 1.5 * c;
        let count = 2 + col % 2;
        for k in 0..count {
            let z = (k as f32 - (count - 1) as f32 * 0.5) * 3f32.sqrt() * c;
            let top = 1.36 - 0.16 * (x * x + 1.6 * z * z) + 0.05 * x;
            let w = 0.95 * c;
            let rings = [(0.88, 0.75 * w), (1.0, w), (top - 0.1, w), (top, 0.7 * w)]
                .map(|(y, w)| (y * r, w * r));
            drum(&mut b, v3(x, 0.0, z) * r, &rings, 0.0, armour);
            core(&mut b, v3(x, top, z) * r, 0.085 * r, 0.0);
        }
    }
    // The head: a faceted block under a brow, with a bar of sensors.
    let section = |x: f32, half: f32, lo: f32, hi: f32| {
        [
            (-half, lo + 0.06),
            (-half * 0.7, lo),
            (half * 0.7, lo),
            (half, lo + 0.06),
            (half * 0.7, hi),
            (-half * 0.7, hi),
        ]
        .map(|(z, y)| v3(x, y, z) * r)
        .to_vec()
    };
    b.hull(
        &[
            section(0.78, 0.36, 0.7, 1.12),
            section(1.1, 0.32, 0.72, 1.08),
            section(1.28, 0.2, 0.76, 0.94),
        ],
        [false, true],
        armour,
    );
    b.block(
        v3(1.2, 0.95, -0.17) * r,
        v3(1.27, 1.0, 0.17) * r,
        Paint::LIGHT.glowing(3.0),
    );
    for s in [-1.0, 1.0] {
        for (k, x) in [0.6, 0.2, -0.22, -0.64].into_iter().enumerate() {
            let fan = 0.75 - 0.5 * k as f32;
            let half = if (k % 2 == 0) == (s > 0.0) { 0.0 } else { 0.5 };
            let hip = v3(x, 0.84, s * 0.38);
            axle(&mut b, hip * r, Vec3::X, 0.13 * r, 0.2 * r, iron);
            leg(
                &mut b,
                r,
                hip,
                v3(x + 0.16 * fan, 1.02, s * 0.9),
                v3(x + 0.4 * fan, 0.0, s * (1.2 - 0.08 * fan.abs())),
                0.075,
                half + 0.06 * k as f32,
            );
        }
        // Launch tubes for the volley, leaning out over each flank.
        for x in [0.0, -0.4] {
            let base = v3(x, 1.12, s * 0.62) * r;
            let lean = v3(-0.1, 0.34, s * 0.12) * r;
            b.beam(base, base + lean, Vec2::new(0.16, 0.3) * r, 1.0, iron);
            for dx in [-0.075, 0.075] {
                let tube = base + v3(dx, 0.0, 0.0) * r;
                b.barrel(
                    tube + lean * 0.8,
                    tube + lean * 1.12,
                    0.05 * r,
                    Paint::STEEL.shaded(0.4),
                );
            }
        }
        arm(&mut b, r, s);
    }
    b.rig.half = r;
    b.rig.gait = Some(Gait {
        stride: 0.55 * r,
        duty: 0.62,
        lift: 0.22 * r,
        bob: 0.02 * r,
        dips: 2.0,
    });
    Model::body(b)
}

/// One of the colossus's tool arms, held out before it. It is a leg whose
/// foot never comes down: the grab.
fn arm(b: &mut MeshBuilder, r: f32, s: f32) {
    let shoulder = v3(0.86, 0.96, s * 0.4) * r;
    let elbow = v3(1.12, 1.1, s * 0.86) * r;
    let wrist = v3(1.55, 0.72, s * 0.62) * r;
    let phase = if s > 0.0 { 0.0 } else { 0.5 };
    let joint = b.joint(Joint::leg(shoulder, elbow, wrist, phase));
    b.attach(joint, Part::Thigh);
    axle(b, shoulder, Vec3::Y, 0.13 * r, 0.24 * r, Paint::IRON);
    b.beam(
        shoulder,
        elbow,
        Vec2::new(0.17, 0.2) * r,
        0.85,
        Paint::BRONZE.scaled(0.12),
    );
    b.attach(joint, Part::Shin);
    axle(b, elbow, Vec3::Y, 0.12 * r, 0.26 * r, Paint::STEEL);
    b.beam(
        elbow,
        wrist,
        Vec2::new(0.15, 0.18) * r,
        0.75,
        Paint::IRON.scaled(0.12),
    );
    let over = Vec3::Y * 0.13 * r;
    b.beam(
        elbow.lerp(wrist, 0.15) + over,
        elbow.lerp(wrist, 0.85) + over * 0.8,
        Vec2::splat(0.05 * r),
        1.0,
        Paint::STEEL,
    );
    b.attach(joint, Part::Foot);
    grab(b, wrist, 0.5 * r, s);
    b.detach();
}

/// The T1 raider: one cell on six legs, with a gun on each flank and a pair
/// of cutters in front.
pub fn raider(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let armour = Paint::BRONZE.scaled(0.35);
    // The cell, drawn out along its length: an iron tray, a band of light
    // and an armoured lid.
    let ring = |y: f32, long: f32, wide: f32| {
        hexagon(Vec3::ZERO, 1.0, 0.0)
            .into_iter()
            .map(|p| v3(p.x * long, y, p.z * wide) * r)
            .collect::<Vec<Vec3>>()
    };
    b.hull(
        &[ring(0.36, 0.62, 0.34), ring(0.52, 0.84, 0.5)],
        [true, true],
        Paint::IRON,
    );
    b.hull(
        &[ring(0.52, 0.76, 0.45), ring(0.57, 0.76, 0.45)],
        [false, false],
        Paint::LIGHT.glowing(1.6),
    );
    b.hull(
        &[
            ring(0.57, 0.88, 0.54),
            ring(0.66, 0.88, 0.54),
            ring(0.86, 0.5, 0.34),
        ],
        [true, true],
        armour,
    );
    core(&mut b, v3(0.0, 0.86, 0.0) * r, 0.17 * r, 0.0);
    // A power pack with two exhausts behind, a sensor bar in front.
    b.block(
        v3(-0.98, 0.46, -0.22) * r,
        v3(-0.6, 0.76, 0.22) * r,
        Paint::IRON,
    );
    b.beam(
        v3(0.6, 0.52, 0.0) * r,
        v3(0.98, 0.46, 0.0) * r,
        Vec2::new(0.34, 0.2) * r,
        0.7,
        armour,
    );
    b.block(
        v3(0.94, 0.45, -0.1) * r,
        v3(1.0, 0.5, 0.1) * r,
        Paint::LIGHT.glowing(3.0),
    );
    for s in [-1.0, 1.0] {
        let exhaust = v3(-0.86, 0.7, s * 0.12) * r;
        b.barrel(
            exhaust,
            exhaust + v3(-0.16, 0.14, 0.0) * r,
            0.06 * r,
            Paint::STEEL.shaded(0.4),
        );
        // The gun: a receiver on the lid's shoulder, and a barrel.
        b.block(
            v3(-0.12, 0.74, s * 0.4 - 0.07) * r,
            v3(0.34, 0.92, s * 0.4 + 0.07) * r,
            Paint::IRON,
        );
        b.barrel(
            v3(0.34, 0.83, s * 0.4) * r,
            v3(0.92, 0.83, s * 0.4) * r,
            0.04 * r,
            Paint::STEEL.shaded(0.5),
        );
        // A cutter: an arm and a steel blade.
        let (root, bend) = (v3(0.72, 0.42, s * 0.24) * r, v3(1.02, 0.36, s * 0.34) * r);
        b.beam(root, bend, Vec2::splat(0.09 * r), 0.9, Paint::IRON);
        b.beam(
            bend,
            v3(1.3, 0.28, s * 0.14) * r,
            Vec2::new(0.05, 0.12) * r,
            0.3,
            Paint::STEEL,
        );
        // Three legs a side, moving as two tripods with a slight ripple.
        for (k, x) in [0.4, 0.0, -0.4].into_iter().enumerate() {
            let fan = 1.0 - k as f32;
            let tripod = if (k % 2 == 0) == (s > 0.0) { 0.0 } else { 0.5 };
            leg(
                &mut b,
                r,
                v3(x, 0.48, s * 0.36),
                v3(x + 0.2 * fan, 0.68, s * 0.8),
                v3(x + 0.42 * fan, 0.0, s * (1.14 - 0.06 * fan.abs())),
                0.075,
                tripod + 0.04 * k as f32,
            );
        }
    }
    b.rig.half = r;
    b.rig.gait = Some(Gait {
        stride: 0.8 * r,
        duty: 0.55,
        lift: 0.26 * r,
        bob: 0.025 * r,
        dips: 2.0,
    });
    Model::body(b)
}
