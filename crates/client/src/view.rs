//! Units: one Bevy entity per simulation unit, sharing one mesh and one
//! material per player so Bevy batches them. Positions are interpolated
//! between the last two ticks. Past the strategic-zoom threshold the meshes
//! give way to flat icons of constant screen size.

use std::collections::HashMap;

use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use crate::camera::{FOV, RtsCamera};
use crate::demo::PLAYERS;
use crate::{Game, to_world};

/// Placeholder unit size, in metres: length, height, width.
const UNIT_SIZE: Vec3 = Vec3::new(14.0, 5.0, 8.0);
/// Icon size on screen, in logical pixels.
pub const ICON_PX: f32 = 7.0;

/// Player colours: blue and red.
pub const PLAYER_COLOURS: [Color; PLAYERS] =
    [Color::srgb(0.25, 0.55, 1.0), Color::srgb(1.0, 0.3, 0.2)];

pub struct ViewPlugin;

impl Plugin for ViewPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<UnitViews>()
            .add_systems(Startup, load_assets)
            .add_systems(Update, (sync_units, place_units).chain());
    }
}

/// Marks a unit's Bevy entity.
#[derive(Component)]
pub struct UnitView;

#[derive(Resource)]
struct UnitAssets {
    mesh: Handle<Mesh>,
    icon: Handle<Mesh>,
    materials: [Handle<StandardMaterial>; PLAYERS],
    icon_materials: [Handle<StandardMaterial>; PLAYERS],
}

/// The mapping from simulation units to Bevy entities.
#[derive(Resource, Default)]
pub struct UnitViews {
    by_id: HashMap<u64, (Entity, u32)>,
    /// The Bevy entity for each dense row, as of `synced_tick`.
    pub rows: Vec<Entity>,
    synced_tick: Option<u32>,
    pub counts: [usize; PLAYERS],
    strategic: bool,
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
    commands.insert_resource(UnitAssets {
        mesh: meshes.add(Cuboid::from_size(UNIT_SIZE)),
        icon: meshes.add(Rectangle::new(1.0, 1.0)),
        materials: PLAYER_COLOURS.map(|c| materials.add(lit(c))),
        icon_materials: PLAYER_COLOURS.map(|c| materials.add(unlit(c))),
    });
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
    let looks = |owner: usize| {
        if strategic {
            (
                Mesh3d(assets.icon.clone()),
                MeshMaterial3d(assets.icon_materials[owner].clone()),
            )
        } else {
            (
                Mesh3d(assets.mesh.clone()),
                MeshMaterial3d(assets.materials[owner].clone()),
            )
        }
    };
    let units = game.sim.units();
    let tick = game.sim.current_tick();
    let views = &mut *views;
    if views.synced_tick != Some(tick) {
        views.synced_tick = Some(tick);
        sync_rows(&mut commands, views, units, tick, &looks);
    }
    if views.strategic != strategic {
        views.strategic = strategic;
        for (&e, &owner) in views.rows.iter().zip(units.owners()) {
            commands.entity(e).insert(looks(usize::from(owner)));
        }
    }
}

fn sync_rows<B: Bundle>(
    commands: &mut Commands,
    views: &mut UnitViews,
    units: &sim::Units,
    tick: u32,
    looks: &impl Fn(usize) -> B,
) {
    views.rows.clear();
    views.counts = [0; PLAYERS];
    for (i, id) in units.ids().iter().enumerate() {
        let owner = usize::from(units.owners()[i]);
        views.counts[owner] += 1;
        let entry = views.by_id.entry(id.0).or_insert_with(|| {
            let e = commands
                .spawn((
                    UnitView,
                    looks(owner),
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

/// Every frame, places each unit between its previous and current
/// positions by the fixed-timestep overstep, and faces icons to the camera
/// at constant screen size.
fn place_units(
    game: Res<Game>,
    views: Res<UnitViews>,
    fixed: Res<Time<Fixed>>,
    camera: Single<&Transform, (With<Camera3d>, Without<UnitView>)>,
    window: Single<&Window, With<PrimaryWindow>>,
    mut transforms: Query<&mut Transform, With<UnitView>>,
) {
    let f = fixed.overstep_fraction().clamp(0.0, 1.0);
    let units = game.sim.units();
    let eye = camera.translation;
    // World size of one logical pixel at unit distance from the camera.
    let px_per_m = 2.0 * (FOV * 0.5).tan() / window.height().max(1.0);
    for (i, &e) in views.rows.iter().enumerate() {
        let Ok(mut t) = transforms.get_mut(e) else {
            continue;
        };
        let a = to_world(units.prev_positions()[i]);
        let b = to_world(units.positions()[i]);
        let p = a.lerp(b, f);
        if views.strategic {
            let size = ICON_PX * px_per_m * eye.distance(p);
            let to_eye = (eye - p).normalize_or_zero();
            // Lift the icon towards the camera so hills do not clip it.
            t.translation = p + to_eye * size * 3.0;
            t.rotation = camera.rotation * Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
            t.scale = Vec3::splat(size);
        } else {
            t.translation = p + Vec3::Y * (UNIT_SIZE.y * 0.5);
            t.rotation = Quat::from_rotation_y(units.headings()[i]);
            t.scale = Vec3::ONE;
        }
    }
}

/// The interpolated world position of dense row `i`, as drawn.
pub fn drawn_position(game: &Game, fixed: &Time<Fixed>, i: usize) -> Vec3 {
    let f = fixed.overstep_fraction().clamp(0.0, 1.0);
    let units = game.sim.units();
    to_world(units.prev_positions()[i]).lerp(to_world(units.positions()[i]), f)
}
