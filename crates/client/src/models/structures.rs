//! Structure models, sized to each type's footprint `s` and height `h`,
//! on a plinth that reaches below the ground so slopes do not show under
//! them. Higher tiers add parts: more pistons, fins, towers and dishes.
//!
//! Extractors drill over their deposits, generators carry radial fins,
//! factories have bay doors facing +X, turrets turn on a ring, radars
//! hold up dishes, the shield generator has emitter pylons round an orb,
//! and the long-range gun has a long barrel on a turntable.

use bevy::prelude::*;
use sim::{Faction, StructureKind, StructureTypeId as S};

use super::mesh::{MeshBuilder, Paint, z_to_y};
use super::{Model, fin, plate, post, v2, v3};

/// How far plinths reach below the ground.
pub const PLINTH_DEPTH_M: f32 = 4.0;

fn block(b: &mut MeshBuilder, lo: Vec3, hi: Vec3, paint: Paint) {
    b.block(lo, hi, paint);
}

/// A plinth `w` wide and deep, from below ground to `top`.
fn plinth(b: &mut MeshBuilder, w: f32, top: f32) {
    let half = w * 0.5;
    block(
        b,
        v3(-half, -PLINTH_DEPTH_M, -half),
        v3(half, top, half),
        Paint::DETAIL.scaled(0.12).shaded(0.8),
    );
}

/// An octagonal plinth `w` across.
fn round_plinth(b: &mut MeshBuilder, w: f32, top: f32) {
    b.cylinder(
        Transform::from_rotation(z_to_y()),
        w * 0.5 / (std::f32::consts::PI / 8.0).cos(),
        -PLINTH_DEPTH_M,
        top,
        1.0,
        8,
        Paint::DETAIL.scaled(0.12).shaded(0.8),
    );
}

/// Lights at the four corners of a square `w` across, at height `y`.
fn corner_lights(b: &mut MeshBuilder, w: f32, y: f32, size: f32) {
    let c = w * 0.5 - size;
    for (x, z) in [(c, c), (-c, c), (c, -c), (-c, -c)] {
        b.cuboid(
            Transform::from_xyz(x, y, z),
            Vec3::splat(size),
            Paint::LIGHT,
        );
    }
}

fn mass_extractor(s: f32, h: f32, tier: u8) -> Model {
    let mut b = MeshBuilder::new();
    round_plinth(&mut b, s * 0.95, 0.8);
    // The drill housing, with pistons round it.
    post(
        &mut b,
        0.0,
        0.0,
        0.8,
        h * 0.7,
        s * 0.2,
        0.8,
        8,
        Paint::STRIPE.scaled(0.15),
    );
    post(&mut b, 0.0, 0.0, h * 0.7, h, s * 0.12, 0.6, 8, Paint::DARK);
    let pistons = 2 + 2 * u32::from(tier);
    for k in 0..pistons {
        let a = k as f32 / pistons as f32 * std::f32::consts::TAU;
        let (x, z) = (a.cos() * s * 0.32, a.sin() * s * 0.32);
        post(&mut b, x, z, 0.8, h * 0.55, s * 0.05, 1.0, 6, Paint::DARK);
        post(
            &mut b,
            x,
            z,
            h * 0.55,
            h * 0.62,
            s * 0.065,
            1.0,
            6,
            Paint::HULL,
        );
    }
    // A glowing ring of mass at the base.
    post(&mut b, 0.0, 0.0, 0.8, 1.3, s * 0.27, 1.0, 12, Paint::LIGHT);
    Model::body(b)
}

fn energy_generator(s: f32, h: f32, tier: u8) -> Model {
    let mut b = MeshBuilder::new();
    round_plinth(&mut b, s * 0.95, 1.0);
    post(
        &mut b,
        0.0,
        0.0,
        1.0,
        h * 0.85,
        s * 0.18,
        0.85,
        10,
        Paint::HULL.scaled(0.15),
    );
    // Radial cooling fins, more by tier.
    let fins = 4 + 2 * u32::from(tier);
    for k in 0..fins {
        let a = k as f32 / fins as f32 * std::f32::consts::TAU;
        let side = [
            v2(s * 0.12, 1.0),
            v2(s * 0.44, 1.0),
            v2(s * 0.3, h * 0.7),
            v2(s * 0.12, h * 0.8),
        ];
        let xf = Transform::from_rotation(Quat::from_rotation_y(a));
        b.wedge(xf, &side, s * 0.035, Paint::STRIPE.scaled(0.12));
    }
    // A glowing crown.
    post(
        &mut b,
        0.0,
        0.0,
        h * 0.85,
        h,
        s * 0.12,
        0.7,
        10,
        Paint::LIGHT,
    );
    Model::body(b)
}

fn storage(s: f32, h: f32, energy: bool) -> Model {
    let mut b = MeshBuilder::new();
    plinth(&mut b, s * 0.95, 0.8);
    if energy {
        // A drum with glowing bands.
        post(
            &mut b,
            0.0,
            0.0,
            0.8,
            h,
            s * 0.38,
            0.92,
            12,
            Paint::HULL.scaled(0.15),
        );
        for y in [0.35, 0.7] {
            post(
                &mut b,
                0.0,
                0.0,
                h * y,
                h * y + 0.8,
                s * 0.39,
                1.0,
                12,
                Paint::LIGHT,
            );
        }
    } else {
        // A squat ribbed bunker with a team band.
        block(
            &mut b,
            v3(-s * 0.4, 0.8, -s * 0.4),
            v3(s * 0.4, h * 0.8, s * 0.4),
            Paint::TREAD.scaled(0.3).shaded(4.0),
        );
        block(
            &mut b,
            v3(-s * 0.42, h * 0.5, -s * 0.42),
            v3(s * 0.42, h * 0.62, s * 0.42),
            Paint::TRIM,
        );
        block(
            &mut b,
            v3(-s * 0.3, h * 0.8, -s * 0.3),
            v3(s * 0.3, h, s * 0.3),
            Paint::HULL.scaled(0.15),
        );
        corner_lights(&mut b, s * 0.82, h * 0.82, 0.7);
    }
    Model::body(b)
}

fn land_factory(s: f32, h: f32, tier: u8) -> Model {
    let mut b = MeshBuilder::new();
    plinth(&mut b, s * 0.96, 0.8);
    let (x0, x1) = (-s * 0.42, s * 0.42);
    let w = s * 0.7;
    // The hall: a sloped roof rising from the bay door at the front.
    let side = [
        v2(x0, 0.8),
        v2(x1, 0.8),
        v2(x1, h * 0.7),
        v2(x1 - s * 0.15, h),
        v2(x0, h),
    ];
    fin(&mut b, &side, 0.0, w, Paint::HULL.scaled(0.12));
    // The bay door and its frame.
    block(
        &mut b,
        v3(x1 - 0.5, 0.8, -w * 0.32),
        v3(x1 + 0.3, h * 0.6, w * 0.32),
        Paint::TREAD.scaled(0.25).shaded(3.0),
    );
    block(
        &mut b,
        v3(x1 - 0.4, h * 0.6, -w * 0.38),
        v3(x1 + 0.4, h * 0.68, w * 0.38),
        Paint::TRIM,
    );
    // Roof vents and a team band along each side.
    for z in [-w * 0.22, w * 0.22] {
        block(
            &mut b,
            v3(x0 + s * 0.1, h - 0.2, z - s * 0.06),
            v3(x0 + s * 0.45, h + 1.2, z + s * 0.06),
            Paint::DETAIL.scaled(0.3),
        );
    }
    for sz in [-1.0, 1.0] {
        block(
            &mut b,
            v3(x0 + 1.0, h * 0.45, sz * w * 0.5 - 0.3),
            v3(x1 - 2.0, h * 0.55, sz * w * 0.5 + 0.3),
            Paint::TRIM,
        );
    }
    // Side towers by tier.
    for k in 0..tier {
        let x = x0 + s * 0.1 + k as f32 * s * 0.22;
        for sz in [-1.0, 1.0] {
            let z = sz * (w * 0.5 + s * 0.07);
            block(
                &mut b,
                v3(x, 0.8, z - s * 0.06),
                v3(x + s * 0.14, h * (0.65 + 0.1 * k as f32), z + s * 0.06),
                Paint::STRIPE.scaled(0.2),
            );
            b.cuboid(
                Transform::from_xyz(x + s * 0.07, h * (0.65 + 0.1 * k as f32), z),
                Vec3::splat(0.8),
                Paint::LIGHT,
            );
        }
    }
    // A loading apron in front of the door.
    plate(
        &mut b,
        &[
            v2(x1, -w * 0.3),
            v2(s * 0.48, -w * 0.3),
            v2(s * 0.48, w * 0.3),
            v2(x1, w * 0.3),
        ],
        0.85,
        0.2,
        Paint::STRIPE.scaled(0.3),
    );
    Model::body(b)
}

fn air_factory(s: f32, h: f32, tier: u8) -> Model {
    let mut b = MeshBuilder::new();
    plinth(&mut b, s * 0.96, 0.8);
    // A low hangar with a landing pad on its roof.
    let half = s * 0.4;
    block(
        &mut b,
        v3(-half, 0.8, -half),
        v3(half * 0.6, h * 0.6, half),
        Paint::HULL.scaled(0.12),
    );
    block(
        &mut b,
        v3(half * 0.6 - 0.4, 0.8, -half * 0.6),
        v3(half * 0.6 + 0.3, h * 0.5, half * 0.6),
        Paint::TREAD.scaled(0.25).shaded(3.0),
    );
    let pad = h * 0.6;
    b.cylinder(
        Transform::from_xyz(-half * 0.2, 0.0, 0.0).with_rotation(z_to_y()),
        half * 0.75,
        pad,
        pad + 0.6,
        1.0,
        12,
        Paint::TRIM,
    );
    b.cylinder(
        Transform::from_xyz(-half * 0.2, 0.0, 0.0).with_rotation(z_to_y()),
        half * 0.55,
        pad + 0.6,
        pad + 0.7,
        1.0,
        12,
        Paint::DARK,
    );
    for k in 0..8 {
        let a = k as f32 / 8.0 * std::f32::consts::TAU;
        let (x, z) = (-half * 0.2 + a.cos() * half * 0.68, a.sin() * half * 0.68);
        b.cuboid(
            Transform::from_xyz(x, pad + 0.8, z),
            Vec3::splat(0.6),
            Paint::LIGHT,
        );
    }
    // A control tower, taller by tier.
    let top = h * (0.85 + 0.1 * f32::from(tier));
    block(
        &mut b,
        v3(half * 0.6, 0.8, half * 0.55),
        v3(half * 0.95, top, half * 0.95),
        Paint::STRIPE.scaled(0.2),
    );
    block(
        &mut b,
        v3(half * 0.55, top - 2.0, half * 0.5),
        v3(half * 1.0, top - 0.6, half * 1.0),
        Paint::GLASS,
    );
    post(
        &mut b,
        half * 0.78,
        half * 0.75,
        top,
        top + 4.0,
        0.25,
        1.0,
        6,
        Paint::DARK,
    );
    Model::body(b)
}

/// A turret on a plinth: a point defence gun, or anti-air barrels or
/// missiles.
fn turret(s: f32, h: f32, tier: u8, anti_air: bool) -> Model {
    let mut b = MeshBuilder::new();
    round_plinth(&mut b, s * 0.9, 1.0);
    post(
        &mut b,
        0.0,
        0.0,
        1.0,
        h * 0.5,
        s * 0.28,
        0.85,
        8,
        Paint::STRIPE.scaled(0.15),
    );
    let mut t = MeshBuilder::new();
    let r = s * 0.3;
    t.cylinder(
        Transform::from_rotation(z_to_y()),
        r,
        0.0,
        h * 0.25,
        0.8,
        8,
        Paint::HULL.scaled(0.2),
    );
    if anti_air {
        if tier >= 2 {
            // Missile boxes on both sides.
            for sz in [-1.0, 1.0] {
                let xf = Transform::from_xyz(0.0, h * 0.25, sz * r * 1.1)
                    .with_rotation(Quat::from_rotation_z(0.6));
                t.cuboid(xf, v3(r * 1.4, r * 0.7, r * 0.6), Paint::DETAIL.scaled(0.3));
                t.cuboid(
                    xf * Transform::from_xyz(r * 0.7, 0.0, 0.0),
                    v3(0.2, r * 0.6, r * 0.5),
                    Paint::TRIM,
                );
            }
        } else {
            for sz in [-1.0, 1.0] {
                let from = v3(0.0, h * 0.18, sz * r * 0.35);
                let dir = v3(0.55, 0.83, 0.0);
                t.barrel(from, from + dir * s * 0.55, s * 0.035, Paint::DARK);
            }
        }
    } else {
        let len = s * (0.4 + 0.1 * f32::from(tier));
        let guns: &[f32] = if tier >= 2 { &[-0.25, 0.25] } else { &[0.0] };
        for &z in guns {
            let from = v3(r * 0.5, h * 0.14, z * r);
            t.barrel(from, from + Vec3::X * len, s * 0.04, Paint::DARK);
            t.barrel(
                from + Vec3::X * (len - 1.0),
                from + Vec3::X * (len + 0.2),
                s * 0.06,
                Paint::DARK,
            );
        }
        block(
            &mut t,
            v3(-r * 0.9, h * 0.05, -r * 0.6),
            v3(r * 0.2, h * 0.22, r * 0.6),
            Paint::TRIM,
        );
    }
    t.cuboid(
        Transform::from_xyz(-r * 0.3, h * 0.26, 0.0),
        Vec3::splat(0.6),
        Paint::LIGHT,
    );
    Model::with_turret(b, t, v3(0.0, h * 0.5, 0.0))
}

fn radar(s: f32, h: f32, tier: u8) -> Model {
    let mut b = MeshBuilder::new();
    round_plinth(&mut b, s * 0.8, 0.8);
    // A lattice mast: three legs and cross braces.
    let top = h * 0.8;
    let legs: Vec<Vec3> = (0..3)
        .map(|k| {
            let a = k as f32 / 3.0 * std::f32::consts::TAU;
            v3(a.cos() * s * 0.3, 0.8, a.sin() * s * 0.3)
        })
        .collect();
    let apex = v3(0.0, top, 0.0);
    for (k, &l) in legs.iter().enumerate() {
        b.barrel(l, apex, s * 0.03, Paint::DARK);
        let m = legs[(k + 1) % 3];
        for f in [0.3, 0.6] {
            b.barrel(l.lerp(apex, f), m.lerp(apex, f), s * 0.02, Paint::HULL);
        }
    }
    // Dishes: one, two or three, larger by tier.
    let dish = s * (0.28 + 0.05 * f32::from(tier));
    for k in 0..tier {
        let y = top - k as f32 * h * 0.18;
        let a = k as f32 * 2.1;
        let xf = Transform::from_xyz(0.0, y, 0.0)
            .with_rotation(Quat::from_rotation_y(a) * Quat::from_rotation_z(-1.0) * z_to_y());
        b.cylinder(
            xf,
            dish * (1.0 - 0.2 * k as f32),
            -0.3,
            0.5,
            0.5,
            12,
            Paint::STRIPE.scaled(0.2),
        );
    }
    b.cuboid(
        Transform::from_xyz(0.0, top + 1.0, 0.0),
        Vec3::splat(1.0),
        Paint::LIGHT,
    );
    Model::body(b)
}

fn shield(s: f32, h: f32) -> Model {
    let mut b = MeshBuilder::new();
    round_plinth(&mut b, s * 0.95, 1.0);
    post(
        &mut b,
        0.0,
        0.0,
        1.0,
        h * 0.35,
        s * 0.32,
        0.8,
        10,
        Paint::HULL.scaled(0.15),
    );
    // Emitter pylons leaning in towards an orb.
    let orb = v3(0.0, h * 0.75, 0.0);
    for k in 0..4 {
        let a = (k as f32 + 0.5) / 4.0 * std::f32::consts::TAU;
        let foot = v3(a.cos() * s * 0.4, 1.0, a.sin() * s * 0.4);
        let head = v3(a.cos() * s * 0.2, h * 0.85, a.sin() * s * 0.2);
        b.barrel(foot, head, s * 0.05, Paint::STRIPE.scaled(0.2));
        b.cuboid(
            Transform::from_translation(head),
            Vec3::splat(s * 0.07),
            Paint::LIGHT,
        );
    }
    post(
        &mut b,
        0.0,
        0.0,
        h * 0.35,
        orb.y - s * 0.1,
        s * 0.06,
        1.0,
        8,
        Paint::DARK,
    );
    b.cylinder(
        Transform::from_translation(orb).with_rotation(z_to_y()),
        s * 0.15,
        -s * 0.15,
        s * 0.15,
        0.3,
        10,
        Paint::LIGHT,
    );
    Model::body(b)
}

fn artillery(s: f32, h: f32) -> Model {
    let mut b = MeshBuilder::new();
    round_plinth(&mut b, s * 0.95, 1.2);
    post(
        &mut b,
        0.0,
        0.0,
        1.2,
        h * 0.25,
        s * 0.42,
        0.95,
        12,
        Paint::DETAIL.scaled(0.15),
    );
    // The gun turns on its turntable: a housing and a long raised barrel
    // with recoil cylinders.
    let mut t = MeshBuilder::new();
    let side = [
        v2(-s * 0.3, 0.0),
        v2(s * 0.2, 0.0),
        v2(s * 0.28, h * 0.3),
        v2(-s * 0.1, h * 0.45),
        v2(-s * 0.3, h * 0.4),
    ];
    fin(&mut t, &side, 0.0, s * 0.42, Paint::STRIPE.scaled(0.12));
    let elev = 0.42f32;
    let dir = v3(elev.cos(), elev.sin(), 0.0);
    let from = v3(s * 0.05, h * 0.3, 0.0);
    t.barrel(from, from + dir * s * 1.15, s * 0.045, Paint::DARK);
    t.barrel(
        from,
        from + dir * s * 0.35,
        s * 0.08,
        Paint::DARK.shaded(1.5),
    );
    let muzzle = from + dir * s * 1.15;
    t.barrel(muzzle - dir * s * 0.06, muzzle, s * 0.065, Paint::DARK);
    for sz in [-1.0, 1.0] {
        let f = from + v3(0.0, -1.0, sz * s * 0.1);
        t.barrel(f, f + dir * s * 0.45, s * 0.03, Paint::HULL);
    }
    t.cuboid(
        Transform::from_xyz(-s * 0.2, h * 0.43, 0.0),
        Vec3::splat(1.0),
        Paint::LIGHT,
    );
    Model::with_turret(b, t, v3(0.0, h * 0.25, 0.0))
}

/// The model for a structure type.
pub fn structure_model(t: S) -> Model {
    let def = t.def();
    let (s, h, tier) = (def.size_m(), def.height, def.tier);
    match def.kind {
        StructureKind::Block => {
            let mut b = MeshBuilder::new();
            block(
                &mut b,
                v3(-0.5, 0.0, -0.5),
                v3(0.5, 1.0, 0.5),
                Paint::HULL.scaled(1.0),
            );
            Model::body(b)
        }
        StructureKind::MassExtractor => mass_extractor(s, h, tier),
        StructureKind::EnergyGenerator => energy_generator(s, h, tier),
        // A placeholder for tier 4 sites: the mass store at their size.
        StructureKind::MassStorage | StructureKind::Assembly => storage(s, h, false),
        StructureKind::EnergyStorage => storage(s, h, true),
        StructureKind::LandFactory if def.faction == Some(Faction::Lattice) => {
            let mut m = super::lattice::factory(s * 0.5);
            plinth(&mut m.body, s, 0.0);
            m
        }
        StructureKind::LandFactory => land_factory(s, h, tier),
        StructureKind::Nest => {
            let mut m = super::brood::nest(s * 0.5);
            plinth(&mut m.body, s, 0.0);
            m
        }
        StructureKind::AirFactory => air_factory(s, h, tier),
        StructureKind::Turret => {
            let anti_air = def
                .weapons
                .iter()
                .all(|w| !w.targets.hits(sim::Layer::Land));
            turret(s, h, tier, anti_air)
        }
        StructureKind::Radar => radar(s, h, tier),
        StructureKind::Shield => shield(s, h),
        StructureKind::Artillery => artillery(s, h),
        // Placeholders, until Lattice has models of its own.
        StructureKind::RailHub => storage(s, h, false),
        StructureKind::RailJunction => storage(s, h, true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim::STRUCTURE_TYPES;

    const VERTEX_BUDGET: usize = 3_000;

    #[test]
    fn every_structure_fits_its_footprint_and_budget() {
        for k in 1..STRUCTURE_TYPES.len() {
            let t = S(k as u8);
            let def = t.def();
            let m = structure_model(t);
            let (lo, hi) = m.bounds();
            let s = def.size_m();
            let n = m.vertex_count();
            // Few factories of the new factions are on screen at once.
            let new = matches!(def.faction, Some(Faction::Brood | Faction::Lattice));
            let budget = if new && def.kind.is_factory() {
                6_000
            } else {
                VERTEX_BUDGET
            };
            assert!(n > 0 && n <= budget, "{}: {n} vertices", def.name);
            assert!(
                lo.z >= -s * 0.55 && hi.z <= s * 0.55,
                "{} is {} wide",
                def.name,
                hi.z - lo.z
            );
            // Barrels may overhang the footprint along +X.
            let reach = match def.kind {
                StructureKind::Artillery => 1.2 * s,
                StructureKind::Turret => 0.8 * s,
                _ => 0.6 * s,
            };
            assert!(
                lo.x >= -s * 0.55 && hi.x <= reach,
                "{} spans x {}..{}",
                def.name,
                lo.x,
                hi.x
            );
            assert!(
                (lo.y + PLINTH_DEPTH_M).abs() < 1e-3,
                "{} plinth at {}",
                def.name,
                lo.y
            );
            // The long-range gun's raised barrel stands above everything else.
            let tall = if def.kind == StructureKind::Artillery {
                def.height + s
            } else {
                def.height * 1.6 + 4.0
            };
            assert!(hi.y <= tall, "{} is {} tall", def.name, hi.y);
        }
    }

    #[test]
    fn turrets_turn_and_other_buildings_do_not() {
        for k in 1..STRUCTURE_TYPES.len() {
            let t = S(k as u8);
            let def = t.def();
            let turns = matches!(def.kind, StructureKind::Turret | StructureKind::Artillery);
            assert_eq!(structure_model(t).turret.is_some(), turns, "{}", def.name);
        }
    }
}
