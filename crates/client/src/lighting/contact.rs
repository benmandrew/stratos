//! Soft dark patches on the ground under units, structures and wrecks,
//! where they keep out the light of the sky.
//!
//! A patch is an instanced grid laid over the baked ground, so it bends
//! with the terrain. Units add theirs as the view fills its batches;
//! everything drawn as an entity gets one here from its bounds.

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::VisibilitySystems;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;

use crate::instancing::{Batch, BatchKind, Instance, InstanceBatches};
use crate::models::material::TeamMaterial;

/// Quads along each side of a patch.
const CELLS: u32 = 6;

/// The mesh every patch draws: a grid from -1 to 1 in x and z.
#[derive(Resource, Clone)]
pub struct ContactMesh(pub Handle<Mesh>);

pub struct ContactPlugin;

impl Plugin for ContactPlugin {
    fn build(&self, app: &mut App) {
        let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(grid());
        app.insert_resource(ContactMesh(mesh)).add_systems(
            PostUpdate,
            under_entities.after(VisibilitySystems::CheckVisibility),
        );
    }
}

fn grid() -> Mesh {
    let side = CELLS + 1;
    let at = |k: u32| k as f32 / CELLS as f32 * 2.0 - 1.0;
    let positions: Vec<[f32; 3]> = (0..side * side)
        .map(|k| [at(k % side), 0.0, at(k / side)])
        .collect();
    let indices = (0..CELLS * CELLS)
        .flat_map(|k| {
            let i = k / CELLS * side + k % CELLS;
            [i, i + side, i + 1, i + 1, i + side, i + side + 1]
        })
        .collect();
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_indices(Indices::U32(indices))
}

/// Where a model meets the ground: the centre and half extents, in x and
/// z, of what lies in the lowest third of its height.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Footing {
    pub centre: Vec2,
    pub half: Vec2,
}

impl Footing {
    /// From a mesh's vertices.
    pub fn of(mesh: &Mesh) -> Option<Self> {
        let at = mesh.attribute(Mesh::ATTRIBUTE_POSITION)?.as_float3()?;
        let height = at.iter().fold(0.0f32, |h, p| h.max(p[1]));
        let (lo, hi) = at.iter().filter(|p| p[1] <= height / 3.0).fold(
            (Vec2::INFINITY, Vec2::NEG_INFINITY),
            |(lo, hi), p| {
                let p = Vec2::new(p[0], p[2]);
                (lo.min(p), hi.max(p))
            },
        );
        lo.is_finite().then(|| Self {
            centre: (lo + hi) * 0.5,
            half: (hi - lo) * 0.5,
        })
    }
}

/// Draws the patches of the finished structures, wrecks and falling
/// aircraft in view.
#[allow(clippy::type_complexity)]
fn under_entities(
    models: Query<
        (&GlobalTransform, &Mesh3d, &ViewVisibility),
        (With<MeshMaterial3d<TeamMaterial>>, Without<ChildOf>),
    >,
    mesh: Res<ContactMesh>,
    meshes: Res<Assets<Mesh>>,
    mut footings: Local<HashMap<AssetId<Mesh>, Footing>>,
    mut batches: ResMut<InstanceBatches>,
    mut batch: Local<Option<usize>>,
    mut patches: Local<Vec<Instance>>,
) {
    let k = *batch.get_or_insert_with(|| {
        let b = Batch::new(mesh.0.clone(), BatchKind::Contact);
        batches.batches.push(b);
        batches.batches.len() - 1
    });
    patches.clear();
    let shown = models.iter().filter(|(.., v)| v.get());
    patches.extend(shown.map(|(t, model, _)| {
        let (scale, rotation, at) = t.to_scale_rotation_translation();
        let forward = rotation * Vec3::X;
        let yaw = (-forward.z).atan2(forward.x);
        let foot = *footings.entry(model.id()).or_insert_with(|| {
            let of = meshes.get(&model.0).and_then(Footing::of);
            of.unwrap_or_default()
        });
        let footing = Footing {
            centre: foot.centre * scale.xz(),
            half: foot.half * scale.xz(),
        };
        Instance::contact(Instance::body(at, yaw, at, yaw, 0), footing, 0.12)
    }));
    if batches.batches[k].instances != *patches {
        let b = &mut batches.batches[k];
        std::mem::swap(&mut b.instances, &mut patches);
        b.version += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::mesh::{MeshBuilder, Paint};

    #[test]
    fn a_footing_ignores_what_overhangs() {
        let mut b = MeshBuilder::new();
        b.block(
            Vec3::new(-2.0, 0.0, -1.0),
            Vec3::new(2.0, 1.0, 1.0),
            Paint::HULL,
        );
        // A gun high above, twice as long.
        b.block(
            Vec3::new(0.0, 2.5, -0.2),
            Vec3::new(9.0, 3.0, 0.2),
            Paint::DARK,
        );
        let f = Footing::of(&b.build()).unwrap();
        assert_eq!(f.centre, Vec2::ZERO);
        assert_eq!(f.half, Vec2::new(2.0, 1.0));
    }

    #[test]
    fn the_grid_faces_up() {
        let m = grid();
        let at = m.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
        let at = at.as_float3().unwrap();
        let Some(Indices::U32(idx)) = m.indices() else {
            panic!("u32 indices")
        };
        assert_eq!(idx.len() as u32, CELLS * CELLS * 6);
        for t in idx.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| Vec3::from(at[i as usize]));
            assert!((b - a).cross(c - a).y > 0.0);
        }
    }
}
