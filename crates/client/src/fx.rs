//! Combat effects, drawn with gizmos: projectiles as short tracers, beams,
//! a flash where each blast or instant hit lands, and health bars over
//! damaged and selected units. All of them are close-view only: at
//! strategic zoom they would be smaller than a pixel. The exception is
//! the long-range artillery's shells, whose arcs climb kilometres: they
//! show at every zoom as a glowing head with a long fading trail, scaled
//! with the camera's distance. Through a player's eyes, only effects in
//! that player's vision show, and the player's own shots.

use bevy::gizmos::config::{GizmoConfig, GizmoLineConfig};
use bevy::prelude::*;
use sim::WeaponKind;

use crate::camera::RtsCamera;
use crate::intel::Viewpoint;
use crate::select::Selection;
use crate::view::{PLAYER_COLOURS, drawn_position};
use crate::{Game, to_world};

/// How long an impact flash lasts, in seconds.
const FLASH_SECS: f32 = 0.45;
/// Flashes kept at most; the oldest go first.
const MAX_FLASHES: usize = 4_000;
/// Health bars show when the camera is closer than this, in metres.
const HEALTH_BAR_DIST: f32 = 1_500.0;

pub struct FxPlugin;

impl Plugin for FxPlugin {
    fn build(&self, app: &mut App) {
        app.insert_gizmo_config(
            BarGizmos,
            GizmoConfig {
                line: GizmoLineConfig {
                    width: 4.0,
                    ..default()
                },
                depth_bias: -1.0,
                ..default()
            },
        )
        .insert_gizmo_config(
            FxGizmos,
            GizmoConfig {
                line: GizmoLineConfig {
                    width: 2.5,
                    ..default()
                },
                ..default()
            },
        )
        .init_resource::<Flashes>()
        .add_systems(
            Update,
            (
                collect_flashes,
                (
                    draw_projectiles,
                    draw_long_shells,
                    draw_beams,
                    draw_flashes,
                    draw_health_bars,
                ),
            )
                .chain(),
        );
    }
}

/// Thick lines for health bars, drawn over everything.
#[derive(Default, Reflect, GizmoConfigGroup)]
struct BarGizmos;

/// Tracers, beams and flashes.
#[derive(Default, Reflect, GizmoConfigGroup)]
struct FxGizmos;

/// Recent impacts: where, the blast radius (0 for an instant hit), and
/// when, in seconds of real time.
#[derive(Resource, Default)]
struct Flashes {
    list: Vec<(Vec3, f32, f32)>,
    synced_tick: Option<u32>,
}

/// After each tick, records its impacts.
fn collect_flashes(
    game: Res<Game>,
    time: Res<Time<Real>>,
    viewpoint: Res<Viewpoint>,
    mut flashes: ResMut<Flashes>,
) {
    let tick = game.sim.current_tick();
    if flashes.synced_tick == Some(tick) {
        return;
    }
    flashes.synced_tick = Some(tick);
    let now = time.elapsed_secs();
    flashes.list.retain(|f| now - f.2 < FLASH_SECS);
    for i in game.sim.impacts() {
        if viewpoint.sees(&game.sim, i.pos.xy()) {
            flashes.list.push((to_world(i.pos), i.radius, now));
        }
    }
    let excess = flashes.list.len().saturating_sub(MAX_FLASHES);
    flashes.list.drain(..excess);
}

/// A colour for effects from `owner`'s weapons: its colour, much lighter.
fn fx_colour(owner: u8) -> Color {
    PLAYER_COLOURS[usize::from(owner).min(PLAYER_COLOURS.len() - 1)]
        .mix(&Color::srgb(1.0, 0.95, 0.6), 0.6)
}

/// Each projectile as a short line behind its interpolated position:
/// long and thin for fast shots, short for shells and bombs.
fn draw_projectiles(
    game: Res<Game>,
    fixed: Res<Time<Fixed>>,
    rts: Res<RtsCamera>,
    viewpoint: Res<Viewpoint>,
    mut gizmos: Gizmos<FxGizmos>,
) {
    if rts.is_strategic() {
        return;
    }
    let f = fixed.overstep_fraction().clamp(0.0, 1.0);
    let p = game.sim.projectiles();
    for k in 0..p.len() {
        let own = viewpoint.0 == Some(p.owners()[k]);
        if !own && !viewpoint.sees(&game.sim, p.positions()[k].xy()) {
            continue;
        }
        let a = to_world(p.prev_positions()[k]);
        let b = to_world(p.positions()[k]);
        let at = a.lerp(b, f);
        let step = b - a;
        let dir = if step.length_squared() > 1e-6 {
            step.normalize()
        } else {
            to_world(p.velocities()[k]).normalize_or_zero()
        };
        if is_long(p.weapons()[k].def()) {
            continue;
        }
        let (len, colour) = match p.weapons()[k].def().kind {
            WeaponKind::Direct => (12.0, fx_colour(p.owners()[k])),
            WeaponKind::Ballistic => (6.0, Color::srgb(1.0, 0.7, 0.3)),
            WeaponKind::Homing { .. } => (5.0, Color::WHITE),
            WeaponKind::Bomb => (3.0, Color::srgb(0.2, 0.2, 0.2)),
            WeaponKind::Instant { .. } => continue,
        };
        gizmos.line(at - dir * len, at, colour);
        if let WeaponKind::Homing { .. } = p.weapons()[k].def().kind {
            // A fading smoke trail.
            gizmos.line_gradient(
                at - dir * 30.0,
                at - dir * len,
                Color::srgba(0.8, 0.8, 0.8, 0.0),
                Color::srgba(0.8, 0.8, 0.8, 0.6),
            );
        }
    }
}

/// Whether a weapon's shells are drawn as long-range ones.
fn is_long(w: &sim::Weapon) -> bool {
    w.range > sim::unit_types::LONG_RANGE_M
}

/// Long-range shells at every zoom: a bright head and a trail behind it
/// along the arc, both sized with the camera's distance so they stay
/// visible from the strategic view.
fn draw_long_shells(
    game: Res<Game>,
    fixed: Res<Time<Fixed>>,
    rts: Res<RtsCamera>,
    viewpoint: Res<Viewpoint>,
    mut gizmos: Gizmos<FxGizmos>,
) {
    let f = fixed.overstep_fraction().clamp(0.0, 1.0);
    let p = game.sim.projectiles();
    let trail = (0.06 * rts.dist).max(120.0);
    let head = (0.004 * rts.dist).max(3.0);
    for k in 0..p.len() {
        if !is_long(p.weapons()[k].def()) {
            continue;
        }
        let own = viewpoint.0 == Some(p.owners()[k]);
        if !own && !viewpoint.sees(&game.sim, p.positions()[k].xy()) {
            continue;
        }
        let at = to_world(p.prev_positions()[k]).lerp(to_world(p.positions()[k]), f);
        let dir = to_world(p.velocities()[k]).normalize_or_zero();
        let glow = Color::srgb(1.0, 0.55, 0.15);
        gizmos.line_gradient(
            at - dir * trail,
            at,
            glow.with_alpha(0.0),
            glow.with_alpha(0.9),
        );
        gizmos.sphere(
            Isometry3d::from_translation(at),
            head,
            Color::srgb(1.0, 0.9, 0.6),
        );
    }
}

/// Beams fired this tick, from the muzzle to what they hit.
fn draw_beams(
    game: Res<Game>,
    rts: Res<RtsCamera>,
    viewpoint: Res<Viewpoint>,
    mut gizmos: Gizmos<FxGizmos>,
) {
    if rts.is_strategic() {
        return;
    }
    for b in game.sim.beams() {
        let seen = viewpoint.0 == Some(b.owner)
            || viewpoint.sees(&game.sim, b.from.xy())
            || viewpoint.sees(&game.sim, b.to.xy());
        if !seen {
            continue;
        }
        let colour = PLAYER_COLOURS[usize::from(b.owner).min(PLAYER_COLOURS.len() - 1)]
            .mix(&Color::srgb(0.6, 1.0, 1.0), 0.7);
        gizmos.line(to_world(b.from), to_world(b.to), colour);
    }
}

/// An expanding, fading sphere for each blast, and a small spark for each
/// instant hit.
fn draw_flashes(
    flashes: Res<Flashes>,
    time: Res<Time<Real>>,
    rts: Res<RtsCamera>,
    mut gizmos: Gizmos<FxGizmos>,
) {
    if rts.is_strategic() {
        return;
    }
    let now = time.elapsed_secs();
    for &(p, radius, born) in &flashes.list {
        let age = ((now - born) / FLASH_SECS).clamp(0.0, 1.0);
        if age >= 1.0 {
            continue;
        }
        let fade = 1.0 - age;
        if radius > 0.0 {
            let r = radius * (0.4 + 0.6 * age);
            let colour = Color::srgba(1.0, 0.55 + 0.4 * fade, 0.15, fade);
            gizmos
                .sphere(Isometry3d::from_translation(p), r, colour)
                .resolution(12);
        } else {
            gizmos
                .sphere(
                    Isometry3d::from_translation(p),
                    1.5,
                    Color::srgba(1.0, 1.0, 0.8, fade),
                )
                .resolution(6);
        }
    }
}

/// In close view, a bar over each damaged or selected unit: its health,
/// green when whole, through yellow to red.
fn draw_health_bars(
    game: Res<Game>,
    fixed: Res<Time<Fixed>>,
    rts: Res<RtsCamera>,
    selection: Res<Selection>,
    viewpoint: Res<Viewpoint>,
    camera: Single<&Transform, With<Camera>>,
    mut gizmos: Gizmos<BarGizmos>,
) {
    if rts.dist > HEALTH_BAR_DIST {
        return;
    }
    let units = game.sim.units();
    let right = camera.rotation * Vec3::X;
    let eye = camera.translation;
    let reach2 = (rts.dist * 2.5).powi(2);
    for i in 0..units.len() {
        let t = units.types()[i].def();
        let health = units.health()[i];
        if health >= t.health && !selection.ids.contains(&units.ids()[i].0) {
            continue;
        }
        if !viewpoint.shows_unit(&game.sim, i) {
            continue;
        }
        let p = drawn_position(&game, &fixed, i);
        if p.distance_squared(eye) > reach2 {
            continue;
        }
        let frac = (health / t.health).clamp(0.0, 1.0);
        let width = (t.radius * 3.0).clamp(10.0, 36.0);
        let above = p + Vec3::Y * (t.radius * 1.2 + 4.0);
        let left = above - right * (width * 0.5);
        let colour = if frac > 0.5 {
            Color::srgb(2.0 * (1.0 - frac), 0.9, 0.1)
        } else {
            Color::srgb(1.0, 1.8 * frac, 0.1)
        };
        let split = left + right * (width * frac);
        gizmos.line(left, split, colour);
        gizmos.line(
            split,
            left + right * width,
            Color::srgba(0.0, 0.0, 0.0, 0.7),
        );
    }
}
