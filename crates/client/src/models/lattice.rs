//! Lattice models: rolling stock and cranes. Pale, clean modules with
//! rounded corners sit on dark open frames, trusses and arches; whole
//! modules are in team colour. Everything stands on wheels or beside
//! rails.
//!
//! Lengths are in footprint radii `r`, as in [`super::units`].

pub mod structures;
pub mod track;
pub mod units;

use bevy::prelude::*;

use super::mesh::{MeshBuilder, Paint};
use super::units::{beam, wheel};
use super::{Model, v3};

/// Team colour on a rounded module.
const TEAM: Paint = Paint::TRIM.scaled(0.12);

/// A flat truss from `from` to `to`, `deep` deep towards `down`: two
/// chords and `bays` diagonals.
fn truss(b: &mut MeshBuilder, from: Vec3, to: Vec3, down: Vec3, bays: usize, thick: f32) {
    let paint = Paint::FRAME;
    beam(b, from, to, thick, thick, paint);
    beam(b, from + down, to + down, thick, thick, paint);
    let at = |k: usize| from.lerp(to, k as f32 / bays as f32);
    for k in 0..bays {
        let (p, q) = if k % 2 == 0 {
            (at(k) + down, at(k + 1))
        } else {
            (at(k), at(k + 1) + down)
        };
        beam(b, p, q, thick * 0.7, thick * 0.7, paint);
    }
}

/// An arch of square section across Z at `x`, `half` wide each way and
/// `high` tall, with rounded shoulders.
fn arch(b: &mut MeshBuilder, x: f32, half: f32, high: f32, thick: f32, paint: Paint) {
    let bend = high.min(half) * 0.45;
    let path: Vec<(f32, f32)> = {
        // Up the left leg, round, across, round, and down the right leg.
        let mut p = vec![(-half, 0.0)];
        for k in 0..=3 {
            let a = k as f32 / 3.0 * std::f32::consts::FRAC_PI_2;
            p.push((
                -half + bend * (1.0 - a.cos()),
                high - bend * (1.0 - a.sin()),
            ));
        }
        let right: Vec<_> = p.iter().rev().map(|&(z, y)| (-z, y)).collect();
        p.extend(right);
        p
    };
    let n = path.len();
    let rings: Vec<Vec<Vec3>> = (0..n)
        .map(|i| {
            let (p, q) = (path[i.saturating_sub(1)], path[(i + 1).min(n - 1)]);
            let d = Vec2::new(q.0 - p.0, q.1 - p.1).normalize();
            // Outward from the arch, in Z and Y.
            let out = Vec2::new(-d.y, d.x) * thick * 0.5;
            let (z, y) = path[i];
            let h = thick * 0.5;
            // Rounded a little, so the skin reads as a box girder.
            [
                (1.0, 0.7),
                (1.0, -0.7),
                (0.7, -1.0),
                (-0.7, -1.0),
                (-1.0, -0.7),
                (-1.0, 0.7),
                (-0.7, 1.0),
                (0.7, 1.0),
            ]
            .map(|(u, w): (f32, f32)| v3(x + w * h, y + out.y * u, z + out.x * u))
            .to_vec()
        })
        .collect();
    b.loft(&rings, paint);
}

/// The T1 tank: a cab, a body module in team colour and a power module in
/// line on an open six-wheeled frame, with a gun turret on an arch.
pub fn tank(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let (wr, axles) = (0.24 * r, [-0.82, -0.1, 0.72]);
    for x in axles {
        for s in [-1.0, 1.0] {
            wheel(
                &mut b,
                v3(x * r, wr, s * 0.42 * r),
                wr,
                0.18 * r,
                Paint::FRAME,
            );
        }
        beam(
            &mut b,
            v3(x * r, wr, -0.42 * r),
            v3(x * r, wr, 0.42 * r),
            0.08 * r,
            0.08 * r,
            Paint::DARK,
        );
    }
    // Side trusses, which carry the modules clear of the wheels.
    let deck = 0.56 * r;
    for s in [-1.0, 1.0] {
        truss(
            &mut b,
            v3(-1.05 * r, deck, s * 0.24 * r),
            v3(1.0 * r, deck, s * 0.24 * r),
            v3(0.0, -0.2 * r, 0.0),
            6,
            0.06 * r,
        );
    }
    let mut module = |x0: f32, x1: f32, top: f32, paint: Paint| {
        b.module(
            v3(x0 * r, deck, -0.33 * r),
            v3(x1 * r, top * r, 0.33 * r),
            0.09 * r,
            paint,
        );
    };
    module(-1.12, -0.52, 0.88, Paint::PALE.scaled(0.14));
    module(-0.47, 0.42, 0.8, TEAM);
    module(0.47, 1.12, 0.92, Paint::PALE.scaled(0.14));
    // The cab's window, and lights at both ends.
    b.module(
        v3(0.98 * r, 0.72 * r, -0.26 * r),
        v3(1.14 * r, 0.84 * r, 0.26 * r),
        0.03 * r,
        Paint::GLASS,
    );
    for s in [-1.0, 1.0] {
        for x in [-1.12, 1.12] {
            b.cuboid(
                Transform::from_xyz(x * r, 0.62 * r, s * 0.22 * r),
                v3(0.03, 0.04, 0.1) * r,
                Paint::LIGHT,
            );
        }
    }
    // The arch stands on the frame, inside the wheels.
    let mut a = MeshBuilder::new();
    arch(&mut a, 0.0, 0.38 * r, 0.44 * r, 0.1 * r, Paint::FRAME);
    b.merge(&a, Transform::from_xyz(-0.03 * r, 0.5 * r, 0.0));
    beam(
        &mut b,
        v3(-0.03, 0.5, -0.4) * r,
        v3(-0.03, 0.5, 0.4) * r,
        0.12 * r,
        0.08 * r,
        Paint::FRAME,
    );
    let mut t = MeshBuilder::new();
    t.cylinder(
        Transform::from_rotation(super::mesh::z_to_y()),
        0.15 * r,
        -0.1 * r,
        0.08 * r,
        1.0,
        10,
        Paint::DARK,
    );
    t.module(
        v3(-0.42, 0.04, -0.24) * r,
        v3(0.26, 0.32, 0.24) * r,
        0.1 * r,
        Paint::PALE.scaled(0.14),
    );
    t.module(
        v3(-0.56, 0.08, -0.17) * r,
        v3(-0.36, 0.28, 0.17) * r,
        0.05 * r,
        TEAM,
    );
    // A long gun between two rails.
    for s in [-1.0, 1.0] {
        beam(
            &mut t,
            v3(0.2, 0.18, s * 0.08) * r,
            v3(1.15, 0.18, s * 0.08) * r,
            0.045 * r,
            0.11 * r,
            Paint::FRAME,
        );
    }
    t.barrel(
        v3(0.2, 0.18, 0.0) * r,
        v3(1.3, 0.18, 0.0) * r,
        0.045 * r,
        Paint::DARK,
    );
    t.cuboid(
        Transform::from_translation(v3(0.95, 0.18, 0.0) * r),
        v3(0.1, 0.16, 0.24) * r,
        Paint::PALE,
    );
    b.rig.half = 0.42 * r;
    Model::with_turret(b, t, v3(-0.03 * r, 1.02 * r, 0.0))
}

/// The factory: an assembly line under arches, with a truss crane along
/// the top, a tank half built on it and a row of like modules down one
/// side. The first tier has two arches and three modules, the second three
/// and five, and the third four arches and a second deck of modules. `r` is
/// half its length.
pub fn factory(r: f32, tier: u8) -> Model {
    let mut b = MeshBuilder::new();
    let pale = Paint::PALE.scaled(0.06);
    // The platform, and the line's rails along it.
    b.module(
        v3(-1.0, -0.02, -0.72) * r,
        v3(1.0, 0.06, 0.72) * r,
        0.035 * r,
        Paint::FRAME.scaled(0.06),
    );
    for z in [-0.31, -0.13] {
        b.block(
            v3(-1.0, 0.06, z - 0.015) * r,
            v3(1.0, 0.085, z + 0.015) * r,
            Paint::DARK,
        );
    }
    let arches: &[f32] = match tier {
        1 => &[-0.72, 0.72],
        2 => &[-0.72, 0.0, 0.72],
        _ => &[-0.8, -0.27, 0.27, 0.8],
    };
    for &x in arches {
        // The arches stand over the line, not over the modules.
        let mut a = MeshBuilder::new();
        arch(&mut a, 0.0, 0.42 * r, 0.72 * r, 0.09 * r, pale);
        b.merge(&a, Transform::from_xyz(x * r, 0.05 * r, -0.22 * r));
        for s in [-1.0, 1.0] {
            let z = -0.22 + s * 0.42;
            b.module(
                v3(x - 0.09, 0.05, z - 0.075) * r,
                v3(x + 0.09, 0.17, z + 0.075) * r,
                0.025 * r,
                Paint::FRAME.scaled(0.06),
            );
        }
    }
    // The crane rails, the crane and what it holds.
    for z in [-0.36, -0.08] {
        truss(
            &mut b,
            v3(-0.98, 0.7, z) * r,
            v3(0.98, 0.7, z) * r,
            v3(0.0, -0.09 * r, 0.0),
            12,
            0.022 * r,
        );
    }
    b.module(
        v3(-0.42, 0.55, -0.4) * r,
        v3(-0.2, 0.66, -0.04) * r,
        0.03 * r,
        TEAM.scaled(0.05),
    );
    for z in [-0.29, -0.15] {
        beam(
            &mut b,
            v3(-0.31, 0.38, z) * r,
            v3(-0.31, 0.56, z) * r,
            0.012 * r,
            0.012 * r,
            Paint::DARK,
        );
    }
    b.module(
        v3(-0.42, 0.31, -0.31) * r,
        v3(-0.2, 0.39, -0.13) * r,
        0.02 * r,
        pale,
    );
    // A tank near the end of the line, and a bare one behind the crane.
    let scale = 0.17 * r / 4.0;
    let done = tank(4.0).merged();
    let mut on_line = |x: f32| {
        let mut m = MeshBuilder::new();
        m.merge(
            &done,
            Transform::from_xyz(x * r, 0.075 * r, -0.22 * r).with_scale(Vec3::splat(scale)),
        );
        m.freeze();
        b.merge(&m, Transform::default());
    };
    on_line(0.42);
    for (x, w) in [(-0.35, 0.02), (-0.27, 0.02)] {
        b.block(
            v3(x - w, 0.085, -0.3) * r,
            v3(x + w, 0.16, -0.14) * r,
            Paint::FRAME,
        );
    }
    b.block(
        v3(-0.46, 0.14, -0.27) * r,
        v3(-0.16, 0.18, -0.17) * r,
        Paint::DARK,
    );
    // Like modules down the other side, the middle one the team's, each lit
    // at its door and joined by a pipe.
    let (count, gap) = if tier == 1 { (3, 0.6) } else { (5, 0.4) };
    let middle = (count - 1) as f32 * 0.5;
    for k in 0..count {
        let x = (k as f32 - middle) * gap;
        let paint = if k == count / 2 {
            TEAM.scaled(0.05)
        } else {
            pale
        };
        b.module(
            v3(x - 0.175, 0.05, 0.3) * r,
            v3(x + 0.175, 0.36, 0.66) * r,
            0.05 * r,
            paint,
        );
        b.cuboid(
            Transform::from_translation(v3(x, 0.17, 0.665) * r),
            v3(0.12, 0.018, 0.01) * r,
            Paint::LIGHT,
        );
        b.module(
            v3(x - 0.08, 0.35, 0.42) * r,
            v3(x + 0.08, 0.4, 0.56) * r,
            0.02 * r,
            Paint::FRAME.scaled(0.1),
        );
    }
    b.tube(
        &[
            (v3(-0.95, 0.42, 0.49) * r, 0.02 * r),
            (v3(0.95, 0.42, 0.49) * r, 0.02 * r),
        ],
        6,
        Paint::FRAME,
    );
    if tier >= 3 {
        // The second deck, set back and carried on the first.
        for k in 0..4 {
            let x = -0.6 + 0.4 * k as f32;
            b.module(
                v3(x - 0.17, 0.42, 0.34) * r,
                v3(x + 0.17, 0.64, 0.62) * r,
                0.05 * r,
                if k % 3 == 0 { pale } else { TEAM.scaled(0.05) },
            );
            b.cuboid(
                Transform::from_translation(v3(x, 0.52, 0.335) * r),
                v3(0.16, 0.02, 0.012) * r,
                Paint::LIGHT,
            );
        }
    }
    // A signal mast at the exit.
    for z in [0.2, 0.26] {
        beam(
            &mut b,
            v3(0.93, 0.06, z) * r,
            v3(0.93, 0.95, 0.23) * r,
            0.018 * r,
            0.018 * r,
            Paint::FRAME,
        );
    }
    for y in [0.8, 0.88, 0.96] {
        b.cuboid(
            Transform::from_translation(v3(0.94, y, 0.23) * r),
            v3(0.03, 0.04, 0.05) * r,
            Paint::LIGHT,
        );
    }
    Model::body(b)
}

/// The railway gun: a long gun in an arched, trussed cradle slung between
/// two pairs of bogies, with modules at each end and folded braces.
pub fn railway_gun(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let pale = Paint::PALE.scaled(0.07);
    let wr = 0.1 * r;
    for x in [-1.42, -0.98, 0.72, 1.16] {
        for dx in [-0.13, 0.13] {
            for s in [-1.0, 1.0] {
                wheel(
                    &mut b,
                    v3((x + dx) * r, wr, s * 0.2 * r),
                    wr,
                    0.05 * r,
                    Paint::FRAME,
                );
            }
        }
        b.module(
            v3(x - 0.2, 0.1, -0.15) * r,
            v3(x + 0.2, 0.25, 0.15) * r,
            0.03 * r,
            Paint::FRAME.scaled(0.1),
        );
        b.cylinder(
            Transform::from_xyz(x * r, 0.0, 0.0).with_rotation(super::mesh::z_to_y()),
            0.09 * r,
            0.24 * r,
            0.33 * r,
            1.0,
            6,
            Paint::DARK,
        );
    }
    // The end platforms, each over a pair of bogies.
    for (x0, x1) in [(-1.66, -0.74), (0.48, 1.4)] {
        b.module(
            v3(x0, 0.31, -0.24) * r,
            v3(x1, 0.42, 0.24) * r,
            0.035 * r,
            pale,
        );
    }
    // The cradle: two curved girders that rise from the platforms and
    // carry the gun over the gap between them.
    for s in [-1.0, 1.0] {
        let girder: Vec<Vec<Vec3>> = [
            (-1.2, 0.42, 0.06),
            (-0.8, 0.52, 0.09),
            (-0.4, 0.66, 0.1),
            (0.0, 0.7, 0.1),
            (0.4, 0.62, 0.09),
            (0.75, 0.46, 0.07),
            (0.98, 0.4, 0.04),
        ]
        .iter()
        .map(|&(x, y, h)| {
            [
                (-1.0, -0.6),
                (-0.6, -1.0),
                (0.6, -1.0),
                (1.0, -0.6),
                (1.0, 0.6),
                (0.6, 1.0),
                (-0.6, 1.0),
                (-1.0, 0.6),
            ]
            .map(|(v, w): (f32, f32)| v3(x, y + v * h, s * 0.2 + w * 0.045) * r)
            .to_vec()
        })
        .collect();
        b.loft(&girder, pale);
        // A truss under the arch.
        truss(
            &mut b,
            v3(-0.72, 0.5, s * 0.2) * r,
            v3(0.5, 0.5, s * 0.2) * r,
            v3(0.0, -0.13 * r, 0.0),
            8,
            0.024 * r,
        );
        // Braces folded up beside the platforms, feet on top.
        for x in [-0.86, 0.54] {
            beam(
                &mut b,
                v3(x, 0.28, s * 0.27) * r,
                v3(x, 0.8, s * 0.27) * r,
                0.05 * r,
                0.07 * r,
                TEAM,
            );
            b.module(
                v3(x - 0.08, 0.78, s * 0.27 - 0.05) * r,
                v3(x + 0.08, 0.83, s * 0.27 + 0.05) * r,
                0.02 * r,
                Paint::FRAME,
            );
        }
    }
    // Like modules on the rear platform: two power cells and the team's.
    for (x0, x1, top, paint) in [
        (-1.62, -1.36, 0.72, pale),
        (-1.33, -1.07, 0.72, TEAM.scaled(0.06)),
        (-1.04, -0.78, 0.6, pale),
    ] {
        b.module(
            v3(x0, 0.41, -0.2) * r,
            v3(x1, top, 0.2) * r,
            0.045 * r,
            paint,
        );
        for s in [-1.0, 1.0] {
            b.cuboid(
                Transform::from_translation(v3((x0 + x1) * 0.5, 0.52, s * 0.201) * r),
                v3(0.16, 0.02, 0.012) * r,
                Paint::LIGHT,
            );
        }
    }
    // The gun: a breech module, a barrel in two rails, held by collars.
    b.module(
        v3(-0.72, 0.72, -0.15) * r,
        v3(-0.24, 1.02, 0.15) * r,
        0.06 * r,
        TEAM.scaled(0.06),
    );
    let (tail, muzzle) = (v3(-0.3, 0.88, 0.0) * r, v3(1.72, 1.02, 0.0) * r);
    b.barrel(tail, muzzle, 0.05 * r, Paint::DARK);
    for s in [-1.0, 1.0] {
        beam(
            &mut b,
            tail + v3(0.0, 0.0, s * 0.085 * r),
            tail.lerp(muzzle, 0.92) + v3(0.0, 0.0, s * 0.085 * r),
            0.04 * r,
            0.1 * r,
            Paint::PALE.scaled(0.1),
        );
    }
    for k in 1..=5 {
        let at = tail.lerp(muzzle, 0.17 * k as f32);
        let slope = Quat::from_rotation_arc(Vec3::X, (muzzle - tail).normalize());
        b.cuboid(
            Transform::from_translation(at).with_rotation(slope),
            v3(0.05, 0.15, 0.24) * r,
            Paint::FRAME,
        );
        b.cuboid(
            Transform::from_translation(at + Vec3::Y * 0.08 * r).with_rotation(slope),
            v3(0.03, 0.02, 0.12) * r,
            Paint::LIGHT,
        );
    }
    // The control cab at the front.
    b.module(
        v3(1.08, 0.41, -0.2) * r,
        v3(1.38, 0.66, 0.2) * r,
        0.05 * r,
        pale,
    );
    b.module(
        v3(1.3, 0.53, -0.16) * r,
        v3(1.39, 0.62, 0.16) * r,
        0.015 * r,
        Paint::GLASS,
    );
    b.rig.half = 0.2 * r;
    Model::body(b)
}
