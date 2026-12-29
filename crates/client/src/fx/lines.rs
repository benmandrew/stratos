//! Lines drawn through instanced line batches (see
//! [`crate::instancing::Line`]) instead of gizmos: tracers behind
//! projectiles, with a smoke trail behind missiles, beams, long-range
//! shells, health bars, a faint line from each aircraft down to the
//! ground, and engine trails behind the aircraft nearest the camera.
//! Tracers, beams, aircraft lines and trails are filled once per tick and
//! interpolated on the GPU, like the units; health bars also when the
//! camera or selection changes; long-range shells, which are few, when
//! the zoom changes too.
//!
//! As gizmo lines, they cost the render thread about 0.4 ms per frame to
//! prepare; as batches, a batch is uploaded only when it is filled.

use bevy::prelude::*;
use sim::WeaponKind;

use crate::camera::RtsCamera;
use crate::frame::{Frame, FrameShot};
use crate::instancing::{Batch, BatchKind, Instance, InstanceBatches, Line, LineMesh};
use crate::select::Selection;
use crate::view::{PLAYER_COLOURS, player_colour};

use super::fx_colour;

/// Health bars show when the camera is closer than this, in metres.
const HEALTH_BAR_DIST: f32 = 1_500.0;
/// Health bars show within this multiple of the camera's distance from
/// the eye.
const HEALTH_BAR_REACH: f32 = 2.5;
/// Widths in pixels: tracers and beams, health bars, aircraft lines.
const FX_WIDTH: f32 = 2.5;
const BAR_WIDTH: f32 = 4.0;
const ALTITUDE_WIDTH: f32 = 2.0;
/// Segments in each of the three circles round a long-range shell's head.
const HEAD_SEGMENTS: usize = 12;
/// Engine trails: the ticks of flight each one shows, its width in
/// pixels, the most aircraft that have one, and how far from the eye
/// they may be, in metres. An aircraft slower than `TRAIL_SPEED` m/s, a
/// hovering one at rest, leaves none.
const TRAIL_TICKS: usize = 8;
const TRAIL_WIDTH: f32 = 2.0;
const TRAIL_MAX: usize = 96;
const TRAIL_DIST: f32 = 2_000.0;
const TRAIL_SPEED: f32 = 15.0;

pub struct LinesPlugin;

impl Plugin for LinesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LineBatches>()
            .init_resource::<Trails>()
            .add_systems(
                Update,
                (
                    fill_shots,
                    fill_long_shells,
                    fill_health_bars,
                    fill_altitude,
                    fill_trails,
                ),
            );
    }
}

/// The line batches, as indices into [`InstanceBatches`].
#[derive(Clone, Copy)]
enum Kind {
    Shots,
    LongShells,
    Bars,
    Altitude,
    Trails,
}

#[derive(Resource, Default)]
struct LineBatches {
    index: Option<[usize; 5]>,
    /// What each batch was last filled for: strategic zoom, and the
    /// camera's distance for long-range shells.
    shots_strategic: Option<bool>,
    altitude_strategic: Option<bool>,
    long_dist: f32,
}

impl LineBatches {
    /// Batch `kind`, emptied, with its version bumped so it is uploaded.
    fn refill<'a>(
        &mut self,
        kind: Kind,
        mesh: &LineMesh,
        batches: &'a mut InstanceBatches,
    ) -> &'a mut Vec<Instance> {
        let index = *self.index.get_or_insert_with(|| {
            std::array::from_fn(|_| {
                batches
                    .batches
                    .push(Batch::new(mesh.0.clone(), BatchKind::Line));
                batches.batches.len() - 1
            })
        });
        let b = &mut batches.batches[index[kind as usize]];
        b.instances.clear();
        b.version += 1;
        &mut b.instances
    }

    fn is_empty(&self, kind: Kind, batches: &InstanceBatches) -> bool {
        self.index
            .is_none_or(|i| batches.batches[i[kind as usize]].instances.is_empty())
    }
}

/// A projectile's tracer, and a missile's smoke trail: long and thin for
/// fast shots, short for shells and bombs. None for long-range shells and
/// instant hits.
fn tracer(shot: &FrameShot) -> impl Iterator<Item = Line> {
    let dir = shot.dir;
    let (len, colour) = match shot.kind {
        _ if shot.long => (0.0, Color::NONE),
        WeaponKind::Direct => (12.0, fx_colour(shot.owner)),
        WeaponKind::Ballistic => (6.0, Color::srgb(1.0, 0.7, 0.3)),
        WeaponKind::Homing { .. } => (5.0, Color::WHITE),
        WeaponKind::Bomb => (3.0, Color::srgb(0.2, 0.2, 0.2)),
        WeaponKind::Instant { .. } | WeaponKind::Slug => (0.0, Color::NONE),
    };
    let line =
        |a: Vec3, b: Vec3, colours| Line::moving(shot.prev, shot.cur, a, b, FX_WIDTH, colours);
    let head = (len > 0.0).then(|| line(-dir * len, Vec3::ZERO, [colour; 2]));
    let smoke = Color::srgba(0.8, 0.8, 0.8, 0.6);
    let trail = matches!(shot.kind, WeaponKind::Homing { .. })
        .then(|| line(-dir * 30.0, -dir * len, [smoke.with_alpha(0.0), smoke]));
    head.into_iter().chain(trail)
}

/// After each tick, the tracers and beams, in close view.
fn fill_shots(
    frame: Res<Frame>,
    rts: Res<RtsCamera>,
    mesh: Res<LineMesh>,
    mut lines: ResMut<LineBatches>,
    mut batches: ResMut<InstanceBatches>,
) {
    let strategic = rts.is_strategic();
    if !frame.is_changed() && lines.shots_strategic == Some(strategic) {
        return;
    }
    lines.shots_strategic = Some(strategic);
    let out = lines.refill(Kind::Shots, &mesh, &mut batches);
    if strategic {
        return;
    }
    out.extend(frame.shots.iter().flat_map(tracer).map(Instance::from));
    out.extend(frame.beams.iter().map(|b| {
        let colour = PLAYER_COLOURS[usize::from(b.owner).min(PLAYER_COLOURS.len() - 1)]
            .mix(&Color::srgb(0.6, 1.0, 1.0), 0.7);
        Instance::from(Line::still(b.from, b.to, FX_WIDTH, colour))
    }));
}

/// Long-range shells at every zoom: a bright head and a trail behind it
/// along the arc, both sized with the camera's distance so they stay
/// visible from the strategic view.
fn fill_long_shells(
    frame: Res<Frame>,
    rts: Res<RtsCamera>,
    mesh: Res<LineMesh>,
    mut lines: ResMut<LineBatches>,
    mut batches: ResMut<InstanceBatches>,
) {
    let any = frame.shots.iter().any(|s| s.long);
    if !any && lines.is_empty(Kind::LongShells, &batches) {
        return;
    }
    if !frame.is_changed() && lines.long_dist == rts.dist {
        return;
    }
    lines.long_dist = rts.dist;
    let trail = (0.06 * rts.dist).max(120.0);
    let head = (0.004 * rts.dist).max(3.0);
    let out = lines.refill(Kind::LongShells, &mesh, &mut batches);
    for shot in frame.shots.iter().filter(|s| s.long) {
        out.extend(long_shell(shot, trail, head).map(Instance::from));
    }
}

/// A long-range shell's trail, `trail` metres long, and its head: three
/// circles of radius `head` round it, as a gizmo sphere.
fn long_shell(shot: &FrameShot, trail: f32, head: f32) -> impl Iterator<Item = Line> {
    let glow = Color::srgb(1.0, 0.55, 0.15);
    let bright = Color::srgb(1.0, 0.9, 0.6);
    let line =
        |a: Vec3, b: Vec3, colours| Line::moving(shot.prev, shot.cur, a, b, FX_WIDTH, colours);
    let tail = line(
        -shot.dir * trail,
        Vec3::ZERO,
        [glow.with_alpha(0.0), glow.with_alpha(0.9)],
    );
    let circles = [(Vec3::X, Vec3::Y), (Vec3::Y, Vec3::Z), (Vec3::Z, Vec3::X)];
    let rim = circles.into_iter().flat_map(move |(u, v)| {
        let at = move |k: usize| {
            let a = k as f32 * std::f32::consts::TAU / HEAD_SEGMENTS as f32;
            (u * a.cos() + v * a.sin()) * head
        };
        (0..HEAD_SEGMENTS).map(move |k| line(at(k), at(k + 1), [bright; 2]))
    });
    std::iter::once(tail).chain(rim)
}

/// In close view, a bar over each damaged or selected unit: its health,
/// green when whole, through yellow to red, square to the screen and
/// drawn over everything.
fn fill_health_bars(
    frame: Res<Frame>,
    rts: Res<RtsCamera>,
    selection: Res<Selection>,
    camera: Single<Ref<Transform>, With<Camera3d>>,
    mesh: Res<LineMesh>,
    mut lines: ResMut<LineBatches>,
    mut batches: ResMut<InstanceBatches>,
) {
    let changed =
        frame.is_changed() || rts.is_changed() || selection.is_changed() || camera.is_changed();
    let close = rts.dist <= HEALTH_BAR_DIST;
    if !changed || (!close && lines.is_empty(Kind::Bars, &batches)) {
        return;
    }
    let out = lines.refill(Kind::Bars, &mesh, &mut batches);
    if !close {
        return;
    }
    let units = &frame.units;
    let eye = camera.translation;
    let reach2 = (rts.dist * HEALTH_BAR_REACH).powi(2);
    for i in 0..units.len() {
        let t = units.types[i].def();
        let health = units.health[i];
        if !units.shown[i] || (health >= t.health && !selection.ids.contains(&units.ids[i])) {
            continue;
        }
        if units.cur[i].distance_squared(eye) > reach2 {
            continue;
        }
        let frac = (health / t.health).clamp(0.0, 1.0);
        let width = (t.radius * 3.0).clamp(10.0, 36.0);
        let up = Vec3::Y * (t.radius * 1.2 + 4.0);
        let colour = if frac > 0.5 {
            Color::srgb(2.0 * (1.0 - frac), 0.9, 0.1)
        } else {
            Color::srgb(1.0, 1.8 * frac, 0.1)
        };
        let left = Vec3::X * (-0.5 * width);
        let split = left + Vec3::X * (width * frac);
        let bar = |a, b, colour| {
            let line = Line::moving(
                units.prev[i] + up,
                units.cur[i] + up,
                a,
                b,
                BAR_WIDTH,
                [colour; 2],
            );
            Instance::from(line.with(Line::SCREEN | Line::ON_TOP))
        };
        out.push(bar(left, split, colour));
        out.push(bar(split, -left, Color::srgba(0.0, 0.0, 0.0, 0.7)));
    }
}

/// After each tick, in close view, a faint line from each aircraft down
/// to the ground, so its height reads at a glance.
fn fill_altitude(
    frame: Res<Frame>,
    rts: Res<RtsCamera>,
    mesh: Res<LineMesh>,
    mut lines: ResMut<LineBatches>,
    mut batches: ResMut<InstanceBatches>,
) {
    let strategic = rts.is_strategic();
    if !frame.is_changed() && lines.altitude_strategic == Some(strategic) {
        return;
    }
    lines.altitude_strategic = Some(strategic);
    let out = lines.refill(Kind::Altitude, &mesh, &mut batches);
    let Some(map) = &frame.heightmap else {
        return;
    };
    if strategic {
        return;
    }
    let units = &frame.units;
    for i in (0..units.len()).filter(|&i| units.is_air(i) && units.shown[i]) {
        let (prev, cur) = (units.prev[i], units.cur[i]);
        // The drop to the ground under the current position; the
        // aircraft keeps a steady height over the ground in one tick.
        let drop = map.sample(crate::to_ground(cur)) - cur.y;
        let colour = player_colour(units.owners[i]).with_alpha(0.35);
        out.push(
            Line::moving(
                prev,
                cur,
                Vec3::ZERO,
                Vec3::Y * drop,
                ALTITUDE_WIDTH,
                [colour; 2],
            )
            .into(),
        );
    }
}

/// Where each aircraft has been over the last [`TRAIL_TICKS`] ticks,
/// newest first, by unit ID.
#[derive(Resource, Default)]
struct Trails {
    tick: Option<u32>,
    resets: u32,
    strategic: Option<bool>,
    by_id: bevy::platform::collections::HashMap<u64, Vec<Vec3>>,
}

impl Trails {
    /// Records this tick's aircraft positions; forgets aircraft gone from
    /// the frame.
    fn record(&mut self, frame: &Frame) {
        let units = &frame.units;
        let mut by_id = std::mem::take(&mut self.by_id);
        let mut next = bevy::platform::collections::HashMap::with_capacity(by_id.len());
        for i in (0..units.len()).filter(|&i| units.is_air(i)) {
            let mut points = by_id.remove(&units.ids[i]).unwrap_or_default();
            if points.is_empty() {
                points.push(units.prev[i]);
            }
            points.insert(0, units.cur[i]);
            points.truncate(TRAIL_TICKS + 1);
            next.insert(units.ids[i], points);
        }
        self.by_id = next;
    }
}

/// The segments of a trail through `points`, newest first, the first the
/// aircraft's position now. Each segment's anchor moves one point on
/// through the tick, so the trail follows the aircraft smoothly, and it
/// fades from `colour` to clear at its end.
fn trail(points: &[Vec3], colour: Color) -> impl Iterator<Item = Line> + '_ {
    let n = points.len().saturating_sub(1);
    let alpha = move |k: usize| colour.with_alpha(colour.alpha() * (1.0 - k as f32 / n as f32));
    (0..n).map(move |k| {
        let (new, old) = (points[k], points[k + 1]);
        Line::moving(
            old,
            new,
            Vec3::ZERO,
            old - new,
            TRAIL_WIDTH,
            [alpha(k), alpha(k + 1)],
        )
    })
}

/// After each tick, the engine trails of the moving aircraft nearest the
/// camera, in close view.
fn fill_trails(
    frame: Res<Frame>,
    rts: Res<RtsCamera>,
    camera: Single<&Transform, With<Camera3d>>,
    mesh: Res<LineMesh>,
    mut trails: ResMut<Trails>,
    mut lines: ResMut<LineBatches>,
    mut batches: ResMut<InstanceBatches>,
) {
    let strategic = rts.is_strategic();
    if trails.resets != frame.resets {
        trails.resets = frame.resets;
        trails.by_id.clear();
        trails.tick = None;
    }
    let advance = frame.tick.is_some() && trails.tick != frame.tick;
    if !advance && trails.strategic == Some(strategic) {
        return;
    }
    if advance {
        trails.tick = frame.tick;
        trails.record(&frame);
    }
    trails.strategic = Some(strategic);
    let out = lines.refill(Kind::Trails, &mesh, &mut batches);
    if strategic {
        return;
    }
    let units = &frame.units;
    let eye = camera.translation;
    let mut near: Vec<(f32, usize)> = (0..units.len())
        .filter(|&i| units.is_air(i) && units.shown[i])
        .filter(|&i| units.vel[i].xy().length() >= TRAIL_SPEED)
        .map(|i| (eye.distance_squared(units.cur[i]), i))
        .filter(|&(d2, _)| d2 <= TRAIL_DIST * TRAIL_DIST)
        .collect();
    if near.len() > TRAIL_MAX {
        near.select_nth_unstable_by(TRAIL_MAX, |a, b| a.0.total_cmp(&b.0));
        near.truncate(TRAIL_MAX);
    }
    let smoke = Color::srgba(0.85, 0.85, 0.85, 0.45);
    for (_, i) in near {
        if let Some(points) = trails.by_id.get(&units.ids[i]) {
            out.extend(trail(points, smoke).map(Instance::from));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A trail starts at the aircraft at the end of the tick, runs back
    /// through where it was, and fades out.
    #[test]
    fn trails_follow_the_aircraft_and_fade() {
        let points: Vec<Vec3> = (0..4)
            .map(|k| Vec3::new(-10.0 * k as f32, 50.0, 0.0))
            .collect();
        let lines: Vec<Line> = trail(&points, Color::WHITE).collect();
        assert_eq!(lines.len(), 3);
        // At the end of the tick each segment spans two points in turn.
        for (k, l) in lines.iter().enumerate() {
            assert_eq!(l.cur + l.a, points[k]);
            assert_eq!(l.cur + l.b, points[k + 1]);
            // At its start, one point further back.
            assert_eq!(l.prev + l.a, points[k + 1]);
        }
        assert_eq!(lines[0].colour_a[3], 255);
        assert_eq!(lines[2].colour_b[3], 0);
        assert!(lines[1].colour_a[3] < 255 && lines[1].colour_a[3] > 0);
    }

    fn shot(kind: WeaponKind, long: bool) -> FrameShot {
        FrameShot {
            prev: Vec3::ZERO,
            cur: Vec3::new(10.0, 0.0, 0.0),
            dir: Vec3::X,
            owner: 1,
            kind,
            long,
        }
    }

    #[test]
    fn tracers_trail_their_shot_and_missiles_smoke() {
        let direct: Vec<Line> = tracer(&shot(WeaponKind::Direct, false)).collect();
        assert_eq!(direct.len(), 1);
        assert_eq!(direct[0].a, Vec3::X * -12.0);
        assert_eq!(direct[0].b, Vec3::ZERO);
        assert_eq!(direct[0].cur, Vec3::new(10.0, 0.0, 0.0));
        let missile: Vec<Line> =
            tracer(&shot(WeaponKind::Homing { turn_rate: 1.0 }, false)).collect();
        assert_eq!(missile.len(), 2);
        // The trail fades out behind the missile.
        assert_eq!(missile[1].colour_a[3], 0);
        assert!(missile[1].colour_b[3] > 100);
        assert_eq!(tracer(&shot(WeaponKind::Direct, true)).count(), 0);
        assert_eq!(
            tracer(&shot(WeaponKind::Instant { beam_ticks: 0 }, false)).count(),
            0
        );
    }

    #[test]
    fn long_shells_have_a_trail_and_a_round_head() {
        let lines: Vec<Line> = long_shell(&shot(WeaponKind::Ballistic, true), 500.0, 8.0).collect();
        assert_eq!(lines.len(), 1 + 3 * HEAD_SEGMENTS);
        assert_eq!(lines[0].a, Vec3::X * -500.0);
        for l in &lines[1..] {
            assert!((l.a.length() - 8.0).abs() < 1e-4 && (l.b.length() - 8.0).abs() < 1e-4);
        }
    }
}
