//! Units and structures. Units have no Bevy entities: after each tick,
//! every unit the viewpoint shows goes into the instance batches of
//! [`crate::instancing`], one batch per mesh, and the vertex shader
//! interpolates between the last two ticks. Turrets are instances of
//! their own that turn towards their weapon's target. Units farther from
//! the camera than [`FAR_M`] draw their low-detail mesh, turret included.
//! Past the strategic-zoom threshold the models give way to flat icons of
//! constant screen size, drawn by [`crate::icons`]: the shape gives the
//! general type, a black marking the role and bars below it the tier.
//! Structures are their models on a plinth at the height of the highest
//! ground under them, with a foundation below where the ground falls
//! away further than the plinth reaches. A shield generator's bubble is a
//! translucent dome, cyan at full health and fading through amber to red
//! as it weakens; it is hidden while down. Unfinished sites are
//! translucent and grow with their build progress. At strategic zoom
//! structures are icons too. Wrecks are scorched copies of the unit or
//! structure models, left where they died; they are hidden at strategic
//! zoom. An aircraft that dies falls first: its own model, in its team
//! colours, follows the arc the simulation worked out, pitching down
//! along it and rolling, until the wreck appears where it lands. Deposits are green rings on the ground. Working
//! engineers' streams to what they work on are particles, in [`crate::fx`].
//!
//! Everything is drawn as the [`Viewpoint`] knows it: enemy units and
//! wrecks only in vision, and enemy structures out of vision as faded
//! ghosts of what was last seen there.

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::sync::Arc;

use bevy::prelude::*;
use sim::{StructureKind, StructureTypeId, WreckSource};

use crate::camera::{RtsCamera, metres_per_px};
use bevy::camera::primitives::{Frustum, Sphere as Bounds};

use crate::frame::Frame;
use crate::icons;
use crate::instancing::{Attitude, Batch, BatchKind, Instance, InstanceBatches, InstanceGlobals};
use crate::intel::Viewpoint;
use crate::lighting::contact::{ContactMesh, Footing};
use crate::lighting::{CascadeDepths, fit_cascades, shadow_length};
use crate::models::ModelAssets;
use crate::models::material::{TeamMaterial, TeamMaterials};
use crate::models::rig::{Motion, Rig};
use crate::models::structures::PLINTH_DEPTH_M;
use crate::{Game, to_world};

/// Height on screen of a land unit's icon, without its tier bars, in
/// logical pixels. Every icon is drawn at this scale.
pub const ICON_PX: f32 = 16.0;
/// Height of a structure above the highest ground under it, in metres.
const STRUCTURE_HEIGHT_M: f32 = 24.0;

/// Players the viewer draws in their own colours; later players share
/// the last colour.
pub const PLAYERS: usize = 8;

/// Player colours, and their names for the HUD.
pub const PLAYER_COLOURS: [Color; PLAYERS] = [
    Color::srgb(0.25, 0.55, 1.0),
    Color::srgb(1.0, 0.3, 0.2),
    Color::srgb(0.3, 0.85, 0.35),
    Color::srgb(1.0, 0.85, 0.2),
    Color::srgb(0.7, 0.4, 1.0),
    Color::srgb(1.0, 0.55, 0.1),
    Color::srgb(0.2, 0.9, 0.9),
    Color::srgb(1.0, 0.45, 0.75),
];
pub const PLAYER_NAMES: [&str; PLAYERS] = [
    "blue", "red", "green", "yellow", "purple", "orange", "cyan", "pink",
];

/// A player's colour.
pub fn player_colour(p: u8) -> Color {
    PLAYER_COLOURS[usize::from(p).min(PLAYERS - 1)]
}

/// A player's colour name.
pub fn player_name(p: u8) -> &'static str {
    PLAYER_NAMES[usize::from(p).min(PLAYERS - 1)]
}

pub struct ViewPlugin;

impl Plugin for ViewPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<UnitViews>()
            .init_resource::<StructureViews>()
            .init_resource::<WreckViews>()
            .init_resource::<FallViews>()
            .init_resource::<ShieldViews>()
            .add_systems(Startup, (load_assets, register_warm_up).chain())
            .add_systems(
                PostUpdate,
                cull_unit_batches
                    .after(bevy::camera::visibility::VisibilitySystems::UpdateFrusta)
                    .after(fit_cascades),
            )
            .add_systems(
                Update,
                (
                    (fill_unit_batches, set_fraction),
                    draw_falls,
                    (
                        (
                            sync_structures,
                            place_structure_icons,
                            aim_structure_turrets,
                        )
                            .chain(),
                        sync_wrecks,
                        sync_shields,
                        draw_deposits,
                    )
                        .in_set(crate::link::UsesGame),
                ),
            );
    }
}

#[derive(Resource)]
struct UnitAssets {
    /// Icons by unit type and by structure type.
    unit_icons: Vec<Handle<Mesh>>,
    structure_icons: Vec<Handle<Mesh>>,
    icon_materials: [Handle<StandardMaterial>; PLAYERS],
    /// Unfinished sites, by owner.
    site_materials: [Handle<StandardMaterial>; PLAYERS],
    /// Remembered enemy structures, by owner, as meshes and as icons.
    ghost_materials: [Handle<StandardMaterial>; PLAYERS],
    icon_ghost_materials: [Handle<StandardMaterial>; PLAYERS],
    /// A unit sphere for shield bubbles.
    dome: Handle<Mesh>,
    /// Bubble materials by owner and health, weakest first.
    dome_materials: [[Handle<StandardMaterial>; DOME_SHADES]; PLAYERS],
}

/// Steps of bubble health that get their own shade.
const DOME_SHADES: usize = 5;

/// How fast turrets turn, in radians per second.
const TURRET_TURN: f32 = 2.5;

/// A material of either kind, for entities that switch between models and
/// icons.
#[derive(Clone)]
enum Skin {
    Team(Handle<TeamMaterial>),
    Plain(Handle<StandardMaterial>),
}

/// Gives an entity a mesh and a material, removing a material of the
/// other kind.
fn dress(commands: &mut Commands, e: Entity, mesh: Handle<Mesh>, skin: Skin) {
    let mut entity = commands.entity(e);
    entity.insert(Mesh3d(mesh));
    match skin {
        Skin::Team(m) => {
            entity
                .remove::<MeshMaterial3d<StandardMaterial>>()
                .insert(MeshMaterial3d(m));
        }
        Skin::Plain(m) => {
            entity
                .remove::<MeshMaterial3d<TeamMaterial>>()
                .insert(MeshMaterial3d(m));
        }
    }
}

/// Shown, or hidden.
fn visible(shown: bool) -> Visibility {
    if shown {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    }
}

/// Units farther from the camera than this, in metres, switch to their
/// low-detail mesh; nearer than `NEAR_M`, back to full detail.
pub const FAR_M: f32 = 600.0;
const NEAR_M: f32 = 520.0;

/// A structure's turret, turned `yaw` radians from its body's nose.
#[derive(Component, Default)]
struct TurretView {
    yaw: f32,
}

/// How a unit was drawn at the last tick.
#[derive(Clone, Copy, Default)]
struct UnitDrawn {
    /// Turret yaw relative to the body, before and after the tick.
    turret_prev: f32,
    turret: f32,
    /// An aircraft's bank and pitch before and after the tick, and its
    /// velocity over the tick, in the simulation's frame.
    attitude_prev: Attitude,
    attitude: Attitude,
    vel: sim::Vec3,
    /// How far its gun has recoiled, before and after the tick, from 0 to
    /// 1, and how its hull rocks after it.
    recoil_prev: f32,
    recoil: f32,
    rock_prev: Attitude,
    rock: Attitude,
    /// Its tracks, wheels or legs before and after the tick.
    motion_prev: Motion,
    motion: Motion,
    /// Whether it shows its low-detail mesh.
    far: bool,
}

/// A hovering aircraft leans this many radians at top speed, nose down
/// when flying forward and to the side it slides.
const HOVER_LEAN: f32 = 0.2;
/// Nor does it lean more than this.
const HOVER_LEAN_MAX: f32 = 0.5;
/// A hovering aircraft moves this share of the way to its new lean each
/// tick, so that the jolts of its controller do not show.
const HOVER_EASE: f32 = 0.4;

/// How far a gun recoils, in footprint radii.
const RECOIL_RADII: f32 = 0.16;
/// The share of its recoil a gun has left after each tick.
const RECOIL_LEFT: f32 = 0.5;
/// A firing gun rocks its hull this many radians.
const ROCK: f32 = 0.055;
/// The hull swings back by this share of its rock each tick.
const ROCK_SWING: f32 = -0.45;

/// A hull's rock after a tick in which its gun, `yaw` radians to the left
/// of its nose, kicked with `kick` from 0 to 1: away from the shot, then
/// back and to rest within half a second.
fn rock(was: Attitude, yaw: f32, kick: f32) -> Attitude {
    let next = |was: f32, push: f32| {
        let r = was * ROCK_SWING + push * kick * ROCK;
        if r.abs() < 0.004 { 0.0 } else { r }
    };
    Attitude {
        roll: next(was.roll, yaw.sin()),
        pitch: next(was.pitch, yaw.cos()),
    }
}

/// An aircraft's bank and pitch after a tick, given its velocity `vel`
/// and turn rate over it, its heading, and how it was drawn before
/// (`None` when it was not). A fixed-wing aircraft banks as far as its
/// turn takes and points its nose along its climb. A hovering one leans
/// into its acceleration and its speed. Land units stay level.
fn attitude(
    t: &sim::UnitType,
    vel: sim::Vec3,
    yaw_rate: f32,
    heading: f32,
    was: Option<&UnitDrawn>,
    dt: f32,
) -> Attitude {
    const G: f32 = 9.81;
    match t.flight {
        sim::Flight::Ground => Attitude::default(),
        sim::Flight::Wing { .. } => {
            let speed = vel.xy().length();
            Attitude {
                roll: -(speed * yaw_rate / G).atan(),
                pitch: vel.z.atan2(speed),
            }
        }
        sim::Flight::Hover { .. } => {
            let v = vel.xy();
            let accel = was.map_or(sim::Vec2::ZERO, |w| (v - w.vel.xy()) / dt);
            let fwd = sim::Vec2::new(heading.cos(), heading.sin());
            let left = sim::Vec2::new(-fwd.y, fwd.x);
            // Lean down towards `axis` as the aircraft speeds up or
            // moves along it.
            let lean = |axis: sim::Vec2| {
                let a = -(accel.dot(axis) / G).atan() - HOVER_LEAN * v.dot(axis) / t.max_speed;
                a.clamp(-HOVER_LEAN_MAX, HOVER_LEAN_MAX)
            };
            let (pitch, roll) = (lean(fwd), lean(left));
            let before = was.map_or(Attitude::default(), |w| w.attitude);
            Attitude {
                roll: before.roll + (roll - before.roll) * HOVER_EASE,
                pitch: before.pitch + (pitch - before.pitch) * HOVER_EASE,
            }
        }
    }
}

/// The instance batches units are drawn in.
struct UnitBatches {
    types: Vec<TypeBatches>,
    /// Icons by unit type.
    icons: Vec<usize>,
    /// The dark patches under land units.
    contact: usize,
    staged: Vec<Staged>,
}

/// A unit type's body, turret (with its pivot) and low-detail batches, as
/// indices into [`UnitBatches::staged`].
#[derive(Clone, Copy)]
struct TypeBatches {
    body: usize,
    turret: Option<(usize, Vec3)>,
    far: usize,
    /// Where the body meets the ground.
    foot: Footing,
}

/// Every instance of one batch as of the last fill. Each frame the
/// instances in view are copied into the batch itself.
pub struct Staged {
    /// The batch's index in [`InstanceBatches`].
    pub batch: usize,
    /// The radius of a sphere about each instance's origin that holds
    /// its mesh, or `None` for icons, which are not culled.
    pub radius: Option<f32>,
    /// How far down the sun's rays its shadow falls, in metres.
    pub reach: f32,
    pub instances: Vec<Instance>,
}

/// How units are drawn.
#[derive(Resource, Default)]
pub struct UnitViews {
    /// How each unit was drawn, by ID, and last tick's map, kept for its
    /// capacity. Bevy's map hashes with foldhash, much faster than the
    /// standard library's SipHash on 16,000 units a tick.
    by_id: bevy::platform::collections::HashMap<u64, UnitDrawn>,
    spare: bevy::platform::collections::HashMap<u64, UnitDrawn>,
    batches: Option<UnitBatches>,
    /// Whether the staged instances changed since they were last culled.
    staged_changed: bool,
    /// The tick, reset count, strategic state and eye the batches were
    /// filled for.
    filled_tick: Option<u32>,
    resets: u32,
    strategic: bool,
    eye: Vec3,
    /// Units per player that the viewpoint shows.
    pub counts: [usize; PLAYERS],
    /// Aircraft per player that the viewpoint shows.
    pub aircraft: [usize; PLAYERS],
}

fn load_assets(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let unlit = |c: Color| StandardMaterial {
        base_color: c,
        unlit: true,
        ..default()
    };
    let faded = |c: Color| StandardMaterial {
        base_color: c.mix(&Color::srgb(0.5, 0.5, 0.5), 0.5).with_alpha(0.3),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        ..default()
    };
    commands.insert_resource(UnitAssets {
        unit_icons: (0..)
            .map(sim::UnitTypeId)
            .take_while(|t| t.get().is_some())
            .map(|t| meshes.add(icons::icon_mesh(icons::unit_icon(t))))
            .collect(),
        structure_icons: (0..)
            .map(StructureTypeId)
            .take_while(|t| t.get().is_some())
            .map(|t| meshes.add(icons::icon_mesh(icons::structure_icon(t))))
            .collect(),
        icon_materials: PLAYER_COLOURS.map(|c| materials.add(unlit(c))),
        site_materials: PLAYER_COLOURS.map(|c| {
            materials.add(StandardMaterial {
                base_color: c.mix(&Color::WHITE, 0.4).with_alpha(0.4),
                alpha_mode: AlphaMode::Blend,
                unlit: true,
                ..default()
            })
        }),
        ghost_materials: PLAYER_COLOURS.map(|c| materials.add(faded(c))),
        icon_ghost_materials: PLAYER_COLOURS.map(|c| {
            materials.add(StandardMaterial {
                base_color: c.mix(&Color::srgb(0.5, 0.5, 0.5), 0.4).with_alpha(0.45),
                ..faded(c)
            })
        }),
        dome: meshes.add(Sphere::new(1.0).mesh().uv(48, 24)),
        dome_materials: PLAYER_COLOURS.map(|c| {
            std::array::from_fn(|k| {
                let health = (k as f32 + 0.5) / DOME_SHADES as f32;
                let shade = dome_colour(health).mix(&c, 0.2);
                materials.add(StandardMaterial {
                    base_color: shade.with_alpha(0.16 + 0.16 * health),
                    emissive: LinearRgba::from(shade) * (0.3 + 0.5 * health),
                    alpha_mode: AlphaMode::Blend,
                    cull_mode: None,
                    unlit: true,
                    ..default()
                })
            })
        }),
    });
}

/// Registers every mesh and material pair the views draw, so their
/// pipelines compile at start-up and not on first sight: models,
/// turrets, foundations and wrecks with the team materials, sites and
/// ghosts, icons, and shield domes.
fn register_warm_up(
    assets: Res<UnitAssets>,
    models: Res<ModelAssets>,
    team: Res<TeamMaterials>,
    mut warm: ResMut<crate::warm_up::WarmUp>,
) {
    for m in &models.structures {
        warm.add(&m.body, team.player(0));
        if let Some((turret, _)) = &m.turret {
            warm.add(turret, team.player(0));
        }
        warm.add(&m.whole, team.wreck.clone());
        warm.add(&m.whole, assets.site_materials[0].clone());
        warm.add(&m.whole, assets.ghost_materials[0].clone());
    }
    for m in &models.units {
        warm.add(&m.whole, team.wreck.clone());
    }
    warm.add(&models.foundation, team.player(0));
    for icon in &assets.structure_icons {
        warm.add(icon, assets.icon_materials[0].clone());
        warm.add(icon, assets.icon_ghost_materials[0].clone());
    }
    warm.add(&assets.dome, assets.dome_materials[0][0].clone());
}

/// Spawns a turret for a model that has one, as a child of `parent`.
fn spawn_turret(
    commands: &mut Commands,
    parent: Entity,
    turret: &Option<(Handle<Mesh>, Vec3)>,
    material: Handle<TeamMaterial>,
    shown: bool,
) -> Option<Entity> {
    turret.as_ref().map(|(mesh, pivot)| {
        commands
            .spawn((
                TurretView::default(),
                Mesh3d(mesh.clone()),
                MeshMaterial3d(material),
                Transform::from_translation(*pivot),
                visible(shown),
                ChildOf(parent),
            ))
            .id()
    })
}

/// Seconds of game time per simulation tick.
const TICK_S: f32 = 0.1;

/// How far the eye moves, in metres, before the batches are filled again
/// between ticks, so the detail level follows the camera while paused.
const REFILL_MOVE_M: f32 = 20.0;

/// Above the highest cruise height, in metres, with room for a valley
/// under the aircraft.
const AIR_HEIGHT_M: f32 = 130.0;

/// Adds a batch for every unit mesh and icon.
fn make_batches(
    models: &ModelAssets,
    assets: &UnitAssets,
    meshes: &Assets<Mesh>,
    batches: &mut InstanceBatches,
    contact: &ContactMesh,
) -> UnitBatches {
    let mut staged = Vec::new();
    let mut add = |mesh: &Handle<Mesh>, kind, radius, reach, rig: &Option<Arc<Rig>>| {
        let batch = Batch::new(mesh.clone(), kind).rigged(rig.clone());
        batches.batches.push(batch);
        staged.push(Staged {
            batch: batches.batches.len() - 1,
            radius,
            reach,
            instances: Vec::new(),
        });
        staged.len() - 1
    };
    let live = BatchKind::Model { scorch: 0.0 };
    let types: Vec<_> = models
        .units
        .iter()
        .enumerate()
        .map(|(k, m)| {
            // The whole model at rest, about the body's origin, with
            // room for the turret to swing its barrel round.
            let radius = meshes
                .get(&m.whole)
                .and_then(|mesh| mesh.attribute(Mesh::ATTRIBUTE_POSITION))
                .and_then(|p| p.as_float3())
                .map_or(30.0, |p| {
                    1.25 * p
                        .iter()
                        .map(|&v| Vec3::from(v).length())
                        .fold(0.0, f32::max)
                });
            let air = sim::UnitTypeId(k as u8).def().layer == sim::Layer::Air;
            let reach = shadow_length(radius + if air { AIR_HEIGHT_M } else { 0.0 });
            let foot = meshes.get(&m.body).and_then(Footing::of);
            let body = add(&m.body, live, Some(radius), reach, &m.rig);
            let turret = m
                .turret
                .as_ref()
                .map(|(mesh, pivot)| (add(mesh, live, Some(radius), reach, &None), *pivot));
            TypeBatches {
                body,
                turret,
                far: add(&m.far, live, Some(radius), reach, &None),
                foot: foot.unwrap_or_default(),
            }
        })
        .collect();
    let icons = assets
        .unit_icons
        .iter()
        .map(|mesh| add(mesh, BatchKind::Icon { px: ICON_PX }, None, 0.0, &None))
        .collect();
    let widest = types.iter().map(|t: &TypeBatches| t.foot.half.length());
    let widest = 2.0 * widest.fold(1.0, f32::max);
    let contact = add(&contact.0, BatchKind::Contact, Some(widest), 0.0, &None);
    UnitBatches {
        types,
        icons,
        contact,
        staged,
    }
}

/// After each tick, turns turrets and refills the unit batches. Between
/// ticks, refills them when the zoom crosses the strategic threshold, the
/// frame is taken again, or the eye has moved far enough to change the
/// detail level.
#[allow(clippy::too_many_arguments)]
fn fill_unit_batches(
    frame: Res<Frame>,
    rts: Res<RtsCamera>,
    camera: Single<&Transform, With<Camera3d>>,
    models: Res<ModelAssets>,
    assets: Res<UnitAssets>,
    meshes: Res<Assets<Mesh>>,
    contact: Res<ContactMesh>,
    mut views: ResMut<UnitViews>,
    mut batches: ResMut<InstanceBatches>,
) {
    let Some(tick) = frame.tick else {
        return;
    };
    let strategic = rts.is_strategic();
    let eye = camera.translation;
    let views = &mut *views;
    let index = views
        .batches
        .get_or_insert_with(|| make_batches(&models, &assets, &meshes, &mut batches, &contact));
    if views.resets != frame.resets {
        // A load or seek: turret bearings and detail levels start afresh.
        views.resets = frame.resets;
        views.by_id.clear();
        views.filled_tick = None;
    }
    // Ticks since the last fill; more than one when a frame runs several.
    let ticks = views
        .filled_tick
        .map_or(1, |t| tick.saturating_sub(t).clamp(1, 10));
    let advance = views.filled_tick != Some(tick);
    let moved = !strategic && eye.distance_squared(views.eye) > REFILL_MOVE_M * REFILL_MOVE_M;
    if !(advance || frame.is_changed() || strategic != views.strategic || moved) {
        return;
    }
    views.filled_tick = Some(tick);
    views.staged_changed = true;
    views.strategic = strategic;
    views.eye = eye;
    let units = &frame.units;

    // Counted on every fill, so a new viewpoint counts at once.
    views.counts = [0; PLAYERS];
    views.aircraft = [0; PLAYERS];
    for i in (0..units.len()).filter(|&i| units.shown[i]) {
        let owner = usize::from(units.owners[i]).min(PLAYERS - 1);
        views.counts[owner] += 1;
        views.aircraft[owner] += usize::from(units.is_air(i));
    }
    if advance {
        std::mem::swap(&mut views.by_id, &mut views.spare);
        views.by_id.clear();
        views.by_id.reserve(units.len());
        let before = &views.spare;
        let step = TURRET_TURN * TICK_S * ticks as f32;
        let dt = TICK_S * ticks as f32;
        for i in 0..units.len() {
            let seen = before.get(&units.ids[i]);
            let was = seen.copied().unwrap_or_default();
            let want = units.aims[i].map_or(0.0, |a| a - units.headings[i]);
            let def = units.types[i].def();
            let (vel, heading) = (units.vel[i], units.headings[i]);
            let now = attitude(def, vel, units.yaw_rates[i], heading, seen, dt);
            // One step for each tick since the last fill, of which the last
            // is the one drawn, as the body is.
            let (motion_prev, motion) = models.units[usize::from(units.types[i].0)]
                .rig
                .as_ref()
                .map_or((was.motion, was.motion), |rig| {
                    let forward = vel.x * heading.cos() + vel.y * heading.sin();
                    let turned = turn_from(units.prev_headings[i], heading);
                    let step = |m: Motion| m.step(rig, forward * TICK_S, turned);
                    let before = (1..ticks).fold(was.motion, |m, _| step(m));
                    (before, step(before))
                });
            let kick = units.kicks[i];
            let recoil = was.recoil * RECOIL_LEFT + kick;
            views.by_id.insert(
                units.ids[i],
                UnitDrawn {
                    recoil_prev: was.recoil,
                    recoil: if recoil < 0.02 { 0.0 } else { recoil.min(1.0) },
                    rock_prev: was.rock,
                    rock: rock(was.rock, want, kick),
                    motion_prev,
                    motion,
                    turret_prev: was.turret,
                    turret: turn(was.turret, want, step),
                    attitude_prev: seen.map_or(now, |w| w.attitude),
                    attitude: now,
                    vel,
                    far: was.far,
                },
            );
        }
    }

    for s in &mut index.staged {
        s.instances.clear();
    }
    let staged = &mut index.staged;
    for i in 0..units.len() {
        if !units.shown[i] {
            continue;
        }
        let owner = u32::from(units.owners[i]).min(PLAYERS as u32 - 1);
        let t = units.types[i];
        if strategic {
            staged[index.icons[usize::from(t.0)]]
                .instances
                .push(Instance::icon(units.prev[i], units.cur[i], owner, 1.0));
            continue;
        }
        let drawn = views.by_id.entry(units.ids[i]).or_default();
        drawn.far = is_far(drawn.far, eye.distance_squared(units.cur[i]));
        let TypeBatches {
            body,
            turret,
            far,
            foot,
        } = index.types[usize::from(t.0)];
        // Vehicles rock as they fire. Legs keep their feet on the ground.
        let rig = models.units[usize::from(t.0)].rig.as_ref();
        let rocks = !units.is_air(i) && rig.is_none_or(|r| r.gait.is_none());
        let (att_prev, att) = if rocks {
            (drawn.rock_prev, drawn.rock)
        } else {
            (drawn.attitude_prev, drawn.attitude)
        };
        let instance = Instance::body(
            units.prev[i],
            units.prev_headings[i],
            units.cur[i],
            units.headings[i],
            owner,
        )
        .tilted(att_prev, att);
        staged[index.contact]
            .instances
            .push(Instance::contact(instance, foot, 1.0));
        if drawn.far {
            staged[far].instances.push(instance);
            continue;
        }
        // The body dips as it walks, and its turret with it.
        let (before, after) = Motion::pair(drawn.motion_prev, drawn.motion);
        let mut instance = instance;
        if let Some(gait) = rig.and_then(|r| r.gait) {
            instance.prev.y += gait.bob_at(before.phase, before.amp());
            instance.cur.y += gait.bob_at(after.phase, after.amp());
        }
        staged[body].instances.push(if rig.is_some() {
            instance.moving(before, after)
        } else {
            instance
        });
        if let Some((k, pivot)) = turret {
            let reach = RECOIL_RADII * t.def().radius;
            staged[k].instances.push(
                Instance::turret(instance, pivot, drawn.turret_prev, drawn.turret)
                    .recoiled(drawn.recoil_prev * reach, drawn.recoil * reach),
            );
        }
    }
}

/// Copies the staged instances in the camera's view into their batches,
/// when they or the view have changed. Runs after Bevy updates the
/// camera's frustum, so the cull matches the frame being drawn.
fn cull_unit_batches(
    camera: Single<(Ref<Frustum>, &GlobalTransform), With<Camera3d>>,
    depths: Res<CascadeDepths>,
    mut views: ResMut<UnitViews>,
    mut batches: ResMut<InstanceBatches>,
) {
    let views = &mut *views;
    let Some(index) = &views.batches else {
        return;
    };
    let (frustum, eye) = &*camera;
    if !views.staged_changed && !frustum.is_changed() {
        return;
    }
    views.staged_changed = false;
    cull(&index.staged, frustum, eye, &depths, &mut batches);
}

/// Copies the instances of `staged` that are in the view, and those whose
/// shadow may fall in it, into their batches.
pub fn cull(
    staged: &[Staged],
    frustum: &Frustum,
    eye: &GlobalTransform,
    depths: &CascadeDepths,
    batches: &mut InstanceBatches,
) {
    for s in staged {
        let b = &mut batches.batches[s.batch];
        b.instances.clear();
        b.casters.clear();
        b.version += 1;
        let Some(radius) = s.radius else {
            b.instances.extend_from_slice(&s.instances);
            continue;
        };
        for i in &s.instances {
            let bounds = tick_bounds(i, radius);
            if frustum.intersects_sphere(&bounds, true) {
                b.instances.push(*i);
            }
            if s.reach == 0.0 {
                continue;
            }
            let shadow = shadow_bounds(&bounds, s.reach);
            if !frustum.intersects_sphere(&shadow, true) {
                continue;
            }
            // The depths at which its shadow may fall.
            let depth = (Vec3::from(shadow.center) - eye.translation()).dot(*eye.forward());
            b.casters.add(*i, depth, shadow.radius, depths);
        }
    }
}

/// A sphere that holds what is in `b` and its shadow, which reaches
/// `reach` metres down the sun's rays.
fn shadow_bounds(b: &Bounds, reach: f32) -> Bounds {
    let to_sun = crate::lighting::to_sun();
    Bounds {
        center: (Vec3::from(b.center) - to_sun * reach * 0.5).into(),
        radius: b.radius + reach * 0.5,
    }
}

/// Whether a unit `d2` square metres from the eye draws its low-detail
/// mesh, given whether it did. The gap between [`NEAR_M`] and [`FAR_M`]
/// keeps a unit near the boundary from switching back and forth.
fn is_far(was_far: bool, d2: f32) -> bool {
    let limit = if was_far { NEAR_M } else { FAR_M };
    d2 > limit * limit
}

/// A sphere that holds an instance's mesh, of radius `radius` about its
/// origin, all through the tick.
fn tick_bounds(i: &Instance, radius: f32) -> Bounds {
    Bounds {
        center: ((i.prev + i.cur) * 0.5).into(),
        radius: radius + i.prev.distance(i.cur) * 0.5,
    }
}

/// Every frame, sets how far the frame is between ticks.
pub fn set_fraction(fixed: Res<Time<Fixed>>, mut globals: ResMut<InstanceGlobals>) {
    globals.fraction = fixed.overstep_fraction().clamp(0.0, 1.0);
}

/// The heading from `from` to what the first armed weapon in `combat`
/// aims at, if anything.
pub(crate) fn aim(sim: &sim::Sim, combat: &sim::Combat, from: sim::Vec2) -> Option<f32> {
    let target = combat.weapons.iter().find_map(|w| w.target)?;
    let at = match target {
        sim::Target::Unit(h) => {
            let units = sim.units();
            let k = units.dense_index(h)?;
            let p = units.positions()[k];
            sim::Vec2::new(p.x, p.y)
        }
        sim::Target::Structure(h) => {
            let s = sim.structures();
            s.footprints()[s.dense_index(h)?].centre()
        }
    };
    Some((at.y - from.y).atan2(at.x - from.x))
}

/// The turn from heading `a` to `b`, the shorter way.
fn turn_from(a: f32, b: f32) -> f32 {
    (b - a + PI).rem_euclid(TAU) - PI
}

/// `from` turned towards `to` by at most `step` radians.
fn turn(from: f32, to: f32, step: f32) -> f32 {
    let d = (to - from + PI).rem_euclid(TAU) - PI;
    (from + d.clamp(-step, step)).rem_euclid(TAU)
}

/// In close view, turns each structure's turret towards its weapon's
/// target; idle ones hold their last bearing.
fn aim_structure_turrets(
    game: Res<Game>,
    views: Res<StructureViews>,
    time: Res<Time>,
    mut turrets: Query<(&mut Transform, &mut TurretView)>,
) {
    if views.strategic {
        return;
    }
    let step = TURRET_TURN * time.delta_secs();
    let sim = &game.sim;
    let s = sim.structures();
    for j in 0..s.len() {
        if s.types()[j].def().weapons.is_empty() {
            continue;
        }
        let Some(e) = views.by_id.get(&s.ids()[j].0).and_then(|v| v.turret) else {
            continue;
        };
        let Ok((mut transform, mut view)) = turrets.get_mut(e) else {
            continue;
        };
        if let Some(want) = aim(sim, &s.combat()[j], s.footprints()[j].centre()) {
            view.yaw = turn(view.yaw, want, step);
            transform.rotation = Quat::from_rotation_y(view.yaw);
        }
    }
}

/// One structure's entity and what it was last drawn as.
struct StructureView {
    entity: Entity,
    seen: u32,
    stype: StructureTypeId,
    /// Build progress as drawn, in steps of [`SITE_STEPS`].
    step: u32,
    ghost: bool,
    /// The turret and foundation entities, children of `entity`.
    turret: Option<Entity>,
    foundation: Option<Entity>,
}

/// Sites are redrawn when their progress crosses one of this many steps.
const SITE_STEPS: f32 = 50.0;

/// The mapping from simulation structures, and remembered ones, to Bevy
/// entities.
#[derive(Resource, Default)]
pub struct StructureViews {
    by_id: HashMap<u64, StructureView>,
    synced_tick: Option<u32>,
    strategic: bool,
}

/// Marks a structure's Bevy entity, with the centre of the top of its
/// box, for placing icons.
#[derive(Component)]
struct StructureBox {
    centre: Vec3,
}

/// A structure as the viewpoint knows it: as it is, or as a ghost of how
/// it was last seen.
struct Known {
    id: u64,
    owner: u8,
    stype: StructureTypeId,
    footprint: sim::Footprint,
    /// Ground height under it.
    z: f32,
    build: f32,
    ghost: bool,
}

/// The structures the viewpoint knows: own ones, debug blocks and others
/// in vision as they are, then remembered ones out of vision.
fn known_structures(game: &Game, viewpoint: Viewpoint) -> Vec<Known> {
    let s = game.sim.structures();
    let mut out: Vec<Known> = (0..s.len())
        .filter(|&j| viewpoint.shows_structure(&game.sim, j))
        .map(|j| Known {
            id: s.ids()[j].0,
            owner: s.owners()[j],
            stype: s.types()[j],
            footprint: s.footprints()[j],
            z: s.heights()[j],
            build: s.build_progress()[j],
            ghost: false,
        })
        .collect();
    if let Some(me) = viewpoint.0 {
        out.extend(game.sim.view_for(me).ghosts().map(|g| Known {
            id: g.id.0,
            owner: g.owner,
            stype: g.stype,
            footprint: g.footprint,
            z: g.z,
            build: g.build,
            ghost: true,
        }));
    }
    out
}

/// Bottom and top of a structure's box: from just below the lowest
/// ground under its footprint to its height above the highest.
fn structure_span(k: &Known, map: &sim::Heightmap) -> (f32, f32) {
    let (lo, hi) = k.footprint.bounds();
    let corners = [
        lo,
        hi,
        sim::Vec2::new(lo.x, hi.y),
        sim::Vec2::new(hi.x, lo.y),
    ];
    let low = corners
        .iter()
        .map(|&c| map.sample(c))
        .fold(f32::INFINITY, f32::min);
    let def = k.stype.def();
    let height = if def.kind == StructureKind::Block {
        STRUCTURE_HEIGHT_M
    } else {
        def.height
    };
    (low - 2.0, k.z + height)
}

/// A structure as drawn in close view.
struct StructureLook {
    transform: Transform,
    mesh: Handle<Mesh>,
    skin: Skin,
    sbox: StructureBox,
    /// Whether the turret shows apart from the body.
    turret: bool,
}

/// How a structure stands: a finished one is its model with its turret,
/// a site is translucent and grows with its build progress, and a ghost
/// is faded. Debug blocks fill their box.
fn structure_look(
    assets: &UnitAssets,
    models: &ModelAssets,
    team: &TeamMaterials,
    k: &Known,
    map: &sim::Heightmap,
) -> StructureLook {
    let t = k.stype;
    let (lo, hi) = k.footprint.bounds();
    let centre = (lo + hi) * 0.5;
    let size = hi - lo;
    let (bottom, top) = structure_span(k, map);
    let owner = usize::from(k.owner).min(PLAYERS - 1);
    let complete = k.build >= 1.0;
    let grown = if complete { 1.0 } else { k.build.max(0.08) };
    let transform = if t.def().kind == StructureKind::Block {
        Transform::from_xyz(centre.x, bottom, -centre.y).with_scale(Vec3::new(
            size.x,
            top - bottom,
            size.y,
        ))
    } else {
        Transform::from_xyz(centre.x, k.z, -centre.y).with_scale(Vec3::new(1.0, grown, 1.0))
    };
    let meshes = &models.structures[usize::from(t.0)];
    let (mesh, skin) = if k.ghost {
        (
            meshes.whole.clone(),
            Skin::Plain(assets.ghost_materials[owner].clone()),
        )
    } else if complete {
        (meshes.body.clone(), Skin::Team(team.player(owner)))
    } else {
        (
            meshes.whole.clone(),
            Skin::Plain(assets.site_materials[owner].clone()),
        )
    };
    StructureLook {
        transform,
        mesh,
        skin,
        sbox: StructureBox {
            centre: Vec3::new(centre.x, top, -centre.y),
        },
        turret: complete && !k.ghost,
    }
}

/// Depth of foundation needed below a structure's plinth, where the
/// ground under its footprint falls away further than the plinth
/// reaches; zero if none.
fn foundation_depth(k: &Known, map: &sim::Heightmap) -> f32 {
    if k.stype.def().kind == StructureKind::Block {
        return 0.0;
    }
    let (bottom, _) = structure_span(k, map);
    // `bottom` is 2 m below the lowest corner.
    (k.z - bottom - PLINTH_DEPTH_M).max(0.0)
}

/// Spawns a structure's entity, with its turret and foundation.
fn spawn_structure(
    commands: &mut Commands,
    models: &ModelAssets,
    team: &TeamMaterials,
    k: &Known,
    map: &sim::Heightmap,
    tick: u32,
) -> StructureView {
    let entity = commands.spawn(Transform::default()).id();
    let owner = usize::from(k.owner).min(PLAYERS - 1);
    let turret = spawn_turret(
        commands,
        entity,
        &models.structures[usize::from(k.stype.0)].turret,
        team.player(owner),
        false,
    );
    let depth = foundation_depth(k, map);
    let foundation = (depth > 0.5).then(|| {
        let (lo, hi) = k.footprint.bounds();
        let size = hi - lo;
        commands
            .spawn((
                Transform::from_xyz(0.0, 0.5 - PLINTH_DEPTH_M, 0.0).with_scale(Vec3::new(
                    size.x * 0.98,
                    depth + 0.5,
                    size.y * 0.98,
                )),
                Visibility::Hidden,
                ChildOf(entity),
            ))
            .id()
    });
    StructureView {
        entity,
        seen: tick,
        stype: k.stype,
        step: (k.build * SITE_STEPS) as u32,
        ghost: k.ghost,
        turret,
        foundation,
    }
}

/// After each tick, adds models for newly known structures, redraws those
/// that grew, were upgraded or became ghosts, and removes those no longer
/// known. At strategic zoom every structure is an icon instead.
#[allow(clippy::too_many_arguments)]
fn sync_structures(
    mut commands: Commands,
    game: Res<Game>,
    mut views: ResMut<StructureViews>,
    assets: Res<UnitAssets>,
    models: Res<ModelAssets>,
    team: Res<TeamMaterials>,
    rts: Res<RtsCamera>,
    viewpoint: Res<Viewpoint>,
) {
    let strategic = rts.is_strategic();
    let tick = game.sim.current_tick();
    let views = &mut *views;
    let switched = views.strategic != strategic;
    views.strategic = strategic;
    if views.synced_tick == Some(tick) && !switched && !viewpoint.is_changed() {
        return;
    }
    views.synced_tick = Some(tick);
    let map = game.sim.heightmap();
    for k in known_structures(&game, *viewpoint) {
        let step = (k.build * SITE_STEPS) as u32;
        let owner = usize::from(k.owner).min(PLAYERS - 1);
        let redraw = |commands: &mut Commands, v: &StructureView| {
            let look = structure_look(&assets, &models, &team, &k, map);
            if strategic {
                let icon = if k.ghost {
                    &assets.icon_ghost_materials[owner]
                } else {
                    &assets.icon_materials[owner]
                };
                commands.entity(v.entity).insert(look.sbox);
                dress(
                    commands,
                    v.entity,
                    assets.structure_icons[usize::from(k.stype.0)].clone(),
                    Skin::Plain(icon.clone()),
                );
            } else {
                commands
                    .entity(v.entity)
                    .insert((look.transform, look.sbox));
                dress(commands, v.entity, look.mesh, look.skin.clone());
            }
            if let Some(t) = v.turret {
                commands
                    .entity(t)
                    .insert(visible(!strategic && look.turret));
            }
            if let Some(f) = v.foundation {
                commands.entity(f).insert(visible(!strategic));
                dress(commands, f, models.foundation.clone(), look.skin);
            }
        };
        // An upgrade in place may change the turret, so it starts afresh.
        if let Some(v) = views.by_id.get(&k.id)
            && v.stype != k.stype
        {
            commands.entity(v.entity).despawn();
            views.by_id.remove(&k.id);
        }
        match views.by_id.get_mut(&k.id) {
            Some(v) => {
                v.seen = tick;
                if switched || v.step != step || v.ghost != k.ghost {
                    v.step = step;
                    v.ghost = k.ghost;
                    redraw(&mut commands, v);
                }
            }
            None => {
                let v = spawn_structure(&mut commands, &models, &team, &k, map, tick);
                redraw(&mut commands, &v);
                views.by_id.insert(k.id, v);
            }
        }
    }
    views.by_id.retain(|_, v| {
        if v.seen != tick {
            commands.entity(v.entity).despawn();
        }
        v.seen == tick
    });
}

/// At strategic zoom, faces structure icons to the camera at a constant
/// screen size.
#[allow(clippy::type_complexity)]
fn place_structure_icons(
    views: Res<StructureViews>,
    camera: Single<(&Camera, &Transform), (With<Camera3d>, Without<StructureBox>)>,
    mut icons: Query<(&mut Transform, &StructureBox)>,
) {
    if !views.strategic {
        return;
    }
    let (camera, camera_transform) = *camera;
    let eye = camera_transform.translation;
    let px_per_m = metres_per_px(camera);
    for (mut t, b) in &mut icons {
        let size = ICON_PX * px_per_m * eye.distance(b.centre);
        let to_eye = (eye - b.centre).normalize_or_zero();
        t.translation = b.centre + to_eye * size * 3.0;
        t.rotation = camera_transform.rotation;
        t.scale = Vec3::splat(size);
    }
}

/// Free mass deposits: a ring on the ground at close zoom.
fn draw_deposits(
    game: Res<Game>,
    rts: Res<RtsCamera>,
    mut gizmos: Gizmos<crate::link::HeldGizmos>,
) {
    if rts.is_strategic() {
        return;
    }
    let map = game.sim.heightmap();
    let flat = Quat::from_rotation_x(FRAC_PI_2);
    for &d in &game.sim.map_info().deposits {
        if (d - rts.focus).length() > rts.dist * 4.0 {
            continue;
        }
        if game
            .sim
            .check_site(0, StructureTypeId::MASS_EXTRACTOR_T1, d)
            .is_none()
        {
            continue;
        }
        let at = Vec3::new(d.x, map.sample(d) + 0.5, -d.y);
        let colour = Color::srgb(0.45, 1.0, 0.55);
        gizmos
            .circle(Isometry3d::new(at, flat), 7.0, colour)
            .resolution(20);
        gizmos
            .circle(Isometry3d::new(at, flat), 3.0, colour.with_alpha(0.6))
            .resolution(12);
    }
}

/// The mapping from simulation wrecks to Bevy entities.
#[derive(Resource, Default)]
struct WreckViews {
    /// Entity, the tick it was last seen, and whether it is drawn.
    by_id: HashMap<u64, (Entity, u32, bool)>,
    synced_tick: Option<u32>,
    strategic: bool,
}

/// After each tick, adds a scorched copy of the model for each new wreck,
/// tilted and sunk a little into the ground, and removes those of wrecks
/// that are gone. Wrecks are hidden at strategic zoom, and out of the
/// viewpoint's vision.
fn sync_wrecks(
    mut commands: Commands,
    game: Res<Game>,
    mut views: ResMut<WreckViews>,
    models: Res<ModelAssets>,
    team: Res<TeamMaterials>,
    rts: Res<RtsCamera>,
    viewpoint: Res<Viewpoint>,
) {
    let strategic = rts.is_strategic();
    let views = &mut *views;
    let switched = views.strategic != strategic;
    views.strategic = strategic;
    let tick = game.sim.current_tick();
    if views.synced_tick == Some(tick) && !switched && !viewpoint.is_changed() {
        return;
    }
    views.synced_tick = Some(tick);
    let visibility = |shown: bool| {
        if shown {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        }
    };
    let w = game.sim.wrecks();
    for i in 0..w.len() {
        let id = w.ids()[i].0;
        let shown = !strategic && viewpoint.sees(&game.sim, w.positions()[i].xy());
        let entry = views.by_id.entry(id).or_insert_with(|| {
            // A fixed tilt per wreck, from its ID.
            let tilt = ((id % 7) as f32 - 3.0) * 0.05;
            let rotation = Quat::from_rotation_y(w.headings()[i]) * Quat::from_rotation_x(tilt);
            let at = to_world(w.positions()[i]);
            let (mesh, transform) = match w.sources()[i] {
                WreckSource::Unit(t) => (
                    models.units[usize::from(t.0)].whole.clone(),
                    Transform::from_translation(at - Vec3::Y * (0.15 * t.def().radius))
                        .with_rotation(rotation)
                        .with_scale(Vec3::new(1.0, 0.7, 1.0)),
                ),
                WreckSource::Structure(t) => (
                    models.structures[usize::from(t.0)].whole.clone(),
                    Transform::from_translation(at - Vec3::Y * 1.0)
                        .with_rotation(Quat::from_rotation_x(tilt))
                        .with_scale(Vec3::new(0.9, 0.45, 0.9)),
                ),
            };
            let e = commands
                .spawn((
                    Mesh3d(mesh),
                    MeshMaterial3d(team.wreck.clone()),
                    transform,
                    visibility(shown),
                ))
                .id();
            (e, tick, shown)
        });
        entry.1 = tick;
        if entry.2 != shown {
            entry.2 = shown;
            commands.entity(entry.0).insert(visibility(shown));
        }
    }
    views.by_id.retain(|_, &mut (e, seen, _)| {
        if seen != tick {
            commands.entity(e).despawn();
        }
        seen == tick
    });
}

/// Falling hulls drawn, by the dead unit's ID.
#[derive(Resource, Default)]
struct FallViews {
    by_id: HashMap<u64, Entity>,
}

/// A falling hull's roll rate, in radians per second: 1.5 to 3.5 either
/// way, fixed per unit from its ID. Only the look; the simulation keeps
/// the yaw.
fn roll_rate(id: u64) -> f32 {
    let bits = id.wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let r = (bits >> 40) as f32 / (1u32 << 24) as f32;
    let rate = 1.5 + 2.0 * (2.0 * r - 1.0).abs();
    if bits & 1 == 0 { rate } else { -rate }
}

/// Where and how a falling hull is drawn `t` seconds after its death: on
/// the arc, turned by the simulation's yaw, nose pitched along its
/// velocity and rolling, both easing in over the first half second.
fn fall_transform(fall: &sim::Fall, t: f32, map: &sim::Heightmap) -> Transform {
    let vel = fall.vel_at(t);
    let flat = vel.x.hypot(vel.y).max(10.0);
    let ease = (t / 0.5).clamp(0.0, 1.0);
    let pitch = vel.z.atan2(flat) * ease;
    let roll = roll_rate(fall.id.0) * t.max(0.0) * ease;
    let rotation = Quat::from_rotation_y(fall.heading_at(t))
        * Quat::from_rotation_z(pitch)
        * Quat::from_rotation_x(roll);
    Transform::from_translation(to_world(fall.pos_at(t, map))).with_rotation(rotation)
}

/// Every frame, draws each falling hull in the snapshot with its unit's
/// model, interpolated like units, and removes those that landed. Hulls
/// are hidden at strategic zoom.
#[allow(clippy::too_many_arguments)]
fn draw_falls(
    mut commands: Commands,
    frame: Res<Frame>,
    fixed: Res<Time<Fixed>>,
    rts: Res<RtsCamera>,
    models: Res<ModelAssets>,
    team: Res<TeamMaterials>,
    mut views: ResMut<FallViews>,
    mut transforms: Query<&mut Transform>,
) {
    let views = &mut *views;
    let map = frame.heightmap.as_deref();
    let shown: &[sim::Fall] = match map {
        Some(_) if !rts.is_strategic() => &frame.falls,
        _ => &[],
    };
    views.by_id.retain(|id, e| {
        let keep = shown.iter().any(|f| f.id.0 == *id);
        if !keep {
            commands.entity(*e).despawn();
        }
        keep
    });
    let Some(map) = map else {
        return;
    };
    let f = fixed.overstep_fraction().clamp(0.0, 1.0);
    for fall in shown {
        let transform = fall_transform(fall, frame.fall_time(fall, f), map);
        match views.by_id.get(&fall.id.0) {
            Some(&e) => {
                if let Ok(mut t) = transforms.get_mut(e) {
                    *t = transform;
                }
            }
            None => {
                let e = commands
                    .spawn((
                        Mesh3d(models.units[usize::from(fall.unit_type.0)].whole.clone()),
                        MeshMaterial3d(
                            team.players[usize::from(fall.owner).min(PLAYERS - 1)].clone(),
                        ),
                        transform,
                    ))
                    .id();
                views.by_id.insert(fall.id.0, e);
            }
        }
    }
}

/// A bubble's colour at a fraction of its health: cyan when full, amber
/// at half, red when nearly gone.
pub(crate) fn dome_colour(health: f32) -> Color {
    let cyan = Color::srgb(0.35, 0.85, 1.0);
    let amber = Color::srgb(1.0, 0.7, 0.2);
    let red = Color::srgb(1.0, 0.2, 0.15);
    if health >= 0.5 {
        amber.mix(&cyan, (health - 0.5) * 2.0)
    } else {
        red.mix(&amber, health * 2.0)
    }
}

/// The mapping from shield generators to their bubbles' entities.
#[derive(Resource, Default)]
struct ShieldViews {
    /// Entity, the tick it was last seen, and its shade.
    by_id: HashMap<u64, (Entity, u32, usize)>,
    synced_tick: Option<u32>,
}

/// After each tick, draws a dome over every shield generator the
/// viewpoint sees whose bubble is up, shaded by the bubble's health, and
/// removes the others. Domes stay at strategic zoom, where bases are
/// still large enough to show them.
fn sync_shields(
    mut commands: Commands,
    game: Res<Game>,
    mut views: ResMut<ShieldViews>,
    assets: Res<UnitAssets>,
    viewpoint: Res<Viewpoint>,
) {
    let tick = game.sim.current_tick();
    if views.synced_tick == Some(tick) && !viewpoint.is_changed() {
        return;
    }
    views.synced_tick = Some(tick);
    let s = game.sim.structures();
    for j in 0..s.len() {
        let Some(stats) = s.types()[j].def().shield else {
            continue;
        };
        let state = s.shields()[j];
        if !state.is_up() || !viewpoint.shows_structure(&game.sim, j) {
            continue;
        }
        let owner = usize::from(s.owners()[j]).min(PLAYERS - 1);
        let health = (state.hp / stats.health).clamp(0.0, 1.0);
        let shade = ((health * DOME_SHADES as f32) as usize).min(DOME_SHADES - 1);
        let material = || MeshMaterial3d(assets.dome_materials[owner][shade].clone());
        let id = s.ids()[j].0;
        match views.by_id.get_mut(&id) {
            Some(v) => {
                v.1 = tick;
                if v.2 != shade {
                    v.2 = shade;
                    commands.entity(v.0).insert(material());
                }
            }
            None => {
                let at = to_world(s.shield_centre(j));
                let e = commands
                    .spawn((
                        Mesh3d(assets.dome.clone()),
                        material(),
                        Transform::from_translation(at).with_scale(Vec3::splat(stats.radius)),
                        bevy::light::NotShadowCaster,
                    ))
                    .id();
                views.by_id.insert(id, (e, tick, shade));
            }
        }
    }
    views.by_id.retain(|_, &mut (e, seen, _)| {
        if seen != tick {
            commands.entity(e).despawn();
        }
        seen == tick
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fighter turning left banks left, lowering its left wing, and one
    /// turning right banks right; a climb lifts the nose. A gunship
    /// speeding up forward dips its nose, and leans the way it slides. A
    /// tank stays level.
    #[test]
    fn aircraft_bank_into_turns_and_lean_into_motion() {
        let fighter = sim::UnitTypeId::INTERCEPTOR.def();
        let v = sim::Vec3::new(100.0, 0.0, 0.0);
        let left = attitude(fighter, v, 0.3, 0.0, None, 0.1);
        let right = attitude(fighter, v, -0.3, 0.0, None, 0.1);
        assert!(left.roll < -1.0 && left.roll > -1.4, "{left:?}");
        assert_eq!(right.roll, -left.roll);
        // 100 m/s at 0.3 rad/s pulls 3 g: about 72 degrees of bank.
        assert!((left.roll + (3.0f32 / 0.981).atan()).abs() < 0.01);
        let climb = attitude(
            fighter,
            sim::Vec3::new(100.0, 0.0, 20.0),
            0.0,
            0.0,
            None,
            0.1,
        );
        assert!(climb.pitch > 0.19 && climb.pitch < 0.2, "{climb:?}");
        assert_eq!(climb.roll, 0.0);

        let gunship = sim::UnitTypeId::GUNSHIP.def();
        let still = UnitDrawn::default();
        let fwd = attitude(
            gunship,
            sim::Vec3::new(1.0, 0.0, 0.0),
            0.0,
            0.0,
            Some(&still),
            0.1,
        );
        assert!(fwd.pitch < -0.01 && fwd.roll == 0.0, "{fwd:?}");
        let slide = attitude(
            gunship,
            sim::Vec3::new(0.0, 1.0, 0.0),
            0.0,
            0.0,
            Some(&still),
            0.1,
        );
        assert!(slide.roll < -0.01 && slide.pitch == 0.0, "{slide:?}");
        // It eases into its lean: steady flight at top speed settles at
        // the lean for that speed.
        let mut drawn = UnitDrawn::default();
        let top = sim::Vec3::new(gunship.max_speed, 0.0, 0.0);
        for _ in 0..30 {
            drawn.attitude = attitude(gunship, top, 0.0, 0.0, Some(&drawn), 0.1);
            drawn.vel = top;
        }
        assert!((drawn.attitude.pitch + HOVER_LEAN).abs() < 1e-3);

        let tank = sim::UnitTypeId::LIGHT_TANK.def();
        let level = attitude(tank, sim::Vec3::new(5.0, 0.0, 1.0), 0.5, 0.0, None, 0.1);
        assert_eq!(level, Attitude::default());
    }

    #[test]
    fn hulls_rock_away_from_the_shot_and_settle() {
        let ahead = rock(Attitude::default(), 0.0, 1.0);
        assert!(ahead.pitch > 0.04 && ahead.roll == 0.0, "{ahead:?}");
        let left = rock(Attitude::default(), std::f32::consts::FRAC_PI_2, 1.0);
        assert!(left.roll > 0.04 && left.pitch.abs() < 1e-3, "{left:?}");
        let mut r = ahead;
        r = rock(r, 0.0, 0.0);
        assert!(r.pitch < 0.0, "it swings back");
        for _ in 0..4 {
            r = rock(r, 0.0, 0.0);
        }
        assert_eq!(r, Attitude::default());
    }

    /// A falling hull starts level on its unit's heading, where the unit
    /// was drawn, then noses down along its arc as it rolls; it ends at
    /// the landing point.
    #[test]
    fn falling_hulls_nose_down_and_end_where_they_land() {
        let map = sim::Heightmap::flat(101, 101);
        let fall = sim::Fall {
            id: sim::EntityId(42),
            owner: 1,
            unit_type: sim::UnitTypeId::INTERCEPTOR,
            tick: 10,
            start: sim::Vec3::new(500.0, 500.0, 60.0),
            vel: sim::Vec3::new(30.0, 0.0, 0.0),
            heading: 0.5,
            spin: 0.4,
            land_time: 3.5,
            land_tick: 45,
            land: sim::Vec3::new(605.0, 500.0, 0.0),
        };
        for t in [-0.1, 0.0] {
            let tr = fall_transform(&fall, t, &map);
            assert!(tr.rotation.angle_between(Quat::from_rotation_y(0.5)) < 1e-5);
            let at = to_world(fall.start + fall.vel * t);
            assert!(tr.translation.distance(at) < 1e-3);
        }
        let nose = fall_transform(&fall, 2.0, &map).rotation * Vec3::X;
        assert!(nose.y < -0.5, "nose {nose}");
        let end = fall_transform(&fall, 9.0, &map);
        assert_eq!(end.translation, to_world(fall.land));
        for id in 0..1_000 {
            let r = roll_rate(id).abs();
            assert!((1.5..=3.5).contains(&r), "{id}: {r}");
        }
        assert!((0..100).any(|id| roll_rate(id) < 0.0) && (0..100).any(|id| roll_rate(id) > 0.0));
    }

    #[test]
    fn turrets_turn_the_short_way_and_stop_on_target() {
        // From just above zero to just below a full turn is a short step
        // clockwise, not most of a turn.
        let r = turn(0.1, TAU - 0.1, 0.05);
        assert!((r - 0.05).abs() < 1e-5, "{r}");
        // Within one step it lands on the target.
        assert!((turn(1.0, 1.02, 0.05) - 1.02).abs() < 1e-5);
        // The result stays in [0, 2π).
        let r = turn(0.01, -0.5, 0.05);
        assert!(
            (0.0..TAU).contains(&r) && (r - (TAU - 0.04)).abs() < 1e-4,
            "{r}"
        );
    }

    #[test]
    fn detail_switches_with_a_gap() {
        let d2 = |m: f32| m * m;
        // Near units stay near until past FAR_M.
        assert!(!is_far(false, d2(FAR_M - 1.0)));
        assert!(is_far(false, d2(FAR_M + 1.0)));
        // Far units stay far until within NEAR_M.
        assert!(is_far(true, d2(NEAR_M + 1.0)));
        assert!(!is_far(true, d2(NEAR_M - 1.0)));
        // Between the two, each keeps what it had.
        let between = d2((NEAR_M + FAR_M) * 0.5);
        assert!(!is_far(false, between) && is_far(true, between));
    }

    #[test]
    fn tick_bounds_hold_the_mesh_all_through_the_tick() {
        let prev = Vec3::new(10.0, 0.0, 0.0);
        let cur = Vec3::new(16.0, 8.0, 0.0);
        let i = Instance::body(prev, 0.0, cur, 0.0, 0);
        let b = tick_bounds(&i, 3.0);
        for k in 0..=10 {
            let p = prev.lerp(cur, k as f32 / 10.0);
            let c = Vec3::from(b.center);
            // Every point of the mesh, up to 3 m from its origin.
            assert!(p.distance(c) + 3.0 <= b.radius + 1e-4, "{k}");
        }
    }

    #[test]
    fn shadow_bounds_hold_the_mesh_and_its_shadow() {
        let height = 60.0;
        let bounds = tick_bounds(
            &Instance::body(Vec3::Y * height, 0.0, Vec3::Y * height, 0.0, 0),
            5.0,
        );
        let reach = shadow_length(height);
        let b = shadow_bounds(&bounds, reach);
        let c = Vec3::from(b.center);
        let shadow = Vec3::Y * height - crate::lighting::to_sun() * reach;
        // The shadow of its centre lies on the ground.
        assert!(shadow.y.abs() < 1e-3, "{shadow}");
        for p in [Vec3::Y * height, shadow] {
            assert!(p.distance(c) + 5.0 <= b.radius + 1e-3);
        }
    }

    #[test]
    fn units_outside_the_view_are_culled() {
        // A camera at the origin looking down -Z, as Bevy builds frusta.
        use bevy::camera::CameraProjection;
        let projection = PerspectiveProjection {
            fov: 1.0,
            aspect_ratio: 16.0 / 9.0,
            ..default()
        };
        let frustum = Frustum(bevy::shape::ViewFrustum::from_clip_from_world_custom_far(
            &projection.get_clip_from_view(),
            &Vec3::ZERO,
            &Vec3::Z,
            10_000.0,
        ));
        let at = |p: Vec3| tick_bounds(&Instance::body(p, 0.0, p, 0.0, 0), 5.0);
        assert!(frustum.intersects_sphere(&at(Vec3::new(0.0, 0.0, -100.0)), true));
        // Behind the camera, and far off to the side.
        assert!(!frustum.intersects_sphere(&at(Vec3::new(0.0, 0.0, 100.0)), true));
        assert!(!frustum.intersects_sphere(&at(Vec3::new(500.0, 0.0, -100.0)), true));
        // Just outside the edge, but its mesh reaches in.
        let edge = 100.0 * (0.5f32).tan() * 16.0 / 9.0;
        assert!(frustum.intersects_sphere(&at(Vec3::new(edge + 2.0, 0.0, -100.0)), true));
    }
}
