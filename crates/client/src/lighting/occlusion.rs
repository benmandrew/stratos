//! Ambient occlusion baked into models: how much of the sky each vertex
//! sees past the rest of its own model and the ground.
//!
//! It works on finished meshes, so any model gets it whatever built it.
//! The result goes into the fraction of the second UV channel's x, whose
//! whole part is the texture layer: a mesh without it reads as open.

use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::prelude::*;
use rayon::prelude::*;

/// Rays per vertex.
const RAYS: usize = 32;
/// Occluders count for less with distance and for nothing beyond this
/// share of the model's size.
const REACH: f32 = 0.5;
/// What full occlusion adds to the layer: below 0.5, so that shaders
/// that round to the nearest layer still find it.
pub const SPAN: f32 = 0.4;
/// Triangles in a leaf of the tree.
const LEAF: usize = 4;

struct Node {
    lo: Vec3,
    hi: Vec3,
    /// A leaf's triangles, or an inner node's right child in `start` with
    /// `len` 0; its left child follows it.
    start: usize,
    len: usize,
}

/// A bounding-volume tree over a mesh's triangles.
struct Tree {
    tris: Vec<[Vec3; 3]>,
    nodes: Vec<Node>,
}

impl Tree {
    fn new(mut tris: Vec<[Vec3; 3]>) -> Self {
        let mut nodes = Vec::new();
        let n = tris.len();
        if n > 0 {
            Self::split(&mut tris, 0, n, &mut nodes);
        }
        Self { tris, nodes }
    }

    fn split(tris: &mut [[Vec3; 3]], start: usize, len: usize, nodes: &mut Vec<Node>) {
        let part = &mut tris[start..start + len];
        let (lo, hi) = bounds(part.iter().flatten().copied());
        let me = nodes.len();
        nodes.push(Node { lo, hi, start, len });
        if len <= LEAF {
            return;
        }
        let axis = (hi - lo).max_position();
        part.sort_unstable_by(|a, b| {
            let c = |t: &[Vec3; 3]| t[0][axis] + t[1][axis] + t[2][axis];
            c(a).total_cmp(&c(b))
        });
        let half = len / 2;
        Self::split(tris, start, half, nodes);
        nodes[me].start = nodes.len();
        nodes[me].len = 0;
        Self::split(tris, start + half, len - half, nodes);
    }

    /// The distance to the nearest triangle along a ray, up to `max`.
    fn hit(&self, from: Vec3, dir: Vec3, max: f32) -> Option<f32> {
        let inv = dir.recip();
        let mut best = max;
        let mut stack = [0usize; 48];
        let mut top = usize::from(!self.nodes.is_empty());
        while top > 0 {
            top -= 1;
            let k = stack[top];
            let node = &self.nodes[k];
            let (a, b) = ((node.lo - from) * inv, (node.hi - from) * inv);
            let near = a.min(b).max_element().max(0.0);
            if near > a.max(b).min_element().min(best) {
                continue;
            }
            if node.len == 0 {
                stack[top] = node.start;
                stack[top + 1] = k + 1;
                top += 2;
                continue;
            }
            for t in &self.tris[node.start..node.start + node.len] {
                if let Some(d) = ray_triangle(from, dir, t) {
                    best = best.min(d);
                }
            }
        }
        (best < max).then_some(best)
    }
}

fn bounds(points: impl Iterator<Item = Vec3>) -> (Vec3, Vec3) {
    points.fold(
        (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
        |(lo, hi), p| (lo.min(p), hi.max(p)),
    )
}

/// Möller and Trumbore's test, either side.
fn ray_triangle(from: Vec3, dir: Vec3, [a, b, c]: &[Vec3; 3]) -> Option<f32> {
    let (e1, e2) = (*b - *a, *c - *a);
    let p = dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-9 {
        return None;
    }
    let s = (from - *a) / det;
    let u = s.dot(p);
    let q = s.cross(e1);
    let v = dir.dot(q);
    let t = e2.dot(q);
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 0.0).then_some(t)
}

fn vectors(mesh: &Mesh, a: bevy::mesh::MeshVertexAttribute) -> Option<Vec<Vec3>> {
    match mesh.attribute(a)? {
        VertexAttributeValues::Float32x3(v) => Some(v.iter().map(|&p| p.into()).collect()),
        _ => None,
    }
}

/// Each vertex's occlusion, 0 in the open to 1 closed in, or nothing for
/// a mesh that is not plain indexed triangles. With `grounded`, the model
/// stands on a plane at y = 0.
pub fn occlusion(mesh: &Mesh, grounded: bool) -> Vec<f32> {
    let (Some(at), Some(normals), Some(Indices::U32(indices))) = (
        vectors(mesh, Mesh::ATTRIBUTE_POSITION),
        vectors(mesh, Mesh::ATTRIBUTE_NORMAL),
        mesh.indices(),
    ) else {
        return Vec::new();
    };
    let (lo, hi) = bounds(at.iter().copied());
    let size = (hi - lo).length();
    if at.is_empty() || size <= 0.0 {
        return vec![0.0; at.len()];
    }
    let reach = size * REACH;
    // A vertex lies on the edge between parts, where rays start inside
    // the next part. Move it towards the middle of one of its triangles.
    let mut inward = vec![Vec3::ZERO; at.len()];
    for t in indices.as_chunks::<3>().0 {
        let mid = t.iter().map(|&i| at[i as usize]).sum::<Vec3>() / 3.0;
        for &i in t {
            inward[i as usize] = mid;
        }
    }
    let tree = Tree::new(
        indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| t.map(|i| at[i as usize]))
            .collect(),
    );
    (0..at.len())
        .into_par_iter()
        .map(|i| {
            let n = normals[i];
            let from = at[i].lerp(inward[i], 0.12) + n * (size * 2e-3);
            let (t, b) = n.any_orthonormal_pair();
            let mut sum = 0.0;
            for k in 0..RAYS {
                // Cosine-weighted, on a golden spiral.
                let u = (k as f32 + 0.5) / RAYS as f32;
                let (sin, cos) = (k as f32 * 2.399_963).sin_cos();
                let r = u.sqrt();
                let dir = t * (r * cos) + b * (r * sin) + n * (1.0 - u).sqrt();
                let mut near = tree.hit(from, dir, reach).unwrap_or(reach);
                if grounded && dir.y < 0.0 {
                    near = near.min((from.y / -dir.y).max(0.0));
                }
                let open = near / reach;
                sum += (1.0 - open) * (1.0 - open);
            }
            sum / RAYS as f32
        })
        .collect()
}

/// Writes occlusion into a mesh's second UV channel. `values` may cover
/// more vertices than the mesh has.
pub fn write(mesh: &mut Mesh, values: &[f32]) {
    if let Some(VertexAttributeValues::Float32x2(uv)) = mesh.attribute_mut(Mesh::ATTRIBUTE_UV_1) {
        for (uv, o) in uv.iter_mut().zip(values) {
            uv[0] = uv[0].round() + SPAN * o.clamp(0.0, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::mesh::{MeshBuilder, Paint};

    fn cube_mesh(lifted: f32) -> Mesh {
        let mut b = MeshBuilder::new();
        b.block(
            Vec3::new(-1.0, lifted, -1.0),
            Vec3::new(1.0, lifted + 2.0, 1.0),
            Paint::HULL,
        );
        b.build()
    }

    #[test]
    fn a_convex_shape_in_the_open_is_unoccluded() {
        let o = occlusion(&cube_mesh(0.0), false);
        assert!(!o.is_empty());
        assert!(o.iter().all(|&v| v < 1e-3), "{o:?}");
    }

    #[test]
    fn the_ground_darkens_the_feet_and_not_the_top() {
        let mesh = cube_mesh(0.0);
        let o = occlusion(&mesh, true);
        let at = vectors(&mesh, Mesh::ATTRIBUTE_POSITION).unwrap();
        let normals = vectors(&mesh, Mesh::ATTRIBUTE_NORMAL).unwrap();
        for ((p, n), o) in at.iter().zip(&normals).zip(&o) {
            if n.y > 0.5 {
                assert!(*o < 1e-3, "top {o}");
            } else if n.y.abs() < 0.5 && p.y < 0.5 {
                assert!(*o > 0.2, "foot {o}");
            }
        }
    }

    #[test]
    fn a_corner_is_darker_than_an_edge() {
        // An L: a wall on a slab. The slab next to the wall is occluded.
        let mut b = MeshBuilder::new();
        b.block(
            Vec3::new(-4.0, 0.0, -4.0),
            Vec3::new(4.0, 1.0, 4.0),
            Paint::HULL,
        );
        b.block(
            Vec3::new(-4.0, 1.0, -4.0),
            Vec3::new(-3.0, 6.0, 4.0),
            Paint::HULL,
        );
        let mesh = b.build();
        let o = occlusion(&mesh, false);
        let at = vectors(&mesh, Mesh::ATTRIBUTE_POSITION).unwrap();
        let normals = vectors(&mesh, Mesh::ATTRIBUTE_NORMAL).unwrap();
        let slab = |x: f32| {
            at.iter()
                .zip(&normals)
                .zip(&o)
                .filter(|((p, n), _)| n.y > 0.9 && p.y == 1.0 && p.x == x)
                .map(|(_, &o)| o)
                .fold(0.0, f32::max)
        };
        assert!(slab(-4.0) > slab(4.0) + 0.1);
    }

    #[test]
    fn occlusion_leaves_the_layer_readable() {
        let mut mesh = cube_mesh(0.0);
        let layers = |m: &Mesh| match m.attribute(Mesh::ATTRIBUTE_UV_1) {
            Some(VertexAttributeValues::Float32x2(v)) => {
                v.iter().map(|u| (u[0] + 0.5) as i32).collect::<Vec<_>>()
            }
            _ => panic!("uv_b"),
        };
        let before = layers(&mesh);
        write(&mut mesh, &vec![1.0; 100]);
        assert_eq!(layers(&mesh), before);
        // Twice over, the same.
        let once = mesh.clone();
        write(&mut mesh, &vec![1.0; 100]);
        assert_eq!(
            mesh.attribute(Mesh::ATTRIBUTE_UV_1),
            once.attribute(Mesh::ATTRIBUTE_UV_1)
        );
    }
}
