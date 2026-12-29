//! The team material: [`StandardMaterial`] extended with the generated
//! atlas and a team colour. There is one material per player and one for
//! wrecks, shared by every mesh.

use bevy::asset::embedded_asset;
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, ShaderType};
use bevy::shader::ShaderRef;

use super::texture;
use crate::lighting::{EnvMaps, EnvParams};
use crate::view::{PLAYER_COLOURS, PLAYERS};

pub type TeamMaterial = ExtendedMaterial<StandardMaterial, TeamExt>;

#[derive(Clone, Copy, Debug, Default, ShaderType)]
pub struct TeamParams {
    /// Linear RGB team colour.
    pub team: Vec4,
    /// x: scorch, 0 for a live unit and 1 for a wreck.
    pub misc: Vec4,
}

#[derive(Asset, AsBindGroup, TypePath, Debug, Clone)]
pub struct TeamExt {
    #[uniform(100)]
    pub params: TeamParams,
    #[texture(101, dimension = "2d_array")]
    #[sampler(102)]
    pub albedo: Handle<Image>,
    #[texture(103, dimension = "2d_array")]
    #[sampler(104)]
    pub normal: Handle<Image>,
    /// The light every lit shader shares: see [`crate::lighting`].
    #[uniform(105)]
    pub env: EnvParams,
    #[texture(106)]
    #[sampler(107)]
    pub bake: Handle<Image>,
    #[texture(108)]
    #[sampler(109)]
    pub noise: Handle<Image>,
    #[texture(110, dimension = "cube")]
    #[sampler(111)]
    pub sky: Handle<Image>,
}

impl MaterialExtension for TeamExt {
    fn fragment_shader() -> ShaderRef {
        "embedded://client/models/team.wesl".into()
    }
}

/// Team materials for every player, and the wreck material.
#[derive(Resource)]
pub struct TeamMaterials {
    pub players: [Handle<TeamMaterial>; PLAYERS],
    pub wreck: Handle<TeamMaterial>,
}

/// The generated albedo and normal atlases, for renderers outside the
/// material, such as the instanced path in `instancing.rs`.
#[derive(Resource, Clone)]
pub struct TeamAtlas {
    pub albedo: Handle<Image>,
    pub normal: Handle<Image>,
}

impl TeamMaterials {
    pub fn player(&self, owner: usize) -> Handle<TeamMaterial> {
        self.players[owner.min(PLAYERS - 1)].clone()
    }
}

pub struct TeamMaterialPlugin;

impl Plugin for TeamMaterialPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "team.wesl");
        app.add_plugins(MaterialPlugin::<TeamMaterial>::default());
        let (albedo, normal) = texture::atlas_images();
        let world = app.world_mut();
        let env = world
            .get_resource::<EnvMaps>()
            .expect("the models need the LightingPlugin")
            .clone();
        let mut images = world.resource_mut::<Assets<Image>>();
        let albedo = images.add(albedo);
        let normal = images.add(normal);
        let mut materials = world.resource_mut::<Assets<TeamMaterial>>();
        let mut make = |team: Color, scorch: f32| {
            let team = LinearRgba::from(team);
            materials.add(ExtendedMaterial {
                base: StandardMaterial {
                    base_color: Color::WHITE,
                    perceptual_roughness: 0.55,
                    metallic: 0.25,
                    reflectance: 0.4,
                    ..default()
                },
                extension: TeamExt {
                    params: TeamParams {
                        team: Vec4::new(team.red, team.green, team.blue, 1.0),
                        misc: Vec4::new(scorch, 0.0, 0.0, 0.0),
                    },
                    albedo: albedo.clone(),
                    normal: normal.clone(),
                    env: env.params,
                    bake: env.bake.clone(),
                    noise: env.noise.clone(),
                    sky: env.sky.clone(),
                },
            })
        };
        let players = PLAYER_COLOURS.map(|c| make(c, 0.0));
        let wreck = make(Color::srgb(0.3, 0.3, 0.3), 1.0);
        world.insert_resource(TeamMaterials { players, wreck });
        world.insert_resource(TeamAtlas { albedo, normal });
    }
}
