//! Terrain: one mesh over the whole heightmap at reduced resolution,
//! coloured by height and lit by a low sun. Quadtree LOD is later work.

use bevy::asset::RenderAssetUsages;
use bevy::light::GlobalAmbientLight;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use sim::Heightmap;
use sim::heightmap::SAMPLE_SPACING_M;

use crate::Game;

/// Use every `STRIDE`th sample in each direction: 501 × 501 vertices for a
/// 10 km map, 20 m apart.
pub const STRIDE: u32 = 2;

pub struct TerrainPlugin;

impl Plugin for TerrainPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(GlobalAmbientLight {
            color: Color::WHITE,
            brightness: 400.0,
            ..default()
        })
        .add_systems(Startup, spawn_terrain);
    }
}

fn spawn_terrain(
    mut commands: Commands,
    game: Res<Game>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.spawn((
        Mesh3d(meshes.add(terrain_mesh(game.sim.heightmap(), STRIDE))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::WHITE,
            perceptual_roughness: 0.95,
            reflectance: 0.1,
            ..default()
        })),
    ));
    // A low sun from the south-west picks out the relief.
    commands.spawn((
        DirectionalLight {
            illuminance: 9_000.0,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_xyz(-1.0, 0.8, 1.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

/// Builds a triangle mesh with one vertex per `stride` samples, in Bevy's
/// frame, with normals from central differences and colours by height.
/// The UVs run from (0, 0) at the south-west corner to (1, 1) at the
/// north-east, so a texture with one texel per cell, row 0 to the south,
/// lines up with the navigation grid.
pub fn terrain_mesh(map: &Heightmap, stride: u32) -> Mesh {
    let cols = (map.cols() - 1) / stride + 1;
    let rows = (map.rows() - 1) / stride + 1;
    let metres = |col: u32, row: u32| {
        let c = (col * stride).min(map.cols() - 1);
        let r = (row * stride).min(map.rows() - 1);
        f32::from(map.raw(c, r)) * sim::heightmap::METRES_PER_UNIT
    };
    let (lo, hi) = map
        .heights()
        .iter()
        .fold((u16::MAX, 0), |(lo, hi), &h| (lo.min(h), hi.max(h)));
    let lo = f32::from(lo) * sim::heightmap::METRES_PER_UNIT;
    let span = (f32::from(hi) * sim::heightmap::METRES_PER_UNIT - lo).max(1.0);
    let spacing = SAMPLE_SPACING_M * stride as f32;

    let n = (cols * rows) as usize;
    let mut positions = Vec::with_capacity(n);
    let mut normals = Vec::with_capacity(n);
    let mut colours = Vec::with_capacity(n);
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
            colours.push(height_colour((h - lo) / span));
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
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colours)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
    .with_inserted_indices(Indices::U32(indices))
}

/// Lowland green through dry grass and rock to pale summits, with bands
/// every tenth of the range as rough contour lines.
fn height_colour(t: f32) -> [f32; 4] {
    const STOPS: [(f32, [f32; 3]); 5] = [
        (0.0, [0.16, 0.30, 0.14]),
        (0.35, [0.32, 0.45, 0.20]),
        (0.6, [0.55, 0.50, 0.32]),
        (0.8, [0.50, 0.45, 0.40]),
        (1.0, [0.90, 0.90, 0.88]),
    ];
    let t = t.clamp(0.0, 1.0);
    let k = STOPS.windows(2).position(|w| t <= w[1].0).unwrap_or(3);
    let (t0, a) = STOPS[k];
    let (t1, b) = STOPS[k + 1];
    let f = (t - t0) / (t1 - t0);
    let band = if (t * 10.0).fract() < 0.04 { 0.85 } else { 1.0 };
    let c = |i: usize| (a[i] + (b[i] - a[i]) * f) * band;
    // Mesh colours are linear; square the sRGB-ish values to approximate.
    [c(0) * c(0), c(1) * c(1), c(2) * c(2), 1.0]
}
