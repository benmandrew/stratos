//! Bastion's new models. Its first roster is in [`super::units`]; its
//! style is hard slabs with cast, rounded turrets, in mid grey, with broad
//! team stripes.

use bevy::prelude::*;

use super::mesh::{MeshBuilder, Paint, Prism, z_to_y};
use super::rig::{Gait, Joint, Part};
use super::units::{beam, cast_turret, gun};
use super::{Model, fin, v2, v3};

/// A slab with cut corners, `len` by `wide`, from `y0` to `y1`, its top
/// `taper` of the size of its foot.
#[allow(clippy::too_many_arguments)]
fn slab(
    b: &mut MeshBuilder,
    x: f32,
    len: f32,
    wide: f32,
    y0: f32,
    y1: f32,
    taper: f32,
    paint: Paint,
) {
    let (l, w, cut) = (len * 0.5, wide * 0.5, len.min(wide) * 0.2);
    b.prism(
        Transform::from_xyz(x, 0.0, 0.0).with_rotation(z_to_y()),
        &Prism {
            profile: &[
                v2(l, -w + cut),
                v2(l, w - cut),
                v2(l - cut, w),
                v2(-l + cut, w),
                v2(-l, w - cut),
                v2(-l, -w + cut),
                v2(-l + cut, -w),
                v2(l - cut, -w),
            ],
            z0: y0,
            z1: y1,
            taper,
        },
        paint,
    );
}

/// The siege walker: a citadel of stacked slabs on four pillar legs, with
/// two siege cannons in a cast turret, flak at the corners and a shield
/// projector on a mast.
pub fn siege_walker(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let paint = Paint::HULL.scaled(0.1);
    let stripe = Paint::STRIPE.scaled(0.09);
    // The hull: a keel, a wide armoured belt, and two decks.
    slab(
        &mut b,
        0.0,
        1.2 * r,
        0.7 * r,
        0.62 * r,
        0.8 * r,
        1.25,
        Paint::DARK,
    );
    slab(
        &mut b,
        0.0,
        1.7 * r,
        1.12 * r,
        0.74 * r,
        1.0 * r,
        0.96,
        stripe,
    );
    slab(
        &mut b,
        -0.04 * r,
        1.36 * r,
        0.86 * r,
        1.0 * r,
        1.14 * r,
        0.9,
        paint,
    );
    slab(
        &mut b,
        0.0,
        0.9 * r,
        0.72 * r,
        1.12 * r,
        1.24 * r,
        0.92,
        Paint::DETAIL.scaled(0.1),
    );
    // The prow: a sloped plate with a row of ports.
    let prow = [
        v2(0.8 * r, 0.8 * r),
        v2(0.98 * r, 0.82 * r),
        v2(0.78 * r, 1.08 * r),
        v2(0.6 * r, 1.08 * r),
    ];
    fin(&mut b, &prow, 0.0, 0.62 * r, Paint::TRIM.scaled(0.1));
    for k in -2..=2 {
        b.cuboid(
            Transform::from_xyz(0.9 * r, 0.93 * r, k as f32 * 0.11 * r)
                .with_rotation(Quat::from_rotation_z(0.65)),
            v3(0.03, 0.04, 0.07) * r,
            Paint::LIGHT,
        );
    }
    for s in [-1.0, 1.0] {
        // Engine blocks at the back, with stacks.
        b.block(
            v3(-0.92 * r, 0.78 * r, s * 0.26 * r - 0.14 * r),
            v3(-0.66 * r, 1.12 * r, s * 0.26 * r + 0.14 * r),
            Paint::DETAIL.scaled(0.1),
        );
        b.barrel(
            v3(-0.8 * r, 1.05 * r, s * 0.26 * r),
            v3(-0.84 * r, 1.4 * r, s * 0.26 * r),
            0.055 * r,
            Paint::DARK,
        );
        // Buttresses down the flanks.
        for x in [-0.3, 0.0, 0.3] {
            b.block(
                v3(x * r - 0.05 * r, 0.76 * r, s * 0.53 * r - 0.05 * r),
                v3(x * r + 0.05 * r, 1.05 * r, s * 0.53 * r + 0.05 * r),
                paint,
            );
        }
        // Flak mounts fore and aft: domes with twin raised barrels.
        for x in [-0.42, 0.46] {
            let mut m = cast_turret(0.24 * r, 0.22 * r, 0.12 * r, paint);
            for z in [-1.0, 1.0] {
                gun(
                    &mut m,
                    0.02 * r,
                    0.07 * r,
                    z * 0.04 * r,
                    0.26 * r,
                    0.013 * r,
                    0.85,
                );
            }
            b.merge(&m, Transform::from_xyz(x * r, 1.14 * r, s * 0.36 * r));
        }
        for fore in [-1.0, 1.0] {
            leg(&mut b, r, fore, s);
        }
    }
    b.rig.half = 0.85 * r;
    b.rig.gait = Some(Gait {
        stride: 0.42 * r,
        duty: 0.76,
        lift: 0.16 * r,
        bob: 0.018 * r,
        dips: 4.0,
    });
    // The turret, with the shield projector behind it.
    let mut t = cast_turret(0.86 * r, 0.66 * r, 0.3 * r, Paint::STRIPE.scaled(0.12));
    for s in [-1.0, 1.0] {
        t.cuboid(
            Transform::from_xyz(0.42 * r, 0.14 * r, s * 0.15 * r),
            v3(0.2, 0.18, 0.18) * r,
            Paint::DARK.shaded(1.8),
        );
        gun(
            &mut t,
            0.46 * r,
            0.14 * r,
            s * 0.15 * r,
            0.95 * r,
            0.05 * r,
            0.12,
        );
    }
    t.cylinder(
        Transform::from_xyz(-0.2 * r, 0.0, 0.0).with_rotation(z_to_y()),
        0.07 * r,
        0.25 * r,
        0.5 * r,
        0.6,
        6,
        Paint::DARK,
    );
    let ring = |y: f32, k: f32| -> Vec<Vec3> {
        (0..10)
            .map(|i| {
                let a = i as f32 / 10.0 * std::f32::consts::TAU;
                v3(-0.2 + k * a.cos(), y, -k * a.sin()) * r
            })
            .collect()
    };
    t.loft(
        &[
            ring(0.46, 0.0),
            ring(0.5, 0.11),
            ring(0.56, 0.12),
            ring(0.63, 0.07),
            ring(0.65, 0.0),
        ],
        Paint::LIGHT.glowing(1.2),
    );
    Model::with_turret(b, t, v3(0.0, 1.24 * r, 0.0))
}

/// One pillar leg, at the front (`fore` 1) or back, on side `s`.
fn leg(b: &mut MeshBuilder, r: f32, fore: f32, s: f32) {
    let hip = v3(fore * 0.56, 0.86, s * 0.5) * r;
    let knee = v3(fore * 0.84, 1.0, s * 0.84) * r;
    let ankle = v3(fore * 0.92, 0.16, s * 0.92) * r;
    // One foot at a time: back left, front left, back right, front right.
    let phase = 0.25 * (if fore > 0.0 { 1.0 } else { 0.0 }) + if s > 0.0 { 0.5 } else { 0.0 };
    let joint = b.joint(Joint::leg(hip, knee, ankle, phase));
    b.attach(joint, Part::Thigh);
    beam(b, hip, knee, 0.24 * r, 0.24 * r, Paint::HULL.scaled(0.1));
    b.cylinder(
        Transform::from_translation(knee),
        0.17 * r,
        -0.14 * r,
        0.14 * r,
        1.0,
        6,
        Paint::DARK,
    );
    b.attach(joint, Part::Shin);
    beam(
        b,
        knee,
        ankle,
        0.17 * r,
        0.19 * r,
        Paint::DETAIL.scaled(0.1),
    );
    // Shin armour in team stripes, outside the leg.
    let out = v3(fore * 0.06, 0.0, s * 0.07) * r;
    beam(
        b,
        knee.lerp(ankle, 0.08) + out,
        knee.lerp(ankle, 0.8) + out,
        0.27 * r,
        0.25 * r,
        Paint::STRIPE.scaled(0.1),
    );
    b.attach(joint, Part::Foot);
    // A broad foot, six-sided, that keeps flat.
    let at = Transform::from_xyz(ankle.x, 0.0, ankle.z).with_rotation(z_to_y());
    b.cylinder(at, 0.26 * r, 0.0, 0.08 * r, 0.9, 6, Paint::DARK);
    b.cylinder(
        at,
        0.21 * r,
        0.08 * r,
        0.2 * r,
        0.55,
        6,
        Paint::HULL.scaled(0.1),
    );
    b.detach();
}
