//! Units and structures. One Bevy entity per simulation unit, sharing one
//! mesh per unit type and one material per player so Bevy batches them.
//! Positions are interpolated between the last two ticks. Past the
//! strategic-zoom threshold the meshes give way to flat icons of constant
//! screen size: diamonds for land units, triangles for aircraft.
//! Structures are boxes over their footprints. Wrecks are dark copies of
//! the unit meshes, left where units died; they are hidden at strategic
//! zoom.

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};

use bevy::prelude::*;
use sim::{Layer, UNIT_TYPES, UnitTypeId};

use crate::camera::{RtsCamera, metres_per_px};
use crate::demo::PLAYERS;
use crate::{Game, to_world};

/// Icon size on screen for a medium unit, in logical pixels.
pub const ICON_PX: f32 = 7.0;

/// Icon size for a unit type, relative to [`ICON_PX`]: larger units get
/// larger icons.
fn icon_scale(t: &sim::UnitType) -> f32 {
    (0.6 + t.radius / 12.0).min(1.6)
}
/// Height of a structure above the highest ground under it, in metres.
const STRUCTURE_HEIGHT_M: f32 = 24.0;

/// Player colours: blue and red.
pub const PLAYER_COLOURS: [Color; PLAYERS] =
    [Color::srgb(0.25, 0.55, 1.0), Color::srgb(1.0, 0.3, 0.2)];

pub struct ViewPlugin;

impl Plugin for ViewPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<UnitViews>()
            .init_resource::<StructureViews>()
            .init_resource::<WreckViews>()
            .add_systems(Startup, load_assets)
            .add_systems(
                Update,
                (
                    (sync_units, place_units).chain(),
                    sync_structures,
                    sync_wrecks,
                    draw_altitude,
                ),
            );
    }
}

/// Marks a unit's Bevy entity.
#[derive(Component)]
pub struct UnitView;

#[derive(Resource)]
struct UnitAssets {
    /// One mesh per unit type, with its base at the origin and its nose
    /// along +x.
    meshes: [Handle<Mesh>; UNIT_TYPES.len()],
    /// Icons for land units and aircraft.
    icons: [Handle<Mesh>; 2],
    materials: [Handle<StandardMaterial>; PLAYERS],
    icon_materials: [Handle<StandardMaterial>; PLAYERS],
    structure: Handle<Mesh>,
    structure_materials: [Handle<StandardMaterial>; PLAYERS],
    wreck_material: Handle<StandardMaterial>,
}

/// The mapping from simulation units to Bevy entities.
#[derive(Resource, Default)]
pub struct UnitViews {
    by_id: HashMap<u64, (Entity, u32)>,
    /// The Bevy entity for each dense row, as of `synced_tick`.
    pub rows: Vec<Entity>,
    synced_tick: Option<u32>,
    pub counts: [usize; PLAYERS],
    /// Aircraft per player.
    pub aircraft: [usize; PLAYERS],
    strategic: bool,
}

/// The mapping from simulation structures to Bevy entities.
#[derive(Resource, Default)]
struct StructureViews {
    by_id: HashMap<u64, (Entity, u32)>,
    synced_tick: Option<u32>,
}

/// A land unit: a box sized by its footprint radius. An aircraft: a
/// flattened cone, a dart pointing along +x.
fn unit_mesh(t: &sim::UnitType) -> Mesh {
    let r = t.radius;
    match t.layer {
        Layer::Land => {
            let h = 0.7 * r;
            Mesh::from(Cuboid::new(2.0 * r, h, 1.4 * r)).translated_by(Vec3::Y * (h * 0.5))
        }
        Layer::Air => Mesh::from(Cone {
            radius: r,
            height: 3.0 * r,
        })
        .rotated_by(Quat::from_rotation_z(-FRAC_PI_2))
        .scaled_by(Vec3::new(1.0, 0.3, 1.0)),
    }
}

fn load_assets(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let lit = |c: Color| StandardMaterial {
        base_color: c,
        perceptual_roughness: 0.6,
        ..default()
    };
    let unlit = |c: Color| StandardMaterial {
        base_color: c,
        unlit: true,
        ..default()
    };
    let diamond = Mesh::from(Rectangle::new(1.0, 1.0)).rotated_by(Quat::from_rotation_z(FRAC_PI_4));
    let triangle = Mesh::from(Triangle2d::new(
        Vec2::new(0.0, 0.7),
        Vec2::new(-0.6, -0.5),
        Vec2::new(0.6, -0.5),
    ));
    commands.insert_resource(UnitAssets {
        meshes: UNIT_TYPES.each_ref().map(|t| meshes.add(unit_mesh(t))),
        icons: [meshes.add(diamond), meshes.add(triangle)],
        materials: PLAYER_COLOURS.map(|c| materials.add(lit(c))),
        icon_materials: PLAYER_COLOURS.map(|c| materials.add(unlit(c))),
        structure: meshes.add(Cuboid::new(1.0, 1.0, 1.0)),
        structure_materials: PLAYER_COLOURS
            .map(|c| materials.add(lit(c.mix(&Color::srgb(0.35, 0.35, 0.38), 0.6)))),
        wreck_material: materials.add(StandardMaterial {
            base_color: Color::srgb(0.07, 0.065, 0.06),
            perceptual_roughness: 0.95,
            ..default()
        }),
    });
}

/// The mesh and material for a unit of `owner` and type `t`.
fn looks(
    assets: &UnitAssets,
    strategic: bool,
    owner: usize,
    t: UnitTypeId,
) -> (Mesh3d, MeshMaterial3d<StandardMaterial>) {
    if strategic {
        let icon = usize::from(t.def().layer == Layer::Air);
        (
            Mesh3d(assets.icons[icon].clone()),
            MeshMaterial3d(assets.icon_materials[owner].clone()),
        )
    } else {
        (
            Mesh3d(assets.meshes[usize::from(t.0)].clone()),
            MeshMaterial3d(assets.materials[owner].clone()),
        )
    }
}

/// After each tick, spawns entities for new units and despawns those of
/// units that are gone. Also swaps meshes for icons when the zoom crosses
/// the strategic threshold.
fn sync_units(
    mut commands: Commands,
    game: Res<Game>,
    mut views: ResMut<UnitViews>,
    assets: Res<UnitAssets>,
    rts: Res<RtsCamera>,
) {
    let strategic = rts.is_strategic();
    let units = game.sim.units();
    let tick = game.sim.current_tick();
    let views = &mut *views;
    if views.synced_tick != Some(tick) {
        views.synced_tick = Some(tick);
        views.rows.clear();
        views.counts = [0; PLAYERS];
        views.aircraft = [0; PLAYERS];
        for (i, id) in units.ids().iter().enumerate() {
            let owner = usize::from(units.owners()[i]);
            let t = units.types()[i];
            views.counts[owner] += 1;
            if t.def().layer == Layer::Air {
                views.aircraft[owner] += 1;
            }
            let entry = views.by_id.entry(id.0).or_insert_with(|| {
                let e = commands
                    .spawn((
                        UnitView,
                        looks(&assets, views.strategic, owner, t),
                        Transform::from_translation(to_world(units.positions()[i])),
                    ))
                    .id();
                (e, tick)
            });
            entry.1 = tick;
            views.rows.push(entry.0);
        }
        views.by_id.retain(|_, &mut (e, seen)| {
            if seen != tick {
                commands.entity(e).despawn();
            }
            seen == tick
        });
    }
    if views.strategic != strategic {
        views.strategic = strategic;
        for (i, &e) in views.rows.iter().enumerate() {
            let owner = usize::from(units.owners()[i]);
            commands
                .entity(e)
                .insert(looks(&assets, strategic, owner, units.types()[i]));
        }
    }
}

/// Every frame, places each unit between its previous and current
/// positions by the fixed-timestep overstep, and faces icons to the camera
/// at constant screen size.
fn place_units(
    game: Res<Game>,
    views: Res<UnitViews>,
    fixed: Res<Time<Fixed>>,
    camera: Single<(&Camera, &Transform), Without<UnitView>>,
    mut transforms: Query<&mut Transform, With<UnitView>>,
) {
    let f = fixed.overstep_fraction().clamp(0.0, 1.0);
    let units = game.sim.units();
    let (camera, camera_transform) = *camera;
    let eye = camera_transform.translation;
    let px_per_m = metres_per_px(camera);
    for (i, &e) in views.rows.iter().enumerate() {
        let Ok(mut t) = transforms.get_mut(e) else {
            continue;
        };
        let a = to_world(units.prev_positions()[i]);
        let b = to_world(units.positions()[i]);
        let p = a.lerp(b, f);
        if views.strategic {
            let scale = icon_scale(units.types()[i].def());
            let size = ICON_PX * scale * px_per_m * eye.distance(p);
            let to_eye = (eye - p).normalize_or_zero();
            // Lift the icon towards the camera so hills do not clip it.
            t.translation = p + to_eye * size * 3.0;
            t.rotation = camera_transform.rotation;
            t.scale = Vec3::splat(size);
        } else {
            t.translation = p;
            t.rotation = Quat::from_rotation_y(units.headings()[i]);
            t.scale = Vec3::ONE;
        }
    }
}

/// In close view, a faint line from each aircraft down to the ground, so
/// its height reads at a glance.
fn draw_altitude(
    game: Res<Game>,
    fixed: Res<Time<Fixed>>,
    rts: Res<RtsCamera>,
    mut gizmos: Gizmos,
) {
    if rts.is_strategic() {
        return;
    }
    let units = game.sim.units();
    let map = game.sim.heightmap();
    for i in 0..units.len() {
        if units.types()[i].def().layer != Layer::Air {
            continue;
        }
        let p = drawn_position(&game, &fixed, i);
        let ground = map.sample(crate::to_ground(p));
        let colour = PLAYER_COLOURS[usize::from(units.owners()[i])].with_alpha(0.35);
        gizmos.line(p, Vec3::new(p.x, ground, p.z), colour);
    }
}

/// After each tick, adds boxes for new structures and removes those of
/// structures that are gone.
fn sync_structures(
    mut commands: Commands,
    game: Res<Game>,
    mut views: ResMut<StructureViews>,
    assets: Res<UnitAssets>,
) {
    let tick = game.sim.current_tick();
    if views.synced_tick == Some(tick) {
        return;
    }
    views.synced_tick = Some(tick);
    let s = game.sim.structures();
    let map = game.sim.heightmap();
    for i in 0..s.len() {
        let id = s.ids()[i].0;
        let entry = views.by_id.entry(id).or_insert_with(|| {
            let (lo, hi) = s.footprints()[i].bounds();
            let corners = [
                lo,
                hi,
                sim::Vec2::new(lo.x, hi.y),
                sim::Vec2::new(hi.x, lo.y),
            ];
            let heights = corners.map(|c| map.sample(c));
            let bottom = heights.iter().copied().fold(f32::INFINITY, f32::min) - 2.0;
            let top =
                heights.iter().copied().fold(f32::NEG_INFINITY, f32::max) + STRUCTURE_HEIGHT_M;
            let centre = (lo + hi) * 0.5;
            let size = hi - lo;
            let owner = usize::from(s.owners()[i]).min(PLAYERS - 1);
            let e = commands
                .spawn((
                    Mesh3d(assets.structure.clone()),
                    MeshMaterial3d(assets.structure_materials[owner].clone()),
                    Transform::from_translation(Vec3::new(
                        centre.x,
                        (bottom + top) * 0.5,
                        -centre.y,
                    ))
                    .with_scale(Vec3::new(size.x, top - bottom, size.y)),
                ))
                .id();
            (e, tick)
        });
        entry.1 = tick;
    }
    views.by_id.retain(|_, &mut (e, seen)| {
        if seen != tick {
            commands.entity(e).despawn();
        }
        seen == tick
    });
}

/// The mapping from simulation wrecks to Bevy entities.
#[derive(Resource, Default)]
struct WreckViews {
    by_id: HashMap<u64, (Entity, u32)>,
    synced_tick: Option<u32>,
    strategic: bool,
}

/// After each tick, adds a dark unit mesh for each new wreck, tilted and
/// sunk a little into the ground, and removes those of wrecks that are
/// gone. Wrecks are hidden at strategic zoom.
fn sync_wrecks(
    mut commands: Commands,
    game: Res<Game>,
    mut views: ResMut<WreckViews>,
    assets: Res<UnitAssets>,
    rts: Res<RtsCamera>,
) {
    let strategic = rts.is_strategic();
    let visibility = if strategic {
        Visibility::Hidden
    } else {
        Visibility::Inherited
    };
    let views = &mut *views;
    if views.strategic != strategic {
        views.strategic = strategic;
        for &(e, _) in views.by_id.values() {
            commands.entity(e).insert(visibility);
        }
    }
    let tick = game.sim.current_tick();
    if views.synced_tick == Some(tick) {
        return;
    }
    views.synced_tick = Some(tick);
    let w = game.sim.wrecks();
    for i in 0..w.len() {
        let id = w.ids()[i].0;
        let entry = views.by_id.entry(id).or_insert_with(|| {
            let t = w.types()[i];
            let r = t.def().radius;
            // A fixed tilt per wreck, from its ID.
            let tilt = ((id % 7) as f32 - 3.0) * 0.05;
            let rotation = Quat::from_rotation_y(w.headings()[i]) * Quat::from_rotation_x(tilt);
            let e = commands
                .spawn((
                    Mesh3d(assets.meshes[usize::from(t.0)].clone()),
                    MeshMaterial3d(assets.wreck_material.clone()),
                    Transform::from_translation(to_world(w.positions()[i]) - Vec3::Y * (0.15 * r))
                        .with_rotation(rotation)
                        .with_scale(Vec3::new(1.0, 0.7, 1.0)),
                    visibility,
                ))
                .id();
            (e, tick)
        });
        entry.1 = tick;
    }
    views.by_id.retain(|_, &mut (e, seen)| {
        if seen != tick {
            commands.entity(e).despawn();
        }
        seen == tick
    });
}

/// The interpolated world position of dense row `i`, as drawn.
pub fn drawn_position(game: &Game, fixed: &Time<Fixed>, i: usize) -> Vec3 {
    let f = fixed.overstep_fraction().clamp(0.0, 1.0);
    let units = game.sim.units();
    to_world(units.prev_positions()[i]).lerp(to_world(units.positions()[i]), f)
}
