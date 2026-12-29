//! Instanced rendering: thousands of units in one draw call per mesh,
//! with no Bevy entity per unit.
//!
//! The client fills [`InstanceBatches`] with one [`Batch`] per mesh and
//! kind: a unit type's body, its turret, its wreck, or an icon shape. It
//! rewrites a batch's instances once per simulation tick and bumps the
//! batch's `version`; only then is the batch uploaded to the GPU. Every
//! frame it sets [`InstanceGlobals::fraction`], and the vertex shader
//! places each instance between its previous and current state.
//!
//! ```ignore
//! // Once per tick, for each batch:
//! batch.instances.clear();
//! batch.instances.extend(rows.map(|r| Instance::body(prev, prev_yaw, cur, cur_yaw, team)));
//! batch.version += 1;
//! // Every frame:
//! globals.fraction = fixed_time.overstep_fraction();
//! ```
//!
//! Models are lit like the team material (`models/team.wesl`): the same
//! atlas, team mask, glow and scorch, and the same PBR lighting. Icons
//! are flat team colour times their vertex colour, at a constant size on
//! screen, faced to the camera
//! and lifted towards it so hills do not clip them, as `view.rs` places
//! them. Model meshes need every attribute `models/mesh.rs` writes:
//! position, normal, both UVs, tangent and colour. Icon meshes need
//! positions and colours, in the XY plane, 1 unit tall for `px` pixels,
//! with +Z towards the camera.
//!
//! Line batches draw thin lines as Bevy's gizmo lines do, without gizmos:
//! each [`Line`] instance is a segment between two points offset from an
//! anchor that moves from its previous to its current position, widened
//! in the vertex shader to a constant width in pixels and blended over
//! what is behind it. Tracers, beams, health bars and the lines down from
//! aircraft are line batches (see `fx/lines.rs`). A line batch draws the
//! [`LineMesh`].
//!
//! Batches are drawn in the `Transparent3d` phase, models and icons
//! opaque with depth writes, sorted before every truly transparent item,
//! so shields and smoke still blend over them. Contact batches come first
//! of all: dark patches on the ground, blended, without depth. Line
//! batches come last, blended, and write depth as gizmo lines do. The GPU draws every
//! instance; there is no frustum culling. The camera needs no special
//! components.
//!
//! Model batches are drawn into the sun's shadow maps too, with the same
//! vertex shader, whatever mesh they hold. [`Batch::casters`] are drawn
//! only there: they stand outside the view, but their shadows may not.

use std::ops::Range;
use std::sync::Arc;

use bevy::asset::embedded_asset;
use bevy::core_pipeline::core_3d::{CORE_3D_DEPTH_FORMAT, Transparent3d, TransparentSortingInfo3d};
use bevy::ecs::query::ROQueryItem;
use bevy::ecs::system::SystemParamItem;
use bevy::ecs::system::lifetimeless::{Read, SRes};
use bevy::mesh::{MeshVertexBufferLayoutRef, VertexBufferLayout};
use bevy::pbr::{
    LightEntity, MeshPipeline, MeshPipelineKey, MeshPipelineSystems, PrepassPipeline,
    SetMeshViewBindGroup, SetMeshViewBindingArrayBindGroup, SetPrepassViewBindGroup,
    SetPrepassViewEmptyBindGroup, Shadow, ShadowBatchSetKey, ShadowBinKey, ViewKeyCache,
    init_prepass_pipeline,
};
use bevy::prelude::*;
use bevy::render::mesh::allocator::MeshAllocator;
use bevy::render::mesh::{RenderMesh, RenderMeshBufferInfo};
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_phase::{
    AddRenderCommand, BinnedRenderPhaseType, DrawFunctions, InputUniformIndex, PhaseItem,
    PhaseItemExtraIndex, RenderCommand, RenderCommandResult, SetItemPipeline, TrackedRenderPass,
    ViewBinnedRenderPhases, ViewSortedRenderPhases,
};
use bevy::render::render_resource::binding_types::{
    sampler, texture_2d, texture_2d_array, texture_cube, uniform_buffer,
};
use bevy::render::render_resource::{
    BindGroup, BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, Buffer,
    BufferDescriptor, BufferUsages, CompareFunction, DepthBiasState, DepthStencilState,
    DynamicUniformBuffer, MultisampleState, PipelineCache, SamplerBindingType, ShaderStages,
    ShaderType, SpecializedMeshPipeline, SpecializedMeshPipelineError, SpecializedMeshPipelines,
    StencilState, TextureSampleType, UniformBuffer, VertexAttribute, VertexFormat, VertexStepMode,
};
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::render::sync_world::MainEntity;
use bevy::render::texture::GpuImage;
use bevy::render::view::ExtractedView;
use bevy::render::{
    Extract, ExtractSchedule, Render, RenderApp, RenderStartup, RenderSystems,
    render_resource::RenderPipelineDescriptor,
};

use crate::lighting::contact::Footing;
use crate::lighting::{CASCADES, CascadeDepths, EnvMaps, EnvParams};
use crate::models::material::TeamAtlas;
use crate::models::mesh::ATTRIBUTE_RIG;
use crate::models::rig::{JOINTS, Joint, Motion, Rig};
use crate::view::{PLAYER_COLOURS, PLAYERS};

/// Per-frame globals, written by the client every frame.
#[derive(Resource, Default)]
pub struct InstanceGlobals {
    /// Interpolation fraction between each instance's previous and
    /// current state, 0 to 1.
    pub fraction: f32,
}

/// The batches to draw. Rewrite a batch's instances and bump its
/// `version` once per tick; a batch is uploaded only when its version
/// changes. Batches keep their place: batch `k` this frame is batch `k`
/// next frame, so keep the list stable and empty a batch rather than
/// removing it.
#[derive(Resource, Default)]
pub struct InstanceBatches {
    pub batches: Vec<Batch>,
}

impl InstanceBatches {
    /// Instances in every model and icon batch.
    pub fn instance_count(&self) -> usize {
        self.count(|k| !matches!(k, BatchKind::Line | BatchKind::Contact))
    }

    /// Lines in every line batch.
    pub fn line_count(&self) -> usize {
        self.count(|k| k == BatchKind::Line)
    }

    fn count(&self, of: impl Fn(BatchKind) -> bool) -> usize {
        self.batches
            .iter()
            .filter(|b| of(b.kind))
            .map(|b| b.instances.len())
            .sum()
    }
}

/// Instances of one mesh, drawn in one call.
#[derive(Clone, Debug)]
pub struct Batch {
    pub mesh: Handle<Mesh>,
    pub kind: BatchKind,
    pub instances: Vec<Instance>,
    /// Models whose shadows may fall in the view, whether they are in it
    /// or not: see [`Casters`].
    pub casters: Casters,
    pub version: u64,
    /// How the mesh's joints move. Its instances then carry a [`Motion`]
    /// in place of a turret: see [`Instance::moving`].
    pub rig: Option<Arc<Rig>>,
}

impl Batch {
    pub fn new(mesh: Handle<Mesh>, kind: BatchKind) -> Self {
        Self {
            mesh,
            kind,
            instances: Vec::new(),
            casters: Casters::default(),
            version: 0,
            rig: None,
        }
    }

    /// The same, its joints moved by `rig`.
    pub fn rigged(self, rig: Option<Arc<Rig>>) -> Self {
        Self { rig, ..self }
    }
}

/// What a batch draws in the sun's shadow maps, by the cascades its
/// shadows reach. Those that reach both lie between the others, so that
/// each cascade draws one run of instances.
#[derive(Clone, Debug, Default)]
pub struct Casters {
    pub near: Vec<Instance>,
    pub both: Vec<Instance>,
    pub far: Vec<Instance>,
}

impl Casters {
    pub fn clear(&mut self) {
        self.near.clear();
        self.both.clear();
        self.far.clear();
    }

    /// Adds a model whose shadow falls within `radius` of `depth` along
    /// the camera's axis.
    pub fn add(&mut self, i: Instance, depth: f32, radius: f32, cascades: &CascadeDepths) {
        if depth - radius > cascades.split {
            self.far.push(i);
        } else if depth + radius < cascades.far_from() {
            self.near.push(i);
        } else {
            self.both.push(i);
        }
    }

    /// The run that each cascade draws, when the first caster is instance
    /// `at`.
    fn runs(&self, at: u32) -> [Range<u32>; CASCADES] {
        let both = at + self.near.len() as u32;
        let far = both + self.both.len() as u32;
        [at..far, both..far + self.far.len() as u32]
    }
}

/// How a batch is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BatchKind {
    /// Lit with the team material. `scorch` is 0 for live units and 1
    /// for wrecks.
    Model { scorch: f32 },
    /// Unlit team colour times vertex colour: a camera-facing mesh of
    /// constant screen size, `px` logical pixels tall (times each
    /// instance's `scale`), lifted towards the eye by 3 times its size so
    /// hills do not clip it.
    Icon { px: f32 },
    /// Line segments: each instance is a [`Line`], and the mesh is the
    /// [`LineMesh`].
    Line,
    /// Dark patches on the ground: each instance is an
    /// [`Instance::contact`], and the mesh is the
    /// [`crate::lighting::contact::ContactMesh`].
    Contact,
}

/// One instance, as the vertex shader reads it: 64 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Instance {
    /// Position in Bevy's frame, and heading about +Y, at the previous
    /// tick.
    pub prev: Vec3,
    pub prev_yaw: f32,
    /// Position and heading at the current tick.
    pub cur: Vec3,
    pub cur_yaw: f32,
    /// A turret's pivot in the body's frame (zero for bodies), and its
    /// yaw relative to the body, previous and current.
    pub pivot: Vec3,
    pub turret_prev: f32,
    pub turret_cur: f32,
    /// Player index 0 to 7, into [`PLAYER_COLOURS`].
    pub team: u32,
    /// Icon size multiplier, or a turret's recoil: see
    /// [`Instance::recoiled`]. A model at 1 has none.
    pub scale: f32,
    /// Bank and pitch before the tick, then after it, as signed bytes
    /// of a quarter turn: see [`Attitude`]. Zero for land units.
    pub attitude: [i8; 4],
}

/// An aircraft's bank and pitch, in radians. A positive roll lifts the
/// left wing, so an aircraft turning left has a negative roll; a positive
/// pitch lifts the nose. The model turns by pitch, then roll, after its
/// heading.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Attitude {
    pub roll: f32,
    pub pitch: f32,
}

impl Attitude {
    /// Each angle as a signed byte of a quarter turn, as the shader's
    /// `Snorm8x4` attribute reads it.
    fn pack(self) -> [i8; 2] {
        let byte = |a: f32| {
            (a / std::f32::consts::FRAC_PI_2 * 127.0)
                .round()
                .clamp(-127.0, 127.0) as i8
        };
        [byte(self.roll), byte(self.pitch)]
    }
}

const _: () = assert!(size_of::<Instance>() == 64);

impl Instance {
    /// A body, or a mesh without a turret.
    pub fn body(prev: Vec3, prev_yaw: f32, cur: Vec3, cur_yaw: f32, team: u32) -> Self {
        Self {
            prev,
            prev_yaw,
            cur,
            cur_yaw,
            team,
            scale: 1.0,
            ..default()
        }
    }

    /// A turret on the body `body`, at `pivot` in the body's frame,
    /// turned `prev`, then `cur` radians from the body's heading.
    pub fn turret(body: Self, pivot: Vec3, prev: f32, cur: f32) -> Self {
        Self {
            pivot,
            turret_prev: prev,
            turret_cur: cur,
            scale: 1.0,
            ..body
        }
    }

    /// The same turret, drawn back along its barrel by `prev`, then `cur`
    /// metres, each to the centimetre and at most 2.55 m. Both go into
    /// the scale, one above the other, which whole numbers below 2^24
    /// hold exactly.
    pub fn recoiled(self, prev: f32, cur: f32) -> Self {
        let cm = |m: f32| (m * 100.0).round().clamp(0.0, 255.0);
        Self {
            scale: 1.0 + cm(prev) * 256.0 + cm(cur),
            ..self
        }
    }

    /// The same, banked and pitched as `prev`, then `cur`.
    pub fn tilted(self, prev: Attitude, cur: Attitude) -> Self {
        let [a, b] = prev.pack();
        let [c, d] = cur.pack();
        Self {
            attitude: [a, b, c, d],
            ..self
        }
    }

    /// The same body, its joints at `prev`, then `cur`, for a batch with a
    /// rig. A body has no turret, so the motion takes the turret's fields.
    pub fn moving(self, prev: Motion, cur: Motion) -> Self {
        let (prev, cur) = Motion::pair(prev, cur);
        Self {
            pivot: Vec3::new(prev.left, cur.left, prev.right),
            turret_prev: cur.right,
            turret_cur: prev.phase,
            scale: cur.phase,
            ..self
        }
    }

    /// The dark patch under the body `body`, whose foot is `foot`. It
    /// fades out over a margin round the foot, which its pivot's z holds
    /// after the half extents. `pull` is how far to draw it out of the
    /// ground towards the eye: 1 for a model drawn over it, and less for
    /// one drawn before it, whose low parts it would cover.
    pub fn contact(body: Self, foot: Footing, pull: f32) -> Self {
        let centre = Vec3::new(foot.centre.x, 0.0, foot.centre.y);
        let margin = 0.6 + 0.45 * foot.half.min_element().min(14.0);
        Self {
            prev: body.prev + Quat::from_rotation_y(body.prev_yaw) * centre,
            cur: body.cur + Quat::from_rotation_y(body.cur_yaw) * centre,
            pivot: foot.half.extend(margin),
            turret_prev: 0.0,
            scale: pull,
            ..body
        }
    }

    /// An icon at `prev`, then `cur`, `scale` times its batch's size.
    pub fn icon(prev: Vec3, cur: Vec3, team: u32, scale: f32) -> Self {
        Self {
            scale,
            ..Self::body(prev, 0.0, cur, 0.0, team)
        }
    }
}

/// One line segment, as the line shader reads it: 64 bytes, the size of
/// an [`Instance`], so that line batches share the instance buffers.
/// Convert it with `Instance::from`.
///
/// The segment runs from `anchor + a` to `anchor + b`, where the anchor
/// moves from `prev` to `cur` through the tick. With [`Line::SCREEN`],
/// the offsets' x is along the camera's right and their y is up, so a bar
/// stays square to the screen. Colours are sRGB with linear alpha, and
/// blend from the start to the end.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Line {
    /// The anchor at the previous tick, and the width in physical pixels.
    pub prev: Vec3,
    pub width: f32,
    /// The anchor at the current tick, and [`Line::SCREEN`] and
    /// [`Line::ON_TOP`] flags.
    pub cur: Vec3,
    pub flags: u32,
    /// The start's offset from the anchor, and its colour.
    pub a: Vec3,
    pub colour_a: [u8; 4],
    /// The end's offset from the anchor, and its colour.
    pub b: Vec3,
    pub colour_b: [u8; 4],
}

const _: () = assert!(size_of::<Line>() == size_of::<Instance>());

impl Line {
    /// Offsets are along the camera's right (x) and world up (y).
    pub const SCREEN: u32 = 1;
    /// Drawn over everything, as a gizmo line with a depth bias of -1.
    pub const ON_TOP: u32 = 2;

    /// A segment from `anchor + a` to `anchor + b`, where the anchor
    /// moves from `prev` to `cur`, `width` pixels wide, blending from the
    /// first colour to the second.
    pub fn moving(
        prev: Vec3,
        cur: Vec3,
        a: Vec3,
        b: Vec3,
        width: f32,
        colours: [Color; 2],
    ) -> Self {
        Self {
            prev,
            width,
            cur,
            flags: 0,
            a,
            colour_a: colours[0].to_srgba().to_u8_array(),
            b,
            colour_b: colours[1].to_srgba().to_u8_array(),
        }
    }

    /// A still segment from `a` to `b` in one colour.
    pub fn still(a: Vec3, b: Vec3, width: f32, colour: Color) -> Self {
        Self::moving(Vec3::ZERO, Vec3::ZERO, a, b, width, [colour; 2])
    }

    /// The same, with `flags` added.
    pub fn with(self, flags: u32) -> Self {
        Self {
            flags: self.flags | flags,
            ..self
        }
    }
}

impl From<Line> for Instance {
    fn from(line: Line) -> Self {
        bytemuck::cast(line)
    }
}

/// The mesh every line batch draws: a quad from 0 to 1 along x, the
/// segment's start to end, and from -0.5 to 0.5 along y, across it.
#[derive(Resource, Clone)]
pub struct LineMesh(pub Handle<Mesh>);

fn line_mesh() -> Mesh {
    let mut mesh = Mesh::new(
        bevy::mesh::PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::RENDER_WORLD,
    );
    mesh.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        vec![
            [0.0, -0.5, 0.0],
            [1.0, -0.5, 0.0],
            [1.0, 0.5, 0.0],
            [0.0, 0.5, 0.0],
        ],
    );
    mesh.insert_indices(bevy::mesh::Indices::U16(vec![0, 1, 2, 0, 2, 3]));
    mesh
}

fn add_line_mesh(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>) {
    commands.insert_resource(LineMesh(meshes.add(line_mesh())));
}

/// Where a line's ends land at `fraction` through the tick, as the vertex
/// shader places them, for a camera whose right is `right`.
#[cfg(test)]
fn line_ends(l: &Line, fraction: f32, right: Vec3) -> (Vec3, Vec3) {
    let anchor = l.prev.lerp(l.cur, fraction);
    let offset = |o: Vec3| {
        if l.flags & Line::SCREEN != 0 {
            right * o.x + Vec3::Y * o.y
        } else {
            o
        }
    };
    (anchor + offset(l.a), anchor + offset(l.b))
}

/// The angle `t` of the way from `a` to `b`, turning the shorter way.
/// The vertex shader's `lerp_angle` does the same.
#[cfg(test)]
fn lerp_angle(a: f32, b: f32, t: f32) -> f32 {
    let d = b - a;
    a + (d - std::f32::consts::TAU * (d / std::f32::consts::TAU).round()) * t
}

/// Where an instance's vertex `v` lands, as the vertex shader places it.
#[cfg(test)]
fn place(i: &Instance, v: Vec3, fraction: f32) -> Vec3 {
    let p = i.prev.lerp(i.cur, fraction);
    let yaw = lerp_angle(i.prev_yaw, i.cur_yaw, fraction);
    let turret = lerp_angle(i.turret_prev, i.turret_cur, fraction);
    p + Quat::from_rotation_y(yaw) * (i.pivot + Quat::from_rotation_y(turret) * v)
}

pub struct InstancingPlugin;

impl Plugin for InstancingPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "instancing.wesl");
        app.init_resource::<InstanceGlobals>()
            .init_resource::<InstanceBatches>()
            .add_systems(Startup, add_line_mesh);
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<RenderBatches>()
            .init_resource::<SpecializedMeshPipelines<InstancePipeline>>()
            .add_render_command::<Transparent3d, DrawInstances>()
            .add_render_command::<Shadow, DrawShadows>()
            .add_systems(
                RenderStartup,
                init_pipeline
                    .after(MeshPipelineSystems)
                    .after(init_prepass_pipeline),
            )
            .add_systems(ExtractSchedule, extract)
            .add_systems(
                Render,
                (
                    (queue, queue_shadows).in_set(RenderSystems::QueueMeshes),
                    prepare_buffers.in_set(RenderSystems::PrepareResources),
                    prepare_bind_group.in_set(RenderSystems::PrepareBindGroups),
                ),
            );
    }

    fn finish(&self, app: &mut App) {
        let atlas = app
            .world()
            .get_resource::<TeamAtlas>()
            .expect("InstancingPlugin needs the ModelsPlugin")
            .clone();
        let env = app
            .world()
            .get_resource::<EnvMaps>()
            .expect("InstancingPlugin needs the LightingPlugin")
            .clone();
        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            render_app.insert_resource(RenderAtlas {
                albedo: atlas.albedo.id(),
                normal: atlas.normal.id(),
            });
            render_app.insert_resource(RenderEnv {
                params: UniformBuffer::from(env.params),
                bake: env.bake.id(),
                noise: env.noise.id(),
                sky: env.sky.id(),
                shadows: env.shadows,
            });
        }
    }
}

/// The atlas images in the render world.
#[derive(Resource)]
struct RenderAtlas {
    albedo: AssetId<Image>,
    normal: AssetId<Image>,
}

/// The shared light in the render world.
#[derive(Resource)]
struct RenderEnv {
    params: UniformBuffer<EnvParams>,
    bake: AssetId<Image>,
    noise: AssetId<Image>,
    sky: AssetId<Image>,
    /// Whether models cast shadows.
    shadows: bool,
}

/// Globals in the shader's layout.
#[derive(Clone, Copy, Default, ShaderType)]
struct GpuGlobals {
    /// Linear RGB team colours.
    team: [Vec4; PLAYERS],
    fraction: f32,
    /// Physical pixels per logical pixel.
    px_scale: f32,
    _pad: Vec2,
}

/// One batch's parameters, at a dynamic offset.
#[derive(Clone, Copy, Default, ShaderType)]
struct BatchParams {
    scorch: f32,
    px: f32,
    /// 0 for a mesh without a rig, 1 for wheels and tracks, 2 for legs.
    rig: u32,
    /// The gait's dips in a cycle.
    dips: f32,
    /// The gait's stride, duty, lift and bob.
    gait: Vec4,
    joints: [Joint; JOINTS],
}

impl BatchParams {
    fn new(kind: BatchKind, rig: Option<&Rig>) -> Self {
        let mut p = match kind {
            BatchKind::Model { scorch } => Self {
                scorch,
                ..default()
            },
            BatchKind::Icon { px } => Self { px, ..default() },
            BatchKind::Line | BatchKind::Contact => Self::default(),
        };
        if let Some(rig) = rig {
            p.rig = 1;
            if let Some(g) = rig.gait {
                p.rig = 2;
                p.dips = g.dips;
                p.gait = Vec4::new(g.stride, g.duty, g.lift, g.bob);
            }
            for (to, from) in p.joints.iter_mut().zip(&rig.joints) {
                *to = *from;
            }
        }
        p
    }
}

/// Marks the render-world entity that stands for batch `.0` in a phase.
#[derive(Component)]
struct BatchItem(usize);

/// A batch in the render world.
struct RenderBatch {
    entity: Entity,
    version: Option<u64>,
    mesh: AssetId<Mesh>,
    kind: BatchKind,
    rig: Option<Arc<Rig>>,
    /// Instances extracted this frame, waiting to be uploaded: those in
    /// view, then the casters.
    staged: Option<Vec<Instance>>,
    buffer: Option<Buffer>,
    /// Instances in view.
    seen: u32,
    /// The casters that each cascade draws.
    runs: [Range<u32>; CASCADES],
    params_offset: u32,
}

/// The key of batch `k` in the shadow phases, which keep items between
/// frames by main-world entity. Batches have none, so they take indices
/// far beyond any the main world reaches.
fn shadow_key(k: usize) -> MainEntity {
    let index = u32::MAX / 2 + k as u32;
    MainEntity::from(Entity::from_raw_u32(index).expect("below the reserved index"))
}

#[derive(Resource, Default)]
struct RenderBatches {
    batches: Vec<RenderBatch>,
    fraction: f32,
    px_scale: f32,
    globals: UniformBuffer<GpuGlobals>,
    params: DynamicUniformBuffer<BatchParams>,
    bind_group: Option<BindGroup>,
}

fn extract(
    mut commands: Commands,
    batches: Extract<Res<InstanceBatches>>,
    globals: Extract<Res<InstanceGlobals>>,
    cameras: Extract<Query<&Camera, With<Camera3d>>>,
    mut render: ResMut<RenderBatches>,
) {
    render.fraction = globals.fraction.clamp(0.0, 1.0);
    render.px_scale = cameras
        .iter()
        .find(|c| c.is_active)
        .and_then(Camera::target_scaling_factor)
        .unwrap_or(1.0);
    for (k, b) in batches.batches.iter().enumerate() {
        if k == render.batches.len() {
            let entity = commands.spawn(BatchItem(k)).id();
            render.batches.push(RenderBatch {
                entity,
                version: None,
                mesh: b.mesh.id(),
                kind: b.kind,
                rig: None,
                staged: None,
                buffer: None,
                seen: 0,
                runs: default(),
                params_offset: 0,
            });
        }
        let r = &mut render.batches[k];
        r.mesh = b.mesh.id();
        r.kind = b.kind;
        r.rig.clone_from(&b.rig);
        if r.version != Some(b.version) {
            r.version = Some(b.version);
            r.seen = b.instances.len() as u32;
            r.runs = b.casters.runs(r.seen);
            let c = &b.casters;
            r.staged = Some([&b.instances[..], &c.near, &c.both, &c.far].concat());
        }
    }
    let n = batches.batches.len();
    if render.batches.len() > n {
        for r in render.batches.drain(n..) {
            commands.entity(r.entity).despawn();
        }
    }
}

/// Uploads changed batches and this frame's uniforms.
fn prepare_buffers(
    mut render: ResMut<RenderBatches>,
    mut env: ResMut<RenderEnv>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
) {
    if env.params.binding().is_none() {
        env.params.write_buffer(&device, &queue);
    }
    let render = &mut *render;
    render.params.clear();
    for b in &mut render.batches {
        if let Some(staged) = b.staged.take() {
            let bytes: &[u8] = bytemuck::cast_slice(&staged);
            if !bytes.is_empty() {
                let size = bytes.len() as u64;
                if b.buffer.as_ref().is_none_or(|buf| buf.size() < size) {
                    b.buffer = Some(device.create_buffer(&BufferDescriptor {
                        label: Some("unit instances"),
                        // Room to grow, so a batch rarely reallocates.
                        size: size.next_power_of_two(),
                        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }));
                }
                let buffer = b.buffer.as_ref().expect("allocated above");
                queue.write_buffer(buffer, 0, bytes);
            }
        }
        let params = BatchParams::new(b.kind, b.rig.as_deref());
        b.params_offset = render.params.push(&params);
    }
    render.params.write_buffer(&device, &queue);
    let team = PLAYER_COLOURS.map(|c| {
        let c = LinearRgba::from(c);
        Vec4::new(c.red, c.green, c.blue, 1.0)
    });
    render.globals.set(GpuGlobals {
        team,
        fraction: render.fraction,
        px_scale: render.px_scale,
        _pad: Vec2::ZERO,
    });
    render.globals.write_buffer(&device, &queue);
}

fn prepare_bind_group(
    mut render: ResMut<RenderBatches>,
    pipeline: Res<InstancePipeline>,
    pipeline_cache: Res<PipelineCache>,
    device: Res<RenderDevice>,
    images: Res<RenderAssets<GpuImage>>,
    atlas: Res<RenderAtlas>,
    env: Res<RenderEnv>,
) {
    let render = &mut *render;
    render.bind_group = None;
    let (Some(albedo), Some(normal)) = (images.get(atlas.albedo), images.get(atlas.normal)) else {
        return;
    };
    let (Some(bake), Some(noise), Some(sky)) = (
        images.get(env.bake),
        images.get(env.noise),
        images.get(env.sky),
    ) else {
        return;
    };
    let (Some(globals), Some(params), Some(light)) = (
        render.globals.binding(),
        render.params.binding(),
        env.params.binding(),
    ) else {
        return;
    };
    render.bind_group = Some(device.create_bind_group(
        "unit instances",
        &pipeline_cache.get_bind_group_layout(&pipeline.layout),
        &BindGroupEntries::with_indices((
            (100, globals),
            (101, &albedo.texture_view),
            (102, &albedo.sampler),
            (103, &normal.texture_view),
            (104, &normal.sampler),
            (105, params),
            (106, light),
            (107, &bake.texture_view),
            (108, &bake.sampler),
            (109, &noise.texture_view),
            (110, &noise.sampler),
            (111, &sky.texture_view),
            (112, &sky.sampler),
        )),
    ));
}

/// The mesh pipeline with the instance shader, an instance vertex
/// buffer, and the instance bind group in place of the mesh's.
#[derive(Resource)]
struct InstancePipeline {
    mesh: MeshPipeline,
    shader: Handle<Shader>,
    layout: BindGroupLayoutDescriptor,
    /// The view's layouts in the shadow pass, groups 0 and 1.
    shadow_layouts: [BindGroupLayoutDescriptor; 2],
    unclipped_depth: bool,
}

/// The bind group the instance shader reads at group 2.
const INSTANCE_GROUP: usize = 2;

fn init_pipeline(
    mut commands: Commands,
    mesh: Res<MeshPipeline>,
    prepass: Res<PrepassPipeline>,
    asset_server: Res<AssetServer>,
) {
    let layout = BindGroupLayoutDescriptor::new(
        "unit instances",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::VERTEX_FRAGMENT,
            (
                (100, uniform_buffer::<GpuGlobals>(false)),
                (
                    101,
                    texture_2d_array(TextureSampleType::Float { filterable: true }),
                ),
                (102, sampler(SamplerBindingType::Filtering)),
                (
                    103,
                    texture_2d_array(TextureSampleType::Float { filterable: true }),
                ),
                (104, sampler(SamplerBindingType::Filtering)),
                (105, uniform_buffer::<BatchParams>(true)),
                (106, uniform_buffer::<EnvParams>(false)),
                (
                    107,
                    texture_2d(TextureSampleType::Float { filterable: true }),
                ),
                (108, sampler(SamplerBindingType::Filtering)),
                (
                    109,
                    texture_2d(TextureSampleType::Float { filterable: true }),
                ),
                (110, sampler(SamplerBindingType::Filtering)),
                (
                    111,
                    texture_cube(TextureSampleType::Float { filterable: true }),
                ),
                (112, sampler(SamplerBindingType::Filtering)),
            ),
        ),
    );
    let shader = asset_server.load("embedded://client/instancing.wesl");
    commands.insert_resource(InstancePipeline {
        mesh: mesh.clone(),
        shader,
        layout,
        shadow_layouts: [
            prepass.view_layout_no_motion_vectors.clone(),
            prepass.empty_layout.clone(),
        ],
        unclipped_depth: prepass.depth_clip_control_supported,
    });
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct InstanceKey {
    mesh: MeshPipelineKey,
    shader: Shading,
}

/// Which entry points a batch draws with.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Shading {
    Model,
    /// A model in a shadow map: depth alone.
    Shadow,
    Icon,
    Line,
    Contact,
}

impl From<BatchKind> for Shading {
    fn from(kind: BatchKind) -> Self {
        match kind {
            BatchKind::Model { .. } => Self::Model,
            BatchKind::Icon { .. } => Self::Icon,
            BatchKind::Line => Self::Line,
            BatchKind::Contact => Self::Contact,
        }
    }
}

/// Where the instance attributes start, after the mesh's (0 to 7).
const INSTANCE_LOCATION: u32 = 8;
/// Where the rig attribute goes, among the mesh's.
const RIG_LOCATION: u32 = 6;

impl SpecializedMeshPipeline for InstancePipeline {
    type Key = InstanceKey;

    fn specialize(
        &self,
        key: Self::Key,
        layout: &MeshVertexBufferLayoutRef,
    ) -> Result<RenderPipelineDescriptor, SpecializedMeshPipelineError> {
        let mut d = self.mesh.specialize(key.mesh, layout)?;
        d.label = Some("unit instances".into());
        d.layout.truncate(INSTANCE_GROUP);
        d.set_layout(INSTANCE_GROUP, self.layout.clone());
        let (vertex, fragment) = match key.shader {
            Shading::Model | Shading::Shadow => ("model_vertex", "model_fragment"),
            Shading::Contact => ("contact_vertex", "contact_fragment"),
            Shading::Icon => ("icon_vertex", "icon_fragment"),
            Shading::Line => ("line_vertex", "line_fragment"),
        };
        d.vertex.shader = self.shader.clone();
        d.vertex.entry_point = Some(vertex.into());
        let attribute = |format: VertexFormat, offset: u64, k: u32| VertexAttribute {
            format,
            offset,
            shader_location: INSTANCE_LOCATION + k,
        };
        let attributes = if key.shader == Shading::Line {
            // Lines write depth as gizmo lines do, so that models drawn
            // after them cannot cover them.
            if let Some(depth) = d.depth_stencil.as_mut() {
                depth.depth_write_enabled = Some(true);
            }
            d.primitive.cull_mode = None;
            vec![
                attribute(VertexFormat::Float32x4, 0, 0),
                attribute(VertexFormat::Float32x3, 16, 1),
                attribute(VertexFormat::Uint32, 28, 2),
                attribute(VertexFormat::Float32x3, 32, 3),
                attribute(VertexFormat::Unorm8x4, 44, 4),
                attribute(VertexFormat::Float32x3, 48, 5),
                attribute(VertexFormat::Unorm8x4, 60, 6),
            ]
        } else {
            vec![
                attribute(VertexFormat::Float32x4, 0, 0),
                attribute(VertexFormat::Float32x4, 16, 1),
                attribute(VertexFormat::Float32x4, 32, 2),
                attribute(VertexFormat::Float32, 48, 3),
                attribute(VertexFormat::Uint32, 52, 4),
                attribute(VertexFormat::Float32, 56, 5),
                attribute(VertexFormat::Snorm8x4, 60, 6),
            ]
        };
        if matches!(key.shader, Shading::Model | Shading::Shadow) {
            // The mesh pipeline knows nothing of the rig attribute.
            let rig = layout
                .0
                .get_layout(&[ATTRIBUTE_RIG.at_shader_location(RIG_LOCATION)])?;
            d.vertex.buffers[0].attributes.extend(rig.attributes);
        }
        d.vertex.buffers.push(VertexBufferLayout {
            array_stride: size_of::<Instance>() as u64,
            step_mode: VertexStepMode::Instance,
            attributes,
        });
        if key.shader == Shading::Contact
            && let Some(depth) = d.depth_stencil.as_mut()
        {
            depth.depth_write_enabled = Some(false);
        }
        if key.shader == Shading::Shadow {
            d.label = Some("unit instance shadows".into());
            for (k, layout) in self.shadow_layouts.iter().enumerate() {
                d.set_layout(k, layout.clone());
            }
            d.fragment = None;
            d.primitive.cull_mode = None;
            // Casters between the sun and the cascade still count.
            d.primitive.unclipped_depth = self.unclipped_depth;
            d.multisample = MultisampleState::default();
            d.depth_stencil = Some(DepthStencilState {
                format: CORE_3D_DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(CompareFunction::GreaterEqual),
                stencil: StencilState::default(),
                bias: DepthBiasState::default(),
            });
            return Ok(d);
        }
        let f = d
            .fragment
            .as_mut()
            .expect("the mesh pipeline has a fragment stage");
        f.shader = self.shader.clone();
        f.entry_point = Some(fragment.into());
        Ok(d)
    }
}

#[allow(clippy::too_many_arguments)]
fn queue(
    draw_functions: Res<DrawFunctions<Transparent3d>>,
    pipeline: Res<InstancePipeline>,
    mut pipelines: ResMut<SpecializedMeshPipelines<InstancePipeline>>,
    pipeline_cache: Res<PipelineCache>,
    meshes: Res<RenderAssets<RenderMesh>>,
    render: Res<RenderBatches>,
    mut phases: ResMut<ViewSortedRenderPhases<Transparent3d>>,
    views: Query<&ExtractedView>,
    view_keys: Res<ViewKeyCache>,
) {
    let draw = draw_functions.read().id::<DrawInstances>();
    for view in &views {
        let Some(phase) = phases.get_mut(&view.retained_view_entity) else {
            continue;
        };
        let Some(&view_key) = view_keys.get(&view.retained_view_entity) else {
            continue;
        };
        // Contact patches first, then models and icons, then lines, which
        // blend over them: the phase keeps the order of items that sort
        // alike.
        let layer = |n: u8| {
            render.batches.iter().filter(move |b| {
                n == match b.kind {
                    BatchKind::Contact => 0,
                    BatchKind::Model { .. } | BatchKind::Icon { .. } => 1,
                    BatchKind::Line => 2,
                }
            })
        };
        for b in layer(0).chain(layer(1)).chain(layer(2)) {
            if b.seen == 0 {
                continue;
            }
            let Some(mesh) = meshes.get(b.mesh) else {
                continue;
            };
            let blend = if matches!(b.kind, BatchKind::Line | BatchKind::Contact) {
                MeshPipelineKey::BLEND_ALPHA
            } else {
                MeshPipelineKey::NONE
            };
            let key = InstanceKey {
                mesh: view_key
                    | blend
                    | MeshPipelineKey::from_primitive_topology_and_strip_index(
                        mesh.primitive_topology(),
                        mesh.index_format(),
                    ),
                shader: b.kind.into(),
            };
            let Ok(id) = pipelines.specialize(&pipeline_cache, &pipeline, key, &mesh.layout) else {
                continue;
            };
            phase.add_transient(Transparent3d {
                // Sorts to minus infinity, so batches draw before every
                // transparent item, which then blends over them.
                sorting_info: TransparentSortingInfo3d::AlwaysOnTop,
                distance: f32::NEG_INFINITY,
                pipeline: id,
                entity: (b.entity, MainEntity::from(Entity::PLACEHOLDER)),
                draw_function: draw,
                batch_range: 0..1,
                extra_index: PhaseItemExtraIndex::None,
                indexed: mesh.indexed(),
            });
        }
    }
}

/// Puts every model batch in each of the sun's cascades. The phases keep
/// their items from frame to frame, so each batch is taken out first.
#[allow(clippy::too_many_arguments)]
fn queue_shadows(
    draw_functions: Res<DrawFunctions<Shadow>>,
    pipeline: Res<InstancePipeline>,
    mut pipelines: ResMut<SpecializedMeshPipelines<InstancePipeline>>,
    pipeline_cache: Res<PipelineCache>,
    meshes: Res<RenderAssets<RenderMesh>>,
    allocator: Res<MeshAllocator>,
    render: Res<RenderBatches>,
    env: Res<RenderEnv>,
    mut phases: ResMut<ViewBinnedRenderPhases<Shadow>>,
    lights: Query<(&LightEntity, &ExtractedView)>,
) {
    if !env.shadows {
        return;
    }
    let draw = draw_functions.read().id::<DrawShadows>();
    for (light, view) in &lights {
        let LightEntity::Directional { cascade_index, .. } = light else {
            continue;
        };
        let Some(phase) = phases.get_mut(&view.retained_view_entity) else {
            continue;
        };
        for (k, b) in render.batches.iter().enumerate() {
            phase.remove(shadow_key(k));
            if b.runs.get(*cascade_index).is_none_or(Range::is_empty) {
                continue;
            }
            let (Some(mesh), Some(slabs)) = (meshes.get(b.mesh), allocator.mesh_slabs(&b.mesh))
            else {
                continue;
            };
            let key = InstanceKey {
                mesh: MeshPipelineKey::from_primitive_topology_and_strip_index(
                    mesh.primitive_topology(),
                    mesh.index_format(),
                ),
                shader: Shading::Shadow,
            };
            let Ok(id) = pipelines.specialize(&pipeline_cache, &pipeline, key, &mesh.layout) else {
                continue;
            };
            phase.add(
                ShadowBatchSetKey {
                    pipeline: id,
                    draw_function: draw,
                    material_bind_group_index: None,
                    slabs,
                },
                ShadowBinKey {
                    asset_id: b.mesh.untyped(),
                },
                (b.entity, shadow_key(k)),
                InputUniformIndex::default(),
                BinnedRenderPhaseType::NonMesh,
            );
        }
    }
}

type DrawInstances = (
    SetItemPipeline,
    SetMeshViewBindGroup<0>,
    SetMeshViewBindingArrayBindGroup<1>,
    DrawBatch,
);

type DrawShadows = (
    SetItemPipeline,
    SetPrepassViewBindGroup<0>,
    SetPrepassViewEmptyBindGroup<1>,
    DrawCasters,
);

/// Draws a batch's instances in view.
struct DrawBatch;

impl<P: PhaseItem> RenderCommand<P> for DrawBatch {
    type Param = DrawParam;
    type ViewQuery = ();
    type ItemQuery = Read<BatchItem>;

    fn render<'w>(
        _: &P,
        _: ROQueryItem<'w, '_, Self::ViewQuery>,
        item: Option<ROQueryItem<'w, '_, Self::ItemQuery>>,
        param: SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        draw(item, |b| 0..b.seen, param, pass)
    }
}

/// Draws a batch's casters into one of the sun's cascades.
struct DrawCasters;

impl<P: PhaseItem> RenderCommand<P> for DrawCasters {
    type Param = DrawParam;
    type ViewQuery = Read<LightEntity>;
    type ItemQuery = Read<BatchItem>;

    fn render<'w>(
        _: &P,
        light: ROQueryItem<'w, '_, Self::ViewQuery>,
        item: Option<ROQueryItem<'w, '_, Self::ItemQuery>>,
        param: SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let LightEntity::Directional { cascade_index, .. } = light else {
            return RenderCommandResult::Skip;
        };
        let run = |b: &RenderBatch| b.runs.get(*cascade_index).cloned().unwrap_or_default();
        draw(item, run, param, pass)
    }
}

type DrawParam = (
    SRes<RenderBatches>,
    SRes<RenderAssets<RenderMesh>>,
    SRes<MeshAllocator>,
);

/// Binds a batch's mesh, instances and parameters, and draws the
/// instances that `run` picks.
fn draw<'w>(
    item: Option<&BatchItem>,
    run: impl Fn(&RenderBatch) -> Range<u32>,
    (render, meshes, allocator): SystemParamItem<'w, '_, DrawParam>,
    pass: &mut TrackedRenderPass<'w>,
) -> RenderCommandResult {
    let render = render.into_inner();
    let allocator = allocator.into_inner();
    let Some(b) = item.and_then(|i| render.batches.get(i.0)) else {
        return RenderCommandResult::Skip;
    };
    let (Some(bind_group), Some(buffer)) = (&render.bind_group, &b.buffer) else {
        return RenderCommandResult::Skip;
    };
    let Some(mesh) = meshes.into_inner().get(b.mesh) else {
        return RenderCommandResult::Skip;
    };
    let Some(vertices) = allocator.mesh_vertex_slice(&b.mesh) else {
        return RenderCommandResult::Skip;
    };
    let run = run(b);
    if run.is_empty() {
        return RenderCommandResult::Skip;
    }
    pass.set_bind_group(INSTANCE_GROUP, bind_group, &[b.params_offset]);
    pass.set_vertex_buffer(0, vertices.buffer.slice(..));
    pass.set_vertex_buffer(1, buffer.slice(..));
    match &mesh.buffer_info {
        RenderMeshBufferInfo::Indexed {
            index_format,
            count,
        } => {
            let Some(indices) = allocator.mesh_index_slice(&b.mesh) else {
                return RenderCommandResult::Skip;
            };
            pass.set_index_buffer(indices.buffer.slice(..), *index_format);
            pass.draw_indexed(
                indices.range.start..indices.range.start + count,
                vertices.range.start as i32,
                run,
            );
        }
        RenderMeshBufferInfo::NonIndexed => {
            pass.draw(vertices.range.clone(), run);
        }
    }
    RenderCommandResult::Success
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use super::*;

    #[test]
    fn angles_turn_the_short_way() {
        let close = |a: f32, b: f32| (a - b).abs() < 1e-5;
        assert!(close(lerp_angle(0.0, 1.0, 0.5), 0.5));
        // From just below +π to just above -π: through π, not through 0.
        let a = std::f32::consts::PI - 0.1;
        let b = -std::f32::consts::PI + 0.1;
        assert!(close(lerp_angle(a, b, 0.5), std::f32::consts::PI));
        assert!(close(lerp_angle(b, a, 0.5), -std::f32::consts::PI));
        assert!(close(lerp_angle(a, b, 1.0), a + 0.2));
        assert!(close(lerp_angle(1.0, 1.0 + 4.0 * TAU, 0.7), 1.0));
    }

    #[test]
    fn turrets_turn_about_their_pivot_on_the_body() {
        let body = Instance::body(Vec3::ZERO, 0.0, Vec3::new(10.0, 0.0, 0.0), 0.0, 1);
        let pivot = Vec3::new(1.0, 2.0, 0.0);
        let turret = Instance::turret(body, pivot, 0.0, std::f32::consts::FRAC_PI_2);
        // Halfway: at x = 5, the turret turned 45° about its pivot.
        let tip = place(&turret, Vec3::X, 0.5);
        let r = std::f32::consts::FRAC_1_SQRT_2;
        assert!(
            tip.distance(Vec3::new(5.0 + 1.0 + r, 2.0, -r)) < 1e-5,
            "{tip}"
        );
        // The body's heading turns the pivot with it.
        let turned = Instance {
            prev_yaw: std::f32::consts::FRAC_PI_2,
            cur_yaw: std::f32::consts::FRAC_PI_2,
            ..turret
        };
        let p = place(&turned, Vec3::ZERO, 0.0);
        assert!(p.distance(Vec3::new(0.0, 2.0, -1.0)) < 1e-5, "{p}");
    }

    #[test]
    fn lines_pack_into_instances_and_move_with_their_anchor() {
        let line = Line::moving(
            Vec3::ZERO,
            Vec3::new(10.0, 0.0, 0.0),
            Vec3::new(-1.0, 2.0, 0.0),
            Vec3::new(1.0, 2.0, 0.0),
            4.0,
            [Color::WHITE, Color::BLACK.with_alpha(0.5)],
        )
        .with(Line::SCREEN | Line::ON_TOP);
        let i = Instance::from(line);
        let bytes: &[u8] = bytemuck::bytes_of(&i);
        assert_eq!(&bytes[12..16], &4.0f32.to_ne_bytes());
        assert_eq!(&bytes[28..32], &3u32.to_ne_bytes());
        assert_eq!(&bytes[44..48], &[255, 255, 255, 255]);
        assert_eq!(&bytes[60..64], &[0, 0, 0, 128]);
        // Halfway through the tick, square to a camera facing -x, whose
        // right is +z.
        let (a, b) = line_ends(&line, 0.5, Vec3::Z);
        assert!(a.distance(Vec3::new(5.0, 2.0, -1.0)) < 1e-5, "{a}");
        assert!(b.distance(Vec3::new(5.0, 2.0, 1.0)) < 1e-5, "{b}");
        // Without the flag, offsets are in the world's axes.
        let (a, _) = line_ends(&Line { flags: 0, ..line }, 1.0, Vec3::Z);
        assert!(a.distance(Vec3::new(9.0, 2.0, 0.0)) < 1e-5, "{a}");
    }

    #[test]
    fn each_cascade_draws_one_run_of_casters() {
        let i = Instance::default();
        let c = Casters {
            near: vec![i; 3],
            both: vec![i; 2],
            far: vec![i; 4],
        };
        assert_eq!(c.runs(10), [10..15, 13..19]);
        let cascades = CascadeDepths {
            near: 10.0,
            split: 100.0,
            far: 1_000.0,
        };
        let mut c = Casters::default();
        for depth in [50.0, 95.0, 120.0] {
            c.add(i, depth, 10.0, &cascades);
        }
        assert_eq!((c.near.len(), c.both.len(), c.far.len()), (1, 1, 1));
        assert!(Casters::default().runs(7).iter().all(Range::is_empty));
    }

    #[test]
    fn instances_are_tightly_packed() {
        let i = Instance {
            team: 7,
            ..Instance::icon(Vec3::ONE, Vec3::ONE, 7, 2.0)
        };
        let bytes: &[u8] = bytemuck::bytes_of(&i);
        assert_eq!(bytes.len(), 64);
        assert_eq!(&bytes[52..56], &7u32.to_ne_bytes());
        assert_eq!(&bytes[56..60], &2.0f32.to_ne_bytes());
    }
}
