//! Brood's structures, all but the nest: six-sided works of the same cell
//! as its machines. The second tier of each adds cells to the first.
//! `s` is the side of the footprint and `h` the type's height, in metres.

use std::f32::consts::{FRAC_PI_6, TAU};

use bevy::prelude::*;

use super::super::mesh::{MeshBuilder, Paint};
use super::super::structures::PLINTH_DEPTH_M;
use super::super::{Model, v3};
use super::{axle, core, drum, round};

const ARMOUR: Paint = Paint::BRONZE.scaled(0.12);
const IRON: Paint = Paint::IRON.scaled(0.15);
const LIGHT: Paint = Paint::LIGHT.glowing(1.5);

/// Height of the foundation above the ground.
const BASE: f32 = 0.8;

/// A six-sided foundation that reaches below the ground.
fn foundation(b: &mut MeshBuilder, s: f32) {
    let w = 0.54 * s;
    drum(
        b,
        Vec3::ZERO,
        &[(-PLINTH_DEPTH_M, w), (0.45, w), (BASE, 0.94 * w)],
        0.0,
        IRON,
    );
}

/// A cell `w` in radius from `y0` to `y1`, lit under its lid, with a core.
fn cell(b: &mut MeshBuilder, at: Vec3, w: f32, y0: f32, y1: f32, lit: f32) {
    let y = |f: f32| y0 + (y1 - y0) * f;
    drum(b, at, &[(y(0.0), 0.86 * w), (y(0.36), w)], 0.0, IRON);
    drum(
        b,
        at,
        &[(y(0.36), 0.88 * w), (y(0.46), 0.88 * w)],
        0.0,
        LIGHT,
    );
    drum(
        b,
        at,
        &[(y(0.46), w), (y(0.78), w), (y(1.0), 0.66 * w)],
        0.0,
        ARMOUR,
    );
    if lit > 0.0 {
        core(b, at + Vec3::Y * y1, lit, 0.0);
    }
}

/// The siphon: a derrick of three straight legs over a drill, with a ring
/// of light round the bore. The second tier has six legs and three pumps,
/// and the third has six tall pumps between the legs.
pub fn siphon(s: f32, h: f32, tier: u8) -> Model {
    let mut b = MeshBuilder::new();
    foundation(&mut b, s);
    let at = |y: f32, w: f32| (y, w * s);
    drum(
        &mut b,
        Vec3::ZERO,
        &[at(BASE, 0.26), at(1.5, 0.2)],
        0.0,
        LIGHT,
    );
    drum(
        &mut b,
        Vec3::ZERO,
        &[at(BASE, 0.12), at(0.8 * h, 0.07)],
        0.0,
        Paint::STEEL,
    );
    let n = 3 * usize::from(tier.min(2));
    for k in 0..n {
        let dir = round(k as f32 / n as f32 * TAU);
        let foot = dir * 0.42 * s + Vec3::Y * BASE;
        let head = dir * 0.13 * s + Vec3::Y * 0.74 * h;
        b.beam(foot, head, Vec2::new(0.09, 0.12) * s, 0.7, ARMOUR);
        // A ram beside each leg drives the drill.
        let inner = dir * 0.26 * s + Vec3::Y * BASE;
        b.beam(
            inner,
            head - Vec3::Y * 0.1 * h,
            Vec2::splat(0.04 * s),
            1.0,
            Paint::STEEL,
        );
        b.block(
            foot - v3(0.07 * s, 0.1, 0.07 * s),
            foot + v3(0.07 * s, 0.7, 0.07 * s),
            IRON,
        );
    }
    cell(&mut b, Vec3::ZERO, 0.2 * s, 0.68 * h, h, 0.07 * s);
    let (pumps, high) = match tier {
        1 => (0, 0.0),
        2 => (3, 0.42),
        _ => (6, 0.6),
    };
    for k in 0..pumps {
        let turn = k as f32 / pumps as f32 + 1.0 / 12.0;
        let at = round(turn * TAU) * 0.35 * s;
        cell(&mut b, at, 0.11 * s, BASE, high * h, 0.035 * s);
    }
    Model::body(b)
}

/// The power cell: one tall cell with an open core between cooling fins;
/// at the second tier, a honeycomb of seven.
pub fn power_cell(s: f32, h: f32, tier: u8) -> Model {
    let mut b = MeshBuilder::new();
    foundation(&mut b, s);
    if tier < 2 {
        cell(&mut b, Vec3::ZERO, 0.3 * s, BASE, 0.8 * h, 0.13 * s);
    } else {
        cell(&mut b, Vec3::ZERO, 0.17 * s, BASE, h * 0.92, 0.08 * s);
    }
    for k in 0..6 {
        let dir = round((k as f32 + 0.5) / 6.0 * TAU);
        if tier >= 2 {
            let high = if k % 2 == 0 { 0.72 } else { 0.58 };
            cell(&mut b, dir * 0.31 * s, 0.165 * s, BASE, high * h, 0.06 * s);
        } else {
            // A fin on each side, with a steel edge.
            let foot = dir * 0.36 * s + Vec3::Y * BASE;
            let head = dir * 0.29 * s + Vec3::Y * 0.92 * h;
            b.beam(foot, head, Vec2::new(0.05, 0.16) * s, 0.7, IRON);
        }
    }
    Model::body(b)
}

/// The mass vat: three open tanks of steel round a pump.
pub fn mass_vat(s: f32, h: f32) -> Model {
    let mut b = MeshBuilder::new();
    foundation(&mut b, s);
    for k in 0..3 {
        let at = round((k as f32 + 0.5) / 3.0 * TAU) * 0.27 * s;
        let w = 0.2 * s;
        drum(
            &mut b,
            at,
            &[
                (BASE, 0.9 * w),
                (0.3 * h, w),
                (0.72 * h, w),
                (0.8 * h, 0.9 * w),
            ],
            0.0,
            ARMOUR,
        );
        // What it holds, heaped over the rim.
        drum(
            &mut b,
            at,
            &[(0.8 * h, 0.74 * w), (0.92 * h, 0.3 * w)],
            0.3,
            Paint::STEEL.shaded(1.6),
        );
        let pipe = at * 0.5 + Vec3::Y * 0.6 * h;
        b.beam(pipe, Vec3::Y * 0.66 * h, Vec2::splat(0.06 * s), 1.0, IRON);
    }
    drum(
        &mut b,
        Vec3::ZERO,
        &[(BASE, 0.12 * s), (0.86 * h, 0.09 * s)],
        FRAC_PI_6,
        IRON,
    );
    core(&mut b, Vec3::Y * 0.86 * h, 0.05 * s, FRAC_PI_6);
    Model::body(b)
}

/// The energy vat: a stack of plates with light between them, braced by
/// six posts.
pub fn energy_vat(s: f32, h: f32) -> Model {
    let mut b = MeshBuilder::new();
    foundation(&mut b, s);
    let floors = 4;
    let rise = (0.86 * h - BASE) / floors as f32;
    for k in 0..floors {
        let y = BASE + rise * k as f32;
        let w = (0.36 - 0.025 * k as f32) * s;
        drum(
            &mut b,
            Vec3::ZERO,
            &[(y, 0.86 * w), (y + 0.4 * rise, 0.86 * w)],
            0.0,
            LIGHT,
        );
        drum(
            &mut b,
            Vec3::ZERO,
            &[(y + 0.4 * rise, w), (y + rise, 0.94 * w)],
            0.0,
            ARMOUR,
        );
    }
    for k in 0..6 {
        let dir = round(k as f32 / 6.0 * TAU);
        b.beam(
            dir * 0.42 * s + Vec3::Y * BASE,
            dir * 0.32 * s + Vec3::Y * 0.94 * h,
            Vec2::splat(0.06 * s),
            0.8,
            IRON,
        );
    }
    core(&mut b, Vec3::Y * 0.86 * h, 0.12 * s, 0.0);
    Model::body(b)
}

/// The pedestal of a turret: a cell with a bracing leg on each side.
fn pedestal(s: f32, h: f32, tier: u8) -> MeshBuilder {
    let mut b = MeshBuilder::new();
    foundation(&mut b, s);
    cell(&mut b, Vec3::ZERO, 0.25 * s, BASE, 0.5 * h, 0.0);
    for k in 0..6 {
        let dir = round((k as f32 + 0.5) / 6.0 * TAU);
        if tier >= 2 {
            cell(&mut b, dir * 0.36 * s, 0.12 * s, BASE, 0.34 * h, 0.04 * s);
            continue;
        }
        let knee = dir * 0.36 * s + Vec3::Y * 0.34 * h;
        b.beam(
            dir * 0.18 * s + Vec3::Y * 0.36 * h,
            knee,
            Vec2::new(0.07, 0.09) * s,
            0.9,
            ARMOUR,
        );
        b.beam(
            knee,
            dir * 0.44 * s + Vec3::Y * BASE,
            Vec2::new(0.06, 0.08) * s,
            0.7,
            Paint::STEEL,
        );
    }
    b
}

/// The spine turret: a gun in an armoured block; at the second tier, two
/// heavier ones.
pub fn spine_turret(s: f32, h: f32, tier: u8) -> Model {
    let b = pedestal(s, h, tier);
    let mut t = MeshBuilder::new();
    drum(
        &mut t,
        Vec3::ZERO,
        &[(-0.3, 0.2 * s), (0.06 * h, 0.2 * s)],
        0.0,
        IRON,
    );
    let y = 0.17 * h;
    t.beam(
        v3(-0.27 * s, y, 0.0),
        v3(0.17 * s, y, 0.0),
        Vec2::new(0.32 * s, 0.22 * h),
        0.8,
        ARMOUR,
    );
    let guns: &[f32] = if tier >= 2 { &[-0.09, 0.09] } else { &[0.0] };
    let (len, w) = if tier >= 2 { (0.6, 0.04) } else { (0.5, 0.034) };
    for &z in guns {
        let from = v3(0.1 * s, y, z * s);
        let tip = from + Vec3::X * len * s;
        t.barrel(from, tip, w * s, Paint::STEEL.shaded(0.5));
        t.barrel(from, from.lerp(tip, 0.4), 1.5 * w * s, IRON);
        t.barrel(from.lerp(tip, 0.9), tip, 1.35 * w * s, IRON);
    }
    core(&mut t, v3(-0.12 * s, y + 0.1 * h, 0.0), 0.05 * s, 0.0);
    Model::with_turret(b, t, v3(0.0, 0.5 * h, 0.0))
}

/// The needle turret: six thin barrels in two banks, raised at the sky.
pub fn needle_turret(s: f32, h: f32) -> Model {
    let b = pedestal(s, h, 1);
    let mut t = MeshBuilder::new();
    drum(
        &mut t,
        Vec3::ZERO,
        &[(-0.3, 0.17 * s), (0.18 * h, 0.13 * s)],
        0.0,
        IRON,
    );
    let hub = Vec3::Y * 0.2 * h;
    axle(&mut t, hub, Vec3::Z, 0.09 * s, 0.4 * s, Paint::STEEL);
    let dir = v3(0.6, 0.8, 0.0);
    let up = v3(-0.8, 0.6, 0.0);
    for side in [-1.0, 1.0] {
        let bank = hub + Vec3::Z * side * 0.17 * s;
        t.beam(
            bank - dir * 0.12 * s,
            bank + dir * 0.14 * s,
            Vec2::new(0.13, 0.26) * s,
            0.9,
            ARMOUR,
        );
        for k in [-1.0, 0.0, 1.0] {
            let from = bank + up * 0.08 * k * s;
            t.barrel(
                from,
                from + dir * 0.52 * s,
                0.02 * s,
                Paint::STEEL.shaded(0.6),
            );
        }
    }
    core(&mut t, Vec3::Y * 0.29 * h, 0.045 * s, 0.0);
    Model::with_turret(b, t, v3(0.0, 0.5 * h, 0.0))
}

/// The feeler: a mast of straight beams that carries three six-sided
/// receivers.
pub fn feeler(s: f32, h: f32) -> Model {
    let mut b = MeshBuilder::new();
    foundation(&mut b, s);
    cell(&mut b, Vec3::ZERO, 0.24 * s, BASE, 0.24 * h, 0.0);
    let top = Vec3::Y * h;
    drum(
        &mut b,
        Vec3::ZERO,
        &[(0.24 * h, 0.07 * s), (h, 0.035 * s)],
        0.0,
        Paint::STEEL,
    );
    for k in 0..3 {
        let dir = round(k as f32 / 3.0 * TAU);
        b.beam(
            dir * 0.42 * s + Vec3::Y * BASE,
            Vec3::Y * 0.56 * h,
            Vec2::splat(0.06 * s),
            0.6,
            ARMOUR,
        );
        // An arm out and up, and a flat receiver that faces outward.
        let y = (0.6 + 0.12 * k as f32) * h;
        let end = dir * 0.3 * s + Vec3::Y * (y + 0.1 * h);
        b.beam(Vec3::Y * y, end, Vec2::splat(0.05 * s), 0.8, IRON);
        let face = (dir + Vec3::Y * 0.5).normalize();
        b.barrel(
            end - face * 0.02 * s,
            end + face * 0.03 * s,
            0.14 * s,
            ARMOUR,
        );
        b.barrel(
            end + face * 0.03 * s,
            end + face * 0.05 * s,
            0.08 * s,
            LIGHT,
        );
    }
    core(&mut b, top, 0.05 * s, 0.0);
    Model::body(b)
}
