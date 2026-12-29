//! Lattice's track and the wagons that run on it. A length of track is one
//! mesh, laid end to end along each link of the network.

use bevy::prelude::*;

use super::super::mesh::{MeshBuilder, Paint};
use super::super::units::{beam, wheel};
use super::super::v3;
use super::TEAM;

/// Length of one piece of track.
pub const PIECE_M: f32 = 10.0;
/// Length of a short piece, for links with less room than one piece.
pub const SHORT_M: f32 = 2.5;
/// Distance between the rails.
pub const GAUGE_M: f32 = 3.2;
/// Height of the top of the rails above the ground.
pub const RAIL_TOP_M: f32 = 0.85;
/// Length of an engine or a wagon. Riders are 5 m apart on the rails, so
/// each is a little shorter than that.
pub const WAGON_M: f32 = 4.7;
/// Height of a wagon's deck above the ground.
const DECK_M: f32 = 2.2;
/// Parts kept in the low-detail track: the bed, the rails, and the strip.
pub const FAR_PARTS: usize = 4;

/// How a piece of track is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TrackLook {
    /// Linked to a hub: a strip of light runs between the rails.
    Linked,
    /// Cut off: the strip is dark and the rails are dull.
    CutOff,
}

/// A piece of track `long` metres along X, centred on the origin. It reaches a metre
/// into the ground, so a dip under it does not show.
pub fn track(look: TrackLook, long: f32) -> MeshBuilder {
    let mut b = MeshBuilder::new();
    let half = long * 0.5;
    let linked = look == TrackLook::Linked;
    // The bed: pale slabs with a gap between them.
    b.prism(
        Transform::from_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)),
        &super::super::mesh::Prism {
            profile: &[
                Vec2::new(-3.0, -1.0),
                Vec2::new(3.0, -1.0),
                Vec2::new(2.5, 0.25),
                Vec2::new(-2.5, 0.25),
            ],
            z0: -half,
            z1: half,
            taper: 1.0,
        },
        Paint::FRAME.scaled(0.15).shaded(0.7),
    );
    // Slab sleepers.
    let n = (long / SHORT_M).round() as usize;
    for k in 0..n {
        let x = -half + (k as f32 + 0.5) * long / n as f32;
        b.block(
            v3(x - 0.55, 0.2, -2.3),
            v3(x + 0.55, 0.5, 2.3),
            Paint::PALE
                .scaled(0.15)
                .shaded(if linked { 0.75 } else { 0.4 }),
        );
    }
    let steel = Paint::STEEL.shaded(if linked { 2.0 } else { 0.6 });
    for s in [-0.5, 0.5] {
        let z = s * GAUGE_M;
        b.block(
            v3(-half, 0.45, z - 0.14),
            v3(half, RAIL_TOP_M, z + 0.14),
            steel,
        );
    }
    // The strip that carries power, lit while the line is linked.
    let strip = if linked {
        Paint::LIGHT.glowing(0.9)
    } else {
        Paint::DARK
    };
    b.block(v3(-half, 0.3, -0.16), v3(half, 0.56, 0.16), strip);
    b
}

/// The bogies and deck that an engine and a wagon share.
fn chassis() -> MeshBuilder {
    let mut b = MeshBuilder::new();
    let half = WAGON_M * 0.5;
    let wr = 0.5;
    for x in [-1.3, 1.3] {
        for s in [-0.5, 0.5] {
            wheel(
                &mut b,
                v3(x, RAIL_TOP_M + wr, s * GAUGE_M),
                wr,
                0.3,
                Paint::FRAME,
            );
        }
        b.block(
            v3(x - 0.8, RAIL_TOP_M + 0.3, -1.2),
            v3(x + 0.8, RAIL_TOP_M + 0.9, 1.2),
            Paint::DARK,
        );
    }
    // A train is drawn without a rig, so its wheels stay still.
    b.freeze();
    b.block(
        v3(-half, DECK_M - 0.4, -2.2),
        v3(half, DECK_M, 2.2),
        Paint::FRAME,
    );
    // Couplings, which meet those of the wagons before and behind.
    beam(
        &mut b,
        v3(-half - 0.3, DECK_M - 0.2, 0.0),
        v3(half + 0.3, DECK_M - 0.2, 0.0),
        0.3,
        0.25,
        Paint::DARK,
    );
    b
}

/// A wagon: a container in team colour between pale end frames. The unit
/// inside does not show.
pub fn wagon() -> MeshBuilder {
    let mut b = chassis();
    let half = WAGON_M * 0.5;
    b.module(
        v3(-half + 0.35, DECK_M, -2.0),
        v3(half - 0.35, DECK_M + 2.7, 2.0),
        0.35,
        TEAM,
    );
    for s in [-1.0, 1.0] {
        b.module(
            v3(s * (half - 0.3) - 0.25, DECK_M, -2.2),
            v3(s * (half - 0.3) + 0.25, DECK_M + 2.9, 2.2),
            0.2,
            Paint::PALE.scaled(0.14),
        );
    }
    b
}

/// The engine at the head of a train: a cab with a sloped nose, lamps, and
/// a power pack in team colour.
pub fn engine() -> MeshBuilder {
    let mut b = chassis();
    let half = WAGON_M * 0.5;
    let pale = Paint::PALE.scaled(0.14);
    b.module(
        v3(-half, DECK_M, -1.9),
        v3(0.1, DECK_M + 2.5, 1.9),
        0.35,
        TEAM,
    );
    b.module(
        v3(-0.2, DECK_M, -2.1),
        v3(1.3, DECK_M + 3.3, 2.1),
        0.35,
        pale,
    );
    b.module(
        v3(1.0, DECK_M - 0.5, -2.1),
        v3(half + 0.1, DECK_M + 1.7, 2.1),
        0.45,
        pale,
    );
    b.block(
        v3(1.25, DECK_M + 2.0, -1.6),
        v3(1.4, DECK_M + 2.9, 1.6),
        Paint::DARK,
    );
    for z in [-1.4, 1.4] {
        b.cuboid(
            Transform::from_xyz(half + 0.12, DECK_M + 0.8, z),
            v3(0.12, 0.4, 0.6),
            Paint::LIGHT,
        );
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trains_fit_their_track_and_spacing() {
        for (name, m) in [("engine", engine()), ("wagon", wagon())] {
            let (lo, hi) = m.bounds();
            // Riders are 5 m apart, so nothing longer keeps clear.
            assert!(hi.x - lo.x <= 5.5, "{name} is {} m long", hi.x - lo.x);
            assert!(lo.y >= RAIL_TOP_M - 0.01, "{name} sinks to {}", lo.y);
            assert!(hi.z.max(-lo.z) <= 2.5, "{name} is too wide");
            let far = lo.abs().max(hi.abs()).length();
            assert!(far <= crate::rail::TRAIN_RADIUS_M, "{name} reaches {far} m");
            assert!(m.vertex_count() <= 800, "{name}: {}", m.vertex_count());
        }
    }

    /// A long line holds hundreds of pieces.
    #[test]
    fn track_is_cheap_and_ends_flush() {
        for look in [TrackLook::Linked, TrackLook::CutOff] {
            let m = track(look, PIECE_M);
            let (lo, hi) = m.bounds();
            assert!((hi.x - PIECE_M * 0.5).abs() < 1e-3 && (lo.x + hi.x).abs() < 1e-3);
            assert!((hi.y - RAIL_TOP_M).abs() < 1e-3);
            assert!(m.vertex_count() <= 220, "{}", m.vertex_count());
            assert!(m.low_detail(FAR_PARTS).vertex_count() <= 100);
        }
    }
}
