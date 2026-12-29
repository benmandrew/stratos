//! Compiles render pipelines at start-up, before the player needs them.
//!
//! Bevy compiles a pipeline the first time something drawn needs it, and
//! on macOS it compiles on the render thread, so that frame stalls: the
//! first zoom in from the strategic view, which draws the first models,
//! took 60 to 170 ms. Here every mesh and material pair that modules
//! register, every kind of instanced batch and gizmo lines are drawn
//! from the first frame, until the pipeline cache has nothing left to
//! compile. They sit a kilometre under the middle of the map, so the
//! terrain hides them, and the meshes are a thousandth of their size.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bevy::camera::visibility::NoFrustumCulling;
use bevy::prelude::*;
use bevy::render::render_resource::PipelineCache;
use bevy::render::{Render, RenderApp, RenderSystems};

use crate::Game;
use crate::fx::particles::SoftMaterial;
use crate::instancing::{Batch, BatchKind, Instance, InstanceBatches, Line, LineMesh};
use crate::intel::FogMaterial;
use crate::lighting::contact::{ContactMesh, Footing};
use crate::models::ModelAssets;
use crate::models::material::TeamMaterial;

/// Frames the warm-up lasts at least, so that what it spawns reaches the
/// render world and is queued before an idle pipeline cache can end it.
const MIN_FRAMES: u32 = 10;
/// Frames after which it ends anyway, should a pipeline never finish.
const MAX_FRAMES: u32 = 600;
/// Depth under the terrain's lowest point, in metres.
const DEPTH_M: f32 = 1_000.0;
/// Scale of the warm-up meshes.
const SCALE: f32 = 1e-3;

pub struct WarmUpPlugin;

impl Plugin for WarmUpPlugin {
    fn build(&self, app: &mut App) {
        let idle = CacheIdle::default();
        app.init_resource::<WarmUp>()
            .insert_resource(idle.clone())
            .add_systems(PostStartup, start)
            .add_systems(Update, draw_gizmos)
            .add_systems(Last, finish);
        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            render_app
                .insert_resource(idle)
                .add_systems(Render, report_idle.after(RenderSystems::Render));
        }
    }
}

/// A material to compile against a mesh.
#[derive(Clone, Debug)]
pub enum WarmMaterial {
    Standard(Handle<StandardMaterial>),
    Team(Handle<TeamMaterial>),
    Fog(Handle<FogMaterial>),
    Soft(Handle<SoftMaterial>),
}

impl From<Handle<SoftMaterial>> for WarmMaterial {
    fn from(h: Handle<SoftMaterial>) -> Self {
        Self::Soft(h)
    }
}

impl From<Handle<StandardMaterial>> for WarmMaterial {
    fn from(h: Handle<StandardMaterial>) -> Self {
        Self::Standard(h)
    }
}

impl From<Handle<TeamMaterial>> for WarmMaterial {
    fn from(h: Handle<TeamMaterial>) -> Self {
        Self::Team(h)
    }
}

impl From<Handle<FogMaterial>> for WarmMaterial {
    fn from(h: Handle<FogMaterial>) -> Self {
        Self::Fog(h)
    }
}

/// The pairs to draw, which modules add during `Startup`, and the state
/// of the warm-up.
#[derive(Resource, Default)]
pub struct WarmUp {
    pairs: Vec<(Handle<Mesh>, WarmMaterial)>,
    /// Entities and instanced batches drawn while warming up.
    entities: Vec<Entity>,
    batches: Vec<usize>,
    /// Where the gizmos are drawn.
    at: Vec3,
    frames: u32,
    active: bool,
}

impl WarmUp {
    /// Adds a mesh to draw with a material. Call during `Startup`.
    pub fn add(&mut self, mesh: &Handle<Mesh>, material: impl Into<WarmMaterial>) {
        self.pairs.push((mesh.clone(), material.into()));
    }
}

/// Whether the render world's pipeline cache had nothing waiting at the
/// end of its last frame.
#[derive(Resource, Clone, Default)]
struct CacheIdle(Arc<AtomicBool>);

fn report_idle(cache: Res<PipelineCache>, idle: Res<CacheIdle>) {
    idle.0.store(
        cache.waiting_pipelines().next().is_none(),
        Ordering::Relaxed,
    );
}

/// Spawns the registered pairs and adds a model batch, an icon batch and
/// a line batch, each with one instance, under the middle of the map.
fn start(
    mut commands: Commands,
    game: Res<Game>,
    models: Res<ModelAssets>,
    line_mesh: Res<LineMesh>,
    contact: Res<ContactMesh>,
    mut warm: ResMut<WarmUp>,
    mut batches: ResMut<InstanceBatches>,
) {
    let centre = game.sim.heightmap().extent() * 0.5;
    let at = crate::to_world(sim::Vec3::new(centre.x, centre.y, -DEPTH_M));
    let warm = &mut *warm;
    warm.at = at;
    warm.active = true;
    let transform = Transform::from_translation(at).with_scale(Vec3::splat(SCALE));
    for (mesh, material) in &warm.pairs {
        let mut e = commands.spawn((Mesh3d(mesh.clone()), transform, NoFrustumCulling));
        match material {
            WarmMaterial::Standard(m) => e.insert(MeshMaterial3d(m.clone())),
            WarmMaterial::Team(m) => e.insert(MeshMaterial3d(m.clone())),
            WarmMaterial::Fog(m) => e.insert(MeshMaterial3d(m.clone())),
            WarmMaterial::Soft(m) => e.insert(MeshMaterial3d(m.clone())),
        };
        warm.entities.push(e.id());
    }
    let Some(unit) = models.units.first() else {
        return;
    };
    for kind in [
        BatchKind::Model { scorch: 0.0 },
        BatchKind::Icon { px: 0.0 },
    ] {
        let mut batch = Batch::new(unit.body.clone(), kind);
        // An icon of scale 0 has no area; a model ignores the scale.
        let still = Instance::icon(at, at, 0, 0.0);
        batch.instances.push(still);
        if matches!(kind, BatchKind::Model { .. }) {
            batch.casters.both.push(still);
        }
        batch.version = 1;
        batches.batches.push(batch);
        warm.batches.push(batches.batches.len() - 1);
    }
    let mut batch = Batch::new(contact.0.clone(), BatchKind::Contact);
    let still = Instance::body(at, 0.0, at, 0.0, 0);
    batch
        .instances
        .push(Instance::contact(still, Footing::default(), 1.0));
    batch.version = 1;
    batches.batches.push(batch);
    warm.batches.push(batches.batches.len() - 1);
    // A line of no width has no area.
    let mut batch = Batch::new(line_mesh.0.clone(), BatchKind::Line);
    batch
        .instances
        .push(Line::still(at, at + Vec3::X, 0.0, Color::NONE).into());
    batch.version = 1;
    batches.batches.push(batch);
    warm.batches.push(batches.batches.len() - 1);
}

/// Ends the warm-up once the pipeline cache is idle: despawns its
/// entities and empties its batches, which stay in the list so that batch
/// indices do not change.
fn finish(
    mut commands: Commands,
    mut warm: ResMut<WarmUp>,
    mut batches: ResMut<InstanceBatches>,
    idle: Res<CacheIdle>,
) {
    if !warm.active {
        return;
    }
    warm.frames += 1;
    let done =
        warm.frames >= MAX_FRAMES || (warm.frames >= MIN_FRAMES && idle.0.load(Ordering::Relaxed));
    if !done {
        return;
    }
    warm.active = false;
    for e in warm.entities.drain(..) {
        commands.entity(e).despawn();
    }
    for k in warm.batches.drain(..) {
        let b = &mut batches.batches[k];
        b.instances.clear();
        b.casters.clear();
        b.version += 1;
    }
    debug!("pipeline warm-up done after {} frames", warm.frames);
}

/// Draws a fully transparent line and circle while warming up, which
/// compiles the gizmo line and strip pipelines. Bevy keys those by strip,
/// perspective and line style, not by group, and every group here keeps
/// the default perspective and style, so the default group serves all.
fn draw_gizmos(warm: Res<WarmUp>, mut gizmos: Gizmos) {
    if !warm.active {
        return;
    }
    gizmos.line(warm.at, warm.at + Vec3::X, Color::NONE);
    gizmos.circle(Isometry3d::from_translation(warm.at), 1.0, Color::NONE);
}
