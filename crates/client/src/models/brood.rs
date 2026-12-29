//! Brood models: machines that look grown. Smooth, swollen shells overlap
//! from nose to tail over a core that glows through the gaps, hollow
//! underneath, on many jointed legs. Spines and claws are bent tubes.
//!
//! Fused machines show it: each core on a back is a machine it was made
//! from.
//!
//! Lengths are in footprint radii `r`, as in [`super::units`].

use std::f32::consts::TAU;

use bevy::prelude::*;

use super::mesh::{MeshBuilder, Paint};
use super::rig::{Gait, Joint, Part};
use super::{Model, v3};

/// One cross-section of a shell: where along the body it is, the height
/// of its middle, its half width, and how far it rises above the middle
/// and drops below it. A negative drop hollows the underside.
type Station = [f32; 5];

/// A smooth shell through `stations`, from tail to nose, times `r`.
fn shell(b: &mut MeshBuilder, r: f32, stations: &[Station], sides: usize, paint: Paint) {
    let rings: Vec<Vec<Vec3>> = stations
        .iter()
        .map(|&[x, y, half, up, down]| {
            (0..sides)
                .map(|k| {
                    let a = k as f32 / sides as f32 * TAU;
                    let rise = if a.sin() >= 0.0 { up } else { down };
                    // A little squarer than an ellipse at the shoulders.
                    let c = a.cos().signum() * a.cos().abs().powf(0.85);
                    v3(x, y + rise * a.sin(), half * c) * r
                })
                .collect()
        })
        .collect();
    b.loft(&rings, paint);
}

/// A band of light just behind a shell's rear lip, given as that shell's
/// first station: the glow of the core through the gap.
fn seam(b: &mut MeshBuilder, r: f32, lip: Station, width: f32, sides: usize) {
    let [x, y, half, up, down] = lip;
    let at = |x: f32| [x, y, half * 0.97, up * 0.97, down];
    shell(
        b,
        r,
        &[at(x - width), at(x + 0.02)],
        sides,
        Paint::LIGHT.glowing(1.4),
    );
}

/// A leg with a swollen thigh and a shin that ends in a point.
fn leg(b: &mut MeshBuilder, r: f32, hip: Vec3, knee: Vec3, foot: Vec3, thick: f32, phase: f32) {
    let (hip, knee, foot, t) = (hip * r, knee * r, foot * r, thick * r);
    let joint = b.joint(Joint::leg(hip, knee, foot, phase));
    b.attach(joint, Part::Thigh);
    let mid = hip.lerp(knee, 0.55) + Vec3::Y * t * 0.5;
    b.tube(
        &[(hip, t * 0.7), (mid, t * 1.15), (knee, t * 0.6)],
        6,
        Paint::SHELL.scaled(0.6),
    );
    b.attach(joint, Part::Shin);
    // The shin starts above the knee, as a spur, and bows outward.
    let out = v3(0.0, 0.35, foot.z.signum()).normalize();
    let spur = knee + (knee - foot).normalize() * t * 1.6 + out * t * 0.3;
    let calf = knee.lerp(foot, 0.35) + out * t * 0.7;
    b.tube(
        &[(spur, 0.0), (knee, t * 0.75), (calf, t * 0.6), (foot, 0.0)],
        6,
        Paint::SINEW,
    );
    b.detach();
}

/// Rings round the vertical axis at `at`, each at a height and radius,
/// swollen into `lobes` lobes `deep` of the radius deep: a mound.
fn mound(
    b: &mut MeshBuilder,
    at: Vec3,
    rings: &[(f32, f32)],
    lobes: f32,
    deep: f32,
    sides: usize,
    paint: Paint,
) {
    let rings: Vec<Vec<Vec3>> = rings
        .iter()
        .map(|&(y, radius)| {
            (0..sides)
                .map(|k| {
                    let a = k as f32 / sides as f32 * TAU;
                    let radius = radius * (1.0 + deep * (a * lobes).cos());
                    at + v3(radius * a.cos(), y, -radius * a.sin())
                })
                .collect()
        })
        .collect();
    b.loft(&rings, paint);
}

/// A glowing core of radius `size` in a dark collar, on a back at `at`.
fn core(b: &mut MeshBuilder, at: Vec3, size: f32) {
    let s = size;
    mound(
        b,
        at,
        &[
            (-0.5 * s, 1.7 * s),
            (0.25 * s, 1.35 * s),
            (0.3 * s, 0.9 * s),
        ],
        1.0,
        0.0,
        8,
        Paint::SINEW,
    );
    mound(
        b,
        at,
        &[
            (0.0, s),
            (0.5 * s, 0.85 * s),
            (0.85 * s, 0.45 * s),
            (0.95 * s, 0.0),
        ],
        1.0,
        0.0,
        8,
        Paint::LIGHT.glowing(3.0),
    );
}

/// The nest, Brood's only factory: a lobed mound of shells round a core,
/// dug in with bent legs, with a glowing mouth on three sides and pods of
/// half-grown machines between them. `r` is half its width.
pub fn nest(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let o = Vec3::ZERO;
    // Three shells, each lip over the one below it, with a band of light
    // under the lip.
    for (lip, foot, top, width) in [
        (0.0, 0.0, 0.26, 0.86),
        (0.17, 0.04, 0.4, 0.78),
        (0.31, 0.04, 0.55, 0.64),
    ] {
        let band = |b: &mut MeshBuilder, rings: &[(f32, f32)], paint| {
            mound(b, o, rings, 3.0, 0.08, 24, paint);
        };
        band(
            &mut b,
            &[
                (lip * r, width * r),
                ((lip + foot) * r, (width + 0.02) * r),
                ((lip + (top - lip) * 0.55) * r, width * 0.88 * r),
                (top * r, width * 0.55 * r),
            ],
            Paint::SHELL.scaled(0.09),
        );
        if lip > 0.0 {
            band(
                &mut b,
                &[
                    ((lip - 0.035) * r, width * 0.985 * r),
                    ((lip + 0.01) * r, width * 0.985 * r),
                ],
                Paint::LIGHT.glowing(1.4),
            );
        }
    }
    core(&mut b, v3(0.0, 0.5 * r, 0.0), 0.21 * r);
    for k in 0..3 {
        // A mouth: an arched tunnel, flared at the lip, lit from inside.
        let a = k as f32 / 3.0 * TAU;
        let (dir, across) = (v3(a.cos(), 0.0, -a.sin()), v3(a.sin(), 0.0, a.cos()));
        let arch = |out: f32, wide: f32, high: f32| -> Vec<Vec3> {
            (0..12)
                .map(|i| {
                    let t = i as f32 / 12.0 * TAU;
                    let y = (0.05 + high * t.sin().max(-0.25)).max(0.0);
                    (dir * out + across * wide * t.cos() + Vec3::Y * y) * r
                })
                .collect()
        };
        b.loft(
            &[
                arch(0.6, 0.26, 0.27),
                arch(0.92, 0.25, 0.23),
                arch(1.03, 0.29, 0.28),
                arch(1.0, 0.22, 0.21),
                arch(0.8, 0.2, 0.19),
            ],
            Paint::SHELL.scaled(0.09),
        );
        b.face_outward(&arch(0.86, 0.21, 0.2), dir, Paint::LIGHT.glowing(1.6));
        // Two legs and a pod between this mouth and the next.
        for turn in [0.16, 0.33] {
            let a = a + turn * TAU;
            let d = v3(a.cos(), 0.0, -a.sin());
            let at = |out: f32, y: f32| (d * out + Vec3::Y * y) * r;
            b.tube(
                &[
                    (at(0.5, 0.33), 0.05 * r),
                    (at(0.78, 0.47), 0.075 * r),
                    (at(0.99, 0.3), 0.05 * r),
                    (at(1.08, -0.04), 0.0),
                ],
                7,
                Paint::SINEW,
            );
        }
        let a = a + TAU / 4.05;
        let pod = v3(a.cos(), 0.0, -a.sin()) * 0.93 * r;
        for (d, size) in [(0.0, 0.12), (0.17, 0.09)] {
            let at = pod + across * d * r;
            mound(
                &mut b,
                at,
                &[
                    (0.0, size * r),
                    (0.8 * size * r, 1.15 * size * r),
                    (1.7 * size * r, 0.7 * size * r),
                    (2.0 * size * r, 0.0),
                ],
                4.0,
                0.05,
                10,
                Paint::SHELL.scaled(0.12),
            );
            mound(
                &mut b,
                at + Vec3::Y * 1.55 * size * r,
                &[(0.0, 0.62 * size * r), (0.55 * size * r, 0.0)],
                1.0,
                0.0,
                8,
                Paint::LIGHT.glowing(1.8),
            );
        }
    }
    // A crown of spines round the core.
    for k in 0..9 {
        let a = (k as f32 + 0.5) / 9.0 * TAU;
        let d = v3(a.cos(), 0.0, -a.sin());
        spine(
            &mut b,
            r,
            [
                d * 0.33 + Vec3::Y * 0.48,
                d * 0.48 + Vec3::Y * 0.62,
                d * 0.5 + Vec3::Y * 0.86,
            ],
            0.035,
            Paint::SINEW,
        );
    }
    Model::body(b)
}

/// The colossus: twelve T3 bodies fused into one, a core for each along its
/// ridged back, on eight legs, with a pair of claws that swing as it
/// walks.
pub fn colossus(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    shell(
        &mut b,
        r,
        &[
            [-1.0, 0.95, 0.12, 0.1, 0.05],
            [-0.7, 0.98, 0.38, 0.3, 0.02],
            [-0.1, 0.98, 0.45, 0.38, 0.0],
            [0.4, 1.02, 0.36, 0.3, 0.0],
            [0.75, 1.02, 0.2, 0.18, 0.05],
        ],
        12,
        Paint::LIGHT.glowing(1.1),
    );
    // Five back shells, rising towards the shoulders.
    let paint = Paint::SHELL.scaled(0.09);
    for stations in [
        [
            [-1.5, 1.3, 0.0, 0.0, 0.0],
            [-1.25, 1.12, 0.15, 0.13, 0.05],
            [-0.95, 0.98, 0.36, 0.3, 0.1],
            [-0.72, 0.96, 0.4, 0.32, 0.05],
        ],
        [
            [-0.86, 0.97, 0.5, 0.42, -0.04],
            [-0.68, 0.98, 0.51, 0.42, -0.06],
            [-0.46, 0.98, 0.46, 0.37, -0.04],
            [-0.3, 0.98, 0.4, 0.31, 0.0],
        ],
        [
            [-0.44, 0.98, 0.58, 0.5, -0.06],
            [-0.24, 0.99, 0.6, 0.51, -0.1],
            [0.0, 1.0, 0.52, 0.43, -0.06],
            [0.18, 1.0, 0.42, 0.34, 0.0],
        ],
        [
            [0.02, 1.0, 0.6, 0.53, -0.06],
            [0.24, 1.02, 0.61, 0.53, -0.1],
            [0.46, 1.03, 0.5, 0.42, -0.05],
            [0.62, 1.03, 0.36, 0.28, 0.0],
        ],
        [
            [0.52, 1.02, 0.42, 0.34, 0.1],
            [0.75, 0.98, 0.42, 0.3, 0.14],
            [1.02, 0.86, 0.28, 0.18, 0.12],
            [1.25, 0.76, 0.0, 0.0, 0.0],
        ],
    ] {
        shell(&mut b, r, &stations, 16, paint);
        if stations[0][2] > 0.0 {
            seam(&mut b, r, stations[0], 0.035, 16);
        }
    }
    // Twelve cores, one for each body: three across each large shell.
    for (x, y, half) in [
        (-0.62, 1.37, 0.27),
        (-0.18, 1.47, 0.32),
        (0.28, 1.52, 0.32),
        (0.72, 1.27, 0.23),
    ] {
        for (z, drop) in [(-0.85, 0.11), (0.0, -0.01), (0.85, 0.11)] {
            core(
                &mut b,
                v3(x, y - drop * half / 0.32, z * half) * r,
                0.06 * r,
            );
        }
    }
    for s in [-1.0, 1.0] {
        for (k, x) in [0.42, 0.1, -0.24, -0.58].into_iter().enumerate() {
            let fan = 0.75 - 0.5 * k as f32;
            let half = if (k % 2 == 0) == (s > 0.0) { 0.0 } else { 0.5 };
            leg(
                &mut b,
                r,
                v3(x, 0.92, s * 0.4),
                v3(x + 0.2 * fan, 1.32 - 0.05 * fan.abs(), s * 0.82),
                v3(x + 0.62 * fan, 0.0, s * (1.24 - 0.12 * fan.abs())),
                0.085,
                half + 0.06 * k as f32,
            );
        }
        // Spines behind each shoulder, for the volley.
        for (x, h) in [(0.16, 0.42), (-0.08, 0.36), (-0.34, 0.32), (-0.56, 0.26)] {
            spine(
                &mut b,
                r,
                [
                    v3(x, 1.3, s * 0.42),
                    v3(x - 0.06, 1.38 + h * 0.5, s * 0.56),
                    v3(x - 0.24, 1.36 + h, s * 0.62),
                ],
                0.04,
                Paint::SINEW,
            );
        }
        // Eyes.
        for (x, y, z) in [(0.98, 1.0, 0.16), (0.88, 1.08, 0.25)] {
            b.cuboid(
                Transform::from_translation(v3(x, y, s * z) * r)
                    .with_rotation(Quat::from_rotation_x(s * 0.6)),
                v3(0.13, 0.035, 0.06) * r,
                Paint::LIGHT.glowing(3.0),
            );
        }
        claw(&mut b, r, s);
    }
    b.rig.half = r;
    b.rig.gait = Some(Gait {
        stride: 0.62 * r,
        duty: 0.62,
        lift: 0.26 * r,
        bob: 0.02 * r,
        dips: 2.0,
    });
    Model::body(b)
}

/// One of the colossus's claws, held out before it. It is a leg whose
/// foot never comes down: the pincers.
fn claw(b: &mut MeshBuilder, r: f32, s: f32) {
    let shoulder = v3(0.62, 1.0, s * 0.36) * r;
    let elbow = v3(0.9, 1.12, s * 0.95) * r;
    let wrist = v3(1.32, 0.72, s * 0.72) * r;
    let phase = if s > 0.0 { 0.0 } else { 0.5 };
    let joint = b.joint(Joint::leg(shoulder, elbow, wrist, phase));
    b.attach(joint, Part::Thigh);
    b.tube(
        &[
            (shoulder, 0.1 * r),
            (shoulder.lerp(elbow, 0.55) + Vec3::Y * 0.05 * r, 0.14 * r),
            (elbow, 0.08 * r),
        ],
        8,
        Paint::SHELL.scaled(0.12),
    );
    b.attach(joint, Part::Shin);
    b.tube(
        &[
            (elbow - (wrist - elbow) * 0.12, 0.0),
            (elbow, 0.1 * r),
            (elbow.lerp(wrist, 0.5), 0.12 * r),
            (wrist, 0.08 * r),
        ],
        8,
        Paint::SINEW.scaled(0.1),
    );
    b.attach(joint, Part::Foot);
    // A heavy outer blade and a lighter inner one, curving to meet.
    let at = |x: f32, y: f32, z: f32| wrist + v3(x, y, s * z) * r;
    b.tube(
        &[
            (at(-0.06, 0.0, 0.0), 0.05 * r),
            (at(0.08, 0.0, 0.08), 0.13 * r),
            (at(0.28, -0.04, 0.09), 0.09 * r),
            (at(0.52, -0.14, -0.1), 0.0),
        ],
        8,
        Paint::SHELL.scaled(0.12),
    );
    b.tube(
        &[
            (at(0.0, 0.0, -0.04), 0.06 * r),
            (at(0.2, -0.04, -0.14), 0.06 * r),
            (at(0.42, -0.14, -0.15), 0.0),
        ],
        7,
        Paint::SINEW,
    );
    b.cuboid(
        Transform::from_translation(at(0.04, 0.1, 0.05)),
        v3(0.1, 0.04, 0.05) * r,
        Paint::LIGHT.glowing(3.0),
    );
    b.detach();
}

/// A tapering spine through three points.
fn spine(b: &mut MeshBuilder, r: f32, points: [Vec3; 3], thick: f32, paint: Paint) {
    let [p, q, s] = points.map(|p| p * r);
    b.tube(&[(p, thick * r), (q, thick * r * 0.7), (s, 0.0)], 6, paint);
}

/// The T1 raider: a low, quick six-legged machine, with one core on its
/// back, jaws, and a spine gun over each shoulder.
pub fn raider(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    // The core, which shows wherever two shells overlap.
    shell(
        &mut b,
        r,
        &[
            [-1.0, 0.74, 0.1, 0.08, 0.02],
            [-0.7, 0.66, 0.36, 0.3, 0.0],
            [-0.2, 0.56, 0.37, 0.31, 0.0],
            [0.3, 0.5, 0.27, 0.22, 0.0],
            [0.5, 0.48, 0.18, 0.13, 0.02],
        ],
        10,
        Paint::LIGHT.glowing(1.1),
    );
    // Three back shells, each lip lying over the one behind it.
    shell(
        &mut b,
        r,
        &[
            [-1.42, 0.98, 0.0, 0.0, 0.0],
            [-1.22, 0.84, 0.15, 0.13, 0.06],
            [-0.95, 0.71, 0.36, 0.33, 0.06],
            [-0.68, 0.64, 0.42, 0.38, 0.02],
            [-0.5, 0.62, 0.34, 0.3, 0.0],
        ],
        12,
        Paint::SHELL,
    );
    shell(
        &mut b,
        r,
        &[
            [-0.62, 0.62, 0.5, 0.47, -0.06],
            [-0.42, 0.6, 0.49, 0.45, -0.08],
            [-0.18, 0.56, 0.42, 0.36, -0.05],
            [0.0, 0.54, 0.32, 0.26, 0.0],
        ],
        12,
        Paint::SHELL,
    );
    shell(
        &mut b,
        r,
        &[
            [-0.12, 0.54, 0.45, 0.39, -0.05],
            [0.08, 0.52, 0.43, 0.36, -0.05],
            [0.3, 0.49, 0.32, 0.26, -0.02],
            [0.44, 0.48, 0.22, 0.17, 0.0],
        ],
        12,
        Paint::SHELL,
    );
    // The head, low and wedge-shaped.
    shell(
        &mut b,
        r,
        &[
            [0.36, 0.48, 0.29, 0.23, 0.04],
            [0.55, 0.45, 0.3, 0.2, 0.06],
            [0.78, 0.38, 0.2, 0.12, 0.05],
            [0.95, 0.33, 0.0, 0.0, 0.0],
        ],
        10,
        Paint::SHELL.scaled(0.4),
    );
    // The core on its back, in a dark collar.
    shell(
        &mut b,
        r,
        &[
            [-0.56, 1.0, 0.0, 0.0, 0.0],
            [-0.52, 1.0, 0.13, 0.1, 0.08],
            [-0.24, 0.93, 0.13, 0.1, 0.08],
            [-0.2, 0.93, 0.0, 0.0, 0.0],
        ],
        8,
        Paint::SINEW,
    );
    shell(
        &mut b,
        r,
        &[
            [-0.49, 1.02, 0.0, 0.0, 0.0],
            [-0.44, 1.02, 0.08, 0.1, 0.05],
            [-0.32, 0.99, 0.08, 0.1, 0.05],
            [-0.27, 0.97, 0.0, 0.0, 0.0],
        ],
        8,
        Paint::LIGHT.glowing(3.0),
    );
    for s in [-1.0, 1.0] {
        // Eyes, jaws and the shoulder guns.
        b.cuboid(
            Transform::from_xyz(0.68 * r, 0.49 * r, s * 0.15 * r)
                .with_rotation(Quat::from_rotation_x(s * 0.6)),
            v3(0.16, 0.035, 0.07) * r,
            Paint::LIGHT.glowing(3.0),
        );
        spine(
            &mut b,
            r,
            [
                v3(0.66, 0.36, s * 0.2),
                v3(0.98, 0.3, s * 0.27),
                v3(1.2, 0.25, s * 0.05),
            ],
            0.06,
            Paint::SINEW,
        );
        b.tube(
            &[
                (v3(0.0, 0.8, s * 0.33) * r, 0.0),
                (v3(0.1, 0.8, s * 0.35) * r, 0.075 * r),
                (v3(0.35, 0.75, s * 0.36) * r, 0.05 * r),
                (v3(0.85, 0.66, s * 0.34) * r, 0.028 * r),
            ],
            6,
            Paint::SINEW,
        );
        b.cuboid(
            Transform::from_translation(v3(0.85, 0.66, s * 0.34) * r),
            Vec3::splat(0.05 * r),
            Paint::LIGHT.glowing(3.0),
        );
        // Three legs a side, moving as two tripods with a slight ripple.
        for (k, x) in [0.24, -0.08, -0.4].into_iter().enumerate() {
            let fan = 1.0 - k as f32;
            let tripod = if (k % 2 == 0) == (s > 0.0) { 0.0 } else { 0.5 };
            leg(
                &mut b,
                r,
                v3(x, 0.5, s * 0.3),
                v3(x + 0.24 * fan, 0.86 - 0.03 * fan, s * 0.74),
                v3(x + 0.58 * fan, 0.0, s * (1.2 - 0.06 * fan.abs())),
                0.085,
                tripod + 0.04 * k as f32,
            );
        }
    }
    // Spines along the tail, swept back.
    for (x, y, h) in [(-0.78, 0.98, 0.2), (-1.0, 0.98, 0.16)] {
        spine(
            &mut b,
            r,
            [
                v3(x, y - 0.04, 0.0),
                v3(x - 0.1, y + h * 0.6, 0.0),
                v3(x - 0.3, y + h, 0.0),
            ],
            0.045,
            Paint::SINEW,
        );
    }
    b.rig.half = r;
    b.rig.gait = Some(Gait {
        stride: 1.1 * r,
        duty: 0.55,
        lift: 0.32 * r,
        bob: 0.025 * r,
        dips: 2.0,
    });
    Model::body(b)
}
