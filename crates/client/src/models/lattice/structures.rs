//! Lattice's structures: modules, tanks and cranes under arches, on a dark
//! platform with the rails of its line across it. Higher tiers join more
//! of the same parts. `s` is the side of the footprint and `h` the type's
//! height, in metres.

use std::f32::consts::{FRAC_PI_2, TAU};

use bevy::prelude::*;

use super::super::mesh::{MeshBuilder, Paint, z_to_y};
use super::super::structures::PLINTH_DEPTH_M;
use super::super::units::{beam, wheel};
use super::super::{Model, v3};
use super::track::{GAUGE_M, RAIL_TOP_M};
use super::{TEAM, arch, truss};

const PALE: Paint = Paint::PALE.scaled(0.1);
const FRAME: Paint = Paint::FRAME.scaled(0.1);
const TEAM_M: Paint = TEAM.scaled(0.08);

/// Height of the platform above the ground.
const DECK: f32 = 0.6;

/// The platform: a plinth that reaches below the ground, with a rounded
/// pale kerb on it.
fn platform(b: &mut MeshBuilder, s: f32) {
    let half = 0.5 * s;
    b.block(
        v3(-half, -PLINTH_DEPTH_M, -half),
        v3(half, 0.3, half),
        Paint::FRAME.scaled(0.1).shaded(0.6),
    );
    let k = half - 0.3;
    b.module(v3(-k, 0.1, -k), v3(k, DECK, k), 0.25, FRAME);
}

/// Two rails along X on the deck, from `x0` to `x1` at `z`.
fn rails(b: &mut MeshBuilder, x0: f32, x1: f32, z: f32) {
    for side in [-0.5, 0.5] {
        let z = z + side * GAUGE_M;
        b.block(
            v3(x0, DECK, z - 0.12),
            v3(x1, RAIL_TOP_M.max(DECK + 0.25), z + 0.12),
            Paint::STEEL,
        );
    }
}

/// An arch across Z at (`x`, `z`), standing on the deck.
fn arch_at(b: &mut MeshBuilder, x: f32, z: f32, half: f32, high: f32, thick: f32, paint: Paint) {
    let mut a = MeshBuilder::new();
    arch(&mut a, 0.0, half, high, thick, paint);
    b.merge(&a, Transform::from_xyz(x, DECK, z));
}

fn light(b: &mut MeshBuilder, at: Vec3, size: Vec3) {
    b.cuboid(Transform::from_translation(at), size, Paint::LIGHT);
}

/// A signal: a post with two lamps, `high` above the deck.
fn signal(b: &mut MeshBuilder, x: f32, z: f32, high: f32) {
    let top = DECK + high;
    beam(b, v3(x, DECK, z), v3(x, top, z), 0.18, 0.18, Paint::FRAME);
    b.block(
        v3(x - 0.2, top - 1.0, z - 0.3),
        v3(x + 0.12, top, z + 0.3),
        Paint::DARK,
    );
    light(b, v3(x + 0.16, top - 0.28, z), v3(0.1, 0.3, 0.3));
    light(b, v3(x + 0.16, top - 0.72, z), v3(0.1, 0.3, 0.3));
}

/// A round tank along X, its ends domed and banded in team colour or lit.
fn tank_x(b: &mut MeshBuilder, x0: f32, x1: f32, y: f32, z: f32, radius: f32, paint: Paint) {
    let p = |f: f32| v3(x0 + (x1 - x0) * f, y, z);
    b.tube(
        &[
            (p(0.0), 0.55 * radius),
            (p(0.07), 0.92 * radius),
            (p(0.16), radius),
            (p(0.84), radius),
            (p(0.93), 0.92 * radius),
            (p(1.0), 0.55 * radius),
        ],
        12,
        paint,
    );
}

/// The hub: a station where two lines cross under a pair of arches, with
/// platforms either side, a control cab over the line and signals.
pub fn hub(s: f32, h: f32) -> Model {
    let mut b = MeshBuilder::new();
    platform(&mut b, s);
    rails(&mut b, -0.5 * s, 0.5 * s, 0.0);
    // The line that crosses it.
    let mut across = MeshBuilder::new();
    rails(&mut across, -0.5 * s, 0.5 * s, 0.0);
    b.merge(
        &across,
        Transform::from_rotation(Quat::from_rotation_y(FRAC_PI_2)),
    );
    let high = h - DECK;
    for x in [-0.27, 0.27] {
        arch_at(&mut b, x * s, 0.0, 0.33 * s, high, 0.055 * s, PALE);
    }
    for z in [-0.12, 0.12] {
        truss(
            &mut b,
            v3(-0.4 * s, h - 0.03 * s, z * s),
            v3(0.4 * s, h - 0.03 * s, z * s),
            v3(0.0, -0.06 * s, 0.0),
            8,
            0.35,
        );
    }
    // The cab hangs between the arches, over the crossing.
    b.module(
        v3(-0.13 * s, h - 0.05 * s, -0.17 * s),
        v3(0.13 * s, h + 0.1 * s, 0.17 * s),
        0.03 * s,
        TEAM_M,
    );
    b.module(
        v3(0.1 * s, h + 0.005 * s, -0.13 * s),
        v3(0.14 * s, h + 0.07 * s, 0.13 * s),
        0.012 * s,
        Paint::GLASS,
    );
    // Four waiting modules, one in each corner.
    for (x, z) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
        let (x, z) = (x * 0.31 * s, z * 0.31 * s);
        b.module(
            v3(x - 0.13 * s, DECK, z - 0.1 * s),
            v3(x + 0.13 * s, DECK + 0.13 * s, z + 0.1 * s),
            0.03 * s,
            PALE,
        );
        light(
            &mut b,
            v3(x, DECK + 0.08 * s, z - z.signum() * 0.1 * s),
            v3(0.16 * s, 0.35, 0.12),
        );
    }
    signal(&mut b, 0.45 * s, 0.13 * s, 0.6 * h);
    signal(&mut b, -0.45 * s, -0.13 * s, 0.6 * h);
    Model::body(b)
}

/// The junction: a turntable with a bridge of rail across it, and a signal
/// at its edge.
pub fn junction(s: f32, h: f32) -> Model {
    let mut b = MeshBuilder::new();
    let disc = |b: &mut MeshBuilder, w: f32, y0: f32, y1: f32, paint: Paint| {
        b.cylinder(
            Transform::from_rotation(z_to_y()),
            w * s,
            y0,
            y1,
            1.0,
            16,
            paint,
        );
    };
    disc(
        &mut b,
        0.48,
        -PLINTH_DEPTH_M,
        0.3,
        Paint::FRAME.scaled(0.1).shaded(0.6),
    );
    disc(&mut b, 0.43, 0.3, DECK, FRAME);
    disc(&mut b, 0.1, DECK, DECK + 0.1, TEAM_M);
    // Track is laid across the disc at whatever angle it comes, so the
    // cabinet and its signal stand at a corner, off the disc.
    let at = 0.41 * s;
    b.block(
        v3(at - 0.9, -PLINTH_DEPTH_M, at - 0.9),
        v3(at + 0.9, DECK, at + 0.9),
        FRAME,
    );
    b.module(
        v3(at - 0.8, DECK, at - 0.7),
        v3(at + 0.2, DECK + 1.5, at + 0.7),
        0.2,
        TEAM_M,
    );
    signal(&mut b, at + 0.5, at, h);
    Model::body(b)
}

/// The rail extractor: a drill in a tower under an arch, with a hopper
/// that fills a wagon. Each tier adds an arch and a hopper.
pub fn extractor(s: f32, h: f32, tier: u8) -> Model {
    let mut b = MeshBuilder::new();
    platform(&mut b, s);
    let line = 0.31 * s;
    rails(&mut b, -0.5 * s, 0.5 * s, line);
    // The bore.
    b.cylinder(
        Transform::from_xyz(0.0, 0.0, -0.12 * s).with_rotation(z_to_y()),
        0.16 * s,
        DECK,
        DECK + 0.6,
        0.85,
        12,
        Paint::LIGHT.glowing(1.5),
    );
    b.cylinder(
        Transform::from_xyz(0.0, 0.0, -0.12 * s).with_rotation(z_to_y()),
        0.06 * s,
        DECK,
        0.9 * h,
        0.8,
        8,
        Paint::STEEL,
    );
    let n = usize::from(tier);
    for k in 0..n {
        let x = (k as f32 - (n - 1) as f32 * 0.5) * 0.2 * s;
        arch_at(&mut b, x, -0.12 * s, 0.27 * s, h - DECK, 0.07 * s, PALE);
    }
    let wide = 0.07 * s + 0.1 * s * (n - 1) as f32;
    b.module(
        v3(-wide - 0.06 * s, 0.74 * h, -0.22 * s),
        v3(wide + 0.06 * s, 0.92 * h, -0.02 * s),
        0.03 * s,
        TEAM_M,
    );
    // Hoppers beside the bore, and chutes to the line.
    for k in 0..n {
        let x = (k as f32 - (n - 1) as f32 * 0.5) * 0.28 * s;
        b.module(
            v3(x - 0.11 * s, 0.34 * h, 0.02 * s),
            v3(x + 0.11 * s, 0.6 * h, 0.2 * s),
            0.03 * s,
            PALE,
        );
        beam(
            &mut b,
            v3(x, 0.36 * h, 0.14 * s),
            v3(x, 0.24 * h, line),
            0.1 * s,
            0.05 * s,
            Paint::FRAME,
        );
        light(&mut b, v3(x, 0.47 * h, 0.205 * s), v3(0.12 * s, 0.3, 0.1));
    }
    // A wagon under the chute.
    b.module(
        v3(-0.2 * s, RAIL_TOP_M + 0.5, line - 0.09 * s),
        v3(0.2 * s, RAIL_TOP_M + 1.7, line + 0.09 * s),
        0.25,
        FRAME,
    );
    Model::body(b)
}

/// The boiler: round tanks on cradles, with flues at the back. The first
/// tier has one tank, the second three, and the third seven in two decks.
pub fn boiler(s: f32, h: f32, tier: u8) -> Model {
    let mut b = MeshBuilder::new();
    platform(&mut b, s);
    // Rows of (height, spacing, radius), from the bottom.
    let (radius, rows): (f32, &[usize]) = match tier {
        1 => (0.24, &[1]),
        2 => (0.145, &[2, 1]),
        _ => (0.105, &[4, 3]),
    };
    let radius = radius * s;
    let step = 2.15 * radius;
    for (row, &count) in rows.iter().enumerate() {
        let y = DECK + radius * 1.12 + row as f32 * step * 0.87;
        for k in 0..count {
            let z = (k as f32 - (count - 1) as f32 * 0.5) * step;
            let team = row + 1 == rows.len() && k == count / 2;
            let paint = if team { TEAM_M } else { PALE };
            tank_x(&mut b, -0.34 * s, 0.4 * s, y, z, radius, paint);
            // A furnace door, lit.
            b.barrel(
                v3(0.385 * s, y, z),
                v3(0.415 * s, y, z),
                0.42 * radius,
                Paint::LIGHT.glowing(1.6),
            );
        }
    }
    let half = (rows[0] as f32 * 0.5 * step + 0.02 * s).min(0.44 * s);
    for x in [-0.2, 0.24] {
        let high = DECK + radius * 1.12 + (rows.len() - 1) as f32 * step * 0.87 + 1.12 * radius;
        arch_at(
            &mut b,
            x * s,
            0.0,
            half,
            high - DECK,
            0.05 * s,
            Paint::FRAME,
        );
    }
    let flues = usize::from(tier);
    for k in 0..flues {
        let z = (k as f32 - (flues - 1) as f32 * 0.5) * 0.24 * s;
        let top = 1.25 * h;
        b.cylinder(
            Transform::from_xyz(-0.4 * s, 0.0, z).with_rotation(z_to_y()),
            0.055 * s,
            DECK,
            top,
            0.8,
            10,
            FRAME,
        );
        b.cylinder(
            Transform::from_xyz(-0.4 * s, 0.0, z).with_rotation(z_to_y()),
            0.055 * s,
            top - 0.06 * h,
            top,
            1.0,
            10,
            PALE,
        );
        light(&mut b, v3(-0.4 * s, top, z), v3(0.05 * s, 0.2, 0.05 * s));
    }
    Model::body(b)
}

/// The yards: a gantry crane over rows of containers, for mass, or of
/// round tanks, for energy.
pub fn yard(s: f32, h: f32, energy: bool) -> Model {
    let mut b = MeshBuilder::new();
    platform(&mut b, s);
    if energy {
        for z in [-0.26, 0.0, 0.26] {
            for x in [-0.23, 0.23] {
                let (x, z, w) = (x * s, z * s, 0.1 * s);
                let team = z == 0.0 && x > 0.0;
                b.cylinder(
                    Transform::from_xyz(x, 0.0, z).with_rotation(z_to_y()),
                    w,
                    DECK,
                    0.62 * h,
                    1.0,
                    12,
                    if team { TEAM_M } else { PALE },
                );
                b.cylinder(
                    Transform::from_xyz(x, 0.0, z).with_rotation(z_to_y()),
                    0.7 * w,
                    0.62 * h,
                    0.7 * h,
                    0.7,
                    12,
                    Paint::LIGHT.glowing(1.2),
                );
            }
        }
    } else {
        // Containers, stacked two high in places.
        for (k, z) in [-0.26, 0.0, 0.26].into_iter().enumerate() {
            for (j, x) in [-0.24, 0.06].into_iter().enumerate() {
                let stack = 1 + (k + j) % 2;
                for level in 0..stack {
                    let y = DECK + 0.32 * h * level as f32;
                    let team = level == 1 && k == 1;
                    b.module(
                        v3((x - 0.14) * s, y, (z - 0.1) * s),
                        v3((x + 0.13) * s, y + 0.31 * h, (z + 0.1) * s),
                        0.35,
                        if team { TEAM_M } else { PALE },
                    );
                }
            }
        }
    }
    for x in [-0.05, 0.05] {
        arch_at(
            &mut b,
            (0.36 + x) * s,
            0.0,
            0.42 * s,
            h - DECK,
            0.035 * s,
            FRAME,
        );
    }
    b.module(
        v3(0.29 * s, h - 0.09 * s, -0.08 * s),
        v3(0.43 * s, h + 0.01 * s, 0.08 * s),
        0.3,
        TEAM_M,
    );
    light(&mut b, v3(0.36 * s, h - 0.1 * s, 0.0), v3(1.0, 0.25, 1.0));
    Model::body(b)
}

/// The aircraft works: a line of arched hangar bays along the platform,
/// open at the front, with an aircraft on the apron. Each tier adds a bay.
pub fn aircraft_works(s: f32, h: f32, tier: u8) -> Model {
    let mut b = MeshBuilder::new();
    platform(&mut b, s);
    let bays = 2 + usize::from(tier);
    let long = 0.14 * s;
    let half = 0.3 * s;
    for k in 0..bays {
        let x0 = -0.46 * s + long * k as f32;
        let paint = if k == bays - 2 { TEAM_M } else { PALE };
        hangar(
            &mut b,
            x0 + 0.01 * s,
            x0 + long - 0.01 * s,
            half,
            h - DECK,
            paint,
        );
        arch_at(
            &mut b,
            x0 + long,
            0.0,
            half + 0.012 * s,
            h - DECK + 0.15,
            0.025 * s,
            FRAME,
        );
    }
    let mouth = -0.46 * s + long * bays as f32;
    // Lights along the runway, out of the mouth.
    for side in [-1.0, 1.0] {
        let mut x = mouth + 0.04 * s;
        while x < 0.47 * s {
            light(
                &mut b,
                v3(x, DECK + 0.1, side * 0.3 * s),
                v3(1.2, 0.25, 0.4),
            );
            x += 0.09 * s;
        }
    }
    // Workshops down both sides of the hangar.
    for side in [-1.0, 1.0] {
        for k in 0..bays - 1 {
            let x = -0.4 * s + 0.17 * s * k as f32;
            let z = side * 0.41 * s;
            b.module(
                v3(x, DECK, z - 0.06 * s),
                v3(x + 0.13 * s, DECK + 0.32 * h, z + 0.06 * s),
                0.02 * s,
                PALE,
            );
        }
    }
    // A fighter on the apron.
    let mut craft = MeshBuilder::new();
    let scale = 0.12 * s / 5.0;
    craft.merge(
        &super::units::fighter(5.0).body,
        Transform::from_xyz((mouth + 0.45 * s) * 0.5 - 0.01 * s, DECK + 1.6, 0.0)
            .with_scale(Vec3::splat(scale.min(1.3))),
    );
    b.merge(&craft, Transform::default());
    // The control tower.
    let (x, z) = (-0.4 * s, 0.4 * s);
    beam(
        &mut b,
        v3(x, DECK, z),
        v3(x, 1.25 * h, z),
        0.05 * s,
        0.05 * s,
        Paint::FRAME,
    );
    b.module(
        v3(x - 0.06 * s, 1.2 * h, z - 0.06 * s),
        v3(x + 0.06 * s, 1.42 * h, z + 0.06 * s),
        0.02 * s,
        Paint::GLASS,
    );
    b.module(
        v3(x - 0.07 * s, 1.42 * h, z - 0.07 * s),
        v3(x + 0.07 * s, 1.5 * h, z + 0.07 * s),
        0.3,
        PALE,
    );
    Model::body(b)
}

/// One bay of a hangar: a vaulted shell from `x0` to `x1`, open below and
/// at both ends.
fn hangar(b: &mut MeshBuilder, x0: f32, x1: f32, half: f32, high: f32, paint: Paint) {
    let n = 8;
    let at = |k: usize, inset: f32| {
        let a = k as f32 / n as f32 * std::f32::consts::PI;
        // A flattened vault with upright walls.
        let (z, y) = (a.cos(), a.sin().powf(0.6));
        Vec2::new(z * (half - inset), y * (high - inset))
    };
    for k in 0..n {
        let (p, q) = (at(k, 0.0), at(k + 1, 0.0));
        let (pi, qi) = (at(k, 0.6), at(k + 1, 0.6));
        let on = |x: f32, p: Vec2| v3(x, DECK + p.y, p.x);
        let mid = (p + q) * 0.5;
        let out = v3(0.0, mid.y, mid.x);
        b.face_outward(&[on(x0, p), on(x1, p), on(x1, q), on(x0, q)], out, paint);
        b.face_outward(
            &[on(x0, pi), on(x1, pi), on(x1, qi), on(x0, qi)],
            -out,
            Paint::DARK,
        );
        for (x, dir) in [(x0, -1.0), (x1, 1.0)] {
            b.face_outward(
                &[on(x, p), on(x, q), on(x, qi), on(x, pi)],
                Vec3::X * dir,
                FRAME,
            );
        }
    }
}

/// The gun posts: a turret on two crossed arches, with the guns of the
/// tier, for land or for the sky.
pub fn gun_post(s: f32, h: f32, tier: u8, anti_air: bool) -> Model {
    let mut b = MeshBuilder::new();
    platform(&mut b, s);
    let top = 0.52 * h;
    for turn in [0.25, 0.75] {
        let mut a = MeshBuilder::new();
        arch(&mut a, 0.0, 0.34 * s, top - DECK, 0.07 * s, PALE);
        b.merge(
            &a,
            Transform::from_xyz(0.0, DECK, 0.0)
                .with_rotation(Quat::from_rotation_y(turn * std::f32::consts::PI)),
        );
    }
    b.cylinder(
        Transform::from_rotation(z_to_y()),
        0.17 * s,
        DECK,
        top + 0.1,
        0.9,
        10,
        FRAME,
    );
    // Magazines: one more pair at the second tier.
    for k in 0..2 * usize::from(tier) {
        let at = Quat::from_rotation_y(k as f32 / f32::from(tier) * std::f32::consts::PI)
            * v3(-0.36 * s, 0.0, 0.0);
        let half = v3(0.08, 0.0, 0.08) * s;
        b.module(
            at - half + Vec3::Y * DECK,
            at + half + Vec3::Y * (DECK + 0.2 * h),
            0.02 * s,
            if k == 0 { TEAM_M } else { PALE },
        );
    }
    let mut t = MeshBuilder::new();
    t.cylinder(
        Transform::from_rotation(z_to_y()),
        0.17 * s,
        0.0,
        0.06 * h,
        1.0,
        10,
        Paint::DARK,
    );
    let y = 0.2 * h;
    let guns: &[f32] = match (tier, anti_air) {
        (1, false) => &[0.0],
        (1, true) | (_, false) => &[-0.1, 0.1],
        _ => &[-0.2, -0.09, 0.09, 0.2],
    };
    let wide = if guns.len() > 2 { 0.15 } else { 0.18 };
    t.module(
        v3(-0.24 * s, 0.05 * h, -wide * s),
        v3(0.13 * s, 0.36 * h, wide * s),
        0.04 * s,
        PALE,
    );
    t.module(
        v3(-0.34 * s, 0.08 * h, -0.12 * s),
        v3(-0.22 * s, 0.3 * h, 0.12 * s),
        0.03 * s,
        TEAM_M,
    );
    let (dir, len) = if anti_air {
        (v3(0.6, 0.8, 0.0), 0.46 * s)
    } else {
        (Vec3::X, 0.56 * s)
    };
    let radius = if tier >= 2 { 0.024 } else { 0.03 } * s;
    for &z in guns {
        let from = v3(if anti_air { -0.04 } else { 0.06 } * s, y, z * s);
        t.barrel(from, from + dir * len, radius, Paint::DARK);
        for side in [-1.0, 1.0] {
            let out = Vec3::Z * side * 1.8 * radius;
            beam(
                &mut t,
                from + out,
                from + dir * 0.75 * len + out,
                radius,
                2.2 * radius,
                Paint::FRAME,
            );
        }
    }
    light(
        &mut t,
        v3(-0.06 * s, 0.365 * h, 0.0),
        v3(0.12 * s, 0.15, 0.06 * s),
    );
    Model::with_turret(b, t, v3(0.0, top, 0.0))
}

/// The signal mast: a trussed tower with a bank of flat receivers; each
/// tier adds a bank and widens the top.
pub fn signal_mast(s: f32, h: f32, tier: u8) -> Model {
    let mut b = MeshBuilder::new();
    platform(&mut b, s);
    let (foot, head) = (0.24 * s, 0.05 * s);
    let corner = |k: usize, w: f32, y: f32| {
        let a = (k as f32 + 0.5) / 4.0 * TAU;
        v3(a.cos() * w * 1.41, y, a.sin() * w * 1.41)
    };
    let floors = 3 + usize::from(tier);
    let at = |k: usize, f: usize| {
        let share = f as f32 / floors as f32;
        corner(
            k % 4,
            foot + (head - foot) * share,
            DECK + (h - DECK) * share,
        )
    };
    for k in 0..4 {
        beam(&mut b, at(k, 0), at(k, floors), 0.4, 0.4, Paint::PALE);
        for f in 0..floors {
            beam(
                &mut b,
                at(k + f % 2, f),
                at(k + 1 - f % 2, f + 1),
                0.22,
                0.22,
                Paint::FRAME,
            );
        }
    }
    for k in 0..usize::from(tier) {
        let y = h * (0.94 - 0.2 * k as f32);
        let half = (0.3 - 0.03 * k as f32) * s;
        let turn = Quat::from_rotation_y(k as f32 * 2.1);
        let mut panel = MeshBuilder::new();
        panel.module(
            v3(0.08 * s, -0.07 * h, -half),
            v3(0.13 * s, 0.07 * h, half),
            0.02 * s,
            if k == 0 { TEAM_M } else { PALE },
        );
        for z in [-0.6, 0.0, 0.6] {
            light(
                &mut panel,
                v3(0.135 * s, 0.0, z * half),
                v3(0.12, 0.07 * h, 0.3 * half),
            );
        }
        b.merge(&panel, Transform::from_xyz(0.0, y, 0.0).with_rotation(turn));
    }
    b.module(
        v3(-0.42 * s, DECK, -0.14 * s),
        v3(-0.26 * s, DECK + 2.6, 0.14 * s),
        0.4,
        PALE,
    );
    light(&mut b, v3(0.0, h + 0.5, 0.0), Vec3::splat(0.8));
    Model::body(b)
}

/// The site of the railway gun: its bogies and the first girders on a line
/// through two tall gantries.
pub fn gun_site(s: f32, h: f32) -> Model {
    let mut b = MeshBuilder::new();
    platform(&mut b, s);
    rails(&mut b, -0.5 * s, 0.5 * s, 0.0);
    let half = 0.3 * s;
    for x in [-0.3, 0.3] {
        arch_at(&mut b, x * s, 0.0, half, h - DECK, 0.05 * s, PALE);
    }
    for z in [-0.1, 0.1] {
        truss(
            &mut b,
            v3(-0.44 * s, h - 0.03 * s, z * s),
            v3(0.44 * s, h - 0.03 * s, z * s),
            v3(0.0, -0.05 * s, 0.0),
            10,
            0.02 * s,
        );
    }
    // The crane, holding the breech.
    b.module(
        v3(-0.08 * s, h - 0.09 * s, -0.12 * s),
        v3(0.08 * s, h - 0.01 * s, 0.12 * s),
        0.02 * s,
        TEAM_M,
    );
    let rail = DECK + 0.25;
    for z in [-0.04, 0.04] {
        beam(
            &mut b,
            v3(0.0, 0.62 * h, z * s),
            v3(0.0, h - 0.08 * s, z * s),
            0.2,
            0.2,
            Paint::DARK,
        );
    }
    b.module(
        v3(-0.1 * s, 0.5 * h, -0.06 * s),
        v3(0.1 * s, 0.64 * h, 0.06 * s),
        0.02 * s,
        PALE,
    );
    let w = 0.03 * s;
    for x in [-0.34, -0.2, 0.2, 0.34] {
        for z in [-1.0, 1.0] {
            wheel(
                &mut b,
                v3(x * s, rail + w, z * 0.06 * s),
                w,
                0.02 * s,
                Paint::FRAME,
            );
        }
    }
    for x in [-0.27, 0.27] {
        b.module(
            v3((x - 0.13) * s, rail + w, -0.05 * s),
            v3((x + 0.13) * s, rail + 3.0 * w, 0.05 * s),
            0.015 * s,
            FRAME,
        );
    }
    for z in [-0.06, 0.06] {
        beam(
            &mut b,
            v3(-0.38 * s, rail + 4.0 * w, z * s),
            v3(0.38 * s, rail + 4.0 * w, z * s),
            0.02 * s,
            0.04 * s,
            PALE,
        );
    }
    // Wheels on a site do not turn.
    b.freeze();
    // Parts that wait beside the line.
    for (x, z, paint) in [(-0.3, 0.41, PALE), (0.0, 0.41, TEAM_M), (0.3, -0.41, PALE)] {
        b.module(
            v3((x - 0.11) * s, DECK, (z - 0.06) * s),
            v3((x + 0.11) * s, DECK + 0.1 * s, (z + 0.06) * s),
            0.02 * s,
            paint,
        );
    }
    Model::body(b)
}
