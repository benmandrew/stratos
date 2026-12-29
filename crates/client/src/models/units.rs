//! Unit models. Each roster unit and the commander has its own silhouette:
//! engineers carry crane arms, scouts run on wheels, tanks have turrets
//! that grow by tier, artillery has long raised barrels, anti-air has
//! twin barrels or missile pods, walkers stand on two legs, fighters have
//! swept wings, bombers are bulky, and gunships hang from rotor pods.
//!
//! Sizes follow the unit's footprint radius `r`: a land unit is about
//! 1.9 `r` long and 1.35 `r` wide.

use bevy::prelude::*;
use sim::UnitTypeId as U;

use super::mesh::{MeshBuilder, Paint, z_to_x};
use super::rig::{Gait, Joint, Part};
use super::{Model, fin, plate, post, v2, v3};

/// A box from `from` to `to`, `w` wide and `h` tall across its length,
/// for crane arms, legs and struts.
pub(super) fn beam(b: &mut MeshBuilder, from: Vec3, to: Vec3, w: f32, h: f32, paint: Paint) {
    let d = to - from;
    let len = d.length();
    if len < 1e-4 {
        return;
    }
    let xf = Transform::from_translation((from + to) * 0.5)
        .with_rotation(Quat::from_rotation_arc(Vec3::X, d / len));
    b.cuboid(xf, v3(len, h, w), paint);
}

/// A box from `lo` to `hi`.
fn block(b: &mut MeshBuilder, lo: Vec3, hi: Vec3, paint: Paint) {
    b.block(lo, hi, paint);
}

/// A wheel of radius `wr` centred at (x, y, z), `w` wide, its outer face
/// away from the hull, that turns as its side of the unit moves.
pub(super) fn wheel(b: &mut MeshBuilder, at: Vec3, wr: f32, w: f32, paint: Paint) {
    let joint = disc(b, at, wr, w, paint, 12);
    // A square hub, whose corners show the wheel turn.
    b.attach(joint, Part::Wheel);
    b.cuboid(
        Transform::from_translation(at + Vec3::Z * at.z.signum() * w * 0.5),
        v3(wr * 0.6, wr * 0.6, wr * 0.25),
        Paint::DARK,
    );
    b.detach();
}

/// A wheel of `sides` sides with no hub, for the many in a track. Its
/// joint is returned.
fn disc(b: &mut MeshBuilder, at: Vec3, wr: f32, w: f32, paint: Paint, sides: usize) -> usize {
    let joint = b.joint(Joint::wheel(at, wr));
    b.attach(joint, Part::Wheel);
    let ring = |z: f32, r: f32| -> Vec<Vec3> {
        (0..sides)
            .map(|k| {
                let a = k as f32 / sides as f32 * std::f32::consts::TAU;
                at + v3(r * a.cos(), r * a.sin(), z)
            })
            .collect()
    };
    let s = at.z.signum();
    b.loft(&[ring(-s * w * 0.5, wr), ring(s * w * 0.5, wr)], paint);
    // The outer face, with its vents about the axle.
    let mut face = ring(s * w * 0.5, wr);
    if s < 0.0 {
        face.reverse();
    }
    // Clean wheels stay clean on the outside.
    let outer = if matches!(paint.layer, super::mesh::Layer::Panel) {
        paint.scaled(0.02).shaded(1.8)
    } else {
        Paint::DETAIL.scaled(0.2 / wr)
    };
    b.face(&face, None, outer);
    b.detach();
    joint
}

/// Two tracks, `len` long, centred on z = ±`z`, each `w` wide and `h`
/// tall: a belt round raised sprockets and a row of road wheels, all of
/// which run as the unit moves.
fn tracks(b: &mut MeshBuilder, len: f32, z: f32, w: f32, h: f32) {
    const POINTS: usize = 20;
    /// Links to a metre.
    const LINKS: f32 = 1.6;
    let x1 = len * 0.5;
    // The belt is the hull round four circles: sprockets, end wheels.
    let sprocket = (x1 - 0.36 * h, 0.64 * h, 0.36 * h);
    let end = (x1 - 1.05 * h, 0.3 * h, 0.3 * h);
    let round = [
        sprocket,
        end,
        (-sprocket.0, sprocket.1, sprocket.2),
        (-end.0, end.1, end.2),
    ];
    let path: Vec<Vec2> = (0..POINTS)
        .map(|k| {
            let a = (k as f32 + 0.5) / POINTS as f32 * std::f32::consts::TAU;
            let d = v2(a.cos(), a.sin());
            let far = |c: &(f32, f32, f32)| v2(c.0, c.1).dot(d) + c.2;
            let c = round
                .iter()
                .max_by(|p, q| far(p).total_cmp(&far(q)))
                .expect("circles");
            v2(c.0, c.1) + d * c.2
        })
        .collect();
    for s in [-1.0, 1.0] {
        let joint = b.joint(Joint::track(s, 0.0));
        b.attach(joint, Part::Track);
        let scale = b.belt(&path, s * z, w, LINKS, Paint::TREAD.shaded(1.6));
        b.rig.joints[joint] = Joint::track(s, scale);
        b.detach();
        for out in [-1.0, 1.0] {
            let mut side: Vec<Vec3> = path
                .iter()
                .map(|p| v3(p.x, p.y, s * z + out * w * 0.5))
                .collect();
            if out < 0.0 {
                side.reverse();
            }
            b.face(&side, None, Paint::DARK);
        }
        let face = s * (z + w * 0.5);
        for x in [-sprocket.0, sprocket.0] {
            disc(
                b,
                v3(x, sprocket.1, face),
                sprocket.2 * 0.78,
                0.12 * h,
                Paint::DARK,
                8,
            );
        }
        for k in 0..4 {
            let x = end.0 * (k as f32 / 1.5 - 1.0);
            disc(
                b,
                v3(x, end.1, face),
                end.2 * 0.85,
                0.12 * h,
                Paint::DARK,
                8,
            );
        }
    }
    // For the low-detail mesh, which has no belts.
    for s in [-1.0, 1.0] {
        b.coarse_box(
            v3(-x1, 0.0, s * z - w * 0.5),
            v3(x1, h, s * z + w * 0.5),
            Paint::TREAD,
        );
    }
    b.rig.half = z;
}

/// Wheels of radius `wr` and width `w` at each of `xs`, on both sides at
/// z = ±`z`.
fn wheels(b: &mut MeshBuilder, xs: &[f32], z: f32, wr: f32, w: f32) {
    for &x in xs {
        for s in [-1.0, 1.0] {
            wheel(b, v3(x, wr, s * z), wr, w, Paint::TREAD.scaled(0.6));
        }
    }
    b.rig.half = z;
}

/// A hull: a side profile `len` long and `h` tall from `y0`, with a
/// sloped glacis `nose` long and a rear slope `tail` long, extruded
/// across `width`.
#[allow(clippy::too_many_arguments)]
fn hull(
    b: &mut MeshBuilder,
    len: f32,
    width: f32,
    y0: f32,
    h: f32,
    nose: f32,
    tail: f32,
    paint: Paint,
) {
    let (x0, x1) = (-len * 0.5, len * 0.5);
    let side = [
        v2(x0 + tail * 0.4, y0),
        v2(x1 - nose * 0.5, y0),
        v2(x1, y0 + h * 0.45),
        v2(x1 - nose, y0 + h),
        v2(x0 + tail, y0 + h),
        v2(x0, y0 + h * 0.55),
    ];
    fin(b, &side, 0.0, width, paint);
}

/// A turret body with a sloped front, `len` long, `w` wide and `h` tall,
/// on a dark ring, built round its pivot.
fn turret_body(len: f32, w: f32, h: f32, paint: Paint) -> MeshBuilder {
    let mut t = MeshBuilder::new();
    let (x0, x1) = (-len * 0.5, len * 0.5);
    let side = [
        v2(x0, 0.0),
        v2(x1 * 0.7, 0.0),
        v2(x1, h * 0.45),
        v2(x1 * 0.45, h),
        v2(x0 * 0.85, h),
        v2(x0, h * 0.6),
    ];
    fin(&mut t, &side, 0.0, w, paint);
    t.cylinder(
        Transform::from_rotation(super::mesh::z_to_y()),
        w * 0.42,
        -0.25 * h,
        0.02,
        1.0,
        10,
        Paint::DARK,
    );
    t
}

/// A gun barrel along +X from `x0`, `len` long, raised by `elev` radians,
/// at height `y` and side offset `z`, with a muzzle brake.
pub(super) fn gun(t: &mut MeshBuilder, x0: f32, y: f32, z: f32, len: f32, radius: f32, elev: f32) {
    let dir = v3(elev.cos(), elev.sin(), 0.0);
    let from = v3(x0, y, z);
    let to = from + dir * len;
    t.barrel(from, to, radius, Paint::DARK);
    // A sleeve at the root and a brake at the muzzle.
    t.barrel(
        from,
        from + dir * (len * 0.25),
        radius * 1.5,
        Paint::DARK.shaded(1.6),
    );
    t.barrel(
        to - dir * (radius * 3.0),
        to + dir * (radius * 0.5),
        radius * 1.6,
        Paint::DARK,
    );
}

/// A crane arm from `base`, rising to `elbow` and reaching down to `tip`,
/// with a light at the tip.
fn crane(b: &mut MeshBuilder, base: Vec3, elbow: Vec3, tip: Vec3, w: f32) {
    post(
        b,
        base.x,
        base.z,
        base.y - w,
        base.y + w * 0.4,
        w * 0.9,
        1.0,
        8,
        Paint::DARK,
    );
    beam(b, base, elbow, w, w * 1.2, Paint::STRIPE.scaled(0.6));
    beam(b, elbow, tip, w * 0.7, w * 0.8, Paint::HULL);
    b.cuboid(
        Transform::from_translation(tip),
        Vec3::splat(w * 0.9),
        Paint::LIGHT,
    );
}

/// A sensor mast at (x, z) up to `top`, with a dish of radius `dish`
/// tilted forward.
fn mast(b: &mut MeshBuilder, x: f32, z: f32, y0: f32, top: f32, dish: f32) {
    post(b, x, z, y0, top, dish * 0.12, 1.0, 6, Paint::DARK);
    let xf = Transform::from_xyz(x, top, z)
        .with_rotation(Quat::from_rotation_z(-1.1) * super::mesh::z_to_y());
    b.cylinder(xf, dish, -dish * 0.1, dish * 0.12, 0.55, 10, Paint::DETAIL);
    b.cuboid(
        Transform::from_xyz(x, top + dish * 0.1, z),
        Vec3::splat(dish * 0.3),
        Paint::LIGHT,
    );
}

/// A ducted rotor: a ring of `radius` round `c` with a hub and two
/// blades, its axis vertical.
fn rotor(b: &mut MeshBuilder, c: Vec3, radius: f32, depth: f32) {
    let n = 10;
    let step = std::f32::consts::TAU / n as f32;
    for k in 0..n {
        let a0 = k as f32 * step;
        let a1 = a0 + step;
        let p0 = c + v3(a0.cos(), 0.0, a0.sin()) * radius;
        let p1 = c + v3(a1.cos(), 0.0, a1.sin()) * radius;
        // Plain boxes.
        let d = p1 - p0;
        let xf = Transform::from_translation((p0 + p1) * 0.5)
            .with_rotation(Quat::from_rotation_arc(Vec3::X, d.normalize()));
        b.cuboid(
            xf,
            v3(d.length() * 1.05, depth, radius * 0.16),
            Paint::STRIPE.scaled(0.5),
        );
    }
    post(
        b,
        c.x,
        c.z,
        c.y - depth * 0.4,
        c.y + depth * 0.4,
        radius * 0.18,
        0.8,
        8,
        Paint::DARK,
    );
    for a in [0.4f32, 0.4 + std::f32::consts::FRAC_PI_2] {
        let d = v3(a.cos(), 0.0, a.sin()) * radius * 0.92;
        let xf = Transform::from_translation(c)
            .with_rotation(Quat::from_rotation_arc(Vec3::X, d.normalize()));
        b.cuboid(
            xf,
            v3(d.length() * 2.0, depth * 0.12, radius * 0.14),
            Paint::DARK,
        );
    }
}

/// A fuselage along X from `x0` to `x1`, of `radius`, with a pointed nose
/// `nose` long and a tail tapering to `tail` of the radius.
fn fuselage(
    b: &mut MeshBuilder,
    x0: f32,
    x1: f32,
    radius: f32,
    nose: f32,
    tail: f32,
    paint: Paint,
) {
    let body = Transform::from_rotation(z_to_x());
    // Tail cone, main body, nose cone.
    let tail_len = (x1 - x0) * 0.25;
    b.cylinder(
        Transform::from_xyz(x0 + tail_len, 0.0, 0.0)
            .with_rotation(z_to_x() * Quat::from_rotation_z(std::f32::consts::PI)),
        radius,
        0.0,
        tail_len,
        tail,
        8,
        paint,
    );
    b.cylinder(body, radius, x0 + tail_len, x1 - nose, 1.0, 8, paint);
    b.cylinder(body, radius, x1 - nose, x1, 0.08, 8, paint);
}

/// A pair of wings, mirrored across the centre line. `half` is the right
/// wing's outline in X and Z (Z > 0), at height `y`.
fn wings(b: &mut MeshBuilder, half: &[Vec2], y: f32, thick: f32, paint: Paint) {
    plate(b, half, y, thick, paint);
    let left: Vec<Vec2> = half.iter().map(|p| v2(p.x, -p.y)).collect();
    plate(b, &left, y, thick, paint);
}

/// A cockpit canopy on top of a fuselage, from `x0` to `x1`.
fn canopy(b: &mut MeshBuilder, x0: f32, x1: f32, y: f32, w: f32, h: f32) {
    let side = [
        v2(x0, y),
        v2(x1, y),
        v2(x1 - (x1 - x0) * 0.45, y + h),
        v2(x0 + (x1 - x0) * 0.15, y + h * 0.8),
    ];
    fin(b, &side, 0.0, w, Paint::GLASS);
}

/// An engine exhaust glowing at the back of a nacelle at `at`.
fn exhaust(b: &mut MeshBuilder, at: Vec3, radius: f32) {
    b.cylinder(
        Transform::from_translation(at)
            .with_rotation(z_to_x() * Quat::from_rotation_z(std::f32::consts::PI)),
        radius,
        0.0,
        radius * 0.3,
        0.85,
        8,
        Paint::LIGHT,
    );
}

fn engineer(r: f32, tier: u8) -> Model {
    let mut b = MeshBuilder::new();
    let (len, w) = (1.9 * r, 1.4 * r);
    let th = 0.38 * r;
    tracks(&mut b, len, w * 0.36, w * 0.26, th);
    hull(
        &mut b,
        len * 0.92,
        w * 0.5,
        th * 0.35,
        0.42 * r,
        0.25 * r,
        0.15 * r,
        Paint::HULL,
    );
    // A cab at the front with a wide window.
    let top = th * 0.35 + 0.42 * r;
    block(
        &mut b,
        v3(0.15 * r, top - 0.05, -0.35 * r),
        v3(0.75 * r, top + 0.45 * r, 0.35 * r),
        Paint::STRIPE.scaled(0.4),
    );
    block(
        &mut b,
        v3(0.74 * r, top + 0.12 * r, -0.28 * r),
        v3(0.78 * r, top + 0.38 * r, 0.28 * r),
        Paint::GLASS,
    );
    // Crane arms from the rear deck, reaching forward.
    let arms: &[f32] = match tier {
        1 => &[0.0],
        2 => &[-0.3, 0.3],
        _ => &[-0.4, 0.0, 0.4],
    };
    for &z in arms {
        let z = z * r;
        let base = v3(-0.55 * r, top + 0.1 * r, z);
        let reach = if z == 0.0 { 1.0 } else { 0.85 };
        let elbow = v3(-0.05 * r, top + 0.95 * r * reach, z);
        let tip = v3(0.9 * r * reach, top + 0.35 * r, z);
        crane(&mut b, base, elbow, tip, 0.14 * r);
    }
    if tier >= 3 {
        // A glowing fabricator core behind the cab.
        block(
            &mut b,
            v3(-0.35 * r, top, -0.18 * r),
            v3(0.05 * r, top + 0.3 * r, 0.18 * r),
            Paint::LIGHT,
        );
    }
    Model::body(b)
}

fn scout(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let wr = 0.24 * r;
    wheels(&mut b, &[-0.6 * r, 0.6 * r], 0.55 * r, wr, 0.18 * r);
    hull(
        &mut b,
        1.8 * r,
        0.9 * r,
        wr * 0.7,
        0.35 * r,
        0.55 * r,
        0.25 * r,
        Paint::STRIPE.scaled(0.4),
    );
    canopy(
        &mut b,
        -0.1 * r,
        0.35 * r,
        wr * 0.7 + 0.33 * r,
        0.5 * r,
        0.18 * r,
    );
    mast(
        &mut b,
        -0.55 * r,
        0.0,
        wr * 0.7 + 0.3 * r,
        1.25 * r,
        0.3 * r,
    );
    Model::body(b)
}

/// A tracked tank chassis `r` in radius, returning the deck height.
fn tank_chassis(b: &mut MeshBuilder, r: f32, skirts: bool) -> f32 {
    let (len, w) = (1.95 * r, 1.4 * r);
    let th = 0.32 * r;
    tracks(b, len, w * 0.37, w * 0.24, th);
    hull(
        b,
        len * 0.96,
        w * 0.56,
        th * 0.3,
        0.36 * r,
        0.4 * r,
        0.12 * r,
        Paint::HULL,
    );
    if skirts {
        for s in [-1.0, 1.0] {
            let side = [
                v2(-len * 0.47, th * 0.35),
                v2(len * 0.42, th * 0.35),
                v2(len * 0.48, th * 1.05),
                v2(-len * 0.5, th * 1.05),
            ];
            fin(b, &side, s * w * 0.5, 0.06 * r, Paint::STRIPE.scaled(0.35));
        }
    }
    th * 0.3 + 0.36 * r
}

/// A cast turret: a smooth, flattened dome `len` long, `w` wide and `h`
/// tall, on a dark ring, drawn out to a mantlet at the front.
pub(super) fn cast_turret(len: f32, w: f32, h: f32, paint: Paint) -> MeshBuilder {
    const SIDES: usize = 14;
    let mut t = MeshBuilder::new();
    let ring = |y: f32, k: f32| -> Vec<Vec3> {
        (0..SIDES)
            .map(|i| {
                let a = i as f32 / SIDES as f32 * std::f32::consts::TAU;
                let (c, s) = (a.cos(), a.sin());
                // Flatter at the sides, longer at the nose.
                let x = if c > 0.0 { 0.56 } else { 0.44 } * len * c;
                v3(x * k + (1.0 - k) * -0.06 * len, y * h, s * 0.5 * w * k)
            })
            .collect()
    };
    t.loft(
        &[
            ring(0.0, 0.86),
            ring(0.22, 1.0),
            ring(0.55, 0.93),
            ring(0.85, 0.68),
            ring(0.98, 0.36),
            ring(1.0, 0.0),
        ],
        paint,
    );
    t.cylinder(
        Transform::from_rotation(super::mesh::z_to_y()),
        w * 0.42,
        -0.25 * h,
        0.02,
        1.0,
        10,
        Paint::DARK,
    );
    t
}

fn light_tank(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let deck = tank_chassis(&mut b, r, false);
    // Engine grilles and exhausts on the rear deck, and front lights.
    block(
        &mut b,
        v3(-0.86 * r, deck - 0.02 * r, -0.26 * r),
        v3(-0.56 * r, deck + 0.05 * r, 0.26 * r),
        Paint::DETAIL.scaled(0.45),
    );
    for s in [-1.0, 1.0] {
        b.barrel(
            v3(-0.95 * r, 0.36 * r, s * 0.3 * r),
            v3(-0.6 * r, 0.42 * r, s * 0.3 * r),
            0.05 * r,
            Paint::DARK,
        );
        // Mudguards in team colour over the tracks.
        let guard = [
            v2(-0.86 * r, 0.33 * r),
            v2(0.72 * r, 0.33 * r),
            v2(0.95 * r, 0.27 * r),
            v2(0.95 * r, 0.3 * r),
            v2(0.72 * r, 0.38 * r),
            v2(-0.86 * r, 0.38 * r),
        ];
        fin(
            &mut b,
            &guard,
            s * 0.52 * r,
            0.34 * r,
            Paint::STRIPE.scaled(0.35),
        );
        b.cuboid(
            Transform::from_xyz(0.86 * r, 0.31 * r, s * 0.24 * r),
            v3(0.05 * r, 0.05 * r, 0.09 * r),
            Paint::LIGHT,
        );
    }
    let mut t = cast_turret(0.92 * r, 0.7 * r, 0.32 * r, Paint::STRIPE.scaled(0.45));
    // A mantlet, and a hatch behind it.
    t.cuboid(
        Transform::from_xyz(0.44 * r, 0.14 * r, 0.0),
        v3(0.16 * r, 0.18 * r, 0.26 * r),
        Paint::DARK.shaded(1.8),
    );
    post(
        &mut t,
        -0.12 * r,
        0.12 * r,
        0.28 * r,
        0.35 * r,
        0.1 * r,
        0.85,
        6,
        Paint::DETAIL,
    );
    gun(&mut t, 0.42 * r, 0.14 * r, 0.0, 0.9 * r, 0.05 * r, 0.0);
    Model::with_turret(b, t, v3(-0.08 * r, deck, 0.0))
}

fn main_battle_tank(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let deck = tank_chassis(&mut b, r, true);
    let mut t = turret_body(1.05 * r, 0.8 * r, 0.34 * r, Paint::HULL);
    // Side armour with the team band, and a commander's cupola.
    for s in [-1.0, 1.0] {
        block(
            &mut t,
            v3(-0.45 * r, 0.04 * r, s * 0.4 * r - 0.04 * r),
            v3(0.25 * r, 0.26 * r, s * 0.4 * r + 0.04 * r),
            Paint::TRIM,
        );
    }
    post(
        &mut t,
        -0.2 * r,
        0.18 * r,
        0.32 * r,
        0.42 * r,
        0.11 * r,
        0.8,
        8,
        Paint::DETAIL,
    );
    gun(&mut t, 0.4 * r, 0.17 * r, 0.0, 1.25 * r, 0.06 * r, 0.0);
    Model::with_turret(b, t, v3(-0.15 * r, deck, 0.0))
}

fn light_artillery(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let wr = 0.26 * r;
    wheels(&mut b, &[-0.6 * r, 0.0, 0.6 * r], 0.55 * r, wr, 0.2 * r);
    hull(
        &mut b,
        1.8 * r,
        0.85 * r,
        wr * 0.6,
        0.3 * r,
        0.3 * r,
        0.2 * r,
        Paint::HULL,
    );
    let deck = wr * 0.6 + 0.3 * r;
    // An open mount with a long barrel raised steeply, and recoil
    // cylinders.
    let mut t = MeshBuilder::new();
    for s in [-1.0, 1.0] {
        let side = [
            v2(-0.35 * r, 0.0),
            v2(0.25 * r, 0.0),
            v2(0.1 * r, 0.4 * r),
            v2(-0.2 * r, 0.4 * r),
        ];
        fin(
            &mut t,
            &side,
            s * 0.22 * r,
            0.07 * r,
            Paint::STRIPE.scaled(0.6),
        );
    }
    t.cylinder(
        Transform::from_rotation(super::mesh::z_to_y()),
        0.32 * r,
        -0.08 * r,
        0.05 * r,
        1.0,
        10,
        Paint::DARK,
    );
    let elev = 0.6;
    gun(&mut t, -0.25 * r, 0.32 * r, 0.0, 1.5 * r, 0.06 * r, elev);
    let dir = v3(elev.cos(), elev.sin(), 0.0);
    for s in [-1.0, 1.0] {
        let from = v3(-0.2 * r, 0.25 * r, s * 0.1 * r);
        t.barrel(from, from + dir * 0.55 * r, 0.04 * r, Paint::DETAIL);
    }
    Model::with_turret(b, t, v3(-0.25 * r, deck, 0.0))
}

fn mobile_aa(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let wr = 0.25 * r;
    wheels(&mut b, &[-0.6 * r, 0.6 * r], 0.55 * r, wr, 0.18 * r);
    hull(
        &mut b,
        1.8 * r,
        0.9 * r,
        wr * 0.6,
        0.35 * r,
        0.35 * r,
        0.25 * r,
        Paint::HULL,
    );
    let deck = wr * 0.6 + 0.35 * r;
    let mut t = MeshBuilder::new();
    t.cylinder(
        Transform::from_rotation(super::mesh::z_to_y()),
        0.38 * r,
        0.0,
        0.3 * r,
        0.85,
        8,
        Paint::STRIPE.scaled(0.5),
    );
    // Twin barrels raised steeply, side by side.
    for s in [-1.0, 1.0] {
        gun(
            &mut t,
            0.05 * r,
            0.24 * r,
            s * 0.13 * r,
            0.95 * r,
            0.04 * r,
            0.95,
        );
    }
    block(
        &mut t,
        v3(-0.4 * r, 0.1 * r, -0.12 * r),
        v3(-0.25 * r, 0.32 * r, 0.12 * r),
        Paint::GLASS,
    );
    Model::with_turret(b, t, v3(-0.05 * r, deck, 0.0))
}

fn missile_launcher(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let wr = 0.24 * r;
    wheels(
        &mut b,
        &[-0.65 * r, -0.15 * r, 0.65 * r],
        0.55 * r,
        wr,
        0.18 * r,
    );
    // A flatbed with a cab at the front.
    let bed = wr * 0.8;
    block(
        &mut b,
        v3(-0.95 * r, bed, -0.45 * r),
        v3(0.45 * r, bed + 0.18 * r, 0.45 * r),
        Paint::HULL,
    );
    let mut cab = MeshBuilder::new();
    hull(
        &mut cab,
        0.5 * r,
        0.85 * r,
        bed,
        0.5 * r,
        0.22 * r,
        0.04 * r,
        Paint::STRIPE.scaled(0.5),
    );
    canopy(&mut cab, 0.0, 0.2 * r, bed + 0.4 * r, 0.6 * r, 0.1 * r);
    b.merge(&cab, Transform::from_xyz(0.68 * r, 0.0, 0.0));
    let deck = bed + 0.18 * r;
    // The rack: a box of launch cells raised at the front.
    let mut t = MeshBuilder::new();
    t.cylinder(
        Transform::from_rotation(super::mesh::z_to_y()),
        0.25 * r,
        0.0,
        0.1 * r,
        1.0,
        8,
        Paint::DARK,
    );
    let rack = Transform::from_xyz(0.0, 0.32 * r, 0.0).with_rotation(Quat::from_rotation_z(0.45));
    t.cuboid(
        rack,
        v3(1.0 * r, 0.42 * r, 0.75 * r),
        Paint::DETAIL.scaled(0.5),
    );
    let face = rack * Transform::from_xyz(0.5 * r, 0.0, 0.0);
    t.cuboid(face, v3(0.04 * r, 0.34 * r, 0.66 * r), Paint::TRIM);
    beam(
        &mut t,
        v3(-0.1 * r, 0.05 * r, 0.0),
        v3(0.1 * r, 0.3 * r, 0.0),
        0.12 * r,
        0.12 * r,
        Paint::DARK,
    );
    Model::with_turret(b, t, v3(-0.45 * r, deck, 0.0))
}

fn mobile_flak(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let deck = tank_chassis(&mut b, r, false);
    let mut t = MeshBuilder::new();
    t.cylinder(
        Transform::from_rotation(super::mesh::z_to_y()),
        0.5 * r,
        0.0,
        0.34 * r,
        0.8,
        8,
        Paint::STRIPE.scaled(0.45),
    );
    // Four barrels in a square, raised steeply.
    for (y, z) in [(0.2, -0.14), (0.2, 0.14), (0.34, -0.14), (0.34, 0.14)] {
        gun(&mut t, 0.1 * r, y * r, z * r, 0.85 * r, 0.035 * r, 1.0);
    }
    mast(&mut t, -0.35 * r, 0.0, 0.3 * r, 0.6 * r, 0.16 * r);
    Model::with_turret(b, t, v3(-0.1 * r, deck, 0.0))
}

fn heavy_artillery(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let deck = tank_chassis(&mut b, r, true);
    // Spades folded down at the back.
    for s in [-1.0, 1.0] {
        beam(
            &mut b,
            v3(-0.9 * r, deck * 0.8, s * 0.4 * r),
            v3(-1.15 * r, 0.05 * r, s * 0.45 * r),
            0.16 * r,
            0.06 * r,
            Paint::DARK,
        );
    }
    let mut t = turret_body(1.0 * r, 0.85 * r, 0.42 * r, Paint::STRIPE.scaled(0.4));
    let elev = 0.55;
    gun(&mut t, 0.1 * r, 0.3 * r, 0.0, 1.9 * r, 0.075 * r, elev);
    let dir = v3(elev.cos(), elev.sin(), 0.0);
    for s in [-1.0, 1.0] {
        let from = v3(-0.1 * r, 0.25 * r, s * 0.16 * r);
        t.barrel(from, from + dir * 0.8 * r, 0.05 * r, Paint::DETAIL);
    }
    Model::with_turret(b, t, v3(-0.2 * r, deck, 0.0))
}

fn heavy_aa(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let deck = tank_chassis(&mut b, r, true);
    let mut t = MeshBuilder::new();
    t.cylinder(
        Transform::from_rotation(super::mesh::z_to_y()),
        0.42 * r,
        0.0,
        0.25 * r,
        0.9,
        8,
        Paint::HULL,
    );
    // Missile pods on both sides, raised, and a radar mast between them.
    for s in [-1.0, 1.0] {
        let xf = Transform::from_xyz(0.05 * r, 0.42 * r, s * 0.52 * r)
            .with_rotation(Quat::from_rotation_z(0.6));
        t.cuboid(
            xf,
            v3(0.85 * r, 0.36 * r, 0.32 * r),
            Paint::DETAIL.scaled(0.5),
        );
        t.cuboid(
            xf * Transform::from_xyz(0.43 * r, 0.0, 0.0),
            v3(0.03 * r, 0.3 * r, 0.26 * r),
            Paint::TRIM,
        );
        beam(
            &mut t,
            v3(0.0, 0.2 * r, s * 0.3 * r),
            v3(0.05 * r, 0.42 * r, s * 0.45 * r),
            0.1 * r,
            0.1 * r,
            Paint::DARK,
        );
    }
    mast(&mut t, -0.2 * r, 0.0, 0.25 * r, 0.95 * r, 0.28 * r);
    Model::with_turret(b, t, v3(-0.1 * r, deck, 0.0))
}

fn sniper(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let (len, w) = (2.0 * r, 1.25 * r);
    let th = 0.26 * r;
    tracks(&mut b, len, w * 0.38, w * 0.22, th);
    hull(
        &mut b,
        len * 0.95,
        w * 0.55,
        th * 0.3,
        0.26 * r,
        0.6 * r,
        0.2 * r,
        Paint::STRIPE.scaled(0.4),
    );
    let deck = th * 0.3 + 0.26 * r;
    let mut t = turret_body(0.7 * r, 0.5 * r, 0.24 * r, Paint::HULL);
    gun(&mut t, 0.25 * r, 0.13 * r, 0.0, 1.85 * r, 0.035 * r, 0.02);
    // A scope over the barrel.
    block(
        &mut t,
        v3(-0.05 * r, 0.24 * r, -0.05 * r),
        v3(0.3 * r, 0.32 * r, 0.05 * r),
        Paint::DARK,
    );
    block(
        &mut t,
        v3(0.29 * r, 0.25 * r, -0.04 * r),
        v3(0.32 * r, 0.31 * r, 0.04 * r),
        Paint::LIGHT,
    );
    Model::with_turret(b, t, v3(-0.25 * r, deck, 0.0))
}

/// Two legs under hips at height `hip`, `half` apart, with feet.
fn legs(b: &mut MeshBuilder, hip: f32, half: f32, thick: f32) {
    for s in [-1.0, 1.0] {
        let z = s * half;
        let h = v3(0.0, hip, z);
        let knee = v3(0.28 * hip, 0.5 * hip, z * 1.05);
        let ankle = v3(-0.05 * hip, 0.12 * hip, z * 1.1);
        let phase = if s > 0.0 { 0.5 } else { 0.0 };
        let joint = b.joint(Joint::leg(h, knee, ankle, phase));
        b.cuboid(
            Transform::from_translation(h),
            Vec3::splat(thick * 1.3),
            Paint::DARK,
        );
        b.attach(joint, Part::Thigh);
        beam(b, h, knee, thick, thick * 1.2, Paint::STRIPE.scaled(0.4));
        b.attach(joint, Part::Shin);
        b.cuboid(
            Transform::from_translation(knee),
            Vec3::splat(thick * 1.1),
            Paint::DARK,
        );
        beam(b, knee, ankle, thick * 0.9, thick * 1.1, Paint::HULL);
        // A foot: a wedge, toe forward.
        b.attach(joint, Part::Foot);
        let foot = [
            v2(-0.6 * thick * 2.0, 0.0),
            v2(1.4 * thick * 2.0, 0.0),
            v2(0.9 * thick * 2.0, 0.6 * thick),
            v2(-0.4 * thick * 2.0, 0.9 * thick),
        ];
        fin(b, &foot, ankle.z, thick * 1.6, Paint::HULL);
        b.detach();
    }
    b.rig.half = half;
    b.rig.gait = Some(Gait {
        stride: 0.75 * hip,
        duty: 0.62,
        lift: 0.18 * hip,
        bob: 0.03 * hip,
        dips: 2.0,
    });
}

fn assault_walker(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let hip = 1.25 * r;
    legs(&mut b, hip, 0.42 * r, 0.24 * r);
    // The torso turns: a wide armoured body with a gun on each arm and a
    // beam emitter on top.
    let mut t = MeshBuilder::new();
    hull(
        &mut t,
        1.2 * r,
        0.95 * r,
        -0.1 * r,
        0.6 * r,
        0.35 * r,
        0.25 * r,
        Paint::STRIPE.scaled(0.35),
    );
    block(
        &mut t,
        v3(0.42 * r, 0.25 * r, -0.2 * r),
        v3(0.5 * r, 0.36 * r, 0.2 * r),
        Paint::GLASS,
    );
    for s in [-1.0, 1.0] {
        let z = s * 0.66 * r;
        block(
            &mut t,
            v3(-0.25 * r, 0.05 * r, z - 0.16 * r),
            v3(0.35 * r, 0.4 * r, z + 0.16 * r),
            Paint::HULL,
        );
        gun(&mut t, 0.3 * r, 0.2 * r, z, 0.8 * r, 0.06 * r, 0.0);
    }
    post(
        &mut t,
        -0.1 * r,
        0.0,
        0.48 * r,
        0.62 * r,
        0.16 * r,
        0.7,
        8,
        Paint::DARK,
    );
    t.barrel(
        v3(-0.1 * r, 0.6 * r, 0.0),
        v3(0.45 * r, 0.6 * r, 0.0),
        0.07 * r,
        Paint::DARK,
    );
    t.cuboid(
        Transform::from_xyz(0.47 * r, 0.6 * r, 0.0),
        Vec3::splat(0.12 * r),
        Paint::LIGHT,
    );
    Model::with_turret(b, t, v3(0.0, hip, 0.0))
}

fn commander(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let hip = 1.2 * r;
    legs(&mut b, hip, 0.38 * r, 0.26 * r);
    let mut t = MeshBuilder::new();
    // Waist, chest, shoulders, head, backpack.
    block(
        &mut t,
        v3(-0.25 * r, -0.05 * r, -0.3 * r),
        v3(0.25 * r, 0.3 * r, 0.3 * r),
        Paint::DARK,
    );
    hull(
        &mut t,
        0.8 * r,
        0.95 * r,
        0.25 * r,
        0.65 * r,
        0.25 * r,
        0.15 * r,
        Paint::TRIM,
    );
    block(
        &mut t,
        v3(-0.15 * r, 0.45 * r, -0.36 * r),
        v3(0.35 * r, 0.75 * r, 0.36 * r),
        Paint::HULL,
    );
    for s in [-1.0, 1.0] {
        let z = s * 0.62 * r;
        block(
            &mut t,
            v3(-0.28 * r, 0.62 * r, z - 0.2 * r),
            v3(0.28 * r, 0.95 * r, z + 0.2 * r),
            Paint::STRIPE.scaled(0.4),
        );
        beam(
            &mut t,
            v3(0.0, 0.7 * r, z),
            v3(0.15 * r, 0.25 * r, z * 1.05),
            0.2 * r,
            0.22 * r,
            Paint::HULL,
        );
    }
    // Right arm: a heavy cannon; left arm: a fabricator claw.
    gun(
        &mut t,
        0.05 * r,
        0.25 * r,
        0.66 * r,
        0.95 * r,
        0.09 * r,
        0.0,
    );
    block(
        &mut t,
        v3(0.1 * r, 0.12 * r, -0.78 * r),
        v3(0.5 * r, 0.36 * r, -0.54 * r),
        Paint::DETAIL,
    );
    block(
        &mut t,
        v3(0.48 * r, 0.18 * r, -0.72 * r),
        v3(0.6 * r, 0.3 * r, -0.6 * r),
        Paint::LIGHT,
    );
    // A head with a glowing visor.
    block(
        &mut t,
        v3(-0.05 * r, 0.9 * r, -0.16 * r),
        v3(0.28 * r, 1.15 * r, 0.16 * r),
        Paint::HULL,
    );
    block(
        &mut t,
        v3(0.26 * r, 0.98 * r, -0.13 * r),
        v3(0.3 * r, 1.06 * r, 0.13 * r),
        Paint::LIGHT,
    );
    block(
        &mut t,
        v3(-0.6 * r, 0.3 * r, -0.32 * r),
        v3(-0.3 * r, 0.95 * r, 0.32 * r),
        Paint::DETAIL.scaled(0.5),
    );
    for s in [-1.0, 1.0] {
        post(
            &mut t,
            -0.48 * r,
            s * 0.2 * r,
            0.95 * r,
            1.35 * r,
            0.05 * r,
            1.0,
            6,
            Paint::DARK,
        );
    }
    Model::with_turret(b, t, v3(0.0, hip, 0.0))
}

fn air_scout(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    fuselage(&mut b, -r, 1.0 * r, 0.14 * r, 0.35 * r, 0.4, Paint::HULL);
    canopy(&mut b, 0.25 * r, 0.6 * r, 0.08 * r, 0.16 * r, 0.12 * r);
    // Long straight wings and a T-tail.
    wings(
        &mut b,
        &[
            v2(0.05 * r, 0.1 * r),
            v2(0.3 * r, 0.1 * r),
            v2(0.2 * r, 1.1 * r),
            v2(0.05 * r, 1.1 * r),
        ],
        0.02 * r,
        0.04 * r,
        Paint::STRIPE.scaled(0.5),
    );
    fin(
        &mut b,
        &[
            v2(-0.95 * r, 0.0),
            v2(-0.7 * r, 0.0),
            v2(-0.85 * r, 0.35 * r),
            v2(-r, 0.35 * r),
        ],
        0.0,
        0.04 * r,
        Paint::HULL,
    );
    wings(
        &mut b,
        &[
            v2(-0.98 * r, 0.0),
            v2(-0.86 * r, 0.0),
            v2(-0.88 * r, 0.3 * r),
            v2(-0.98 * r, 0.3 * r),
        ],
        0.35 * r,
        0.03 * r,
        Paint::HULL,
    );
    // A sensor pod under the nose.
    post(
        &mut b,
        0.4 * r,
        0.0,
        -0.22 * r,
        -0.08 * r,
        0.08 * r,
        1.0,
        8,
        Paint::LIGHT,
    );
    Model::body(b)
}

fn interceptor(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    fuselage(
        &mut b,
        -0.9 * r,
        0.95 * r,
        0.13 * r,
        0.45 * r,
        0.75,
        Paint::HULL,
    );
    canopy(&mut b, 0.2 * r, 0.55 * r, 0.07 * r, 0.14 * r, 0.1 * r);
    // Swept wings, swept tailplanes and canted fins.
    wings(
        &mut b,
        &[
            v2(0.25 * r, 0.1 * r),
            v2(-0.35 * r, 0.75 * r),
            v2(-0.5 * r, 0.75 * r),
            v2(-0.45 * r, 0.1 * r),
        ],
        0.0,
        0.035 * r,
        Paint::STRIPE.scaled(0.5),
    );
    wings(
        &mut b,
        &[
            v2(-0.6 * r, 0.1 * r),
            v2(-0.85 * r, 0.38 * r),
            v2(-0.95 * r, 0.38 * r),
            v2(-0.9 * r, 0.1 * r),
        ],
        0.0,
        0.03 * r,
        Paint::HULL,
    );
    for s in [-1.0, 1.0] {
        let xf = Transform::from_xyz(0.0, 0.05 * r, s * 0.12 * r)
            .with_rotation(Quat::from_rotation_x(-s * 0.3));
        let side = [
            v2(-0.85 * r, 0.0),
            v2(-0.55 * r, 0.0),
            v2(-0.78 * r, 0.32 * r),
            v2(-0.92 * r, 0.32 * r),
        ];
        b.wedge(xf, &side, 0.03 * r, Paint::TRIM);
    }
    exhaust(&mut b, v3(-0.9 * r, 0.0, 0.0), 0.11 * r);
    Model::body(b)
}

fn light_bomber(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    fuselage(&mut b, -r, 1.0 * r, 0.26 * r, 0.4 * r, 0.5, Paint::HULL);
    canopy(&mut b, 0.3 * r, 0.75 * r, 0.16 * r, 0.26 * r, 0.14 * r);
    wings(
        &mut b,
        &[
            v2(0.25 * r, 0.2 * r),
            v2(0.15 * r, 1.05 * r),
            v2(-0.15 * r, 1.05 * r),
            v2(-0.25 * r, 0.2 * r),
        ],
        -0.05 * r,
        0.07 * r,
        Paint::STRIPE.scaled(0.4),
    );
    // Engine pods under each wing, and a bomb bay.
    for s in [-1.0, 1.0] {
        let xf = Transform::from_xyz(-0.35 * r, -0.14 * r, s * 0.6 * r).with_rotation(z_to_x());
        b.cylinder(xf, 0.12 * r, 0.0, 0.75 * r, 0.7, 8, Paint::DARK);
        exhaust(&mut b, v3(-0.35 * r, -0.14 * r, s * 0.6 * r), 0.1 * r);
    }
    fin(
        &mut b,
        &[
            v2(-r, 0.0),
            v2(-0.6 * r, 0.0),
            v2(-0.8 * r, 0.45 * r),
            v2(-r, 0.45 * r),
        ],
        0.0,
        0.05 * r,
        Paint::TRIM,
    );
    wings(
        &mut b,
        &[
            v2(-0.75 * r, 0.1 * r),
            v2(-0.85 * r, 0.45 * r),
            v2(-r, 0.45 * r),
            v2(-r, 0.1 * r),
        ],
        0.05 * r,
        0.04 * r,
        Paint::HULL,
    );
    block(
        &mut b,
        v3(-0.3 * r, -0.32 * r, -0.14 * r),
        v3(0.3 * r, -0.18 * r, 0.14 * r),
        Paint::DETAIL,
    );
    Model::body(b)
}

fn gunship(r: f32, heavy: bool) -> Model {
    let mut b = MeshBuilder::new();
    let (len, w) = if heavy {
        (1.3 * r, 0.6 * r)
    } else {
        (1.15 * r, 0.42 * r)
    };
    hull(
        &mut b,
        len,
        w,
        -0.18 * r,
        0.36 * r,
        0.3 * r,
        0.25 * r,
        Paint::STRIPE.scaled(0.35),
    );
    canopy(&mut b, 0.2 * r, 0.55 * r, 0.16 * r, w * 0.6, 0.12 * r);
    // A tail boom with a fin.
    b.barrel(
        v3(-0.5 * r, 0.0, 0.0),
        v3(-r, 0.05 * r, 0.0),
        0.07 * r,
        Paint::HULL,
    );
    fin(
        &mut b,
        &[
            v2(-r, 0.0),
            v2(-0.85 * r, 0.0),
            v2(-0.92 * r, 0.3 * r),
            v2(-1.02 * r, 0.3 * r),
        ],
        0.0,
        0.04 * r,
        Paint::TRIM,
    );
    // Rotor pods on stub wings: two, or four on the heavy gunship.
    let pods: &[(f32, f32)] = if heavy {
        &[(0.35, 0.72), (-0.45, 0.72)]
    } else {
        &[(0.0, 0.72)]
    };
    for &(x, z) in pods {
        for s in [-1.0, 1.0] {
            let c = v3(x * r, 0.12 * r, s * z * r);
            beam(
                &mut b,
                v3(x * r, 0.0, 0.0),
                c,
                0.14 * r,
                0.06 * r,
                Paint::HULL,
            );
            rotor(&mut b, c, 0.3 * r, 0.12 * r);
        }
    }
    // Chin guns.
    let guns: &[f32] = if heavy { &[-0.15, 0.15] } else { &[0.0] };
    for &z in guns {
        post(
            &mut b,
            0.38 * r,
            z * r,
            -0.3 * r,
            -0.16 * r,
            0.09 * r,
            1.0,
            8,
            Paint::DARK,
        );
        b.barrel(
            v3(0.38 * r, -0.25 * r, z * r),
            v3(0.85 * r, -0.28 * r, z * r),
            0.03 * r,
            Paint::DARK,
        );
    }
    Model::body(b)
}

fn transport(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    hull(
        &mut b,
        1.9 * r,
        0.55 * r,
        -0.2 * r,
        0.42 * r,
        0.3 * r,
        0.3 * r,
        Paint::HULL,
    );
    canopy(&mut b, 0.5 * r, 0.85 * r, 0.2 * r, 0.4 * r, 0.1 * r);
    block(
        &mut b,
        v3(-0.6 * r, 0.1 * r, -0.29 * r),
        v3(0.4 * r, 0.2 * r, 0.29 * r),
        Paint::STRIPE.scaled(0.3),
    );
    for x in [0.55, -0.55] {
        for s in [-1.0, 1.0] {
            let c = v3(x * r, 0.1 * r, s * 0.6 * r);
            beam(
                &mut b,
                v3(x * r, 0.05 * r, 0.0),
                c,
                0.1 * r,
                0.06 * r,
                Paint::HULL,
            );
            rotor(&mut b, c, 0.28 * r, 0.1 * r);
        }
    }
    // Cargo clamps underneath.
    for x in [-0.4, 0.3] {
        for s in [-1.0, 1.0] {
            beam(
                &mut b,
                v3(x * r, -0.2 * r, s * 0.2 * r),
                v3(x * r, -0.4 * r, s * 0.3 * r),
                0.06 * r,
                0.06 * r,
                Paint::DARK,
            );
        }
    }
    Model::body(b)
}

fn air_superiority(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    fuselage(
        &mut b,
        -0.95 * r,
        1.0 * r,
        0.12 * r,
        0.45 * r,
        0.8,
        Paint::HULL,
    );
    canopy(&mut b, 0.25 * r, 0.6 * r, 0.07 * r, 0.13 * r, 0.09 * r);
    // A cranked delta with canards, twin fins and twin engines.
    wings(
        &mut b,
        &[
            v2(0.3 * r, 0.12 * r),
            v2(-0.55 * r, 0.85 * r),
            v2(-0.7 * r, 0.85 * r),
            v2(-0.7 * r, 0.12 * r),
        ],
        0.0,
        0.035 * r,
        Paint::STRIPE.scaled(0.35),
    );
    wings(
        &mut b,
        &[
            v2(0.55 * r, 0.1 * r),
            v2(0.35 * r, 0.32 * r),
            v2(0.28 * r, 0.32 * r),
            v2(0.3 * r, 0.1 * r),
        ],
        0.02 * r,
        0.025 * r,
        Paint::HULL,
    );
    for s in [-1.0, 1.0] {
        let xf = Transform::from_xyz(0.0, 0.05 * r, s * 0.22 * r)
            .with_rotation(Quat::from_rotation_x(-s * 0.25));
        let side = [
            v2(-0.85 * r, 0.0),
            v2(-0.45 * r, 0.0),
            v2(-0.72 * r, 0.36 * r),
            v2(-0.9 * r, 0.36 * r),
        ];
        b.wedge(xf, &side, 0.025 * r, Paint::TRIM);
        let pod = Transform::from_xyz(-0.95 * r, 0.0, s * 0.12 * r).with_rotation(z_to_x());
        b.cylinder(pod, 0.08 * r, 0.0, 0.7 * r, 1.0, 8, Paint::DARK);
        exhaust(&mut b, v3(-0.95 * r, 0.0, s * 0.12 * r), 0.07 * r);
    }
    Model::body(b)
}

fn strategic_bomber(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    // A flying wing: a thick centre body and two swept outer panels.
    let centre = [
        v2(0.75 * r, 0.0),
        v2(0.1 * r, 0.45 * r),
        v2(-0.55 * r, 0.3 * r),
        v2(-0.55 * r, -0.3 * r),
        v2(0.1 * r, -0.45 * r),
    ];
    plate(&mut b, &centre, 0.0, 0.2 * r, Paint::HULL);
    let hump = [
        v2(0.55 * r, 0.0),
        v2(0.05 * r, 0.22 * r),
        v2(-0.4 * r, 0.15 * r),
        v2(-0.4 * r, -0.15 * r),
        v2(0.05 * r, -0.22 * r),
    ];
    plate(&mut b, &hump, 0.12 * r, 0.1 * r, Paint::STRIPE.scaled(0.3));
    wings(
        &mut b,
        &[
            v2(0.1 * r, 0.42 * r),
            v2(-0.45 * r, 1.05 * r),
            v2(-0.6 * r, 1.05 * r),
            v2(-0.55 * r, 0.3 * r),
        ],
        0.0,
        0.08 * r,
        Paint::HULL,
    );
    canopy(&mut b, 0.35 * r, 0.6 * r, 0.12 * r, 0.2 * r, 0.06 * r);
    for z in [-0.42, -0.2, 0.2, 0.42] {
        exhaust(&mut b, v3(-0.52 * r, 0.02 * r, z * r), 0.07 * r);
    }
    for s in [-1.0, 1.0] {
        fin(
            &mut b,
            &[
                v2(-0.6 * r, 0.0),
                v2(-0.45 * r, 0.0),
                v2(-0.55 * r, 0.12 * r),
                v2(-0.62 * r, 0.12 * r),
            ],
            s * 1.0 * r,
            0.03 * r,
            Paint::TRIM,
        );
    }
    Model::body(b)
}

/// The model for a unit type. Each has its own.
pub fn unit_model(t: U) -> Model {
    use super::{bastion, brood, lattice};
    let def = t.def();
    let r = def.radius;
    match t {
        U::ENGINEER_T1 => engineer(r, 1),
        U::ENGINEER_T2 => engineer(r, 2),
        U::ENGINEER_T3 => engineer(r, 3),
        U::SCOUT => scout(r),
        U::LIGHT_TANK => light_tank(r),
        U::LIGHT_ARTILLERY => light_artillery(r),
        U::MOBILE_AA => mobile_aa(r),
        U::AIR_SCOUT => air_scout(r),
        U::INTERCEPTOR => interceptor(r),
        U::LIGHT_BOMBER => light_bomber(r),
        U::MAIN_BATTLE_TANK => main_battle_tank(r),
        U::MISSILE_LAUNCHER => missile_launcher(r),
        U::MOBILE_FLAK => mobile_flak(r),
        U::GUNSHIP => gunship(r, false),
        U::TRANSPORT => transport(r),
        U::ASSAULT_WALKER => assault_walker(r),
        U::SIEGE_WALKER => bastion::siege_walker(r),
        U::HEAVY_ARTILLERY => heavy_artillery(r),
        U::HEAVY_AA => heavy_aa(r),
        U::SNIPER => sniper(r),
        U::AIR_SUPERIORITY => air_superiority(r),
        U::STRATEGIC_BOMBER => strategic_bomber(r),
        U::HEAVY_GUNSHIP => gunship(r, true),
        U::COMMANDER => commander(r),
        U::DRONE => brood::units::drone(r),
        U::GNAT => brood::units::gnat(r),
        U::RAIDER => brood::raider(r),
        U::SPITTER => brood::units::spitter(r),
        U::NEEDLER => brood::units::needler(r),
        U::WASP => brood::units::wasp(r),
        U::STINGER => brood::units::stinger(r),
        U::MAULER => brood::units::mauler(r),
        U::LOBBER => brood::units::lobber(r),
        U::THORN => brood::units::thorn(r),
        U::HORNET => brood::units::hornet(r),
        U::LOCUST => brood::units::locust(r),
        U::RAVAGER => brood::units::ravager(r),
        U::BOMBARD => brood::units::bombard(r),
        U::COLOSSUS => brood::colossus(r),
        U::LATTICE_ENGINEER_T1 => lattice::units::engineer(r, 1),
        U::LATTICE_ENGINEER_T2 => lattice::units::engineer(r, 2),
        U::LATTICE_ENGINEER_T3 => lattice::units::engineer(r, 3),
        U::LATTICE_OUTRIDER => lattice::units::outrider(r),
        U::LATTICE_LINE_TANK => lattice::tank(r),
        U::LATTICE_FIELD_GUN => lattice::units::field_gun(r),
        U::LATTICE_AA_CARRIER => lattice::units::aa_carrier(r),
        U::LATTICE_SPOTTER => lattice::units::spotter(r),
        U::LATTICE_FIGHTER => lattice::units::fighter(r),
        U::LATTICE_MEDIUM_TANK => lattice::units::medium_tank(r),
        U::LATTICE_LEVEL_BOMBER => lattice::units::level_bomber(r),
        U::LATTICE_HEAVY_TANK => lattice::units::heavy_tank(r),
        U::LATTICE_HEAVY_GUN => lattice::units::heavy_gun(r),
        U::LATTICE_HEAVY_AA_CARRIER => lattice::units::heavy_aa_carrier(r),
        U::LATTICE_HEAVY_FIGHTER => lattice::units::heavy_fighter(r),
        U::LATTICE_RAILWAY_GUN => lattice::railway_gun(r),
        _ => unreachable!("{} has no model", def.name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim::{Layer, UNIT_TYPES};

    /// Vertices allowed per unit model: 16,000 units of the largest stay
    /// within about 32 million vertices a frame before distance culling.
    const VERTEX_BUDGET: usize = 2_000;

    fn all() -> impl Iterator<Item = U> {
        (0..UNIT_TYPES.len()).map(|k| U(k as u8))
    }

    #[test]
    fn every_unit_model_fits_its_footprint_and_budget() {
        for t in all() {
            let def = t.def();
            let m = unit_model(t);
            let (lo, hi) = m.bounds();
            let r = def.radius;
            let n = m.vertex_count();
            // Few tier 4 units are on screen at once.
            let budget = match def.tier {
                sim::EXPERIMENTAL_TIER => 6_000,
                _ => VERTEX_BUDGET,
            };
            assert!(n > 0 && n <= budget, "{}: {n} vertices", def.name);
            // Within the footprint, give or take overhanging barrels and
            // wings.
            assert!(
                hi.x - lo.x <= 3.6 * r,
                "{} is {} long",
                def.name,
                hi.x - lo.x
            );
            assert!(
                hi.z - lo.z <= 2.6 * r,
                "{} is {} wide",
                def.name,
                hi.z - lo.z
            );
            match def.layer {
                Layer::Land => assert!(lo.y > -0.3 * r, "{} sinks to {}", def.name, lo.y),
                Layer::Air => assert!(lo.y < 0.0 && hi.y > 0.0, "{} is not centred", def.name),
            }
        }
    }

    #[test]
    fn silhouettes_differ() {
        // No two types share the same bounds and vertex count.
        let mut seen: Vec<(String, [i32; 7])> = Vec::new();
        for t in all() {
            let m = unit_model(t);
            let (lo, hi) = m.bounds();
            let r = t.def().radius;
            let q = |v: f32| (v / r * 20.0) as i32;
            let key = [
                q(lo.x),
                q(lo.y),
                q(lo.z),
                q(hi.x),
                q(hi.y),
                q(hi.z),
                m.vertex_count() as i32,
            ];
            if let Some((other, _)) = seen.iter().find(|(_, k)| *k == key) {
                panic!("{} and {} share a shape", t.def().name, other);
            }
            seen.push((t.def().name.to_string(), key));
        }
    }

    #[test]
    fn only_tier_4_units_are_larger_than_the_commander() {
        // The railway gun lies along its track: its size is its length.
        let size = |t: U, long: bool| {
            let (lo, hi) = unit_model(t).bounds();
            if long { hi.x - lo.x } else { hi.y - lo.y }
        };
        for t in all().filter(|&t| t != U::COMMANDER && t.def().layer == Layer::Land) {
            let long = t.def().rail_bound;
            let (h, c) = (size(t, long), size(U::COMMANDER, long));
            assert_eq!(
                h > c,
                t.def().tier == sim::EXPERIMENTAL_TIER,
                "{} is {h} high or long, the commander {c}",
                t.def().name
            );
        }
    }
}
