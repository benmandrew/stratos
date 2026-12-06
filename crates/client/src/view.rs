//! Units and structures. One Bevy entity per simulation unit, sharing one
//! mesh per unit type and one material per player so Bevy batches them.
//! Positions are interpolated between the last two ticks. Past the
//! strategic-zoom threshold the meshes give way to flat icons of constant
//! screen size: diamonds for land units, triangles for aircraft, and a
//! larger hexagon for each commander. The commander's mesh is a tall
//! walker with a head and a gun, unlike any other unit.
//! Structures are shapes over their footprints, one per type, tinted by
//! kind: cylinders for extractors (green) and generators (yellow), low
//! boxes for storage, large boxes for factories, cones for turrets, masts
//! with a dish for radar, a squat drum with an emitter ball for shield
//! generators, and a long tilted barrel for long-range artillery. A
//! shield generator's bubble is a translucent dome, cyan at full health
//! and fading through amber to red as it weakens; it is hidden while
//! down. Unfinished sites are translucent and grow
//! with their build progress. At strategic zoom structures are square
//! icons. Wrecks are dark copies of the unit or structure meshes, left
//! where they died; they are hidden at strategic zoom. Deposits are green
//! rings on the ground, and working engineers have a line to what they
//! work on.
//!
//! Everything is drawn as the [`Viewpoint`] knows it: enemy units and
//! wrecks only in vision, and enemy structures out of vision as faded
//! ghosts of what was last seen there.

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};

use bevy::prelude::*;
use sim::{
    Layer, STRUCTURE_TYPES, StructureKind, StructureTypeId, UNIT_TYPES, UnitTypeId, WreckSource,
};

use crate::camera::{RtsCamera, metres_per_px};
use crate::intel::Viewpoint;
use crate::{Game, to_world};

/// Icon size on screen for a medium unit, in logical pixels.
pub const ICON_PX: f32 = 7.0;

/// Icon size for a unit type, relative to [`ICON_PX`]: larger units get
/// larger icons.
fn icon_scale(t: &sim::UnitType) -> f32 {
    if !t.buildable {
        return 2.4;
    }
    (0.6 + t.radius / 12.0).min(1.6)
}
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
            .init_resource::<ShieldViews>()
            .add_systems(Startup, load_assets)
            .add_systems(
                Update,
                (
                    (sync_units, place_units).chain(),
                    (sync_structures, place_structure_icons).chain(),
                    sync_wrecks,
                    sync_shields,
                    draw_altitude,
                    draw_deposits,
                    draw_engineer_work,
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
    /// Icons for land units, aircraft, structures and commanders.
    icons: [Handle<Mesh>; 4],
    materials: [Handle<StandardMaterial>; PLAYERS],
    icon_materials: [Handle<StandardMaterial>; PLAYERS],
    /// One mesh per structure type, of unit height with its base at the
    /// origin.
    structure_meshes: [Handle<Mesh>; STRUCTURE_TYPES.len()],
    /// Finished structures, by owner and kind.
    structure_materials: [[Handle<StandardMaterial>; KINDS]; PLAYERS],
    /// Unfinished sites, by owner.
    site_materials: [Handle<StandardMaterial>; PLAYERS],
    /// Remembered enemy structures, by owner, as meshes and as icons.
    ghost_materials: [Handle<StandardMaterial>; PLAYERS],
    icon_ghost_materials: [Handle<StandardMaterial>; PLAYERS],
    wreck_material: Handle<StandardMaterial>,
    /// A unit sphere for shield bubbles.
    dome: Handle<Mesh>,
    /// Bubble materials by owner and health, weakest first.
    dome_materials: [[Handle<StandardMaterial>; DOME_SHADES]; PLAYERS],
}

/// Steps of bubble health that get their own shade.
const DOME_SHADES: usize = 5;

/// Structure kinds, for materials.
const KINDS: usize = 11;

fn kind_index(k: StructureKind) -> usize {
    match k {
        StructureKind::Block => 0,
        StructureKind::MassExtractor => 1,
        StructureKind::EnergyGenerator => 2,
        StructureKind::MassStorage => 3,
        StructureKind::EnergyStorage => 4,
        StructureKind::LandFactory => 5,
        StructureKind::AirFactory => 6,
        StructureKind::Turret => 7,
        StructureKind::Radar => 8,
        StructureKind::Shield => 9,
        StructureKind::Artillery => 10,
    }
}

/// The accent a kind mixes into its owner's colour.
fn kind_accent(k: StructureKind) -> (Color, f32) {
    let grey = Color::srgb(0.35, 0.35, 0.38);
    let mass = Color::srgb(0.3, 0.85, 0.4);
    let energy = Color::srgb(1.0, 0.85, 0.2);
    match k {
        StructureKind::Block => (grey, 0.6),
        StructureKind::MassExtractor | StructureKind::MassStorage => (mass, 0.75),
        StructureKind::EnergyGenerator | StructureKind::EnergyStorage => (energy, 0.75),
        StructureKind::LandFactory => (grey, 0.5),
        StructureKind::AirFactory => (Color::srgb(0.75, 0.8, 0.9), 0.5),
        StructureKind::Turret => (Color::srgb(0.15, 0.15, 0.15), 0.35),
        StructureKind::Radar => (Color::srgb(0.9, 0.92, 1.0), 0.55),
        StructureKind::Shield => (Color::srgb(0.4, 0.9, 1.0), 0.6),
        StructureKind::Artillery => (Color::srgb(0.18, 0.18, 0.2), 0.45),
    }
}

/// A structure type's shape, of unit height, sized to its footprint.
fn structure_mesh(t: &sim::StructureType) -> Mesh {
    let s = t.size_m();
    let up = Vec3::Y * 0.5;
    match t.kind {
        StructureKind::Block => Mesh::from(Cuboid::new(1.0, 1.0, 1.0)),
        StructureKind::MassExtractor => Mesh::from(Cylinder {
            radius: 0.5 * s,
            half_height: 0.5,
        }),
        StructureKind::EnergyGenerator => Mesh::from(Cylinder {
            radius: 0.42 * s,
            half_height: 0.5,
        }),
        StructureKind::MassStorage | StructureKind::EnergyStorage => {
            Mesh::from(Cuboid::new(0.85 * s, 1.0, 0.85 * s))
        }
        StructureKind::LandFactory | StructureKind::AirFactory => {
            Mesh::from(Cuboid::new(0.92 * s, 1.0, 0.92 * s))
        }
        StructureKind::Turret => Mesh::from(Cone {
            radius: 0.45 * s,
            height: 1.0,
        }),
        StructureKind::Radar => {
            // A mast with a tilted dish at the top, built in metres and
            // squashed to unit height, so the tilt survives the scale.
            let h = t.height;
            let mut mast = Mesh::from(Cylinder {
                radius: 0.08 * s,
                half_height: 0.5 * h,
            });
            let dish = Mesh::from(Cylinder {
                radius: 0.4 * s,
                half_height: 0.04 * s,
            })
            .rotated_by(Quat::from_rotation_x(0.6))
            .translated_by(Vec3::Y * (0.5 * h - 0.25 * s));
            mast.merge(&dish).expect("same attributes");
            mast.scaled_by(Vec3::new(1.0, 1.0 / h, 1.0))
        }
        StructureKind::Shield => {
            // A squat drum with an emitter ball on top.
            let mut drum = Mesh::from(Cylinder {
                radius: 0.4 * s,
                half_height: 0.3,
            })
            .translated_by(Vec3::Y * -0.2);
            let ball = Mesh::from(Sphere::new(0.22 * s))
                .scaled_by(Vec3::new(1.0, 0.3 / (0.22 * s), 1.0))
                .translated_by(Vec3::Y * 0.2);
            drum.merge(&ball).expect("same attributes");
            drum
        }
        StructureKind::Artillery => {
            // A low turntable, a housing and a long barrel raised towards
            // +x, built in metres and squashed to unit height, so the
            // barrel keeps its angle.
            let h = t.height;
            let mut base = Mesh::from(Cylinder {
                radius: 0.45 * s,
                half_height: 0.15 * h,
            })
            .translated_by(Vec3::Y * (-0.35 * h));
            let housing = Mesh::from(Cuboid::new(0.4 * s, 0.4 * h, 0.35 * s))
                .translated_by(Vec3::Y * (-0.05 * h));
            // The barrel is 1.1 s long and rises at 25 degrees from the
            // top of the housing.
            let tilt = 25f32.to_radians();
            let length = 1.1 * s;
            let barrel = Mesh::from(Cylinder {
                radius: 0.04 * s,
                half_height: 0.5 * length,
            })
            .rotated_by(Quat::from_rotation_z(-FRAC_PI_2 + tilt))
            .translated_by(Vec3::new(
                0.5 * length * tilt.cos() - 0.1 * s,
                0.15 * h + 0.5 * length * tilt.sin(),
                0.0,
            ));
            base.merge(&housing).expect("same attributes");
            base.merge(&barrel).expect("same attributes");
            base.scaled_by(Vec3::new(1.0, 1.0 / h, 1.0))
        }
    }
    .translated_by(up)
}

/// The mapping from simulation units to Bevy entities.
#[derive(Resource, Default)]
pub struct UnitViews {
    /// Entity, the tick it was last seen in the simulation, and whether
    /// the viewpoint shows it.
    by_id: HashMap<u64, (Entity, u32, bool)>,
    /// The Bevy entity for each dense row, as of `synced_tick`.
    pub rows: Vec<Entity>,
    synced_tick: Option<u32>,
    pub counts: [usize; PLAYERS],
    /// Aircraft per player.
    pub aircraft: [usize; PLAYERS],
    strategic: bool,
}

/// A land unit: a box sized by its footprint radius. An aircraft: a
/// flattened cone, a dart pointing along +x. The commander: a tall walker
/// with a head and a gun along +x.
fn unit_mesh(t: &sim::UnitType) -> Mesh {
    let r = t.radius;
    if !t.buildable {
        let mut legs =
            Mesh::from(Cuboid::new(0.9 * r, 1.0 * r, 1.4 * r)).translated_by(Vec3::Y * (0.5 * r));
        let body =
            Mesh::from(Cuboid::new(1.6 * r, 0.9 * r, 1.8 * r)).translated_by(Vec3::Y * (1.45 * r));
        let head = Mesh::from(Sphere::new(0.45 * r)).translated_by(Vec3::Y * (2.1 * r));
        let gun = Mesh::from(Cylinder {
            radius: 0.15 * r,
            half_height: 0.8 * r,
        })
        .rotated_by(Quat::from_rotation_z(-FRAC_PI_2))
        .translated_by(Vec3::new(1.0 * r, 1.5 * r, 0.75 * r));
        for part in [body, head, gun] {
            legs.merge(&part).expect("same attributes");
        }
        return legs;
    }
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
    let kinds = [
        StructureKind::Block,
        StructureKind::MassExtractor,
        StructureKind::EnergyGenerator,
        StructureKind::MassStorage,
        StructureKind::EnergyStorage,
        StructureKind::LandFactory,
        StructureKind::AirFactory,
        StructureKind::Turret,
        StructureKind::Radar,
        StructureKind::Shield,
        StructureKind::Artillery,
    ];
    let faded = |c: Color| StandardMaterial {
        base_color: c.mix(&Color::srgb(0.5, 0.5, 0.5), 0.5).with_alpha(0.3),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        ..default()
    };
    commands.insert_resource(UnitAssets {
        meshes: UNIT_TYPES.each_ref().map(|t| meshes.add(unit_mesh(t))),
        icons: [
            meshes.add(diamond),
            meshes.add(triangle),
            meshes.add(Rectangle::new(1.0, 1.0)),
            meshes.add(RegularPolygon::new(0.75, 6)),
        ],
        materials: PLAYER_COLOURS.map(|c| materials.add(lit(c))),
        icon_materials: PLAYER_COLOURS.map(|c| materials.add(unlit(c))),
        structure_meshes: STRUCTURE_TYPES
            .each_ref()
            .map(|t| meshes.add(structure_mesh(t))),
        structure_materials: PLAYER_COLOURS.map(|c| {
            kinds.map(|k| {
                let (accent, f) = kind_accent(k);
                materials.add(lit(c.mix(&accent, f)))
            })
        }),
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
        wreck_material: materials.add(StandardMaterial {
            base_color: Color::srgb(0.07, 0.065, 0.06),
            perceptual_roughness: 0.95,
            ..default()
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

/// The mesh and material for a unit of `owner` and type `t`.
fn looks(
    assets: &UnitAssets,
    strategic: bool,
    owner: usize,
    t: UnitTypeId,
) -> (Mesh3d, MeshMaterial3d<StandardMaterial>) {
    if strategic {
        let icon = if t.is_commander() {
            3
        } else {
            usize::from(t.def().layer == Layer::Air)
        };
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
/// units that are gone, and hides those the viewpoint does not see. Also
/// swaps meshes for icons when the zoom crosses the strategic threshold.
fn sync_units(
    mut commands: Commands,
    game: Res<Game>,
    mut views: ResMut<UnitViews>,
    assets: Res<UnitAssets>,
    rts: Res<RtsCamera>,
    viewpoint: Res<Viewpoint>,
) {
    let strategic = rts.is_strategic();
    let units = game.sim.units();
    let tick = game.sim.current_tick();
    let views = &mut *views;
    if views.synced_tick != Some(tick) || viewpoint.is_changed() {
        views.synced_tick = Some(tick);
        views.rows.clear();
        views.counts = [0; PLAYERS];
        views.aircraft = [0; PLAYERS];
        for (i, id) in units.ids().iter().enumerate() {
            let owner = usize::from(units.owners()[i]).min(PLAYERS - 1);
            let t = units.types()[i];
            views.counts[owner] += 1;
            if t.def().layer == Layer::Air {
                views.aircraft[owner] += 1;
            }
            let shown = viewpoint.shows_unit(&game.sim, i);
            let visibility = if shown {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
            let entry = views.by_id.entry(id.0).or_insert_with(|| {
                let e = commands
                    .spawn((
                        UnitView,
                        looks(&assets, views.strategic, owner, t),
                        Transform::from_translation(to_world(units.positions()[i])),
                        visibility,
                    ))
                    .id();
                (e, tick, shown)
            });
            entry.1 = tick;
            if entry.2 != shown {
                entry.2 = shown;
                commands.entity(entry.0).insert(visibility);
            }
            views.rows.push(entry.0);
        }
        views.by_id.retain(|_, &mut (e, seen, _)| {
            if seen != tick {
                commands.entity(e).despawn();
            }
            seen == tick
        });
    }
    if views.strategic != strategic {
        views.strategic = strategic;
        for (i, &e) in views.rows.iter().enumerate() {
            let owner = usize::from(units.owners()[i]).min(PLAYERS - 1);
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
    viewpoint: Res<Viewpoint>,
    mut gizmos: Gizmos,
) {
    if rts.is_strategic() {
        return;
    }
    let units = game.sim.units();
    let map = game.sim.heightmap();
    for i in 0..units.len() {
        if units.types()[i].def().layer != Layer::Air || !viewpoint.shows_unit(&game.sim, i) {
            continue;
        }
        let p = drawn_position(&game, &fixed, i);
        let ground = map.sample(crate::to_ground(p));
        let colour = player_colour(units.owners()[i]).with_alpha(0.35);
        gizmos.line(p, Vec3::new(p.x, ground, p.z), colour);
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

/// Marks a structure's Bevy entity, with the bottom and full height of
/// its box and its footprint size, for placing icons.
#[derive(Component)]
struct StructureBox {
    centre: Vec3,
    size: f32,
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

/// The transform, mesh and material of a structure as it stands: a site
/// is translucent and grows with its build progress, and a ghost is
/// faded.
fn structure_looks(
    assets: &UnitAssets,
    k: &Known,
    map: &sim::Heightmap,
) -> (
    Transform,
    Mesh3d,
    MeshMaterial3d<StandardMaterial>,
    StructureBox,
) {
    let t = k.stype;
    let (lo, hi) = k.footprint.bounds();
    let centre = (lo + hi) * 0.5;
    let size = hi - lo;
    let (bottom, top) = structure_span(k, map);
    let owner = usize::from(k.owner).min(PLAYERS - 1);
    let complete = k.build >= 1.0;
    let grown = if complete { 1.0 } else { k.build.max(0.08) };
    let scale = if t.def().kind == StructureKind::Block {
        Vec3::new(size.x, top - bottom, size.y)
    } else {
        Vec3::new(1.0, (top - bottom) * grown, 1.0)
    };
    let material = if k.ghost {
        assets.ghost_materials[owner].clone()
    } else if complete {
        assets.structure_materials[owner][kind_index(t.def().kind)].clone()
    } else {
        assets.site_materials[owner].clone()
    };
    let at = Vec3::new(centre.x, bottom, -centre.y);
    (
        Transform::from_translation(at).with_scale(scale),
        Mesh3d(assets.structure_meshes[usize::from(t.0)].clone()),
        MeshMaterial3d(material),
        StructureBox {
            centre: Vec3::new(centre.x, top, -centre.y),
            size: size.x.max(size.y),
        },
    )
}

/// After each tick, adds boxes for newly known structures, redraws those
/// that grew, were upgraded or became ghosts, and removes those no longer
/// known. At strategic zoom every structure is a square icon instead.
fn sync_structures(
    mut commands: Commands,
    game: Res<Game>,
    mut views: ResMut<StructureViews>,
    assets: Res<UnitAssets>,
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
        let looks = |commands: &mut Commands, e: Entity| {
            let (transform, mesh, material, sbox) = structure_looks(&assets, &k, map);
            if strategic {
                let icon = if k.ghost {
                    &assets.icon_ghost_materials[owner]
                } else {
                    &assets.icon_materials[owner]
                };
                commands.entity(e).insert((
                    sbox,
                    Mesh3d(assets.icons[2].clone()),
                    MeshMaterial3d(icon.clone()),
                ));
            } else {
                commands.entity(e).insert((transform, mesh, material, sbox));
            }
        };
        match views.by_id.get_mut(&k.id) {
            Some(v) => {
                v.seen = tick;
                if switched || v.stype != k.stype || v.step != step || v.ghost != k.ghost {
                    v.stype = k.stype;
                    v.step = step;
                    v.ghost = k.ghost;
                    looks(&mut commands, v.entity);
                }
            }
            None => {
                let entity = commands.spawn(Transform::default()).id();
                looks(&mut commands, entity);
                views.by_id.insert(
                    k.id,
                    StructureView {
                        entity,
                        seen: tick,
                        stype: k.stype,
                        step,
                        ghost: k.ghost,
                    },
                );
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
/// screen size, larger for larger structures.
#[allow(clippy::type_complexity)]
fn place_structure_icons(
    views: Res<StructureViews>,
    camera: Single<(&Camera, &Transform), (Without<UnitView>, Without<StructureBox>)>,
    mut icons: Query<(&mut Transform, &StructureBox)>,
) {
    if !views.strategic {
        return;
    }
    let (camera, camera_transform) = *camera;
    let eye = camera_transform.translation;
    let px_per_m = metres_per_px(camera);
    for (mut t, b) in &mut icons {
        let scale = (0.7 + b.size / 60.0).min(1.5);
        let size = ICON_PX * scale * px_per_m * eye.distance(b.centre);
        let to_eye = (eye - b.centre).normalize_or_zero();
        t.translation = b.centre + to_eye * size * 3.0;
        t.rotation = camera_transform.rotation;
        t.scale = Vec3::splat(size);
    }
}

/// Free mass deposits: a ring on the ground at close zoom.
fn draw_deposits(game: Res<Game>, rts: Res<RtsCamera>, mut gizmos: Gizmos) {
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

/// At close zoom, a line from each working engineer to what it works on:
/// cyan for building and repair, amber for reclaim.
fn draw_engineer_work(
    game: Res<Game>,
    fixed: Res<Time<Fixed>>,
    rts: Res<RtsCamera>,
    viewpoint: Res<Viewpoint>,
    mut gizmos: Gizmos,
) {
    if rts.is_strategic() {
        return;
    }
    let units = game.sim.units();
    let s = game.sim.structures();
    let w = game.sim.wrecks();
    for i in 0..units.len() {
        if !viewpoint.shows_unit(&game.sim, i) {
            continue;
        }
        let target = match units.work()[i].active {
            sim::Active::None => continue,
            sim::Active::Build(h) | sim::Active::Repair(sim::Target::Structure(h)) => s
                .dense_index(h)
                .map(|j| (s.aim_point(j), Color::srgb(0.3, 0.9, 1.0))),
            sim::Active::Repair(sim::Target::Unit(h)) => units
                .dense_index(h)
                .map(|k| (units.positions()[k], Color::srgb(0.3, 0.9, 1.0))),
            sim::Active::Reclaim(h) => w
                .dense_index(h)
                .map(|k| (w.positions()[k], Color::srgb(1.0, 0.7, 0.2))),
        };
        let Some((at, colour)) = target else {
            continue;
        };
        let from = drawn_position(&game, &fixed, i) + Vec3::Y * 3.0;
        gizmos.line(from, to_world(at), colour);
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

/// After each tick, adds a dark copy of the mesh for each new wreck,
/// tilted and sunk a little into the ground, and removes those of wrecks
/// that are gone. Wrecks are hidden at strategic zoom, and out of the
/// viewpoint's vision.
fn sync_wrecks(
    mut commands: Commands,
    game: Res<Game>,
    mut views: ResMut<WreckViews>,
    assets: Res<UnitAssets>,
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
                    assets.meshes[usize::from(t.0)].clone(),
                    Transform::from_translation(at - Vec3::Y * (0.15 * t.def().radius))
                        .with_rotation(rotation)
                        .with_scale(Vec3::new(1.0, 0.7, 1.0)),
                ),
                WreckSource::Structure(t) => (
                    assets.structure_meshes[usize::from(t.0)].clone(),
                    Transform::from_translation(at - Vec3::Y * 1.0)
                        .with_rotation(Quat::from_rotation_x(tilt))
                        .with_scale(Vec3::new(0.9, t.def().height * 0.35, 0.9)),
                ),
            };
            let e = commands
                .spawn((
                    Mesh3d(mesh),
                    MeshMaterial3d(assets.wreck_material.clone()),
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

/// A bubble's colour at a fraction of its health: cyan when full, amber
/// at half, red when nearly gone.
fn dome_colour(health: f32) -> Color {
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

/// The interpolated world position of dense row `i`, as drawn.
pub fn drawn_position(game: &Game, fixed: &Time<Fixed>, i: usize) -> Vec3 {
    let f = fixed.overstep_fraction().clamp(0.0, 1.0);
    let units = game.sim.units();
    to_world(units.prev_positions()[i]).lerp(to_world(units.positions()[i]), f)
}
