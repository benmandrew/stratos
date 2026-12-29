//! The rest of Brood's roster. A T1 machine is one cell, a T2 machine the
//! four it was fused from, and a T3 machine a honeycomb of seven. Land
//! units walk; aircraft hang from six-sided lift pods on straight booms.

use bevy::prelude::*;

use super::super::mesh::{MeshBuilder, Paint, z_to_y};
use super::super::rig::Gait;
use super::super::{Model, v3};
use super::{axle, core, drum, grab, hexagon, leg};

/// Armour whose plates keep their size in relation to a unit of radius
/// `r`.
fn armour(r: f32) -> Paint {
    Paint::BRONZE.scaled(1.0 / r)
}

/// A cell on the underside point `at`, `half` long and wide each way and
/// `high` tall: an iron tray, a band of light and an armoured lid, with a
/// core of radius `lit` on top, if any. In radii.
fn cell(b: &mut MeshBuilder, r: f32, at: Vec3, half: Vec2, high: f32, lit: f32) {
    let ring = |y: f32, share: f32| {
        hexagon(Vec3::ZERO, share, 0.0)
            .into_iter()
            .map(|p| (at + v3(p.x * half.x, y * high, p.z * half.y)) * r)
            .collect::<Vec<Vec3>>()
    };
    b.hull(
        &[ring(0.0, 0.7), ring(0.34, 0.95)],
        [true, false],
        Paint::IRON,
    );
    b.hull(
        &[ring(0.34, 0.87), ring(0.44, 0.87)],
        [false, false],
        Paint::LIGHT.glowing(1.6),
    );
    b.hull(
        &[ring(0.44, 1.0), ring(0.64, 1.0), ring(1.0, 0.6)],
        [false, true],
        armour(r),
    );
    if lit > 0.0 {
        core(b, (at + Vec3::Y * high) * r, lit * r, 0.0);
    }
}

/// A honeycomb about `at`, of cells `c` in radius and `high` tall, in
/// columns of `counts` cells from the back. The middle stands highest. The
/// cells have no collar round their cores, and those within `under` of the
/// middle, which a turret hides, no core.
#[allow(clippy::too_many_arguments)]
fn comb(b: &mut MeshBuilder, r: f32, at: Vec3, c: f32, high: f32, counts: &[usize], under: f32) {
    let mid = (counts.len() - 1) as f32 * 0.5;
    for (col, &count) in counts.iter().enumerate() {
        let x = (col as f32 - mid) * 1.5 * c;
        for k in 0..count {
            let z = (k as f32 - (count - 1) as f32 * 0.5) * 3f32.sqrt() * c;
            let drop = 0.35 * high * (x * x + z * z) / (3.0 * c * c);
            let high = high - drop;
            let cell_at = at + v3(x, 0.0, z);
            cell(b, r, cell_at, Vec2::splat(0.96 * c), high, 0.0);
            if x.hypot(z) >= under {
                let top = (cell_at + Vec3::Y * high) * r;
                let (wide, tall) = (0.36 * c * r, 0.18 * c * r);
                let light = Paint::LIGHT.glowing(3.0);
                drum(b, top, &[(0.0, wide), (tall, 0.7 * wide)], 0.0, light);
            }
        }
    }
}

/// Where a side's legs stand, in radii.
struct Stance {
    hip: Vec2,
    knee: Vec2,
    /// How far out the feet are.
    foot: f32,
    thick: f32,
}

/// A row of legs at `xs`, from the front, on each side, fanned out and
/// moving as two alternate sets. Points are (height, distance out).
fn legs(b: &mut MeshBuilder, r: f32, xs: &[f32], s: &Stance) {
    let last = (xs.len() - 1) as f32;
    for side in [-1.0, 1.0] {
        for (k, &x) in xs.iter().enumerate() {
            let fan = 1.0 - 2.0 * k as f32 / last;
            let set = if (k % 2 == 0) == (side > 0.0) {
                0.0
            } else {
                0.5
            };
            leg(
                b,
                r,
                v3(x, s.hip.x, side * s.hip.y),
                v3(x + 0.18 * fan, s.knee.x, side * s.knee.y),
                v3(x + 0.38 * fan, 0.0, side * (s.foot - 0.05 * fan.abs())),
                s.thick,
                set + 0.04 * k as f32,
            );
        }
    }
}

/// The gait of a walker that takes steps of `stride` radii.
fn walks(mut b: MeshBuilder, r: f32, stride: f32) -> MeshBuilder {
    b.rig.half = r;
    b.rig.gait = Some(Gait {
        stride: stride * r,
        duty: 0.58,
        lift: 0.3 * stride * r,
        bob: 0.022 * r,
        dips: 2.0,
    });
    b
}

/// A gun tube with a collar at its muzzle and a sleeve at its root.
fn tube(b: &mut MeshBuilder, from: Vec3, to: Vec3, radius: f32) {
    let dark = Paint::STEEL.shaded(0.5);
    b.barrel(from, to, radius, dark);
    b.barrel(from, from.lerp(to, 0.35), radius * 1.45, Paint::IRON);
    b.barrel(from.lerp(to, 0.88), from.lerp(to, 1.02), radius * 1.3, dark);
}

/// The six-sided ring a turret turns on, `size` in radius.
fn turntable(t: &mut MeshBuilder, size: f32) {
    drum(
        t,
        Vec3::ZERO,
        &[(-0.35 * size, size), (0.12 * size, 0.92 * size)],
        0.0,
        Paint::IRON,
    );
}

/// A pair of steel cutters in front of the hull at height `y`.
fn cutters(b: &mut MeshBuilder, r: f32, x: f32, y: f32, z: f32, size: f32) {
    for s in [-1.0, 1.0] {
        let root = v3(x, y, s * z) * r;
        let bend = v3(x + 0.55 * size, y - 0.1 * size, s * (z + 0.2 * size)) * r;
        let tip = v3(x + 1.2 * size, y - 0.25 * size, s * z * 0.45) * r;
        b.beam(root, bend, Vec2::splat(0.2 * size * r), 0.9, Paint::IRON);
        b.beam(
            bend,
            tip,
            Vec2::new(0.1, 0.26) * size * r,
            0.3,
            Paint::STEEL,
        );
    }
}

/// The drone, Brood's only engineer: a small cell on four legs that
/// carries two tool arms before it and a hopper behind.
pub fn drone(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    cell(
        &mut b,
        r,
        v3(-0.1, 0.4, 0.0),
        Vec2::new(0.62, 0.48),
        0.44,
        0.13,
    );
    // The hopper, open on top, with what it carries.
    b.beam(
        v3(-0.62, 0.62, 0.0) * r,
        v3(-1.08, 0.78, 0.0) * r,
        Vec2::new(0.5, 0.34) * r,
        1.15,
        Paint::IRON,
    );
    b.block(
        v3(-1.02, 0.88, -0.17) * r,
        v3(-0.7, 0.98, 0.17) * r,
        Paint::STEEL,
    );
    for s in [-1.0, 1.0] {
        let shoulder = v3(0.36, 0.72, s * 0.3) * r;
        let elbow = v3(0.72, 1.02, s * 0.44) * r;
        let wrist = v3(1.05, 0.6, s * 0.3) * r;
        axle(&mut b, shoulder, Vec3::Z, 0.1 * r, 0.16 * r, Paint::IRON);
        b.beam(shoulder, elbow, Vec2::new(0.1, 0.14) * r, 0.85, armour(r));
        axle(&mut b, elbow, Vec3::Z, 0.09 * r, 0.16 * r, Paint::STEEL);
        b.beam(elbow, wrist, Vec2::new(0.08, 0.11) * r, 0.8, Paint::IRON);
        grab(&mut b, wrist, 0.36 * r, s);
    }
    let stance = Stance {
        hip: Vec2::new(0.5, 0.34),
        knee: Vec2::new(0.76, 0.74),
        foot: 1.05,
        thick: 0.08,
    };
    legs(&mut b, r, &[0.24, -0.42], &stance);
    Model::body(walks(b, r, 0.6))
}

/// The spitter: a squat cell on six legs, a short wide mortar on it that
/// turns, and a drum of shells behind.
pub fn spitter(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    cell(
        &mut b,
        r,
        v3(0.0, 0.32, 0.0),
        Vec2::new(0.8, 0.6),
        0.36,
        0.0,
    );
    drum(
        &mut b,
        v3(-0.86, 0.36, 0.0) * r,
        &[(0.0, 0.26 * r), (0.36 * r, 0.26 * r), (0.46 * r, 0.16 * r)],
        0.0,
        Paint::IRON,
    );
    b.block(
        v3(0.76, 0.42, -0.14) * r,
        v3(0.84, 0.48, 0.14) * r,
        Paint::LIGHT.glowing(3.0),
    );
    let stance = Stance {
        hip: Vec2::new(0.44, 0.4),
        knee: Vec2::new(0.62, 0.82),
        foot: 1.14,
        thick: 0.075,
    };
    legs(&mut b, r, &[0.42, 0.0, -0.42], &stance);
    let mut t = MeshBuilder::new();
    turntable(&mut t, 0.34 * r);
    for s in [-1.0, 1.0] {
        cheek(&mut t, r, s * 0.2, 0.34);
    }
    let from = v3(-0.22, 0.12, 0.0) * r;
    tube(&mut t, from, from + v3(0.72, 0.62, 0.0) * r, 0.14 * r);
    let glow = v3(-0.3, 0.05, 0.0) * r;
    t.cuboid(
        Transform::from_translation(glow),
        v3(0.1, 0.14, 0.26) * r,
        Paint::LIGHT.glowing(3.0),
    );
    Model::with_turret(walks(b, r, 0.6), t, v3(0.0, 0.72 * r, 0.0))
}

/// One of the two plates a gun hangs between, at `z`, `high` tall.
fn cheek(t: &mut MeshBuilder, r: f32, z: f32, high: f32) {
    t.beam(
        v3(0.0, -0.02, z) * r,
        v3(0.06, high, z) * r,
        Vec2::new(0.08, 0.34) * r,
        0.6,
        armour(r),
    );
}

/// The needler: an upright cell on four long legs, with a block of four
/// thin barrels held up at the sky.
pub fn needler(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    cell(
        &mut b,
        r,
        v3(0.0, 0.5, 0.0),
        Vec2::new(0.56, 0.5),
        0.42,
        0.0,
    );
    b.beam(
        v3(-0.4, 0.66, 0.0) * r,
        v3(-0.86, 0.6, 0.0) * r,
        Vec2::new(0.42, 0.26) * r,
        0.7,
        Paint::IRON,
    );
    let stance = Stance {
        hip: Vec2::new(0.62, 0.34),
        knee: Vec2::new(0.94, 0.74),
        foot: 1.12,
        thick: 0.075,
    };
    legs(&mut b, r, &[0.32, -0.32], &stance);
    let mut t = MeshBuilder::new();
    turntable(&mut t, 0.26 * r);
    needles(&mut t, r, 0.95, 0.034);
    Model::with_turret(walks(b, r, 0.65), t, v3(0.0, 0.96 * r, 0.0))
}

/// A block of four barrels, `len` long, raised at the sky, with a sight
/// between them.
fn needles(t: &mut MeshBuilder, r: f32, len: f32, radius: f32) {
    let dir = v3(0.62, 0.78, 0.0);
    let up = v3(-dir.y, dir.x, 0.0);
    let from = v3(-0.12, 0.12, 0.0);
    t.beam(
        (from - dir * 0.14) * r,
        (from + dir * 0.36) * r,
        Vec2::new(0.42, 0.34) * r,
        0.85,
        armour(r),
    );
    for s in [-1.0, 1.0] {
        for h in [-1.0, 1.0] {
            let at = from + up * 0.08 * h + v3(0.0, 0.0, 0.12 * s);
            t.barrel(
                at * r,
                (at + dir * len) * r,
                radius * r,
                Paint::STEEL.shaded(0.6),
            );
        }
    }
    let sight = from + dir * 0.37;
    t.beam(
        sight * r,
        (sight + dir * 0.08) * r,
        Vec2::splat(0.12 * r),
        0.8,
        Paint::LIGHT.glowing(3.0),
    );
}

/// The mauler: four raiders fused, side by side, with two heavy guns in a
/// turret and a ram of cutters.
pub fn mauler(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    comb(&mut b, r, v3(-0.05, 0.36, 0.0), 0.35, 0.42, &[1, 2, 1], 0.0);
    cutters(&mut b, r, 0.72, 0.5, 0.2, 0.42);
    let stance = Stance {
        hip: Vec2::new(0.46, 0.5),
        knee: Vec2::new(0.74, 0.86),
        foot: 1.16,
        thick: 0.085,
    };
    legs(&mut b, r, &[0.44, -0.04, -0.52], &stance);
    let mut t = MeshBuilder::new();
    turntable(&mut t, 0.26 * r);
    t.beam(
        v3(-0.34, 0.16, 0.0) * r,
        v3(0.22, 0.14, 0.0) * r,
        Vec2::new(0.5, 0.26) * r,
        0.8,
        armour(r),
    );
    for s in [-1.0, 1.0] {
        let from = v3(0.1, 0.13, s * 0.15) * r;
        tube(&mut t, from, from + Vec3::X * 0.82 * r, 0.055 * r);
    }
    t.cuboid(
        Transform::from_translation(v3(-0.12, 0.31, 0.0) * r),
        v3(0.22, 0.05, 0.12) * r,
        Paint::LIGHT.glowing(3.0),
    );
    Model::with_turret(walks(b, r, 0.55), t, v3(-0.05 * r, 0.86 * r, 0.0))
}

/// The lobber: four spitters fused in a line, low, under one long mortar
/// with a steel ram on either side.
pub fn lobber(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    for (k, x) in [0.6, 0.2, -0.2, -0.6].into_iter().enumerate() {
        let wide = if k % 3 == 0 { 0.4 } else { 0.52 };
        let lit = if k == 3 { 0.1 } else { 0.0 };
        cell(&mut b, r, v3(x, 0.32, 0.0), Vec2::new(0.3, wide), 0.34, lit);
    }
    let stance = Stance {
        hip: Vec2::new(0.42, 0.4),
        knee: Vec2::new(0.64, 0.82),
        foot: 1.14,
        thick: 0.08,
    };
    legs(&mut b, r, &[0.5, 0.0, -0.5], &stance);
    let mut t = MeshBuilder::new();
    turntable(&mut t, 0.32 * r);
    mortar(&mut t, r, 1.15, 0.13, 0.24);
    Model::with_turret(walks(b, r, 0.5), t, v3(0.05 * r, 0.72 * r, 0.0))
}

/// A mortar between two cheeks `apart` out, `len` long, with rams.
fn mortar(t: &mut MeshBuilder, r: f32, len: f32, radius: f32, apart: f32) {
    let dir = v3(0.78, 0.626, 0.0);
    let from = v3(-0.36, 0.06, 0.0);
    tube(t, from * r, (from + dir * len) * r, radius * r);
    for s in [-1.0, 1.0] {
        cheek(t, r, s * apart, 0.42);
        let ram = from + v3(0.02, 0.02, s * apart * 0.62);
        t.beam(
            ram * r,
            (ram + dir * len * 0.62) * r,
            Vec2::splat(0.05 * r),
            1.0,
            Paint::STEEL,
        );
    }
    // The breech, glowing where the charge goes in.
    t.beam(
        (from - dir * 0.16) * r,
        (from + dir * 0.04) * r,
        Vec2::splat(radius * 2.7 * r),
        1.0,
        Paint::IRON,
    );
    t.beam(
        (from - dir * 0.2) * r,
        (from - dir * 0.15) * r,
        Vec2::splat(radius * 1.7 * r),
        1.0,
        Paint::LIGHT.glowing(3.0),
    );
}

/// The thorn: four needlers fused round a post, with four long guns that
/// spread at the sky.
pub fn thorn(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    for (x, z) in [(0.36, 0.0), (0.0, 0.4), (0.0, -0.4), (-0.36, 0.0)] {
        cell(&mut b, r, v3(x, 0.4, z), Vec2::splat(0.38), 0.4, 0.1);
    }
    let stance = Stance {
        hip: Vec2::new(0.5, 0.42),
        knee: Vec2::new(0.84, 0.84),
        foot: 1.15,
        thick: 0.085,
    };
    legs(&mut b, r, &[0.44, -0.44], &stance);
    let mut t = MeshBuilder::new();
    drum(
        &mut t,
        Vec3::ZERO,
        &[
            (-0.3 * r, 0.2 * r),
            (0.1 * r, 0.24 * r),
            (0.24 * r, 0.14 * r),
        ],
        0.0,
        Paint::IRON,
    );
    for s in [-1.0, 1.0] {
        for (z, rise, len) in [(0.14, 0.86, 1.05), (0.3, 0.62, 0.95)] {
            let root = v3(-0.08, 0.1, s * z) * r;
            let dir = v3(0.62, rise, s * 0.12).normalize();
            t.beam(
                root - dir * 0.1 * r,
                root + dir * 0.34 * r,
                Vec2::splat(0.14 * r),
                0.8,
                armour(r),
            );
            t.barrel(
                root,
                root + dir * len * r,
                0.036 * r,
                Paint::STEEL.shaded(0.6),
            );
        }
    }
    core(&mut t, v3(0.0, 0.24, 0.0) * r, 0.09 * r, 0.0);
    Model::with_turret(walks(b, r, 0.55), t, v3(0.0, 0.92 * r, 0.0))
}

/// The ravager: a honeycomb of seven on six heavy legs, with a twin gun
/// and a pair of cutters as long as its hull is wide.
pub fn ravager(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    comb(&mut b, r, v3(-0.05, 0.46, 0.0), 0.29, 0.42, &[2, 3, 2], 0.1);
    cutters(&mut b, r, 0.58, 0.58, 0.36, 0.62);
    let stance = Stance {
        hip: Vec2::new(0.58, 0.6),
        knee: Vec2::new(0.92, 0.94),
        foot: 1.18,
        thick: 0.09,
    };
    legs(&mut b, r, &[0.4, -0.05, -0.5], &stance);
    let mut t = MeshBuilder::new();
    turntable(&mut t, 0.24 * r);
    t.beam(
        v3(-0.3, 0.14, 0.0) * r,
        v3(0.2, 0.12, 0.0) * r,
        Vec2::new(0.44, 0.24) * r,
        0.75,
        armour(r),
    );
    for s in [-1.0, 1.0] {
        let from = v3(0.08, 0.12, s * 0.13) * r;
        t.barrel(
            from,
            from + Vec3::X * 0.86 * r,
            0.055 * r,
            Paint::STEEL.shaded(0.5),
        );
    }
    Model::with_turret(walks(b, r, 0.48), t, v3(-0.05 * r, 1.0 * r, 0.0))
}

/// The bombard: seven cells drawn out in a line under a mortar longer
/// than the hull.
pub fn bombard(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    comb(
        &mut b,
        r,
        v3(0.0, 0.34, 0.0),
        0.27,
        0.34,
        &[1, 2, 1, 2, 1],
        0.1,
    );
    let stance = Stance {
        hip: Vec2::new(0.44, 0.42),
        knee: Vec2::new(0.7, 0.84),
        foot: 1.16,
        thick: 0.095,
    };
    legs(&mut b, r, &[0.52, 0.0, -0.52], &stance);
    let mut t = MeshBuilder::new();
    mortar(&mut t, r, 1.42, 0.15, 0.27);
    Model::with_turret(walks(b, r, 0.42), t, v3(-0.05 * r, 0.76 * r, 0.0))
}

/// A lift pod: a six-sided duct of radius `size` that glows above and
/// below.
fn pod(b: &mut MeshBuilder, at: Vec3, size: f32) {
    let ring = |y: f32, w: f32| hexagon(at + Vec3::Y * y * size, w * size, 0.0);
    b.hull(
        &[ring(-0.4, 0.8), ring(0.1, 1.0), ring(0.34, 0.86)],
        [true, true],
        Paint::IRON.scaled(0.5 / size),
    );
    let light = Paint::LIGHT.glowing(2.2);
    b.hull(&[ring(0.34, 0.62), ring(0.4, 0.55)], [false, true], light);
    b.hull(&[ring(-0.46, 0.55), ring(-0.4, 0.62)], [true, false], light);
}

/// Lift pods at the ends of booms from the hull, mirrored: each a root
/// and an end in radii, and the pod's size.
fn booms(b: &mut MeshBuilder, r: f32, of: &[(Vec3, Vec3, f32)]) {
    for s in [-1.0, 1.0] {
        for &(root, end, size) in of {
            let side = v3(1.0, 1.0, s) * r;
            b.beam(
                root * side,
                end * side,
                Vec2::new(0.36, 0.24) * size * r,
                0.8,
                armour(r),
            );
            pod(b, end * side, size * r);
        }
    }
}

/// The gnat: the smallest cell, three pods and a long sensor boom.
pub fn gnat(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    cell(
        &mut b,
        r,
        v3(0.0, -0.17, 0.0),
        Vec2::new(0.5, 0.3),
        0.34,
        0.1,
    );
    let at = (v3(0.1, 0.0, 0.2), v3(0.24, 0.02, 0.82), 0.28);
    booms(&mut b, r, &[at]);
    b.beam(
        v3(-0.4, 0.0, 0.0) * r,
        v3(-0.92, 0.04, 0.0) * r,
        Vec2::new(0.1, 0.08) * r,
        0.8,
        armour(r),
    );
    pod(&mut b, v3(-0.92, 0.04, 0.0) * r, 0.24 * r);
    b.beam(
        v3(0.4, -0.04, 0.0) * r,
        v3(1.15, -0.1, 0.0) * r,
        Vec2::splat(0.07 * r),
        0.5,
        Paint::STEEL,
    );
    b.cuboid(
        Transform::from_translation(v3(1.15, -0.1, 0.0) * r),
        Vec3::splat(0.13 * r),
        Paint::LIGHT.glowing(3.0),
    );
    Model::body(b)
}

/// A straight blade of a wing on each side, from `root` to `tip`, `wide`
/// at the root.
fn blades(b: &mut MeshBuilder, r: f32, root: Vec3, tip: Vec3, wide: f32) {
    for s in [-1.0, 1.0] {
        let side = v3(1.0, 1.0, s) * r;
        b.beam(
            root * side,
            tip * side,
            Vec2::new(wide, 0.07) * r,
            0.35,
            armour(r),
        );
    }
}

/// The wasp: a long cell between swept blades, with a pod under the root
/// of each and a needle gun either side of the nose.
pub fn wasp(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    cell(
        &mut b,
        r,
        v3(0.0, -0.16, 0.0),
        Vec2::new(0.86, 0.3),
        0.36,
        0.11,
    );
    blades(&mut b, r, v3(0.1, 0.02, 0.2), v3(-0.62, 0.12, 1.12), 0.44);
    booms(
        &mut b,
        r,
        &[(v3(-0.3, 0.0, 0.18), v3(-0.46, -0.02, 0.5), 0.26)],
    );
    for s in [-1.0, 1.0] {
        b.barrel(
            v3(0.3, -0.12, s * 0.22) * r,
            v3(1.14, -0.12, s * 0.16) * r,
            0.035 * r,
            Paint::STEEL.shaded(0.6),
        );
        // Fins that stand out and up behind.
        b.beam(
            v3(-0.6, 0.06, s * 0.1) * r,
            v3(-1.0, 0.42, s * 0.3) * r,
            Vec2::new(0.05, 0.26) * r,
            0.4,
            armour(r),
        );
    }
    Model::body(b)
}

/// The stinger: a deep cell slung between four pods, with one heavy gun
/// under its chin.
pub fn stinger(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    cell(
        &mut b,
        r,
        v3(0.0, -0.2, 0.0),
        Vec2::new(0.64, 0.4),
        0.44,
        0.13,
    );
    booms(
        &mut b,
        r,
        &[
            (v3(0.24, 0.02, 0.26), v3(0.52, 0.08, 0.82), 0.27),
            (v3(-0.24, 0.02, 0.26), v3(-0.56, 0.08, 0.82), 0.27),
        ],
    );
    chin_gun(&mut b, r, v3(0.3, -0.3, 0.0), 0.8, 0.06);
    b.beam(
        v3(-0.5, 0.0, 0.0) * r,
        v3(-1.05, 0.22, 0.0) * r,
        Vec2::new(0.12, 0.2) * r,
        0.5,
        Paint::IRON,
    );
    Model::body(b)
}

/// A gun `len` long hung under the hull at `at` from an iron block.
fn chin_gun(b: &mut MeshBuilder, r: f32, at: Vec3, len: f32, radius: f32) {
    let w = 3.2 * radius;
    b.block(
        (at - v3(1.6 * w, w * 0.8, w)) * r,
        (at + v3(0.4 * w, w * 0.8, w)) * r,
        Paint::IRON,
    );
    b.barrel(
        at * r,
        (at + Vec3::X * len) * r,
        radius * r,
        Paint::STEEL.shaded(0.5),
    );
    b.barrel(
        (at + Vec3::X * len * 0.86) * r,
        (at + Vec3::X * len * 1.02) * r,
        radius * 1.4 * r,
        Paint::IRON,
    );
}

/// The hornet: four wasps fused nose to tail, with two pairs of blades and
/// four needle guns.
pub fn hornet(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    let at = [
        (0.62, 0.0, 0.42),
        (0.0, 0.26, 0.4),
        (0.0, -0.26, 0.4),
        (-0.6, 0.0, 0.4),
    ];
    for (x, z, long) in at {
        cell(
            &mut b,
            r,
            v3(x, -0.16, z),
            Vec2::new(long, 0.27),
            0.36,
            0.09,
        );
    }
    blades(&mut b, r, v3(0.26, 0.04, 0.4), v3(-0.38, 0.14, 1.2), 0.42);
    blades(&mut b, r, v3(-0.5, 0.04, 0.2), v3(-1.12, 0.1, 0.8), 0.32);
    booms(
        &mut b,
        r,
        &[(v3(-0.2, 0.0, 0.4), v3(-0.36, -0.04, 0.68), 0.24)],
    );
    for s in [-1.0, 1.0] {
        for (z, tip) in [(0.12, 1.36), (0.4, 0.95)] {
            b.barrel(
                v3(0.3, -0.16, s * z) * r,
                v3(tip, -0.16, s * z) * r,
                0.03 * r,
                Paint::STEEL.shaded(0.6),
            );
        }
    }
    Model::body(b)
}

/// The locust: four stingers fused abreast, on four large pods, with a
/// pair of heavy guns below.
pub fn locust(r: f32) -> Model {
    let mut b = MeshBuilder::new();
    for (x, z) in [(0.34, 0.24), (0.34, -0.24), (-0.34, 0.24), (-0.34, -0.24)] {
        cell(&mut b, r, v3(x, -0.2, z), Vec2::new(0.4, 0.3), 0.44, 0.1);
    }
    booms(
        &mut b,
        r,
        &[
            (v3(0.36, 0.04, 0.4), v3(0.66, 0.1, 0.92), 0.33),
            (v3(-0.36, 0.04, 0.4), v3(-0.66, 0.1, 0.92), 0.33),
        ],
    );
    for s in [-1.0, 1.0] {
        chin_gun(&mut b, r, v3(0.42, -0.3, s * 0.22), 0.78, 0.055);
    }
    // A power pack between the rear pods.
    b.cylinder(
        Transform::from_translation(v3(-0.82, 0.0, 0.0) * r).with_rotation(z_to_y()),
        0.24 * r,
        -0.16 * r,
        0.2 * r,
        0.8,
        6,
        Paint::IRON,
    );
    Model::body(b)
}
