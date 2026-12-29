//! Light, shadow and air, for every lit shader in the client.
//!
//! - The sun casts cascaded shadow maps from whatever is drawn with the
//!   team material, entities and instanced units alike.
//! - The terrain's own shadow, the sky each point sees and the fog in the
//!   valleys come from one texture baked from the heightmap ([`bake`]).
//! - The sky lights everything from above and the ground from below
//!   ([`sky`]).
//! - Models carry occlusion baked per vertex ([`occlusion`]), and stand on
//!   soft dark patches ([`contact`]).
//! - The camera draws in high dynamic range, with bloom and grading.
//!
//! A shader opts in by binding [`EnvMaps`] and calling `baked_at`,
//! `shade_surface` and `air` from `lighting.wesl`; see `models/team.wesl`.
//! `--without` turns effects off one by one: see [`Effect`].

pub mod bake;
pub mod contact;
pub mod occlusion;
pub mod sky;

use bevy::camera::Hdr;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::light::{
    CascadeShadowConfig, DirectionalLightShadowMap, GlobalAmbientLight, NotShadowCaster,
    ShadowFilteringMethod,
};
use bevy::pbr::Material;
use bevy::post_process::bloom::{Bloom, BloomCompositeMode};
use bevy::prelude::*;
use bevy::render::render_resource::ShaderType;
use bevy::render::view::{ColorGrading, ColorGradingGlobal, ColorGradingSection};
use bevy::shader::load_shader_library;

use crate::camera::{FOV, RtsCamera};
use crate::frame::Frame;
use crate::fx::particles::SoftMaterial;
use crate::intel::FogMaterial;
use crate::models::material::TeamMaterial;
use crate::terrain::TerrainMaterial;
use crate::{Game, Options};

/// An effect that `--without` turns off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Effect {
    Shadows = 1 << 0,
    TerrainShadow = 1 << 1,
    Openness = 1 << 2,
    Sky = 1 << 3,
    Occlusion = 1 << 4,
    Contact = 1 << 5,
    Bloom = 1 << 6,
    Grading = 1 << 7,
    Haze = 1 << 8,
    ValleyFog = 1 << 9,
    Clouds = 1 << 10,
    SoftParticles = 1 << 11,
}

impl Effect {
    /// Every effect, by its name on the command line.
    pub const NAMES: [(&str, Self); 12] = [
        ("shadows", Self::Shadows),
        ("terrain-shadow", Self::TerrainShadow),
        ("openness", Self::Openness),
        ("sky", Self::Sky),
        ("occlusion", Self::Occlusion),
        ("contact", Self::Contact),
        ("bloom", Self::Bloom),
        ("grading", Self::Grading),
        ("haze", Self::Haze),
        ("valley-fog", Self::ValleyFog),
        ("clouds", Self::Clouds),
        ("soft-particles", Self::SoftParticles),
    ];
}

/// The effects turned off; none by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Without(u16);

impl Without {
    /// Reads a comma-separated list of names.
    pub fn parse(list: &str) -> Result<Self, String> {
        list.split(',').try_fold(Self::default(), |w, name| {
            let known = Effect::NAMES.iter().find(|(n, _)| *n == name);
            let (_, e) = known.ok_or_else(|| {
                let names: Vec<_> = Effect::NAMES.iter().map(|(n, _)| *n).collect();
                format!("unknown effect {name}: use {}", names.join(", "))
            })?;
            Ok(Self(w.0 | *e as u16))
        })
    }

    /// The effects off in either.
    pub fn and(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub fn has(self, e: Effect) -> bool {
        self.0 & e as u16 == 0
    }

    /// `v` with the effect, 0 without.
    fn of(self, e: Effect, v: f32) -> f32 {
        if self.has(e) { v } else { 0.0 }
    }
}

/// Towards the sun, in Bevy's frame: low in the south-west, so that it
/// picks out the relief.
const TO_SUN: Vec3 = Vec3::new(-1.0, 0.8, 1.0);

/// Towards the sun, in Bevy's frame, as a unit vector.
pub fn to_sun() -> Vec3 {
    TO_SUN.normalize()
}

/// How far down the sun's rays level ground lies from `height` above it.
pub fn shadow_length(height: f32) -> f32 {
    height / to_sun().y
}

/// The shaders' parameters; `lighting.wesl` documents each field.
#[derive(Clone, Copy, Debug, Default, ShaderType)]
pub struct EnvParams {
    pub grid: Vec4,
    pub light: Vec4,
    pub haze: Vec4,
    pub valley: Vec4,
    pub misc: Vec4,
    pub sky: Vec4,
}

impl EnvParams {
    fn new(bake: &bake::Bake, w: Without) -> Self {
        Self {
            grid: bake.grid,
            light: Vec4::new(
                w.of(Effect::TerrainShadow, 1.0),
                w.of(Effect::Openness, 1.0),
                w.of(Effect::Clouds, 0.5),
                w.of(Effect::Occlusion, 1.0),
            ),
            haze: Vec4::new(0.36, 0.47, 0.62, w.of(Effect::Haze, 0.32)),
            valley: Vec4::new(0.42, 0.50, 0.58, w.of(Effect::ValleyFog, 0.24)),
            misc: Vec4::new(
                bake.half_texel.x,
                bake.half_texel.y,
                w.of(Effect::Contact, 0.55),
                w.of(Effect::SoftParticles, 1.0),
            ),
            sky: Vec4::new(w.of(Effect::Sky, sky::INTENSITY), 0.0, 0.0, 0.0),
        }
    }
}

/// What a material binds to be lit as everything else is.
#[derive(Resource, Clone)]
pub struct EnvMaps {
    pub params: EnvParams,
    pub bake: Handle<Image>,
    pub noise: Handle<Image>,
    pub sky: Handle<Image>,
    /// Whether models cast shadows.
    pub shadows: bool,
    /// The lowest ground on the map, in metres.
    pub lowest: f32,
}

/// Bakes the light of the map in [`Game`]. Add it before every plugin
/// that makes a lit material.
pub struct LightingPlugin;

impl Plugin for LightingPlugin {
    fn build(&self, app: &mut App) {
        load_shader_library!(app, "lighting.wesl");
        let world = app.world_mut();
        let without = world.resource::<Options>().without;
        let sun = Vec3::new(TO_SUN.x, -TO_SUN.z, TO_SUN.y).normalize();
        let baked = bake::bake(world.resource::<Game>().sim.heightmap(), sun);
        let params = EnvParams::new(&baked, without);
        let mut images = world.resource_mut::<Assets<Image>>();
        let maps = EnvMaps {
            params,
            bake: images.add(baked.image),
            noise: images.add(bake::noise()),
            sky: images.add(sky::sky()),
            shadows: without.has(Effect::Shadows),
            lowest: baked.lowest,
        };
        app.insert_resource(maps)
            .init_resource::<CascadeDepths>()
            .insert_resource(DirectionalLightShadowMap { size: 2_048 })
            // The sky lights the scene instead: this is what is left where
            // no sky reaches.
            .insert_resource(GlobalAmbientLight {
                color: Color::WHITE,
                brightness: if without.has(Effect::Sky) {
                    40.0
                } else {
                    400.0
                },
                ..default()
            })
            .add_plugins(contact::ContactPlugin)
            .add_systems(Startup, spawn_sun)
            .add_systems(PostStartup, light_camera)
            .add_systems(
                PostUpdate,
                fit_cascades
                    .before(bevy::light::SimulationLightSystems::UpdateDirectionalLightCascades),
            )
            .add_observer(casts_none::<StandardMaterial>)
            .add_observer(casts_none::<SoftMaterial>)
            .add_observer(casts_none::<TerrainMaterial>)
            .add_observer(casts_none::<FogMaterial>);
        if without.has(Effect::Shadows) {
            app.add_observer(casts::<TeamMaterial>);
        } else {
            app.add_observer(casts_none::<TeamMaterial>);
        }
    }
}

/// Models cast shadows.
fn casts<M: Material>(on: On<Insert<MeshMaterial3d<M>>>, mut commands: Commands) {
    commands.entity(on.entity).try_remove::<NotShadowCaster>();
}

/// Icons, sites, ghosts, domes and overlays cast none. Nor does the
/// terrain, whose shadow is baked.
fn casts_none<M: Material>(on: On<Insert<MeshMaterial3d<M>>>, mut commands: Commands) {
    commands.entity(on.entity).try_insert(NotShadowCaster);
}

/// Cascades in the sun's shadow map.
pub const CASCADES: usize = 2;
/// The share of a cascade that the next one overlaps.
const OVERLAP: f32 = 0.15;

/// The depths, along the camera's axis, that the cascades cover.
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct CascadeDepths {
    pub near: f32,
    /// Where the near cascade ends.
    pub split: f32,
    pub far: f32,
}

impl CascadeDepths {
    /// From the bottom edge of the screen to the top, where the lowest
    /// ground lies `drop` metres below the focus.
    fn new(rts: &RtsCamera, drop: f32) -> Self {
        let (near, far) = rts.depth_range(FOV, drop);
        // Level ground sets the split, so that `drop` costs the near
        // cascade no detail.
        let (_, level) = rts.depth_range(FOV, 0.0);
        Self {
            near,
            split: (near * level).sqrt(),
            far,
        }
    }

    /// Where the far cascade begins, inside the near one.
    pub fn far_from(&self) -> f32 {
        self.split * (1.0 - OVERLAP)
    }
}

fn spawn_sun(mut commands: Commands) {
    // Shadow maps stay on at every zoom, because Bevy applies the baked
    // shadow only for a light that has them.
    commands.spawn((
        DirectionalLight {
            color: Color::srgb(1.0, 0.95, 0.86),
            illuminance: 9_800.0,
            shadow_maps_enabled: true,
            ..default()
        },
        CascadeShadowConfig {
            bounds: vec![100.0, 200.0],
            overlap_proportion: OVERLAP,
            minimum_distance: 1.0,
        },
        Transform::from_translation(TO_SUN).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

/// Spreads the shadow map over the ground in view.
pub fn fit_cascades(
    rts: Res<RtsCamera>,
    frame: Res<Frame>,
    maps: Res<EnvMaps>,
    mut depths: ResMut<CascadeDepths>,
    mut sun: Single<&mut CascadeShadowConfig>,
) {
    if !rts.is_changed() && depths.far > 0.0 {
        return;
    }
    let Some(map) = &frame.heightmap else {
        return;
    };
    *depths = CascadeDepths::new(&rts, map.sample(rts.focus) - maps.lowest);
    sun.minimum_distance = depths.near * 0.6;
    sun.bounds.clear();
    sun.bounds.extend([depths.split, depths.far]);
}

/// Gives the camera bloom and grading. Tone mapping is the one
/// the models' and terrain's colours were chosen under.
fn light_camera(
    mut commands: Commands,
    options: Res<Options>,
    camera: Single<Entity, With<Camera3d>>,
) {
    let w = options.without;
    let mut camera = commands.entity(*camera);
    camera.insert((
        Hdr,
        Tonemapping::TonyMcMapface,
        // One bilinear read. The default takes 9.
        ShadowFilteringMethod::Hardware2x2,
    ));
    if w.has(Effect::Bloom) {
        camera.insert(Bloom {
            intensity: 0.09,
            low_frequency_boost: 0.5,
            composite_mode: BloomCompositeMode::EnergyConserving,
            ..Bloom::NATURAL
        });
    }
    if w.has(Effect::Grading) {
        // Contrast in the shadows would sink the unexplored map in black.
        let section = |saturation, contrast, gain| ColorGradingSection {
            saturation,
            contrast,
            gain,
            ..default()
        };
        camera.insert(ColorGrading {
            global: ColorGradingGlobal {
                temperature: 0.006,
                ..default()
            },
            shadows: section(0.82, 1.0, 1.0),
            midtones: section(0.88, 1.04, 1.03),
            highlights: section(1.0, 1.05, 1.04),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cascades_cover_the_view_at_every_zoom() {
        for dist in [60.0, 160.0, 500.0, 2_000.0, 12_500.0, 30_000.0] {
            let rts = RtsCamera {
                focus: sim::Vec2::new(0.0, 0.0),
                dist,
            };
            let level = CascadeDepths::new(&rts, 0.0);
            assert!(0.0 < level.near && level.near < level.far_from());
            assert!(level.far_from() < level.split && level.split < level.far);
            // The focus lies in one of them.
            assert!(level.near < dist && dist < level.far, "{level:?}");
            let valley = CascadeDepths::new(&rts, 200.0);
            assert!(valley.far > level.far && valley.split == level.split);
        }
    }

    #[test]
    fn the_shaders_copies_of_constants_agree() {
        let wesl = include_str!("lighting.wesl");
        assert!(wesl.contains(&format!("const SKY_MIPS: f32 = {}.0;", sky::MIPS - 1)));
        assert!(wesl.contains(&format!("/ {});", occlusion::SPAN)));
        let near = format!(
            "clip_from_view[3].z * {:.1};",
            1.0 / crate::camera::NEAR_SHARE
        );
        assert!(wesl.contains(&near));
    }

    #[test]
    fn effects_are_named_once_and_turn_off() {
        let all = Without::default();
        assert!(Effect::NAMES.iter().all(|&(_, e)| all.has(e)));
        for (name, e) in Effect::NAMES {
            let w = Without::parse(name).unwrap();
            for (other, f) in Effect::NAMES {
                assert_eq!(w.has(f), f != e, "{name} against {other}");
            }
        }
        let two = Without::parse("sky,haze").unwrap();
        assert!(!two.has(Effect::Sky) && !two.has(Effect::Haze) && two.has(Effect::Bloom));
        assert!(Without::parse("sky,fishes").is_err());
    }
}
