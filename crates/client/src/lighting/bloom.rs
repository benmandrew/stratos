//! Bright light bleeds softly into what lies round it on the screen.
//!
//! The picture shrinks through a chain of levels, and each level blurs
//! back into the one above it. Bevy's bloom gives each of its 15 steps a
//! render pass, and on Apple's GPUs the gaps between passes that wait
//! for each other cost more than the steps. Here one compute pass does
//! the chain, and one render pass blends it over the picture.

use bevy::asset::{embedded_asset, load_embedded_asset};
use bevy::core_pipeline::tonemapping::tonemapping;
use bevy::core_pipeline::{Core3d, Core3dSystems, FullscreenShader};
use bevy::math::UVec2;
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::extract_component::{ExtractComponent, ExtractComponentPlugin};
use bevy::render::render_resource::binding_types::{sampler, texture_2d, texture_storage_2d};
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice, ViewQuery};
use bevy::render::texture::{CachedTexture, TextureCache};
use bevy::render::view::ViewTarget;
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};

/// The share of the picture that comes from the blur.
const INTENSITY: f32 = 0.09;
/// The first level's texels are this many pixels a side; each later
/// level's are twice the last's.
const FIRST: u32 = 4;
const LEVELS: u32 = 6;
/// Of the levels, and of a camera with `Hdr`.
const FORMAT: TextureFormat = TextureFormat::Rgba16Float;

/// Gives a camera bloom. It must draw in high dynamic range.
#[derive(Component, Clone, Copy, ExtractComponent)]
#[extract_app(RenderApp)]
pub struct Bloom;

pub struct BloomPlugin;

impl Plugin for BloomPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "bloom.wesl");
        app.add_plugins(ExtractComponentPlugin::<Bloom>::default());
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .add_systems(RenderStartup, init)
            .add_systems(Render, prepare.in_set(RenderSystems::PrepareResources))
            .add_systems(
                Core3d,
                draw.before(tonemapping).in_set(Core3dSystems::PostProcess),
            );
    }
}

#[derive(Resource)]
struct Pipelines {
    layout: BindGroupLayoutDescriptor,
    blend_layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    first: CachedComputePipelineId,
    down: CachedComputePipelineId,
    up: CachedComputePipelineId,
    blend: CachedRenderPipelineId,
}

fn init(
    mut commands: Commands,
    device: Res<RenderDevice>,
    cache: Res<PipelineCache>,
    fullscreen: Res<FullscreenShader>,
    assets: Res<AssetServer>,
) {
    let picture = || texture_2d(TextureSampleType::Float { filterable: true });
    let layout = BindGroupLayoutDescriptor::new(
        "bloom_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::COMPUTE,
            (
                picture(),
                sampler(SamplerBindingType::Filtering),
                picture(),
                texture_storage_2d(FORMAT, StorageTextureAccess::WriteOnly),
            ),
        ),
    );
    let blend_layout = BindGroupLayoutDescriptor::new(
        "bloom_blend_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (picture(), sampler(SamplerBindingType::Filtering)),
        ),
    );
    let shader: Handle<Shader> = load_embedded_asset!(assets.as_ref(), "bloom.wesl");
    let step = |entry: &'static str| {
        cache.queue_compute_pipeline(ComputePipelineDescriptor {
            label: Some(entry.into()),
            layout: vec![layout.clone()],
            shader: shader.clone(),
            entry_point: Some(entry.into()),
            ..default()
        })
    };
    let (first, down, up) = (step("first"), step("down"), step("up"));
    let blend = cache.queue_render_pipeline(RenderPipelineDescriptor {
        label: Some("bloom_blend".into()),
        layout: vec![blend_layout.clone()],
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader,
            entry_point: Some("blend".into()),
            targets: vec![Some(ColorTargetState {
                format: FORMAT,
                blend: Some(BlendState {
                    color: BlendComponent {
                        src_factor: BlendFactor::Constant,
                        dst_factor: BlendFactor::OneMinusConstant,
                        operation: BlendOperation::Add,
                    },
                    alpha: BlendComponent {
                        src_factor: BlendFactor::Zero,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Add,
                    },
                }),
                write_mask: ColorWrites::ALL,
            })],
            ..default()
        }),
        ..default()
    });
    let sampler = device.create_sampler(&SamplerDescriptor {
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        ..default()
    });
    commands.insert_resource(Pipelines {
        layout,
        blend_layout,
        sampler,
        first,
        down,
        up,
        blend,
    });
}

/// A level's size, for a picture of `size` pixels.
fn level_size(size: UVec2, level: u32) -> UVec2 {
    ((size / FIRST).max(UVec2::ONE) >> level).max(UVec2::ONE)
}

/// The chain for one picture size.
#[derive(Component)]
struct Levels {
    id: TextureId,
    size: UVec2,
    /// The view the first step writes.
    top: TextureView,
    /// The steps down to each level after the first.
    down: Vec<BindGroup>,
    /// The steps up to each level but the last, which run last to first.
    up: Vec<BindGroup>,
    blend: BindGroup,
}

fn prepare(
    mut commands: Commands,
    mut textures: ResMut<TextureCache>,
    device: Res<RenderDevice>,
    cache: Res<PipelineCache>,
    pipelines: Res<Pipelines>,
    cameras: Query<(Entity, &ExtractedCamera, Option<&Levels>), With<Bloom>>,
) {
    for (entity, camera, old) in &cameras {
        let Some(size) = camera.physical_viewport_size else {
            continue;
        };
        let mut texture = |label| {
            let UVec2 { x, y } = level_size(size, 0);
            let extent = Extent3d {
                width: x,
                height: y,
                depth_or_array_layers: 1,
            };
            textures.get(
                &device,
                TextureDescriptor {
                    label: Some(label),
                    size: extent,
                    mip_level_count: LEVELS.min(extent.max_mips(TextureDimension::D2)),
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format: FORMAT,
                    usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
            )
        };
        // A step cannot write the level it reads, so the way up has
        // levels of its own.
        let (down, up) = (texture("bloom_down"), texture("bloom_up"));
        if old.is_some_and(|l| l.id == down.texture.id()) {
            continue;
        }
        let level = |t: &CachedTexture, k: u32| {
            t.texture.create_view(&TextureViewDescriptor {
                base_mip_level: k,
                mip_level_count: Some(1),
                ..default()
            })
        };
        let layout = cache.get_bind_group_layout(&pipelines.layout);
        let step = |from: &TextureView, with: &TextureView, to: &TextureView| {
            device.create_bind_group(
                "bloom_step",
                &layout,
                &BindGroupEntries::sequential((from, &pipelines.sampler, with, to)),
            )
        };
        let count = down.texture.mip_level_count();
        let downs: Vec<_> = (0..count).map(|k| level(&down, k)).collect();
        let ups: Vec<_> = (0..count).map(|k| level(&up, k)).collect();
        let last = count as usize - 1;
        let result = if last == 0 { &downs[0] } else { &ups[0] };
        let levels = Levels {
            id: down.texture.id(),
            size,
            down: (1..=last)
                .map(|k| step(&downs[k - 1], &downs[k - 1], &downs[k]))
                .collect(),
            up: (0..last)
                .map(|k| {
                    let lower = if k + 1 == last { &downs } else { &ups };
                    step(&lower[k + 1], &downs[k], &ups[k])
                })
                .collect(),
            blend: device.create_bind_group(
                "bloom_blend",
                &cache.get_bind_group_layout(&pipelines.blend_layout),
                &BindGroupEntries::sequential((result, &pipelines.sampler)),
            ),
            top: downs[0].clone(),
        };
        commands.entity(entity).insert(levels);
    }
}

fn draw(
    view: ViewQuery<(&ViewTarget, &Levels)>,
    pipelines: Res<Pipelines>,
    cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    let (target, levels) = view.into_inner();
    let (Some(first), Some(down), Some(up), Some(blend)) = (
        cache.get_compute_pipeline(pipelines.first),
        cache.get_compute_pipeline(pipelines.down),
        cache.get_compute_pipeline(pipelines.up),
        cache.get_render_pipeline(pipelines.blend),
    ) else {
        return;
    };
    let picture = target.main_texture_view();
    let top = ctx.render_device().create_bind_group(
        "bloom_first",
        &cache.get_bind_group_layout(&pipelines.layout),
        &BindGroupEntries::sequential((picture, &pipelines.sampler, picture, &levels.top)),
    );
    let encoder = ctx.command_encoder();
    {
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("bloom"),
            timestamp_writes: None,
        });
        let steps = std::iter::once((first, &top, 0))
            .chain((1..).zip(&levels.down).map(|(k, b)| (down, b, k)))
            .chain((0..LEVELS).zip(&levels.up).rev().map(|(k, b)| (up, b, k)));
        for (pipeline, bind, level) in steps {
            let groups = level_size(levels.size, level).map(|n| n.div_ceil(8));
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind, &[]);
            pass.dispatch_workgroups(groups.x, groups.y, 1);
        }
    }
    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
        label: Some("bloom_blend"),
        color_attachments: &[Some(target.get_unsampled_color_attachment())],
        ..default()
    });
    pass.set_pipeline(blend);
    pass.set_bind_group(0, &levels.blend, &[]);
    pass.set_blend_constant(LinearRgba::gray(INTENSITY).into());
    pass.draw(0..3, 0..1);
}
