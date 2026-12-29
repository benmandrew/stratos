//! The rest of Lattice's roster: rolling stock on open frames, with more
//! of the same module coupled on at each tier, and aircraft of the same
//! modules on trussed wings.

use bevy::prelude::*;

use super::super::mesh::{MeshBuilder, Paint, z_to_y};
use super::super::units::{beam, wheel};
use super::super::{Model, plate, v2, v3};
use super::{TEAM, arch, truss};

const PALE: Paint = Paint::PALE.scaled(0.14);

/// A module between two corners in radii, its corners rounded by `round`.
fn module(b: &mut MeshBuilder, r: f32, lo: Vec3, hi: Vec3, round: f32, paint: Paint) {
    b.module(lo * r, hi * r, round * r, paint);
}

/// An open frame on wheels, in radii.
struct Frame<'a> {
    axles: &'a [f32],
    /// Radius of the wheels, and how far out they stand.
    wheel: f32,
    half: f32,
    /// Height of the deck, and where it starts and ends.
    deck: f32,
    ends: (f32, f32),
}

impl Frame<'_> {
    fn build(&self, r: f32) -> MeshBuilder {
        let mut b = MeshBuilder::new();
        let (w, half) = (self.wheel, self.half);
        for &x in self.axles {
            for s in [-1.0, 1.0] {
                wheel(
                    &mut b,
                    v3(x, w, s * half) * r,
                    w * r,
                    0.75 * w * r,
                    Paint::FRAME,
                );
            }
            beam(
                &mut b,
                v3(x, w, -half) * r,
                v3(x, w, half) * r,
                0.07 * r,
                0.07 * r,
                Paint::DARK,
            );
        }
        for s in [-1.0, 1.0] {
            truss(
                &mut b,
                v3(self.ends.0, self.deck, s * 0.55 * half) * r,
                v3(self.ends.1, self.deck, s * 0.55 * half) * r,
                v3(0.0, -0.18 * r, 0.0),
                4,
                0.06 * r,
            );
        }
        b.rig.half = half * r;
        b
    }
}

/// A cab at the front: a module from `x0` to `x1` with a window.
fn cab(b: &mut MeshBuilder, r: f32, x0: f32, x1: f32, y0: f32, y1: f32, half: f32) {
    module(b, r, v3(x0, y0, -half), v3(x1, y1, half), 0.08, PALE);
    let y = y0 + (y1 - y0) * 0.45;
    module(
        b,
        r,
        v3(x1 - 0.12, y, -0.8 * half),
        v3(x1 + 0.02, y1 - 0.08, 0.8 * half),
        0.025,
        Paint::GLASS,
    );
    lamps(b, r, x1, y0 + 0.08, 0.65 * half);
}

/// A pair of lights at `x`.
fn lamps(b: &mut MeshBuilder, r: f32, x: f32, y: f32, z: f32) {
    for s in [-1.0, 1.0] {
        b.cuboid(
            Transform::from_translation(v3(x, y, s * z) * r),
            v3(0.035, 0.05, 0.1) * r,
            Paint::LIGHT,
        );
    }
}

/// The ring a turret turns on.
fn ring(t: &mut MeshBuilder, r: f32, size: f32) {
    t.cylinder(
        Transform::from_rotation(z_to_y()),
        size * r,
        -0.12 * r,
        0.06 * r,
        1.0,
        6,
        Paint::DARK,
    );
}

/// A gun barrel between two pale rails, along `dir` from `from`.
fn railed_gun(t: &mut MeshBuilder, r: f32, from: Vec3, dir: Vec3, len: f32, radius: f32) {
    let (a, z) = (from * r, (from + dir * len) * r);
    t.barrel(a, z, radius * r, Paint::DARK);
    for s in [-1.0, 1.0] {
        let out = Vec3::Z * s * 1.9 * radius * r;
        beam(
            t,
            a + out,
            a.lerp(z, 0.8) + out,
            radius * r,
            2.4 * radius * r,
            Paint::FRAME,
        );
    }
    let slope = Quat::from_rotation_arc(Vec3::X, dir.normalize());
    t.cuboid(
        Transform::from_translation(a.lerp(z, 0.76)).with_rotation(slope),
        v3(1.8, 3.2, 5.6) * radius * r,
        Paint::PALE,
    );
}

/// A crane's arm in two trusses, with a glowing tool at its end.
fn boom(b: &mut MeshBuilder, r: f32, base: Vec3, elbow: Vec3, tip: Vec3, thick: f32) {
    let down = v3(0.0, -2.6 * thick * r, 0.0);
    truss(b, base * r, elbow * r, down, 4, thick * r);
    truss(b, elbow * r, tip * r, down, 3, 0.85 * thick * r);
    b.barrel(
        (elbow - Vec3::Z * 1.4 * thick) * r,
        (elbow + Vec3::Z * 1.4 * thick) * r,
        1.5 * thick * r,
        Paint::DARK,
    );
    b.cuboid(
        Transform::from_translation((tip - Vec3::Y * 2.4 * thick) * r),
        v3(2.6, 3.4, 3.4) * thick * r,
        Paint::PALE,
    );
    b.cuboid(
        Transform::from_translation((tip - Vec3::Y * 4.6 * thick) * r),
        Vec3::splat(1.8 * thick * r),
        Paint::LIGHT,
    );
}

/// The engineers: a crane wagon that gains an axle, a tool module and a
/// longer arm at each tier.
pub fn engineer(r: f32, tier: u8) -> Model {
    let axles: &[f32] = match tier {
        1 => &[-0.66, 0.62],
        2 => &[-0.76, -0.2, 0.7],
        _ => &[-0.86, -0.36, 0.3, 0.78],
    };
    let mut b = Frame {
        axles,
        wheel: 0.24,
        half: 0.46,
        deck: 0.52,
        ends: (-1.0, 1.0),
    }
    .build(r);
    cab(&mut b, r, 0.5, 1.02, 0.52, 1.0, 0.36);
    // Tool modules behind, the last one in team colour.
    let n = usize::from(tier);
    let long = 0.62 / n as f32;
    for k in 0..n {
        let x = -1.04 + long * k as f32;
        module(
            &mut b,
            r,
            v3(x, 0.52, -0.36),
            v3(x + long - 0.04, 0.88, 0.36),
            0.07,
            if k == 0 { TEAM } else { PALE },
        );
    }
    // The crane stands on a post between them.
    b.cylinder(
        Transform::from_translation(v3(0.05, 0.0, 0.0) * r).with_rotation(z_to_y()),
        0.17 * r,
        0.5 * r,
        0.98 * r,
        0.8,
        6,
        Paint::FRAME,
    );
    let reach = 0.1 * f32::from(tier);
    boom(
        &mut b,
        r,
        v3(0.05, 1.06, 0.0),
        v3(0.4, 1.3 + 0.5 * reach, 0.0),
        v3(1.2 + reach, 1.12, 0.0),
        0.055,
    );
    if tier >= 3 {
        arch_at(&mut b, r, -0.42, 0.46, 0.52, 0.9, 0.09);
    }
    Model::body(b)
}

/// An arch across the wagon at `x`, from height `y0`, `high` tall.
fn arch_at(b: &mut MeshBuilder, r: f32, x: f32, half: f32, y0: f32, high: f32, thick: f32) {
    let mut a = MeshBuilder::new();
    arch(&mut a, 0.0, half * r, high * r, thick * r, Paint::FRAME);
    b.merge(&a, Transform::from_translation(v3(x, y0, 0.0) * r));
}

/// The outrider: one short module between four large wheels, with a
/// sensor panel on a mast.
pub fn outrider(r: f32) -> Model {
    let mut b = Frame {
        axles: &[-0.62, 0.62],
        wheel: 0.33,
        half: 0.5,
        deck: 0.52,
        ends: (-0.95, 0.95),
    }
    .build(r);
    cab(&mut b, r, -0.1, 0.86, 0.5, 0.92, 0.3);
    module(
        &mut b,
        r,
        v3(-0.86, 0.5, -0.3),
        v3(-0.16, 0.8, 0.3),
        0.08,
        TEAM,
    );
    for s in [-1.0, 1.0] {
        beam(
            &mut b,
            v3(-0.5, 0.78, s * 0.16) * r,
            v3(-0.4, 1.62, 0.0) * r,
            0.05 * r,
            0.05 * r,
            Paint::FRAME,
        );
    }
    module(
        &mut b,
        r,
        v3(-0.46, 1.4, -0.42),
        v3(-0.34, 1.72, 0.42),
        0.04,
        PALE,
    );
    for z in [-0.26, 0.0, 0.26] {
        b.cuboid(
            Transform::from_translation(v3(-0.33, 1.56, z) * r),
            v3(0.03, 0.16, 0.14) * r,
            Paint::LIGHT,
        );
    }
    Model::body(b)
}

/// The field gun: a howitzer on an open flat wagon, its cradle slung in an
/// arch, with outriggers folded at the sides.
pub fn field_gun(r: f32) -> Model {
    let mut b = Frame {
        axles: &[-0.78, -0.26, 0.74],
        wheel: 0.22,
        half: 0.44,
        deck: 0.5,
        ends: (-1.1, 1.05),
    }
    .build(r);
    cab(&mut b, r, 0.62, 1.1, 0.5, 0.88, 0.34);
    outriggers(&mut b, r, &[-0.98, 0.3], 0.54, 0.42);
    let mut t = MeshBuilder::new();
    ring(&mut t, r, 0.24);
    howitzer(&mut t, r, 1.35, 0.06, 1);
    Model::with_turret(b, t, v3(-0.4 * r, 0.62 * r, 0.0))
}

/// Folded outriggers at each of `xs`, `high` tall.
fn outriggers(b: &mut MeshBuilder, r: f32, xs: &[f32], y: f32, high: f32) {
    for &x in xs {
        for s in [-1.0, 1.0] {
            beam(
                b,
                v3(x, y - 0.1, s * 0.46) * r,
                v3(x, y + high, s * 0.5) * r,
                0.08 * r,
                0.08 * r,
                TEAM,
            );
            b.cuboid(
                Transform::from_translation(v3(x, y + high, s * 0.5) * r),
                v3(0.2, 0.06, 0.16) * r,
                Paint::FRAME,
            );
        }
    }
}

/// A howitzer that points up at 35 degrees, `len` long, with `n` modules
/// behind the breech for its shells.
fn howitzer(t: &mut MeshBuilder, r: f32, len: f32, radius: f32, n: usize) {
    let dir = v3(0.82, 0.57, 0.0);
    let from = v3(-0.16, 0.24, 0.0);
    railed_gun(t, r, from, dir, len, radius);
    for s in [-1.0, 1.0] {
        beam(
            t,
            v3(-0.1, 0.02, s * 0.24) * r,
            v3(0.06, 0.52, s * 0.2) * r,
            0.3 * r,
            0.07 * r,
            PALE,
        );
    }
    for k in 0..n {
        let x = -0.5 - 0.3 * k as f32;
        module(
            t,
            r,
            v3(x, 0.04, -0.22),
            v3(x + 0.27, 0.34, 0.22),
            0.06,
            if k == 0 { TEAM } else { PALE },
        );
    }
    t.cuboid(
        Transform::from_translation(v3(-0.36, 0.36, 0.0) * r),
        v3(0.12, 0.04, 0.24) * r,
        Paint::LIGHT,
    );
}

/// Guns that point high, one at each of `zs`, on a module, with a tracking
/// panel between them.
fn flak(t: &mut MeshBuilder, r: f32, zs: &[f32], len: f32, radius: f32) {
    let dir = v3(0.62, 0.78, 0.0);
    let half = zs.iter().fold(0.0f32, |m, z| m.max(z.abs()));
    ring(t, r, 0.2);
    module(
        t,
        r,
        v3(-0.34, 0.03, -0.7 * half),
        v3(0.16, 0.34, 0.7 * half),
        0.08,
        PALE,
    );
    for &z in zs {
        let from = v3(-0.12, 0.18, z);
        t.barrel(from * r, (from + dir * len) * r, radius * r, Paint::DARK);
        t.barrel(
            (from - dir * 0.12) * r,
            (from + dir * 0.3 * len) * r,
            1.8 * radius * r,
            Paint::FRAME,
        );
    }
    module(t, r, v3(-0.5, 0.1, -0.16), v3(-0.32, 0.5, 0.16), 0.05, TEAM);
    t.cuboid(
        Transform::from_translation(v3(0.17, 0.2, 0.0) * r),
        v3(0.03, 0.12, 0.16) * r,
        Paint::LIGHT,
    );
}

/// The AA carrier: a short wagon with two guns raised at the sky.
pub fn aa_carrier(r: f32) -> Model {
    let mut b = Frame {
        axles: &[-0.7, 0.66],
        wheel: 0.25,
        half: 0.44,
        deck: 0.54,
        ends: (-1.0, 1.0),
    }
    .build(r);
    cab(&mut b, r, 0.46, 1.04, 0.54, 0.94, 0.34);
    module(
        &mut b,
        r,
        v3(-1.02, 0.54, -0.34),
        v3(0.4, 0.68, 0.34),
        0.05,
        PALE,
    );
    let mut t = MeshBuilder::new();
    flak(&mut t, r, &[-0.3, 0.3], 1.05, 0.045);
    Model::with_turret(b, t, v3(-0.34 * r, 0.76 * r, 0.0))
}

/// The heavy AA carrier: two coupled wagons under four guns.
pub fn heavy_aa_carrier(r: f32) -> Model {
    let mut b = Frame {
        axles: &[-0.92, -0.5, 0.42, 0.84],
        wheel: 0.2,
        half: 0.46,
        deck: 0.48,
        ends: (-1.15, 1.1),
    }
    .build(r);
    cab(&mut b, r, 0.66, 1.16, 0.48, 0.84, 0.36);
    for (x0, x1, top, paint) in [(-1.18, -0.74, 0.8, TEAM), (-0.7, 0.62, 0.62, PALE)] {
        module(
            &mut b,
            r,
            v3(x0, 0.48, -0.36),
            v3(x1, top, 0.36),
            0.06,
            paint,
        );
    }
    arch_at(&mut b, r, 0.0, 0.42, 0.46, 0.4, 0.1);
    let mut t = MeshBuilder::new();
    flak(&mut t, r, &[-0.42, -0.2, 0.2, 0.42], 1.05, 0.036);
    Model::with_turret(b, t, v3(-0.02 * r, 0.96 * r, 0.0))
}

/// The T2 tank: four modules on eight wheels, and two guns in a turret of
/// two more.
pub fn medium_tank(r: f32) -> Model {
    let mut b = Frame {
        axles: &[-0.86, -0.32, 0.28, 0.82],
        wheel: 0.21,
        half: 0.5,
        deck: 0.5,
        ends: (-1.1, 1.1),
    }
    .build(r);
    cab(&mut b, r, 0.62, 1.16, 0.5, 0.86, 0.42);
    for (x0, x1, top, paint) in [
        (-1.18, -0.64, 0.84, PALE),
        (-0.6, -0.02, 0.76, TEAM),
        (0.02, 0.58, 0.76, TEAM),
    ] {
        module(
            &mut b,
            r,
            v3(x0, 0.5, -0.42),
            v3(x1, top, 0.42),
            0.08,
            paint,
        );
    }
    let mut t = MeshBuilder::new();
    ring(&mut t, r, 0.22);
    for s in [-1.0, 1.0] {
        module(
            &mut t,
            r,
            v3(-0.42, 0.04, s * 0.2 - 0.17),
            v3(0.28, 0.34, s * 0.2 + 0.17),
            0.09,
            PALE,
        );
        railed_gun(&mut t, r, v3(0.2, 0.18, s * 0.19), Vec3::X, 1.0, 0.045);
    }
    module(
        &mut t,
        r,
        v3(-0.58, 0.08, -0.26),
        v3(-0.38, 0.28, 0.26),
        0.05,
        TEAM,
    );
    Model::with_turret(b, t, v3(0.0, 0.86 * r, 0.0))
}

/// The heavy tank: two of the T2 tank's hulls coupled nose to tail, with
/// one long gun over both in an arched turret.
pub fn heavy_tank(r: f32) -> Model {
    let mut b = Frame {
        axles: &[-0.98, -0.49, 0.0, 0.49, 0.98],
        wheel: 0.165,
        half: 0.5,
        deck: 0.4,
        ends: (-1.2, 1.2),
    }
    .build(r);
    cab(&mut b, r, 0.86, 1.24, 0.4, 0.68, 0.42);
    for (x0, x1, top, paint) in [
        (-1.24, -0.86, 0.68, PALE),
        (-0.82, -0.08, 0.6, TEAM),
        (0.08, 0.82, 0.6, TEAM),
    ] {
        module(
            &mut b,
            r,
            v3(x0, 0.4, -0.42),
            v3(x1, top, 0.42),
            0.07,
            paint,
        );
    }
    let mut t = MeshBuilder::new();
    ring(&mut t, r, 0.26);
    for (x0, x1, top, paint) in [(-0.7, -0.42, 0.26, TEAM), (-0.38, 0.24, 0.32, PALE)] {
        module(
            &mut t,
            r,
            v3(x0, 0.04, -0.32),
            v3(x1, top, 0.32),
            0.07,
            paint,
        );
    }
    railed_gun(&mut t, r, v3(0.16, 0.18, 0.0), Vec3::X, 1.3, 0.055);
    t.cuboid(
        Transform::from_translation(v3(-0.08, 0.33, 0.0) * r),
        v3(0.26, 0.03, 0.1) * r,
        Paint::LIGHT,
    );
    Model::with_turret(b, t, v3(0.0, 0.68 * r, 0.0))
}

/// The heavy gun: a long wagon on four axles under a howitzer with two
/// shell modules, its outriggers folded.
pub fn heavy_gun(r: f32) -> Model {
    let mut b = Frame {
        axles: &[-1.0, -0.62, 0.52, 0.9],
        wheel: 0.18,
        half: 0.44,
        deck: 0.42,
        ends: (-1.25, 1.15),
    }
    .build(r);
    cab(&mut b, r, 0.82, 1.2, 0.42, 0.72, 0.36);
    outriggers(&mut b, r, &[-1.12, -0.02, 0.62], 0.44, 0.34);
    let mut t = MeshBuilder::new();
    ring(&mut t, r, 0.26);
    howitzer(&mut t, r, 1.55, 0.065, 2);
    Model::with_turret(b, t, v3(-0.3 * r, 0.54 * r, 0.0))
}

/// A fuselage of modules between the stations `xs`, `half` wide and high
/// about `y`, the one at `team` in team colour.
fn fuselage(b: &mut MeshBuilder, r: f32, xs: &[f32], z: f32, half: Vec2, team: usize) {
    for (k, x) in xs.windows(2).enumerate() {
        module(
            b,
            r,
            v3(x[0] + 0.015, -half.y, z - half.x),
            v3(x[1] - 0.015, half.y, z + half.x),
            0.8 * half.x.min(half.y),
            if k == team { TEAM } else { PALE },
        );
    }
}

/// A glazed nose or canopy.
fn glass(b: &mut MeshBuilder, r: f32, lo: Vec3, hi: Vec3) {
    module(b, r, lo, hi, 0.05, Paint::GLASS);
}

/// An engine pod with its exhaust lit.
fn engine(b: &mut MeshBuilder, r: f32, at: Vec3, long: f32, size: f32) {
    let x = |f: f32| (at + Vec3::X * f * long) * r;
    b.tube(
        &[
            (x(-0.5), 0.8 * size * r),
            (x(0.2), size * r),
            (x(0.5), 0.75 * size * r),
        ],
        8,
        Paint::FRAME,
    );
    b.barrel(x(-0.56), x(-0.48), 0.6 * size * r, Paint::LIGHT);
}

/// A straight or swept wing on both sides: root and tip chords, each the
/// front and the back, and the span each way.
fn wing(b: &mut MeshBuilder, r: f32, root: Vec2, tip: Vec2, half: f32, y: f32, paint: Paint) {
    let outline = [
        v2(root.x, 0.0) * r,
        v2(tip.x, half) * r,
        v2(tip.y, half) * r,
        v2(root.y, 0.0) * r,
    ];
    plate(b, &outline, y * r, 0.06 * r, paint);
    let other: Vec<Vec2> = outline.iter().rev().map(|p| v2(p.x, -p.y)).collect();
    plate(b, &other, y * r, 0.06 * r, paint);
}

/// An upright tail at `z`.
fn tail(b: &mut MeshBuilder, r: f32, x: f32, z: f32, y: f32, high: f32) {
    let p = |dx: f32, dy: f32| v2(x + dx, y + dy) * r;
    super::super::fin(
        b,
        &[p(-0.34, 0.0), p(0.12, 0.0), p(-0.16, high), p(-0.36, high)],
        z * r,
        0.05 * r,
        TEAM,
    );
}

/// The spotter: a glazed pod under a long straight wing, with twin trussed
/// booms to its tail.
pub fn spotter(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    fuselage(&mut b, r, &[-0.4, 0.1, 0.56], 0.0, v2(0.19, 0.18), 0);
    glass(&mut b, r, v3(0.46, -0.16, -0.16), v3(0.86, 0.13, 0.16));
    wing(
        &mut b,
        r,
        v2(0.24, -0.16),
        v2(0.14, -0.12),
        1.22,
        0.24,
        PALE,
    );
    beam(
        &mut b,
        v3(0.04, 0.1, 0.0) * r,
        v3(0.04, 0.26, 0.0) * r,
        0.3 * r,
        0.2 * r,
        Paint::FRAME,
    );
    for s in [-1.0, 1.0] {
        truss(
            &mut b,
            v3(0.0, 0.22, s * 0.42) * r,
            v3(-1.2, 0.18, s * 0.42) * r,
            v3(0.0, -0.13 * r, 0.0),
            5,
            0.04 * r,
        );
        tail(&mut b, r, -1.04, s * 0.42, 0.14, 0.34);
    }
    plate(
        &mut b,
        &[
            v2(-1.0, -0.42) * r,
            v2(-1.24, -0.42) * r,
            v2(-1.24, 0.42) * r,
            v2(-1.0, 0.42) * r,
        ],
        0.18 * r,
        0.04 * r,
        PALE,
    );
    engine(&mut b, r, v3(-0.5, 0.0, 0.0), 0.3, 0.14);
    // The camera under the pod.
    b.cuboid(
        Transform::from_translation(v3(0.1, -0.22, 0.0) * r),
        v3(0.2, 0.1, 0.2) * r,
        Paint::DARK,
    );
    b.cuboid(
        Transform::from_translation(v3(0.21, -0.22, 0.0) * r),
        v3(0.03, 0.07, 0.12) * r,
        Paint::LIGHT,
    );
    Model::body(b)
}

/// A gun beside a fuselage.
fn nose_gun(b: &mut MeshBuilder, r: f32, from: Vec3, len: f32) {
    b.barrel(from * r, (from + Vec3::X * len) * r, 0.035 * r, Paint::DARK);
}

/// The fighter: one line of modules, with swept wings that end in a module
/// each.
pub fn fighter(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    fuselage(
        &mut b,
        r,
        &[-0.9, -0.34, 0.24, 0.86],
        0.0,
        v2(0.18, 0.17),
        1,
    );
    b.tube(
        &[
            (v3(0.8, -0.02, 0.0) * r, 0.14 * r),
            (v3(1.3, -0.04, 0.0) * r, 0.04 * r),
        ],
        8,
        Paint::FRAME,
    );
    glass(&mut b, r, v3(0.3, 0.1, -0.1), v3(0.76, 0.27, 0.1));
    wing(
        &mut b,
        r,
        v2(0.3, -0.52),
        v2(-0.36, -0.7),
        1.05,
        -0.02,
        PALE,
    );
    for s in [-1.0, 1.0] {
        module(
            &mut b,
            r,
            v3(-0.82, -0.09, s * 1.08 - 0.08),
            v3(-0.2, 0.07, s * 1.08 + 0.08),
            0.06,
            TEAM,
        );
        tail(&mut b, r, -0.78, s * 0.2, 0.08, 0.4);
        nose_gun(&mut b, r, v3(0.3, -0.12, s * 0.24), 0.7);
    }
    engine(&mut b, r, v3(-1.02, 0.0, 0.0), 0.36, 0.15);
    Model::body(b)
}

/// The heavy fighter: two of the fighter's fuselages joined by a wing,
/// with a pod of guns between them.
pub fn heavy_fighter(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    for s in [-1.0, 1.0] {
        let z = s * 0.4;
        fuselage(&mut b, r, &[-0.88, -0.2, 0.5], z, v2(0.15, 0.15), 0);
        b.tube(
            &[
                (v3(0.44, 0.0, z) * r, 0.12 * r),
                (v3(1.0, -0.02, z) * r, 0.035 * r),
            ],
            8,
            Paint::FRAME,
        );
        engine(&mut b, r, v3(-1.0, 0.0, z), 0.36, 0.14);
        tail(&mut b, r, -0.8, s * 0.46, 0.08, 0.42);
        nose_gun(&mut b, r, v3(0.4, -0.08, s * 0.1), 0.86);
    }
    wing(&mut b, r, v2(0.34, -0.42), v2(-0.42, -0.72), 1.2, 0.0, PALE);
    fuselage(&mut b, r, &[-0.3, 0.66], 0.0, v2(0.17, 0.15), 1);
    glass(&mut b, r, v3(0.36, 0.06, -0.11), v3(0.8, 0.22, 0.11));
    beam(
        &mut b,
        v3(-0.86, 0.08, -0.4) * r,
        v3(-0.86, 0.08, 0.4) * r,
        0.24 * r,
        0.04 * r,
        PALE,
    );
    Model::body(b)
}

/// The level bomber: a train of five modules under a straight wing with
/// four engines, its bomb bay lit along the belly.
pub fn level_bomber(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    fuselage(
        &mut b,
        r,
        &[-1.1, -0.66, -0.22, 0.22, 0.66, 1.04],
        0.0,
        v2(0.17, 0.17),
        1,
    );
    glass(&mut b, r, v3(0.96, -0.13, -0.13), v3(1.2, 0.11, 0.13));
    glass(&mut b, r, v3(0.72, 0.1, -0.1), v3(0.98, 0.24, 0.1));
    wing(&mut b, r, v2(0.42, -0.2), v2(0.06, -0.2), 1.26, 0.16, PALE);
    for s in [-1.0, 1.0] {
        for (x, z) in [(0.18, 0.46), (0.08, 0.86)] {
            engine(&mut b, r, v3(x, 0.08, s * z), 0.46, 0.09);
        }
        module(
            &mut b,
            r,
            v3(-0.26, 0.09, s * 1.18 - 0.07),
            v3(0.12, 0.23, s * 1.18 + 0.07),
            0.05,
            TEAM,
        );
        tail(&mut b, r, -1.02, s * 0.4, 0.1, 0.36);
    }
    plate(
        &mut b,
        &[
            v2(-0.86, -0.44) * r,
            v2(-1.2, -0.44) * r,
            v2(-1.2, 0.44) * r,
            v2(-0.86, 0.44) * r,
        ],
        0.12 * r,
        0.05 * r,
        PALE,
    );
    for x in [-0.44, 0.0, 0.44] {
        b.cuboid(
            Transform::from_translation(v3(x, -0.175, 0.0) * r),
            v3(0.3, 0.03, 0.12) * r,
            Paint::DARK,
        );
    }
    Model::body(b)
}
