//! Combat effects. Instanced lines (see [`lines`]) draw projectiles as
//! short tracers, beams, and health bars over damaged and selected units.
//! Particles from capped pools (see [`particles`]) draw muzzle flashes
//! where shots leave, an explosion sized by the blast radius where each
//! blast lands and where each unit or structure dies, with a ring of dust
//! out to the blast radius and a fading scorch where a blast meets the
//! ground, a small puff where a shot without blast hits, a ripple over
//! the bubble where a shield stops a shot, a stream of sparks from each
//! working engineer to what it builds or repairs, or from the wreck it
//! reclaims to it, and smoke rising from badly damaged units and fresh
//! wrecks. A dying aircraft bursts in the air, trails smoke and fire as
//! it falls, and throws up dust and leaves a scorch where it lands.
//! Vehicles leave track marks and dust, and wrecks burn, throw debris, and
//! send up tall columns of smoke if they are large (see [`field`]). All of
//! them are close-view only: at strategic zoom they would be smaller
//! than a pixel. The exception is the long-range artillery's shells,
//! whose arcs climb kilometres: they show at every zoom as a glowing head
//! with a long fading trail, scaled with the camera's distance. Through a
//! player's eyes, only effects in that player's vision show, and the
//! player's own shots.

pub mod field;
mod lines;
pub mod particles;

use bevy::prelude::*;
use sim::WeaponKind;
use sim::projectiles::{WeaponRef, lifetime_ticks};

use crate::camera::RtsCamera;
use crate::intel::Viewpoint;
use crate::view::PLAYER_COLOURS;
use crate::{Game, to_ground, to_world};

use particles::{Particle, Particles, ParticlesPlugin, Pool};

/// Particle effects start only within this multiple of the camera's
/// distance from the eye.
const FX_REACH: f32 = 2.5;
/// Cosine of the angle from the view's centre within which particle
/// effects start: a little over half the view's diagonal.
const VIEW_CONE_COS: f32 = 0.72;
/// Units below this fraction of their health smoke.
const SMOKE_HEALTH: f32 = 0.5;
/// Units below this fraction also flicker with fire.
const FIRE_HEALTH: f32 = 0.25;
/// Seconds a fresh wreck smokes.
const WRECK_SMOKE_SECS: f32 = 20.0;
/// Seconds a fresh wreck burns.
const WRECK_FIRE_SECS: f32 = 12.0;
/// Flames on wrecks started per tick at most.
const FLAMES_PER_TICK: usize = 60;
/// Wrecks of at least this radius in metres always send up a column of
/// smoke, and others one time in this many.
const COLUMN_RADIUS_M: f32 = 9.0;
const COLUMN_ONE_IN: f32 = 8.0;
/// Puffs of dust behind land units per tick at most.
const DUST_PER_TICK: usize = 50;
/// Speed in m/s at which a land unit always raises dust in a tick; slower
/// ones do so less often.
const DUST_SPEED: f32 = 22.0;
/// Wrecks smoking at once at most; the oldest stop first.
const MAX_SMOKING_WRECKS: usize = 512;
/// Smoke puffs from damaged units and wrecks per tick at most, so the
/// smoke pool keeps room for explosions.
const SMOKE_PUFFS_PER_TICK: usize = 100;
/// Falling hulls that trail smoke at most, and puffs per hull per tick.
const MAX_TRAILS: usize = 64;
const TRAIL_PUFFS: usize = 3;
/// Shield ripples started per tick at most, so a shield under heavy fire
/// leaves the glow pool room for other effects.
const RIPPLES_PER_TICK: usize = 16;
/// A shield ripple's sparks: how many, how far over the bubble they
/// spread in metres, their life in seconds and their drag.
const RIPPLE_SPARKS: usize = 12;
const RIPPLE_REACH: f32 = 9.0;
const RIPPLE_LIFE: f32 = 0.6;
const RIPPLE_DRAG: f32 = 3.0;
/// How far a ripple's colour is lightened from its dome's, towards white.
const RIPPLE_LIGHTEN: f32 = 0.35;
/// Engineers given a build stream per tick at most, the nearest to the
/// camera first, and the sparks each sends per tick.
const STREAM_ENGINEERS: usize = 48;
const STREAM_PER_TICK: usize = 3;
/// A build stream's sparks fly at this speed in metres per second, but
/// live at most [`STREAM_MAX_LIFE`] seconds, faster over long streams.
const STREAM_SPEED: f32 = 45.0;
const STREAM_MAX_LIFE: f32 = 0.6;

pub struct FxPlugin;

impl Plugin for FxPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((ParticlesPlugin, lines::LinesPlugin))
            .init_resource::<FxState>()
            .add_systems(
                FixedUpdate,
                emit_effects
                    .in_set(crate::link::TickWindow::Read)
                    .after(crate::frame::Snapshot),
            );
    }
}

/// A projectile as it was after the last tick seen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shot {
    id: u64,
    pos: sim::Vec3,
    vel: sim::Vec3,
    weapon: WeaponRef,
    age: u16,
}

/// A wreck still smoking: where, how large, and since when.
#[derive(Clone, Copy, Debug)]
struct SmokingWreck {
    pos: Vec3,
    radius: f32,
    born: f32,
}

/// What effect emission remembers between ticks.
#[derive(Resource)]
struct FxState {
    synced_tick: Option<u32>,
    /// The frame's reset count when last synced.
    resets: u32,
    /// The projectiles after the last tick seen, by ID.
    shots: Vec<Shot>,
    /// The highest wreck ID seen; wreck IDs only grow.
    last_wreck: Option<u64>,
    smoking: Pool<SmokingWreck>,
    columns: Pool<field::Column>,
    tracks: field::Tracks,
    /// Falling aircraft in the last snapshot seen.
    falls: Vec<sim::Fall>,
    rng: Rng,
}

impl Default for FxState {
    fn default() -> Self {
        Self {
            synced_tick: None,
            resets: 0,
            shots: Vec::new(),
            last_wreck: None,
            smoking: Pool::new(MAX_SMOKING_WRECKS),
            columns: Pool::new(field::MAX_COLUMNS),
            tracks: field::Tracks::default(),
            falls: Vec::new(),
            rng: Rng(0x9e37_79b9),
        }
    }
}

/// A small generator for the look of effects, which are client-only.
#[derive(Clone, Copy, Debug)]
pub struct Rng(pub u32);

impl Rng {
    /// In [0, 1).
    pub fn f(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }

    /// In [-1, 1).
    fn signed(&mut self) -> f32 {
        2.0 * self.f() - 1.0
    }

    fn angle(&mut self) -> f32 {
        self.f() * std::f32::consts::TAU
    }
}

/// The shots of `prev` that are not in `cur`. Both are sorted by ID.
fn vanished<'a>(prev: &'a [Shot], cur: &'a [Shot]) -> impl Iterator<Item = &'a Shot> {
    let mut j = 0;
    prev.iter().filter(move |s| {
        while j < cur.len() && cur[j].id < s.id {
            j += 1;
        }
        !(j < cur.len() && cur[j].id == s.id)
    })
}

/// After each tick, starts its effects: muzzle flashes for new shots and
/// beams, explosions for blasts and deaths, puffs for other hits, and
/// smoke from damaged units and fresh wrecks.
#[allow(clippy::too_many_arguments)]
fn emit_effects(
    game: Res<Game>,
    time: Res<Time<Real>>,
    rts: Res<RtsCamera>,
    viewpoint: Res<Viewpoint>,
    camera: Single<&Transform, With<Camera>>,
    frame: Res<crate::frame::Frame>,
    models: Res<crate::models::ModelAssets>,
    mut state: ResMut<FxState>,
    mut particles: ResMut<Particles>,
) {
    if state.resets != frame.resets {
        // A load or seek: shots and wreck IDs from before mean nothing now.
        state.resets = frame.resets;
        state.synced_tick = None;
        state.last_wreck = None;
        state.shots.clear();
        state.falls.clear();
        state.smoking.retain(|_| false);
        state.columns.retain(|_| false);
        state.tracks.clear();
    }
    let tick = game.sim.current_tick();
    if state.synced_tick == Some(tick) {
        return;
    }
    let first = state.synced_tick.is_none();
    let since = state.synced_tick.unwrap_or(tick);
    state.synced_tick = Some(tick);
    let sim = &game.sim;
    let state = &mut *state;
    let fx = &mut *particles;
    let rng = &mut state.rng;
    let now = time.elapsed_secs();
    let eye = camera.translation;
    let reach2 = (rts.dist * FX_REACH).powi(2);
    let show = !first && !rts.is_strategic();
    let forward = camera.rotation * Vec3::NEG_Z;
    // Near enough, and within a cone a little wider than the view.
    let near = |p: Vec3| {
        let d = p - eye;
        let d2 = d.length_squared();
        show && d2 < reach2 && d.dot(forward) > VIEW_CONE_COS * d2.sqrt()
    };
    let sees = |p: sim::Vec3| viewpoint.sees(sim, p.xy());

    // Shots: muzzle flashes for new ones, puffs where those without a
    // blast hit. Blasts come with the impacts below.
    let p = sim.projectiles();
    let mut shots: Vec<Shot> = (0..p.len())
        .map(|k| Shot {
            id: p.ids()[k].0,
            pos: p.positions()[k],
            vel: p.velocities()[k],
            weapon: p.weapons()[k],
            age: p.ages()[k],
        })
        .collect();
    if !shots.is_sorted_by_key(|s| s.id) {
        shots.sort_unstable_by_key(|s| s.id);
    }
    for k in 0..p.len() {
        let at = to_world(p.positions()[k]);
        if p.ages()[k] != 0 || !near(at) {
            continue;
        }
        let owner = p.owners()[k];
        if viewpoint.0 != Some(owner) && !sees(p.positions()[k]) {
            continue;
        }
        let vel = to_world(p.velocities()[k]);
        muzzle_flash(fx, rng, now, at, vel, p.weapons()[k].def(), owner);
    }
    // Where shields stopped shots this tick: those get a ripple below
    // instead of a puff.
    let stopped: Vec<sim::Vec3> = sim
        .impacts()
        .iter()
        .filter(|i| i.shield.is_some())
        .map(|i| i.pos)
        .collect();
    for s in vanished(&state.shots, &shots) {
        let w = s.weapon.def();
        if w.damage_radius > 0.0 || s.age + 1 > lifetime_ticks(w) {
            continue;
        }
        // It hit somewhere along its last step; take the middle.
        let hit = s.pos + s.vel * (0.5 * sim::TICK_SECONDS);
        let at = to_world(hit);
        if !near(at) || !sees(hit) {
            continue;
        }
        let end = s.pos + s.vel * sim::TICK_SECONDS;
        if !stopped.iter().any(|&q| on_segment(s.pos, end, q)) {
            hit_puff(fx, rng, now, at, 1.0);
        }
    }
    state.shots = shots;

    // Beams: a glow at the muzzle every tick they fire.
    for b in sim.beams() {
        let at = to_world(b.from);
        if near(at) && (viewpoint.0 == Some(b.owner) || sees(b.from)) {
            let colour = fx_colour(b.owner)
                .mix(&Color::srgb(0.6, 1.0, 1.0), 0.5)
                .to_linear();
            fx.glow.push(Particle {
                pos: at,
                born: now,
                life: 0.12,
                size: [1.6, 2.2],
                colour: [colour, colour.with_alpha(0.0)],
                spin: rng.angle(),
                ..default()
            });
        }
    }

    // Impacts: a ripple where a shield stopped the shot, else an
    // explosion for a blast and a spark for an instant hit.
    let mut ripples = 0;
    for i in sim.impacts() {
        let at = to_world(i.pos);
        if !near(at) || !sees(i.pos) {
            continue;
        }
        if let Some(centre) = i.shield {
            if ripples < RIPPLES_PER_TICK {
                ripples += 1;
                let colour = ripple_colour(sim, centre);
                shield_ripple(fx, rng, now, at, to_world(centre), colour);
            }
        } else if i.radius > 0.0 {
            explosion(fx, rng, now, at, i.radius);
            let map = sim.heightmap();
            let h = map.sample(i.pos.xy());
            if i.pos.z - h < 0.5 * i.radius {
                let ground = to_world(sim::Vec3::new(i.pos.x, i.pos.y, h));
                ground_blast(
                    fx,
                    rng,
                    now,
                    ground,
                    ground_normal(map, i.pos.xy()),
                    i.radius,
                );
            }
        } else {
            hit_puff(fx, rng, now, at, 0.6);
        }
    }

    // Deaths: each new wreck explodes and smokes for a while.
    let w = sim.wrecks();
    let last = state.last_wreck;
    for k in 0..w.len() {
        let id = w.ids()[k].0;
        if last.is_some_and(|l| id <= l) {
            continue;
        }
        state.last_wreck = Some(state.last_wreck.map_or(id, |l| l.max(id)));
        if first {
            continue;
        }
        let pos = to_world(w.positions()[k]);
        let radius = w.sources()[k].radius();
        state.smoking.push(SmokingWreck {
            pos,
            radius,
            born: now,
        });
        let tall = radius >= COLUMN_RADIUS_M || rng.f() * COLUMN_ONE_IN < 1.0;
        if tall && !state.columns.iter().any(|c| c.crowds(pos)) {
            state.columns.push(field::Column::new(pos, radius, now));
        }
        if near(pos) && sees(w.positions()[k]) {
            let r = (radius * 1.4).clamp(3.0, 30.0);
            let middle = pos + Vec3::Y * radius * 0.5;
            explosion(fx, rng, now, middle, r);
            field::debris(fx, rng, now, middle, radius);
        }
    }
    // Falling aircraft: a burst in the air where each died, and dust and
    // a scorch where each lands, under the wreck's explosion above.
    let map = sim.heightmap();
    for f in frame.falls.iter().filter(|f| !first && f.tick >= since) {
        let at = to_world(f.start);
        if near(at) && (viewpoint.0 == Some(f.owner) || sees(f.start)) {
            let r = (f.unit_type.def().radius * 1.2).clamp(3.0, 20.0);
            explosion(fx, rng, now, at, r);
        }
    }
    for f in state.falls.iter().filter(|f| !first && f.land_tick < tick) {
        let at = to_world(f.land);
        if near(at) && sees(f.land) {
            let r = (f.unit_type.def().radius * 2.0).clamp(4.0, 30.0);
            ground_blast(fx, rng, now, at, ground_normal(map, f.land.xy()), r);
        }
    }
    state.falls.clone_from(&frame.falls);

    state.smoking.retain(|s| now - s.born < WRECK_SMOKE_SECS);
    // Columns go up wherever the camera is, so that they already stand
    // when it turns to them.
    state.columns.retain(|c| c.alive(now));
    for c in state.columns.iter() {
        if viewpoint.sees(sim, to_ground(c.pos)) {
            c.smoke(fx, rng, now);
        }
    }
    if !show {
        state.tracks.clear();
        return;
    }

    // Track marks and dust, from land units on the move.
    let u = &frame.units;
    let mut dust: Vec<usize> = Vec::new();
    state.tracks.begin();
    for i in 0..u.len() {
        if !u.shown[i] || u.is_air(i) || !near(u.cur[i]) {
            continue;
        }
        let rig = models.units[usize::from(u.types[i].0)].rig.as_ref();
        if let Some(rig) = rig.filter(|r| r.gait.is_none() && r.half > 0.0) {
            let normal = |p: Vec3| ground_normal(map, to_ground(p));
            // The track is about as wide as a third of the way out to it.
            let half = rig.half * 1.25;
            let mark = state.tracks.roll(u.ids[i], u.cur[i], half, normal, now);
            if let Some(mark) = mark {
                fx.tracks.push(mark);
            }
        }
        let speed = u.vel[i].xy().length();
        if speed > 1.0 && rng.f() * DUST_SPEED < speed {
            dust.push(i);
        }
    }
    state.tracks.end();
    let step = dust.len().div_ceil(DUST_PER_TICK).max(1);
    let offset = (rng.f() * step as f32) as usize;
    for &i in dust.iter().skip(offset).step_by(step) {
        let radius = u.types[i].def().radius;
        field::dust_puff(fx, rng, now, u.cur[i], to_world(u.vel[i]), radius);
    }

    // Trails behind falling hulls, along the tick the hull is drawn over
    // next, so the smoke stays behind it.
    for f in frame.falls.iter().take(MAX_TRAILS) {
        let radius = f.unit_type.def().radius;
        let t0 = frame.fall_time(f, 0.0);
        let hull = to_world(f.pos_at(t0, map));
        if !near(hull) {
            continue;
        }
        for k in 0..TRAIL_PUFFS {
            let t = t0 - k as f32 * sim::TICK_SECONDS / TRAIL_PUFFS as f32;
            trail_puff(fx, rng, now, to_world(f.pos_at(t, map)), radius);
        }
        fx.glow.push(Particle {
            pos: hull,
            born: now,
            life: 0.15,
            size: [radius * 0.5, radius * 0.8],
            colour: [
                LinearRgba::new(1.0, 0.5, 0.1, 0.9),
                LinearRgba::new(0.7, 0.15, 0.0, 0.0),
            ],
            spin: rng.angle(),
            ..default()
        });
    }

    // Smoke: from damaged units and fresh wrecks, within a budget per
    // tick.
    let mut puffs: Vec<(Vec3, f32, f32)> = Vec::new();
    let u = sim.units();
    for i in 0..u.len() {
        let t = u.types()[i].def();
        let frac = u.health()[i] / t.health;
        if frac >= SMOKE_HEALTH {
            continue;
        }
        let at = to_world(sim::combat::centre(u.positions()[i], t));
        if !near(at) || !viewpoint.shows_unit(sim, i) {
            continue;
        }
        let severity = 1.0 - (frac / SMOKE_HEALTH).max(0.0);
        if rng.f() < 0.3 + 0.6 * severity {
            puffs.push((at + Vec3::Y * t.radius * 0.6, t.radius, severity));
        }
        if frac < FIRE_HEALTH && rng.f() < 0.5 {
            field::flame(fx, rng, now, at, t.radius);
        }
    }
    let mut flames = 0;
    for s in state.smoking.iter().rev() {
        let age = (now - s.born) / WRECK_SMOKE_SECS;
        if !near(s.pos) || !viewpoint.sees(sim, to_ground(s.pos)) {
            continue;
        }
        let burning = 1.0 - (now - s.born) / WRECK_FIRE_SECS;
        if flames < FLAMES_PER_TICK && rng.f() < burning.max(0.0).sqrt().min(0.7) {
            flames += 1;
            let at = s.pos + Vec3::Y * s.radius * 0.25;
            field::flame(fx, rng, now, at, s.radius.min(20.0));
        }
        if rng.f() < 0.9 * (1.0 - age) + 0.1 {
            puffs.push((s.pos + Vec3::Y * s.radius * 0.3, s.radius, 1.0 - age));
        }
    }
    let step = puffs.len().div_ceil(SMOKE_PUFFS_PER_TICK).max(1);
    let offset = (rng.f() * step as f32) as usize;
    for &(at, radius, heat) in puffs.iter().skip(offset).step_by(step) {
        smoke_puff(fx, rng, now, at, radius, heat);
    }

    // Build streams: from each working engineer to what it builds or
    // repairs, or from the wreck it reclaims to it, nearest first.
    let st = sim.structures();
    let w = sim.wrecks();
    let mut streams: Vec<(f32, Vec3, Vec3, bool)> = Vec::new();
    for i in 0..u.len() {
        let target = match u.work()[i].active {
            sim::Active::None => continue,
            sim::Active::Build(h) | sim::Active::Repair(sim::Target::Structure(h)) => {
                st.dense_index(h).map(|j| (st.aim_point(j), false))
            }
            sim::Active::Repair(sim::Target::Unit(h)) => u.dense_index(h).map(|k| {
                (
                    sim::combat::centre(u.positions()[k], u.types()[k].def()),
                    false,
                )
            }),
            sim::Active::Reclaim(h) => w.dense_index(h).map(|k| (w.positions()[k], true)),
        };
        let Some((target, reclaim)) = target else {
            continue;
        };
        let t = u.types()[i].def();
        let at = to_world(sim::combat::centre(u.positions()[i], t)) + Vec3::Y * (t.radius * 0.5);
        if !near(at) || !viewpoint.shows_unit(sim, i) {
            continue;
        }
        let target = to_world(target);
        let (from, to) = if reclaim { (target, at) } else { (at, target) };
        streams.push((at.distance_squared(eye), from, to, reclaim));
    }
    if streams.len() > STREAM_ENGINEERS {
        streams.select_nth_unstable_by(STREAM_ENGINEERS, |a, b| a.0.total_cmp(&b.0));
        streams.truncate(STREAM_ENGINEERS);
    }
    for &(_, from, to, reclaim) in &streams {
        build_stream(fx, rng, now, from, to, reclaim);
    }
}

/// One tick of a build stream from `from` to `to`: cyan sparks for
/// building and repair, amber for reclaim. The sparks leave through the
/// tick, each hidden until it is born, and each fades as it arrives.
fn build_stream(fx: &mut Particles, rng: &mut Rng, now: f32, from: Vec3, to: Vec3, reclaim: bool) {
    let d = to - from;
    let len = d.length();
    if len < 0.5 {
        return;
    }
    let dir = d / len;
    let life = (len / STREAM_SPEED).clamp(0.1, STREAM_MAX_LIFE);
    let colour = if reclaim {
        Color::srgb(1.0, 0.7, 0.2)
    } else {
        Color::srgb(0.3, 0.9, 1.0)
    }
    .to_linear();
    let (e1, e2) = tangents(dir);
    let gap = sim::TICK_SECONDS / STREAM_PER_TICK as f32;
    for k in 0..STREAM_PER_TICK {
        // Leave a little off the line, and arrive on it.
        let off = (e1 * rng.signed() + e2 * rng.signed()) * 0.3;
        fx.glow.push(Particle {
            pos: from + off,
            vel: (d - off) / life,
            born: now + (k as f32 + rng.f()) * gap,
            life,
            size: [0.45, 0.3],
            colour: [colour.with_alpha(0.9), colour.with_alpha(0.3)],
            fade_in: 0.15,
            stretch: dir * 1.8,
            ..default()
        });
    }
}

/// A flash at the muzzle, stretched along the shot and sized by the
/// weapon; artillery and missiles add a puff of smoke.
fn muzzle_flash(
    fx: &mut Particles,
    rng: &mut Rng,
    now: f32,
    at: Vec3,
    vel: Vec3,
    w: &sim::Weapon,
    owner: u8,
) {
    let dir = vel.normalize_or_zero();
    let (size, stretch, smoke) = match w.kind {
        WeaponKind::Direct => (1.8 + 0.1 * w.damage_radius, 2.2, false),
        WeaponKind::Ballistic => ((1.8 + 0.3 * w.damage_radius).min(10.0), 1.8, true),
        WeaponKind::Homing { .. } => (1.4, 1.0, true),
        WeaponKind::Bomb | WeaponKind::Instant { .. } | WeaponKind::Slug => return,
    };
    let hot = fx_colour(owner)
        .mix(&Color::srgb(1.0, 0.9, 0.55), 0.6)
        .to_linear();
    fx.glow.push(Particle {
        pos: at + dir * size,
        born: now,
        life: 0.1,
        size: [size, size * 1.3],
        colour: [hot, hot.with_alpha(0.0)],
        spin: rng.angle(),
        stretch: dir * stretch,
        ..default()
    });
    fx.glow.push(Particle {
        pos: at,
        born: now,
        life: 0.08,
        size: [size * 0.8, size],
        colour: [LinearRgba::new(1.0, 0.95, 0.8, 1.0), LinearRgba::NONE],
        spin: rng.angle(),
        ..default()
    });
    if smoke {
        fx.smoke.push(Particle {
            pos: at + dir * size,
            vel: dir * 6.0 + Vec3::Y * 1.5,
            drag: 1.5,
            born: now,
            life: 1.2 + 0.4 * rng.f(),
            size: [size * 0.6, size * 1.8],
            colour: [
                LinearRgba::new(0.55, 0.53, 0.5, 0.45),
                LinearRgba::new(0.6, 0.6, 0.6, 0.0),
            ],
            fade_in: 0.1,
            spin: rng.angle(),
            ..default()
        });
    }
}

/// An explosion of blast radius `r`: a white flash, a fireball, sparks
/// thrown outwards, and smoke that rises and spreads.
fn explosion(fx: &mut Particles, rng: &mut Rng, now: f32, at: Vec3, r: f32) {
    fx.glow.push(Particle {
        pos: at,
        born: now,
        life: 0.3,
        size: [r * 0.8, r * 1.4],
        colour: [
            LinearRgba::new(1.0, 0.95, 0.75, 1.0),
            LinearRgba::new(1.0, 0.6, 0.2, 0.0),
        ],
        spin: rng.angle(),
        ..default()
    });
    for _ in 0..2 {
        fx.glow.push(Particle {
            pos: at + Vec3::new(rng.signed(), 0.2, rng.signed()) * r * 0.3,
            vel: Vec3::new(rng.signed(), 1.0, rng.signed()) * r * 0.6,
            drag: 2.0,
            born: now,
            life: 0.45 + 0.2 * rng.f(),
            size: [r * 0.45, r * 0.85],
            colour: [
                LinearRgba::new(1.0, 0.38, 0.06, 1.0),
                LinearRgba::new(0.5, 0.08, 0.0, 0.0),
            ],
            spin: rng.angle(),
            ..default()
        });
    }
    let sparks = 3 + (r / 6.0).min(5.0) as usize;
    let speed = 14.0 * r.sqrt();
    for _ in 0..sparks {
        let dir = Vec3::new(rng.signed(), 0.4 + 0.6 * rng.f(), rng.signed()).normalize();
        fx.glow.push(Particle {
            pos: at,
            vel: dir * speed * (0.6 + 0.4 * rng.f()),
            drag: 3.0,
            born: now,
            life: 0.35 + 0.2 * rng.f(),
            size: [0.25 + 0.04 * r, 0.15],
            colour: [
                LinearRgba::new(1.0, 0.8, 0.4, 1.0),
                LinearRgba::new(1.0, 0.3, 0.0, 0.0),
            ],
            stretch: dir * 4.0,
            ..default()
        });
    }
    let puffs = 1 + (r / 8.0).min(3.0) as usize;
    for _ in 0..puffs {
        fx.smoke.push(Particle {
            pos: at + Vec3::new(rng.signed(), 0.3, rng.signed()) * r * 0.4,
            vel: Vec3::new(rng.signed() * 0.3, 1.0, rng.signed() * 0.3) * (2.0 + r * 0.4),
            drag: 0.5,
            born: now,
            life: 2.5 + 1.5 * rng.f(),
            size: [r * 0.5, r * 1.6],
            colour: [
                LinearRgba::new(0.14, 0.12, 0.1, 0.85),
                LinearRgba::new(0.32, 0.32, 0.32, 0.0),
            ],
            fade_in: 0.06,
            spin: rng.angle(),
            ..default()
        });
    }
}

/// Seconds a blast's scorch stays on the ground.
const SCORCH_SECS: f32 = 6.0;

/// Where a blast of radius `r` meets the ground at `at`, whose unit normal
/// is `normal`: a flash of light over the ground the blast covers, a ring
/// of dust thrown out to the blast radius, and a dark scorch that fades.
fn ground_blast(fx: &mut Particles, rng: &mut Rng, now: f32, at: Vec3, normal: Vec3, r: f32) {
    let (e1, e2) = tangents(normal);
    fx.glow.push(Particle {
        pos: at,
        born: now,
        life: 0.4,
        size: [r * 0.7, r * 1.05],
        colour: [
            LinearRgba::new(1.0, 0.55, 0.18, 0.9),
            LinearRgba::new(1.0, 0.3, 0.05, 0.0),
        ],
        spin: rng.angle(),
        ground: normal,
        ..default()
    });
    let n = (6.0 + r * 0.4).min(20.0) as usize;
    let turn = std::f32::consts::TAU / n as f32;
    for k in 0..n {
        let a = (k as f32 + 0.5 * rng.f()) * turn;
        let out = e1 * a.cos() + e2 * a.sin();
        fx.smoke.push(Particle {
            pos: at + out * (r * 0.35) + normal * (r * 0.05),
            vel: out * (r * 1.4) + normal * (r * 0.15),
            drag: 2.5,
            born: now,
            life: 1.4 + 0.6 * rng.f(),
            size: [r * 0.18, r * 0.42],
            colour: [
                LinearRgba::new(0.42, 0.37, 0.3, 0.8),
                LinearRgba::new(0.5, 0.47, 0.42, 0.0),
            ],
            fade_in: 0.05,
            spin: rng.angle(),
            ..default()
        });
    }
    fx.smoke.push(Particle {
        pos: at,
        born: now,
        life: SCORCH_SECS,
        size: [r * 0.9, r],
        colour: [
            LinearRgba::new(0.03, 0.025, 0.02, 0.9),
            LinearRgba::new(0.03, 0.025, 0.02, 0.0),
        ],
        fade_in: 0.02,
        spin: rng.angle(),
        ground: normal,
        ..default()
    });
}

/// Two unit vectors at right angles to each other and to the unit vector
/// `n`.
fn tangents(n: Vec3) -> (Vec3, Vec3) {
    let side = if n.x.abs() < 0.9 { Vec3::X } else { Vec3::Z };
    let e1 = n.cross(side).normalize();
    (e1, n.cross(e1))
}

/// Whether `q` lies within a metre of the segment from `a` to `b`.
fn on_segment(a: sim::Vec3, b: sim::Vec3, q: sim::Vec3) -> bool {
    let ab = b - a;
    let t = ((q - a).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
    (a + ab * t - q).length_squared() < 1.0
}

/// Where a shield stopped a shot, at `at` on the bubble round `centre`: a
/// flash lying on the bubble, a bright spark, and a ring of sparks that
/// spreads [`RIPPLE_REACH`] metres over the bubble's surface.
fn shield_ripple(
    fx: &mut Particles,
    rng: &mut Rng,
    now: f32,
    at: Vec3,
    centre: Vec3,
    colour: Color,
) {
    let out = at - centre;
    let r = out.length();
    if r < 1.0 {
        return;
    }
    let n = out / r;
    let (e1, e2) = tangents(n);
    let colour = colour.to_linear();
    fx.glow.push(Particle {
        pos: at,
        born: now,
        life: 0.4,
        size: [1.5, RIPPLE_REACH * 0.9],
        colour: [colour.with_alpha(0.8), colour.with_alpha(0.0)],
        spin: rng.angle(),
        ground: n,
        ..default()
    });
    fx.glow.push(Particle {
        pos: at,
        born: now,
        life: 0.12,
        size: [1.2, 2.0],
        colour: [LinearRgba::new(0.9, 1.0, 1.0, 1.0), LinearRgba::NONE],
        spin: rng.angle(),
        ..default()
    });
    // Each spark flies straight, aimed inwards by the bubble's sag at its
    // full reach, so it ends on the bubble instead of off it.
    let bend = RIPPLE_REACH / (2.0 * r);
    let speed = RIPPLE_REACH * (1.0 + RIPPLE_DRAG * RIPPLE_LIFE) / RIPPLE_LIFE;
    let turn = std::f32::consts::TAU / RIPPLE_SPARKS as f32;
    let a0 = rng.angle();
    for k in 0..RIPPLE_SPARKS {
        let a = a0 + k as f32 * turn;
        let t = e1 * a.cos() + e2 * a.sin();
        fx.glow.push(Particle {
            pos: at,
            vel: (t - n * bend) * speed,
            drag: RIPPLE_DRAG,
            born: now,
            life: RIPPLE_LIFE,
            size: [0.45, 0.8],
            colour: [colour, colour.with_alpha(0.0)],
            stretch: t * 1.5,
            ..default()
        });
    }
}

/// The colour of the dome whose bubble is centred on `centre`, at its
/// health now, lightened for a ripple on it.
fn ripple_colour(sim: &sim::Sim, centre: sim::Vec3) -> Color {
    let s = sim.structures();
    let health = (0..s.len())
        .find_map(|j| {
            let stats = s.types()[j].def().shield?;
            (s.shield_centre(j) == centre).then(|| s.shields()[j].hp / stats.health)
        })
        .unwrap_or(1.0);
    crate::view::dome_colour(health.clamp(0.0, 1.0)).mix(&Color::WHITE, RIPPLE_LIGHTEN)
}

/// The ground's unit normal at `p`, in Bevy axes.
fn ground_normal(map: &sim::Heightmap, p: sim::Vec2) -> Vec3 {
    const D: f32 = 5.0;
    let h = |dx: f32, dy: f32| map.sample(p + sim::Vec2::new(dx, dy));
    let gx = (h(D, 0.0) - h(-D, 0.0)) / (2.0 * D);
    let gy = (h(0.0, D) - h(0.0, -D)) / (2.0 * D);
    to_world(sim::Vec3::new(-gx, -gy, 1.0)).normalize()
}

/// A small flash and a puff of dust where a shot without a blast hit;
/// `scale` is 1 for a shell, less for an instant hit.
fn hit_puff(fx: &mut Particles, rng: &mut Rng, now: f32, at: Vec3, scale: f32) {
    fx.glow.push(Particle {
        pos: at,
        born: now,
        life: 0.14,
        size: [1.4 * scale, 2.2 * scale],
        colour: [
            LinearRgba::new(1.0, 0.9, 0.6, 1.0),
            LinearRgba::new(1.0, 0.5, 0.1, 0.0),
        ],
        spin: rng.angle(),
        ..default()
    });
    fx.smoke.push(Particle {
        pos: at,
        vel: Vec3::new(rng.signed(), 1.5, rng.signed()) * 1.5,
        drag: 1.0,
        born: now,
        life: 0.9 + 0.4 * rng.f(),
        size: [scale, 3.0 * scale],
        colour: [
            LinearRgba::new(0.4, 0.36, 0.3, 0.5),
            LinearRgba::new(0.45, 0.42, 0.38, 0.0),
        ],
        fade_in: 0.1,
        spin: rng.angle(),
        ..default()
    });
}

/// A puff of smoke from a damaged unit or a wreck of radius `radius`;
/// `heat` from 0 to 1 makes it darker and denser.
fn smoke_puff(fx: &mut Particles, rng: &mut Rng, now: f32, at: Vec3, radius: f32, heat: f32) {
    let dark = 0.28 - 0.18 * heat;
    fx.smoke.push(Particle {
        pos: at + Vec3::new(rng.signed(), 0.0, rng.signed()) * radius * 0.2,
        vel: Vec3::new(rng.signed() * 0.8, 4.0 + 2.0 * rng.f(), rng.signed() * 0.8),
        drag: 0.25,
        born: now,
        life: 2.2 + 0.8 * rng.f(),
        size: [radius * 0.35, radius * (1.0 + 0.6 * heat)],
        colour: [
            LinearRgba::new(dark, dark, dark, 0.45 + 0.3 * heat),
            LinearRgba::new(0.35, 0.35, 0.35, 0.0),
        ],
        fade_in: 0.1,
        spin: rng.angle(),
        ..default()
    });
}

/// A puff of the dark smoke a falling hull of radius `radius` trails.
fn trail_puff(fx: &mut Particles, rng: &mut Rng, now: f32, at: Vec3, radius: f32) {
    let jitter = Vec3::new(rng.signed(), rng.signed(), rng.signed()) * radius * 0.15;
    fx.smoke.push(Particle {
        pos: at + jitter,
        vel: Vec3::new(rng.signed() * 0.5, 1.5, rng.signed() * 0.5),
        drag: 0.3,
        born: now,
        life: 2.5 + rng.f(),
        size: [radius * 0.4, radius * 1.5],
        colour: [
            LinearRgba::new(0.1, 0.09, 0.08, 0.75),
            LinearRgba::new(0.35, 0.35, 0.35, 0.0),
        ],
        fade_in: 0.05,
        spin: rng.angle(),
        ..default()
    });
}

/// A colour for effects from `owner`'s weapons: its colour, much lighter.
fn fx_colour(owner: u8) -> Color {
    PLAYER_COLOURS[usize::from(owner).min(PLAYER_COLOURS.len() - 1)]
        .mix(&Color::srgb(1.0, 0.95, 0.6), 0.6)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim::UnitTypeId;
    use sim::projectiles::WeaponSource;

    fn shot(id: u64) -> Shot {
        Shot {
            id,
            pos: sim::Vec3::ZERO,
            vel: sim::Vec3::ZERO,
            weapon: WeaponRef {
                source: WeaponSource::Unit(UnitTypeId::LIGHT_TANK),
                slot: 0,
            },
            age: 0,
        }
    }

    #[test]
    fn vanished_finds_shots_gone_since_the_last_tick() {
        let prev: Vec<Shot> = [1, 3, 4, 7, 9].map(shot).to_vec();
        let cur: Vec<Shot> = [3, 7, 10, 11].map(shot).to_vec();
        let gone: Vec<u64> = vanished(&prev, &cur).map(|s| s.id).collect();
        assert_eq!(gone, [1, 4, 9]);
        assert_eq!(vanished(&prev, &[]).count(), prev.len());
        assert_eq!(vanished(&[], &cur).count(), 0);
    }

    #[test]
    fn effects_stay_within_their_pools() {
        let mut fx = Particles::default();
        let mut rng = Rng(1);
        for k in 0..10_000 {
            explosion(&mut fx, &mut rng, k as f32 * 0.001, Vec3::ZERO, 30.0);
            smoke_puff(&mut fx, &mut rng, 0.0, Vec3::ZERO, 5.0, 1.0);
        }
        assert_eq!(fx.glow.len(), particles::MAX_GLOW);
        assert_eq!(fx.smoke.len(), particles::MAX_SMOKE);
        // The oldest went first: the earliest left is recent.
        let oldest = fx.glow.iter().next().expect("full").born;
        assert!(oldest > 9.0, "oldest kept was born at {oldest}");
    }

    #[test]
    fn explosions_grow_with_blast_radius() {
        let size = |r: f32| {
            let mut fx = Particles::default();
            explosion(&mut fx, &mut Rng(7), 0.0, Vec3::ZERO, r);
            fx.glow.iter().map(|p| p.size[1]).fold(0.0, f32::max)
        };
        assert!(size(30.0) > 5.0 * size(4.0));
    }

    #[test]
    fn ground_blasts_ring_the_blast_radius_and_scorch() {
        let mut fx = Particles::default();
        let r = 16.0;
        ground_blast(&mut fx, &mut Rng(3), 0.0, Vec3::ZERO, Vec3::Y, r);
        let scorch: Vec<_> = fx.smoke.iter().filter(|p| p.ground != Vec3::ZERO).collect();
        assert_eq!(scorch.len(), 1);
        assert_eq!(scorch[0].ground, Vec3::Y);
        assert!(scorch[0].life > 3.0);
        // The flash on the ground covers the blast.
        let flash: Vec<_> = fx.glow.iter().filter(|p| p.ground != Vec3::ZERO).collect();
        assert_eq!(flash.len(), 1);
        assert!(flash[0].size[1] >= r);
        // The dust ends up near the blast's edge.
        for p in fx.smoke.iter().filter(|p| p.ground == Vec3::ZERO) {
            let end = p.pos + p.vel * (p.life / (1.0 + p.drag * p.life));
            let d = Vec2::new(end.x, end.z).length();
            assert!((0.6 * r..1.1 * r).contains(&d), "dust ends {d} m out");
        }
    }

    #[test]
    fn shield_ripples_spread_over_the_bubble() {
        let mut fx = Particles::default();
        let centre = Vec3::new(10.0, 5.0, -20.0);
        let r = 40.0;
        let n = Vec3::new(0.3, 0.8, -0.52).normalize();
        let at = centre + n * r;
        shield_ripple(&mut fx, &mut Rng(5), 0.0, at, centre, Color::WHITE);
        assert_eq!(fx.glow.len(), RIPPLE_SPARKS + 2);
        assert!(fx.smoke.is_empty());
        // The flash lies on the bubble.
        let flash: Vec<_> = fx.glow.iter().filter(|p| p.ground != Vec3::ZERO).collect();
        assert_eq!(flash.len(), 1);
        assert!(flash[0].ground.distance(n) < 1e-5);
        // The sparks spread round the hit and end on the bubble.
        let mut sum = Vec3::ZERO;
        for p in fx.glow.iter().filter(|p| p.vel != Vec3::ZERO) {
            let end = p.pos + p.vel * (p.life / (1.0 + p.drag * p.life));
            let off = (end.distance(centre) - r).abs();
            assert!(off < 0.3, "spark ends {off} m off the bubble");
            let spread = end.distance(at);
            assert!((0.9 * RIPPLE_REACH..1.1 * RIPPLE_REACH).contains(&spread));
            sum += end - at;
        }
        // Evenly round it: the ring's centre stays near the hit.
        assert!(sum.length() / (RIPPLE_SPARKS as f32) < 1.5);
        // A shield under heavy fire for the sparks' whole life fills at
        // most a third of the glow pool.
        let ticks = (RIPPLE_LIFE / sim::TICK_SECONDS).ceil() as usize;
        assert!(RIPPLES_PER_TICK * (RIPPLE_SPARKS + 2) * ticks <= particles::MAX_GLOW / 3);
    }

    #[test]
    fn build_streams_run_from_source_to_target_within_a_tick() {
        let mut fx = Particles::default();
        let from = Vec3::new(1.0, 2.0, 3.0);
        let to = Vec3::new(21.0, 6.0, -9.0);
        build_stream(&mut fx, &mut Rng(9), 10.0, from, to, false);
        assert_eq!(fx.glow.len(), STREAM_PER_TICK);
        for p in fx.glow.iter() {
            assert!((10.0..10.0 + sim::TICK_SECONDS).contains(&p.born));
            assert!(p.pos.distance(from) < 0.5);
            assert!((p.pos + p.vel * p.life).distance(to) < 1e-3);
            assert!(p.life <= STREAM_MAX_LIFE && p.fade_in > 0.0);
        }
        // Reclaim is amber, building cyan.
        let mut amber = Particles::default();
        build_stream(&mut amber, &mut Rng(9), 0.0, to, from, true);
        let c = |fx: &Particles| fx.glow.iter().next().unwrap().colour[0];
        assert!(c(&amber).red > c(&amber).blue && c(&fx).blue > c(&fx).red);
        // Nothing for an engineer on top of its target.
        let mut none = Particles::default();
        build_stream(&mut none, &mut Rng(9), 0.0, from, from, false);
        assert!(none.glow.is_empty());
        // The most streams at once, each for its sparks' whole life and
        // the tick they are born over, fill at most a quarter of the
        // glow pool.
        let ticks = (STREAM_MAX_LIFE / sim::TICK_SECONDS).ceil() as usize + 1;
        assert!(STREAM_ENGINEERS * STREAM_PER_TICK * ticks <= particles::MAX_GLOW / 4);
    }

    #[test]
    fn shots_stopped_on_their_last_step_are_found() {
        let a = sim::Vec3::new(0.0, 0.0, 10.0);
        let b = sim::Vec3::new(30.0, 0.0, 10.0);
        assert!(on_segment(a, b, sim::Vec3::new(12.0, 0.5, 10.0)));
        assert!(!on_segment(a, b, sim::Vec3::new(12.0, 2.0, 10.0)));
        assert!(!on_segment(a, b, sim::Vec3::new(32.0, 0.0, 10.0)));
        assert!(on_segment(a, a, a));
    }

    #[test]
    fn ground_normal_tilts_downhill() {
        // Rising towards +x in the simulation, which is +x in Bevy.
        // 2 m per 10 m sample, in steps of 1/64 m.
        let heights = (0..121).map(|k| (k % 11) as u16 * 128).collect();
        let map = sim::Heightmap::from_raw(11, 11, heights);
        let n = ground_normal(&map, sim::Vec2::new(50.0, 50.0));
        assert!((n.length() - 1.0).abs() < 1e-5);
        assert!(n.x < -0.1 && n.y > 0.9 && n.z.abs() < 1e-5, "{n}");
    }

    #[test]
    fn rng_stays_in_range() {
        let mut rng = Rng(42);
        for _ in 0..10_000 {
            let f = rng.f();
            assert!((0.0..1.0).contains(&f));
        }
    }
}
