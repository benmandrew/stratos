//! Terrain: one mesh over the whole heightmap at reduced resolution, lit
//! as `lighting` describes. Its material blends grass, dirt, rock and
//! snow by height and slope from generated textures (see
//! `terrain/terrain.wesl`).
//! Quadtree LOD is later work.

mod texture;

use bevy::asset::{RenderAssetUsages, embedded_asset};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, ShaderType};
use bevy::shader::ShaderRef;
use sim::Heightmap;
use sim::heightmap::{METRES_PER_UNIT, SAMPLE_SPACING_M};

use crate::Game;
use crate::lighting::{EnvMaps, EnvParams};

/// Use every `STRIDE`th sample in each direction: 501 × 501 vertices for a
/// 10 km map, 20 m apart.
pub const STRIDE: u32 = 2;

pub struct TerrainPlugin;

impl Plugin for TerrainPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "terrain/terrain.wesl");
        app.add_plugins(MaterialPlugin::<TerrainMaterial>::default())
            .add_systems(Startup, spawn_terrain);
    }
}

pub type TerrainMaterial = ExtendedMaterial<StandardMaterial, TerrainExt>;

/// The terrain shader's parameters; `terrain.wesl` documents each field.
#[derive(Clone, Copy, Debug, Default, ShaderType)]
pub struct TerrainParams {
    pub heights: Vec4,
    pub fade: Vec4,
    pub shape: Vec4,
    pub zones: Vec4,
    pub grass: Vec4,
    pub dirt: Vec4,
    pub rock: Vec4,
    pub snow: Vec4,
}

#[derive(Asset, AsBindGroup, TypePath, Debug, Clone)]
pub struct TerrainExt {
    #[uniform(100)]
    pub params: TerrainParams,
    #[texture(101, dimension = "2d_array")]
    #[sampler(102)]
    pub detail: Handle<Image>,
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

impl MaterialExtension for TerrainExt {
    fn fragment_shader() -> ShaderRef {
        "embedded://client/terrain/terrain.wesl".into()
    }
}

/// Lowest height and span in metres, the span at least 1 m.
pub fn height_range(map: &Heightmap) -> (f32, f32) {
    let (lo, hi) = map
        .heights()
        .iter()
        .fold((u16::MAX, 0), |(lo, hi), &h| (lo.min(h), hi.max(h)));
    let lo = f32::from(lo) * METRES_PER_UNIT;
    let hi = f32::from(hi) * METRES_PER_UNIT;
    (lo, (hi - lo).max(1.0))
}

/// The heights below which fractions `qs` of the map lie, in metres,
/// from every 7th sample.
pub fn height_quantiles<const N: usize>(map: &Heightmap, qs: [f32; N]) -> [f32; N] {
    let mut sample: Vec<u16> = map.heights().iter().step_by(7).copied().collect();
    sample.sort_unstable();
    let last = sample.len() - 1;
    qs.map(|q| {
        let k = ((q.clamp(0.0, 1.0) * last as f32) as usize).min(last);
        f32::from(sample[k]) * METRES_PER_UNIT
    })
}

/// Shader parameters for a map. Zones follow the map's own heights: dirt
/// takes over above the 70th percentile, rock shows through above the
/// 85th, and snow lies above the 93rd. Snow fades out on maps with less
/// than about 150 m of relief.
pub fn terrain_params(map: &Heightmap) -> TerrainParams {
    let (lo, span) = height_range(map);
    let linear = |r: f32, g: f32, b: f32| {
        let c = LinearRgba::from(Color::srgb(r, g, b));
        Vec4::new(c.red, c.green, c.blue, 1.0)
    };
    let frac = |h: f32| (h - lo) / span;
    let [dirt0, dirt1, rock0, rock1, snow_line] =
        height_quantiles(map, [0.78, 0.88, 0.85, 0.97, 0.93]).map(frac);
    let snow = ((span - 80.0) / 120.0).clamp(0.0, 1.0);
    TerrainParams {
        // Tiles of 17 m and 113 m: no small whole ratio, so the two
        // scales do not line up.
        heights: Vec4::new(lo, span, 17.0, 113.0),
        fade: Vec4::new(500.0, 1_800.0, 3_000.0, 11_000.0),
        shape: Vec4::new(2_300.0, 7_900.0, snow_line, snow),
        zones: Vec4::new(
            dirt0,
            dirt1.max(dirt0 + 0.01),
            rock0,
            rock1.max(rock0 + 0.01),
        ),
        grass: linear(0.31, 0.39, 0.22),
        dirt: linear(0.44, 0.37, 0.28),
        rock: linear(0.45, 0.43, 0.41),
        snow: linear(0.80, 0.82, 0.86),
    }
}

fn spawn_terrain(
    mut commands: Commands,
    game: Res<Game>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<TerrainMaterial>>,
    env: Res<EnvMaps>,
) {
    let map = game.sim.heightmap();
    let (detail, normal) = texture::texture_images();
    commands.spawn((
        Mesh3d(meshes.add(terrain_mesh(map, STRIDE))),
        MeshMaterial3d(materials.add(ExtendedMaterial {
            base: StandardMaterial {
                base_color: Color::WHITE,
                perceptual_roughness: 0.95,
                reflectance: 0.1,
                ..default()
            },
            extension: TerrainExt {
                params: terrain_params(map),
                detail: images.add(detail),
                normal: images.add(normal),
                env: env.params,
                bake: env.bake.clone(),
                noise: env.noise.clone(),
                sky: env.sky.clone(),
            },
        })),
    ));
}

/// Builds a triangle mesh with one vertex per `stride` samples, in Bevy's
/// frame, with normals from central differences. The UVs run from (0, 0)
/// at the south-west corner to (1, 1) at the north-east, so a texture with
/// one texel per cell, row 0 to the south, lines up with the navigation
/// grid. The terrain material ignores the UVs; overlays use them.
pub fn terrain_mesh(map: &Heightmap, stride: u32) -> Mesh {
    let cols = (map.cols() - 1) / stride + 1;
    let rows = (map.rows() - 1) / stride + 1;
    let metres = |col: u32, row: u32| {
        let c = (col * stride).min(map.cols() - 1);
        let r = (row * stride).min(map.rows() - 1);
        f32::from(map.raw(c, r)) * METRES_PER_UNIT
    };
    let spacing = SAMPLE_SPACING_M * stride as f32;

    let n = (cols * rows) as usize;
    let mut positions = Vec::with_capacity(n);
    let mut normals = Vec::with_capacity(n);
    let mut uvs = Vec::with_capacity(n);
    let (sx, sy) = ((map.cols() - 1) as f32, (map.rows() - 1) as f32);
    for row in 0..rows {
        for col in 0..cols {
            let h = metres(col, row);
            positions.push([col as f32 * spacing, h, -(row as f32 * spacing)]);
            let (c, r) = (
                (col * stride).min(map.cols() - 1),
                (row * stride).min(map.rows() - 1),
            );
            uvs.push([c as f32 / sx, r as f32 / sy]);
            // Slopes along sim x and sim y (north).
            let dx = (metres((col + 1).min(cols - 1), row) - metres(col.saturating_sub(1), row))
                / (2.0 * spacing);
            let dy = (metres(col, (row + 1).min(rows - 1)) - metres(col, row.saturating_sub(1)))
                / (2.0 * spacing);
            // Bevy z is minus sim y, so the slope along z is -dy.
            normals.push(Vec3::new(-dx, 1.0, dy).normalize().to_array());
        }
    }
    let mut indices = Vec::with_capacity(((cols - 1) * (rows - 1) * 6) as usize);
    for row in 0..rows - 1 {
        for col in 0..cols - 1 {
            let i = row * cols + col;
            let (i10, i01, i11) = (i + 1, i + cols, i + cols + 1);
            // Counter-clockwise seen from above.
            indices.extend_from_slice(&[i, i10, i01, i10, i11, i01]);
        }
    }
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
    .with_inserted_indices(Indices::U32(indices))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn height_range_reads_the_map() {
        let mut heights = vec![640u16; 9];
        heights[4] = 64 * 300;
        let map = Heightmap::from_raw(3, 3, heights);
        let (lo, span) = height_range(&map);
        assert_eq!(lo, 10.0);
        assert_eq!(span, 290.0);
        assert_eq!(height_range(&Heightmap::flat(3, 3)).1, 1.0);
    }

    #[test]
    fn snow_needs_relief() {
        let p = terrain_params(&Heightmap::flat(3, 3));
        assert_eq!(p.shape.w, 0.0);
        let map = Heightmap::generate_test_map(1, 201, 201);
        let p = terrain_params(&map);
        assert!(p.heights.y > 0.0);
        assert!((0.0..=1.0).contains(&p.shape.w));
    }

    #[test]
    fn mesh_normals_are_unit_and_point_up() {
        let map = Heightmap::generate_test_map(3, 101, 101);
        let mesh = terrain_mesh(&map, STRIDE);
        let Some(bevy::mesh::VertexAttributeValues::Float32x3(normals)) =
            mesh.attribute(Mesh::ATTRIBUTE_NORMAL)
        else {
            panic!("normals missing");
        };
        assert_eq!(normals.len(), 51 * 51);
        for n in normals {
            let n = Vec3::from_array(*n);
            assert!((n.length() - 1.0).abs() < 1e-4);
            assert!(n.y > 0.0);
        }
        assert!(mesh.attribute(Mesh::ATTRIBUTE_COLOR).is_none());
    }
}
