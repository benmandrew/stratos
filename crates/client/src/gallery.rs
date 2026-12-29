//! The gallery scenes: every unit model, or every structure model,
//! laid out in rows on flat ground with labels, in rotating team colours.
//! `--faction brood` shows one faction's alone, closer up. The simulation
//! holds nothing; the models are spawned straight from [`ModelAssets`].
//!
//! `gallery-instanced` instead fills [`InstanceBatches`] with 16,000
//! units of every type, in all eight colours, driving in circles with
//! their turrets turning, and some wrecks: a test and benchmark of the
//! instanced render path. Past the strategic zoom distance they are
//! icons.
//!
//! `gallery-factions` drives the sample models of the three factions
//! round circles through the same path, tracks and legs moving.

use std::sync::Arc;

use ai::{AiDriver, Threads};
use bevy::prelude::*;
use sim::{
    Faction, Heightmap, Layer, MapInfo, STRUCTURE_TYPES, Sim, StructureKind, UNIT_TYPES,
    UnitTypeId, Vec2,
};

use crate::camera::{RtsCamera, STRATEGIC_DIST};
use crate::instancing::{Batch, BatchKind, Instance, InstanceBatches};
use crate::models::ModelAssets;
use crate::models::material::{TeamMaterial, TeamMaterials};
use crate::view::FAR_M;
use crate::{Driver, Game, PlayerKind, SEED};

/// What the gallery shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GallerySet {
    /// Every unit type, or one faction's.
    Units(Option<Faction>),
    /// Every structure type, or one faction's.
    Structures(Option<Faction>),
    /// Many units through the instanced render path.
    Instanced,
    /// The factions' sample models, driving in circles.
    Factions,
}

/// A 2 km flat map.
const SAMPLES: u32 = 201;
/// Players whose colours the gallery uses.
const COLOURS: [usize; 3] = [1, 0, 2];
/// Height of aircraft above the ground.
const AIR_M: f32 = 12.0;

/// An empty match on flat ground, for the camera and HUD to stand on.
pub fn game() -> Game {
    let map = Arc::new(Heightmap::flat(SAMPLES, SAMPLES));
    let extent = map.extent();
    let info = MapInfo {
        // Start positions, and so the commanders, out of the camera's view.
        starts: vec![
            extent * 0.05,
            extent * 0.95,
            Vec2::new(extent.x * 0.05, extent.y * 0.95),
        ],
        deposits: Vec::new(),
    };
    let mut sim = Sim::new_match(SEED, map, Arc::new(info), 3);
    let driver = Driver::Ai(AiDriver::new(&mut sim, &[], Threads::Inline));
    Game::with_driver(sim, 3, driver, vec![PlayerKind::Idle; 3])
}

/// The distance the camera starts from, to frame the set.
pub fn camera_distance(set: GallerySet) -> f32 {
    match set {
        GallerySet::Units(None) => 230.0,
        GallerySet::Units(Some(_)) => 150.0,
        GallerySet::Structures(None) => 330.0,
        GallerySet::Structures(Some(_)) => 450.0,
        GallerySet::Instanced => 300.0,
        GallerySet::Factions => 210.0,
    }
}

pub struct GalleryPlugin(pub GallerySet);

impl Plugin for GalleryPlugin {
    fn build(&self, app: &mut App) {
        if self.0 == GallerySet::Instanced {
            app.add_systems(Startup, instanced::spawn)
                .add_systems(FixedUpdate, instanced::step);
            return;
        }
        if self.0 == GallerySet::Factions {
            app.add_systems(Startup, factions::spawn)
                .add_systems(FixedUpdate, factions::step);
            return;
        }
        app.insert_resource(Set(self.0))
            .add_systems(Startup, spawn)
            .add_systems(Update, place_labels);
    }
}

#[derive(Resource)]
struct Set(GallerySet);

/// A label, and the point above its model it hangs from.
#[derive(Component)]
struct Label(Vec3);

/// Places for models that each need a square `size` metres wide, in order,
/// in rows at most `across` wide, centred on `centre`, the first row
/// furthest from the camera.
fn rows(sizes: &[f32], across: f32, centre: Vec3) -> Vec<Vec3> {
    let mut at = Vec::new();
    let (mut from, mut z, mut last) = (0, 0.0, 0.0);
    while from < sizes.len() {
        let mut wide = sizes[from];
        let mut to = from + 1;
        while to < sizes.len() && wide + sizes[to] <= across {
            wide += sizes[to];
            to += 1;
        }
        let deep = sizes[from..to].iter().copied().fold(0.0, f32::max);
        if from > 0 {
            z += (last + deep) * 0.5;
        }
        let mut x = -wide * 0.5;
        for w in &sizes[from..to] {
            at.push(Vec3::new(x + w * 0.5, 0.0, z));
            x += w;
        }
        (from, last) = (to, deep);
    }
    at.iter().map(|p| centre + *p - Vec3::Z * z * 0.5).collect()
}

fn spawn(
    mut commands: Commands,
    set: Res<Set>,
    game: Res<Game>,
    models: Res<ModelAssets>,
    materials: Res<TeamMaterials>,
) {
    let extent = game.sim.heightmap().extent();
    let centre = Vec3::new(extent.x * 0.5, 0.0, -extent.y * 0.5);
    let mut spawn_one = |at: Vec3,
                         mesh: &crate::models::ModelMeshes,
                         material: Handle<TeamMaterial>,
                         label: String,
                         top: f32| {
        let mut e = commands.spawn((
            Mesh3d(mesh.body.clone()),
            MeshMaterial3d(material.clone()),
            // Turned a little towards the camera, to show a side.
            Transform::from_translation(at).with_rotation(Quat::from_rotation_y(-0.5)),
        ));
        if let Some((turret, pivot)) = &mesh.turret {
            e.with_child((
                Mesh3d(turret.clone()),
                MeshMaterial3d(material),
                Transform::from_translation(*pivot).with_rotation(Quat::from_rotation_y(0.35)),
            ));
        }
        commands.spawn((
            Label(at + Vec3::Y * top),
            Text::new(label),
            TextFont {
                font_size: bevy::text::FontSize::Px(12.0),
                ..default()
            },
            TextColor(Color::WHITE),
            Node {
                position_type: PositionType::Absolute,
                ..default()
            },
        ));
    };
    match set.0 {
        GallerySet::Units(faction) => {
            let types: Vec<UnitTypeId> = (0..UNIT_TYPES.len())
                .map(|k| UnitTypeId(k as u8))
                .filter(|t| faction.is_none() || t.def().faction == faction)
                .collect();
            let across = if faction.is_none() { 230.0 } else { 115.0 };
            // Legs and guns reach well beyond the footprint.
            let sizes: Vec<f32> = types
                .iter()
                .map(|t| (3.4 * t.def().radius).max(17.0))
                .collect();
            let at = rows(&sizes, across, centre);
            for (k, (&t, &p)) in types.iter().zip(&at).enumerate() {
                let def = t.def();
                let lift = if def.layer == Layer::Air { AIR_M } else { 0.0 };
                let colour = COLOURS[k % COLOURS.len()];
                spawn_one(
                    p + Vec3::Y * lift,
                    &models.units[usize::from(t.0)],
                    materials.player(colour),
                    if def.name.starts_with('T')
                        && def.name.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
                    {
                        def.name.to_string()
                    } else {
                        format!("T{} {}", def.tier, def.name)
                    },
                    -4.0 - lift,
                );
            }
        }
        GallerySet::Structures(faction) => {
            let types: Vec<usize> = (1..STRUCTURE_TYPES.len())
                .filter(|&k| {
                    let def = sim::StructureTypeId(k as u8).def();
                    def.kind != StructureKind::Block
                        && (faction.is_none() || def.faction == faction)
                })
                .collect();
            let across = if faction.is_none() { 560.0 } else { 280.0 };
            let sizes: Vec<f32> = types
                .iter()
                .map(|&k| (1.25 * STRUCTURE_TYPES[k].size_m()).max(26.0))
                .collect();
            let at = rows(&sizes, across, centre);
            for (n, (&k, &p)) in types.iter().zip(&at).enumerate() {
                let def = sim::StructureTypeId(k as u8).def();
                let colour = COLOURS[n % COLOURS.len()];
                spawn_one(
                    p,
                    &models.structures[k],
                    materials.player(colour),
                    def.name.to_string(),
                    -4.0,
                );
            }
        }
        GallerySet::Instanced | GallerySet::Factions => {}
    }
}

/// Hangs each label under its model, where the camera sees it.
fn place_labels(
    camera: Single<(&Camera, &GlobalTransform), With<Camera3d>>,
    mut labels: Query<(&Label, &mut Node, &ComputedNode)>,
) {
    let (camera, eye) = *camera;
    for (label, mut node, computed) in &mut labels {
        let Ok(p) = camera.world_to_viewport(eye, label.0) else {
            continue;
        };
        let size = computed.size() * computed.inverse_scale_factor();
        node.left = Val::Px(p.x - size.x * 0.5);
        node.top = Val::Px(p.y);
    }
}

/// The `gallery-instanced` scene.
mod instanced {
    use super::*;

    /// Units in the scene.
    const UNITS: usize = 16_000;
    /// Units per row, and their spacing in metres.
    const COLS: usize = 128;
    const SPACING: f32 = 15.0;
    /// One unit in this many is a wreck.
    const WRECK_EVERY: usize = 13;
    /// Radius of each unit's circle, in metres, and its angular speed in
    /// radians per tick.
    const CIRCLE_M: f32 = 4.0;
    const TURN_PER_TICK: f32 = 0.12;
    use crate::view::ICON_PX;

    /// One unit of the scene.
    struct Unit {
        centre: Vec3,
        phase: f32,
        team: u32,
        wreck: bool,
        /// Its batches: body, turret, low-detail mesh and icon.
        body: usize,
        turret: Option<(usize, Vec3)>,
        far: usize,
        icon: usize,
    }

    #[derive(Resource)]
    pub struct Scene {
        units: Vec<Unit>,
        tick: u32,
        /// The scene's batches, the first in the list; the view adds its
        /// own after them.
        batches: usize,
    }

    pub fn spawn(
        mut commands: Commands,
        game: Res<Game>,
        models: Res<ModelAssets>,
        mut meshes: ResMut<Assets<Mesh>>,
        mut batches: ResMut<InstanceBatches>,
    ) {
        let extent = game.sim.heightmap().extent();
        let centre = Vec3::new(extent.x * 0.5, 0.0, -extent.y * 0.5);
        let mut list = Vec::new();
        let mut add = |mesh: &Handle<Mesh>, kind| {
            list.push(Batch::new(mesh.clone(), kind));
            list.len() - 1
        };
        // Per type: icon batches.
        let icons: Vec<_> = (0..models.units.len())
            .map(|t| {
                let icon = crate::icons::unit_icon(UnitTypeId(t as u8));
                add(
                    &meshes.add(crate::icons::icon_mesh(icon)),
                    BatchKind::Icon { px: ICON_PX },
                )
            })
            .collect();
        // Per type: body, turret and wreck batches.
        let per_type: Vec<_> = models
            .units
            .iter()
            .map(|m| {
                let body = add(&m.body, BatchKind::Model { scorch: 0.0 });
                let turret = m
                    .turret
                    .as_ref()
                    .map(|(mesh, pivot)| (add(mesh, BatchKind::Model { scorch: 0.0 }), *pivot));
                let wreck = add(&m.whole, BatchKind::Model { scorch: 1.0 });
                let far = add(&m.far, BatchKind::Model { scorch: 0.0 });
                (body, turret, wreck, far)
            })
            .collect();
        let types = per_type.len();
        let rows = UNITS.div_ceil(COLS);
        let units = (0..UNITS)
            .map(|k| {
                let (c, r) = (k % COLS, k / COLS);
                let t = (c + r * 3) % types;
                let def = UnitTypeId(t as u8).def();
                let air = def.layer == Layer::Air;
                let lift = if air { AIR_M } else { 0.0 };
                let x = (c as f32 - (COLS as f32 - 1.0) * 0.5) * SPACING;
                let z = (r as f32 - (rows as f32 - 1.0) * 0.5) * SPACING;
                let wreck = k % WRECK_EVERY == 5 && !air;
                let (body, turret, whole, far) = per_type[t];
                Unit {
                    centre: centre + Vec3::new(x, lift, z),
                    phase: k as f32 * 0.37,
                    team: ((c / 8 + r / 4) % 8) as u32,
                    wreck,
                    body: if wreck { whole } else { body },
                    turret: if wreck { None } else { turret },
                    far: if wreck { whole } else { far },
                    icon: icons[t],
                }
            })
            .collect();
        let own = list.len();
        batches.batches = list;
        commands.insert_resource(Scene {
            units,
            tick: 0,
            batches: own,
        });
    }

    /// Position, heading and turret yaw of a unit at a tick.
    fn state(u: &Unit, tick: u32) -> (Vec3, f32, f32) {
        if u.wreck {
            return (u.centre, u.phase, 0.0);
        }
        let a = u.phase + tick as f32 * TURN_PER_TICK;
        let p = u.centre + Vec3::new(a.cos(), 0.0, -a.sin()) * CIRCLE_M;
        // Heading along the circle, counter-clockwise seen from above.
        let heading = a + std::f32::consts::FRAC_PI_2;
        let turret = (u.phase + tick as f32 * 0.05).sin() * 2.0;
        (p, heading, turret)
    }

    /// Each tick, moves every unit along its circle and rewrites the
    /// batches. Units beyond [`FAR_M`] draw their low-detail mesh, as in
    /// the game.
    pub fn step(
        mut scene: ResMut<Scene>,
        mut batches: ResMut<InstanceBatches>,
        rts: Res<RtsCamera>,
        camera: Single<&Transform, With<Camera3d>>,
    ) {
        let eye = camera.translation;
        let tick = scene.tick;
        scene.tick += 1;
        let strategic = rts.dist > STRATEGIC_DIST;
        for b in &mut batches.batches[..scene.batches] {
            b.instances.clear();
            b.version += 1;
        }
        for u in &scene.units {
            let (p0, h0, t0) = state(u, tick);
            let (p1, h1, t1) = state(u, tick + 1);
            if strategic {
                if !u.wreck {
                    batches.batches[u.icon]
                        .instances
                        .push(Instance::icon(p0, p1, u.team, 1.0));
                }
                continue;
            }
            let body = Instance::body(p0, h0, p1, h1, u.team);
            if eye.distance(p1) > FAR_M {
                batches.batches[u.far].instances.push(body);
                continue;
            }
            batches.batches[u.body].instances.push(body);
            if let Some((k, pivot)) = u.turret {
                batches.batches[k]
                    .instances
                    .push(Instance::turret(body, pivot, t0, t1));
            }
        }
    }
}

/// The `gallery-factions` scene: each sample drives a circle of its
/// own at its own speed: factories at the back, then experimentals, with
/// ordinary units in front.
mod factions {
    use super::*;
    use crate::lighting::contact::{ContactMesh, Footing};
    use crate::models::rig::Motion;
    use crate::models::samples;

    struct Unit {
        centre: Vec3,
        circle: f32,
        speed: f32,
        batch: usize,
        turret: Option<(usize, Vec3)>,
        foot: Footing,
        rig: Option<Arc<crate::models::rig::Rig>>,
        motion: Motion,
        angle: f32,
        team: u32,
    }

    #[derive(Resource)]
    pub struct Scene {
        units: Vec<Unit>,
        /// The batch of the patches under them, the scene's last.
        contact: usize,
    }

    pub fn spawn(
        mut commands: Commands,
        game: Res<Game>,
        models: Res<ModelAssets>,
        meshes: Res<Assets<Mesh>>,
        contact: Res<ContactMesh>,
        mut batches: ResMut<InstanceBatches>,
    ) {
        let extent = game.sim.heightmap().extent();
        let centre = Vec3::new(extent.x * 0.5, 0.0, -extent.y * 0.5);
        let list = samples::samples();
        // Each row, by its place in depth, and how many stand in it already.
        let row = |s: &samples::Sample| match (s.speed > 0.0, s.radius < 15.0) {
            (false, _) => (0, -95.0, 100.0),
            (_, false) => (1, 0.0, 95.0),
            (_, true) => (2, 65.0, 34.0),
        };
        let mut counts = [0.0_f32; 3];
        for s in &list {
            counts[row(s).0] += 1.0;
        }
        let mut placed = [0.0_f32; 3];
        let at: Vec<Vec3> = list
            .iter()
            .map(|s| {
                let (k, z, apart) = row(s);
                let x = (placed[k] - (counts[k] - 1.0) * 0.5) * apart;
                placed[k] += 1.0;
                centre + Vec3::new(x, 0.0, z)
            })
            .collect();
        let live = BatchKind::Model { scorch: 0.0 };
        let units = list
            .iter()
            .zip(&models.samples)
            .zip(at)
            .enumerate()
            .map(|(k, ((s, m), centre))| {
                let mut add = |b: Batch| {
                    batches.batches.push(b);
                    batches.batches.len() - 1
                };
                Unit {
                    centre,
                    circle: if s.speed > 0.0 { s.radius * 1.3 } else { 0.0 },
                    speed: s.speed,
                    batch: add(Batch::new(m.body.clone(), live).rigged(m.rig.clone())),
                    turret: m
                        .turret
                        .as_ref()
                        .map(|(t, pivot)| (add(Batch::new(t.clone(), live)), *pivot)),
                    foot: meshes
                        .get(&m.body)
                        .and_then(Footing::of)
                        .unwrap_or_default(),
                    rig: m.rig.clone(),
                    motion: Motion::default(),
                    angle: k as f32 * 2.1 + 4.0,
                    team: COLOURS[k % COLOURS.len()] as u32,
                }
            })
            .collect();
        let patches = Batch::new(contact.0.clone(), BatchKind::Contact);
        batches.batches.push(patches);
        commands.insert_resource(Scene {
            units,
            contact: batches.batches.len() - 1,
        });
    }

    pub fn step(mut scene: ResMut<Scene>, mut batches: ResMut<InstanceBatches>) {
        let contact = scene.contact;
        for b in &mut batches.batches[..=contact] {
            b.instances.clear();
            b.casters.clear();
            b.version += 1;
        }
        for u in &mut scene.units {
            let turn = if u.speed > 0.0 {
                u.speed * 0.1 / u.circle
            } else {
                0.0
            };
            let place = |a: f32| {
                let p = u.centre + Vec3::new(a.cos(), 0.0, -a.sin()) * u.circle;
                (p, a + std::f32::consts::FRAC_PI_2)
            };
            let (p0, h0) = place(u.angle);
            u.angle += turn;
            let (p1, h1) = place(u.angle);
            let mut body = Instance::body(p0, h0, p1, h1, u.team);
            batches.batches[contact]
                .instances
                .push(Instance::contact(body, u.foot, 1.0));
            let before = u.motion;
            if let Some(rig) = &u.rig {
                u.motion = before.step(rig, u.speed * 0.1, turn);
                if let Some(g) = rig.gait {
                    body.prev.y += g.bob_at(before.phase, before.amp());
                    body.cur.y += g.bob_at(u.motion.phase, u.motion.amp());
                }
            }
            // Few enough that every one may cast into both cascades.
            let mut draw = |k: usize, i: Instance| {
                batches.batches[k].instances.push(i);
                batches.batches[k].casters.both.push(i);
            };
            let hull = if u.rig.is_some() {
                body.moving(before, u.motion)
            } else {
                body
            };
            draw(u.batch, hull);
            if let Some((k, pivot)) = u.turret {
                draw(k, Instance::turret(body, pivot, 0.3, 0.3));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_keep_models_apart() {
        let sizes = [10.0, 10.0, 40.0, 10.0, 25.0, 60.0, 10.0];
        let at = rows(&sizes, 60.0, Vec3::ZERO);
        assert_eq!(at.len(), sizes.len());
        for i in 0..at.len() {
            for j in 0..i {
                let gap = (at[i] - at[j]).abs();
                let need = (sizes[i] + sizes[j]) * 0.5 - 1e-3;
                assert!(gap.x.max(gap.z) >= need, "{i} and {j} overlap");
            }
        }
    }
}
