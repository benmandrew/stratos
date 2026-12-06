//! A builder for hard-edged, low-poly meshes made of parametric parts.
//!
//! Every part is a *prism*: a convex profile in its local XY plane,
//! extruded along local Z, optionally tapered towards its far end. Boxes,
//! wedges, cylinders, cones and frustums are all prisms. Each face gets its own vertices, so edges stay
//! hard.
//!
//! UVs are box-projected in the mesh's own frame, in metres times the
//! paint's scale, so panel lines run on across faces and parts. A second
//! UV channel carries the paint's texture layer and glow, and the vertex
//! colour carries its shade. Tangents follow the U direction, for normal
//! mapping.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

/// The texture layers of the generated atlas, as the shader indexes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Layer {
    /// Large hull plates with panel lines, rivets and wear.
    Plate = 0,
    /// Small panels and vent grilles.
    Detail = 1,
    /// Plates with a team-colour band across them.
    Stripe = 2,
    /// Team colour all over, with panel lines.
    Trim = 3,
    /// Track links and ribbed grilles.
    Tread = 4,
    /// Plain and bright, for lights and glass, in team colour.
    Glow = 5,
}

/// Number of [`Layer`]s.
pub const LAYERS: u32 = 6;

/// How a part is painted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Paint {
    pub layer: Layer,
    /// Linear RGB multiplier for the texture.
    pub shade: [f32; 3],
    /// Emission in team colour, 0 for none.
    pub glow: f32,
    /// Texture tiles per metre.
    pub scale: f32,
}

/// Linear value of an sRGB grey level.
const fn grey(linear: f32) -> [f32; 3] {
    [linear, linear, linear * 1.04]
}

impl Paint {
    const fn new(layer: Layer, shade: [f32; 3]) -> Self {
        Self {
            layer,
            shade,
            glow: 0.0,
            scale: 0.2,
        }
    }

    /// Light hull metal.
    pub const HULL: Self = Self::new(Layer::Plate, grey(0.15));
    /// Mid-grey panels and vents.
    pub const DETAIL: Self = Self::new(Layer::Detail, grey(0.09));
    /// Dark gunmetal for barrels, joints and undersides.
    pub const DARK: Self = Self::new(Layer::Plate, grey(0.03));
    /// Hull plates with a team band.
    pub const STRIPE: Self = Self::new(Layer::Stripe, grey(0.15));
    /// Team colour all over.
    pub const TRIM: Self = Self::new(Layer::Trim, grey(1.0));
    /// Tracks and wheels.
    pub const TREAD: Self = Self::new(Layer::Tread, grey(0.025));
    /// Lights and sensor glass, glowing in team colour.
    pub const LIGHT: Self = Self {
        glow: 2.5,
        ..Self::new(Layer::Glow, grey(1.0))
    };
    /// Cockpit and window glass, dark with a faint glow.
    pub const GLASS: Self = Self {
        glow: 0.15,
        ..Self::new(Layer::Glow, [0.02, 0.03, 0.04])
    };

    /// The same paint with a different texture scale, in tiles per metre.
    pub const fn scaled(self, scale: f32) -> Self {
        Self { scale, ..self }
    }

    /// The same paint, its shade multiplied by `f`.
    pub const fn shaded(self, f: f32) -> Self {
        Self {
            shade: [self.shade[0] * f, self.shade[1] * f, self.shade[2] * f],
            ..self
        }
    }
}

/// A prism: `profile`, convex, in the local XY plane, extruded along local
/// Z from `z0` to `z1`. Either winding works.
#[derive(Clone, Debug)]
pub struct Prism<'a> {
    pub profile: &'a [Vec2],
    pub z0: f32,
    pub z1: f32,
    /// Scale of the profile at `z1` relative to `z0`, about the local Z
    /// axis: 1 for a straight prism, 0 for a cone or pyramid.
    pub taper: f32,
}

/// A mesh under construction.
#[derive(Default)]
pub struct MeshBuilder {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    uv_b: Vec<[f32; 2]>,
    tangents: Vec<[f32; 4]>,
    colours: Vec<[f32; 4]>,
    indices: Vec<u32>,
    /// Each prism's bounding box, for the low-detail mesh.
    parts: Vec<Part>,
}

/// A box round one part: `size`, centred on the origin before `xf`.
#[derive(Clone, Copy, Debug)]
struct Part {
    xf: Transform,
    size: Vec3,
    paint: Paint,
}

impl Part {
    /// Half the box's surface area, by which parts are ranked.
    fn area(&self) -> f32 {
        let s = self.size * self.xf.scale;
        s.x * s.y + s.y * s.z + s.z * s.x
    }
}

/// The rotation that takes local +Z to +X.
pub fn z_to_x() -> Quat {
    Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)
}

/// The rotation that takes local +Z to +Y.
pub fn z_to_y() -> Quat {
    Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)
}

/// A regular polygon of `sides` round the origin, counter-clockwise,
/// starting on +X rotated by half a side so a square has flat sides.
pub fn polygon(radius: f32, sides: u32) -> Vec<Vec2> {
    let step = std::f32::consts::TAU / sides as f32;
    (0..sides)
        .map(|k| {
            let a = (k as f32 + 0.5) * step;
            Vec2::new(a.cos(), a.sin()) * radius
        })
        .collect()
}

/// A `w` × `h` rectangle round the origin, counter-clockwise.
pub fn rect(w: f32, h: f32) -> Vec<Vec2> {
    let (x, y) = (w * 0.5, h * 0.5);
    vec![
        Vec2::new(-x, -y),
        Vec2::new(x, -y),
        Vec2::new(x, y),
        Vec2::new(-x, y),
    ]
}

impl MeshBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    /// Adds a convex polygon, counter-clockwise seen from its front. With
    /// `normals`, each vertex takes its own normal; otherwise the face's.
    pub fn face(&mut self, verts: &[Vec3], normals: Option<&[Vec3]>, paint: Paint) {
        debug_assert!(verts.len() >= 3);
        // Newell's method, robust for slightly non-planar faces.
        let mut n = Vec3::ZERO;
        for (k, &a) in verts.iter().enumerate() {
            let b = verts[(k + 1) % verts.len()];
            n += Vec3::new(
                (a.y - b.y) * (a.z + b.z),
                (a.z - b.z) * (a.x + b.x),
                (a.x - b.x) * (a.y + b.y),
            );
        }
        let Some(n) = n.try_normalize() else {
            // Degenerate, such as the tip of a cone.
            return;
        };
        // Box projection: drop the dominant axis of the face normal.
        let a = n.abs();
        let (u_dir, v_dir) = if a.x >= a.y && a.x >= a.z {
            (Vec3::Z * -n.x.signum(), Vec3::Y)
        } else if a.y >= a.z {
            (Vec3::X, Vec3::Z * -n.y.signum())
        } else {
            (Vec3::X * n.z.signum(), Vec3::Y)
        };
        let base = self.positions.len() as u32;
        for (k, &p) in verts.iter().enumerate() {
            let vn = normals.map_or(n, |ns| ns[k]);
            let t = (u_dir - vn * vn.dot(u_dir)).normalize_or(u_dir);
            let w = if vn.cross(t).dot(v_dir) >= 0.0 {
                1.0
            } else {
                -1.0
            };
            self.positions.push(p.to_array());
            self.normals.push(vn.to_array());
            self.uvs
                .push([p.dot(u_dir) * paint.scale, -p.dot(v_dir) * paint.scale]);
            self.uv_b.push([f32::from(paint.layer as u8), paint.glow]);
            self.tangents.push([t.x, t.y, t.z, w]);
            let [r, g, b] = paint.shade;
            self.colours.push([r, g, b, 1.0]);
        }
        for k in 1..verts.len() as u32 - 1 {
            self.indices
                .extend_from_slice(&[base, base + k, base + k + 1]);
        }
    }

    /// Adds a prism, placed by `xf`, which must not mirror.
    pub fn prism(&mut self, xf: Transform, p: &Prism, paint: Paint) {
        debug_assert!(xf.scale.min_element() > 0.0, "mirroring transform");
        // Accept either winding: reverse a clockwise profile.
        let area: f32 = (0..p.profile.len())
            .map(|i| p.profile[i].perp_dot(p.profile[(i + 1) % p.profile.len()]))
            .sum();
        if area < 0.0 {
            let rev: Vec<Vec2> = p.profile.iter().rev().copied().collect();
            return self.prism(
                xf,
                &Prism {
                    profile: &rev,
                    ..p.clone()
                },
                paint,
            );
        }
        let (lo, hi) = p.profile.iter().fold(
            (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY)),
            |(lo, hi), &v| (lo.min(v), hi.max(v)),
        );
        let (lo, hi) = (lo * p.taper.max(1.0), hi * p.taper.max(1.0));
        let centre = Vec3::new(
            (lo.x + hi.x) * 0.5,
            (lo.y + hi.y) * 0.5,
            (p.z0 + p.z1) * 0.5,
        );
        self.parts.push(Part {
            xf: xf * Transform::from_translation(centre),
            size: Vec3::new(hi.x - lo.x, hi.y - lo.y, p.z1 - p.z0),
            paint,
        });
        let n = p.profile.len();
        let far: Vec<Vec2> = p.profile.iter().map(|&v| v * p.taper).collect();
        let near = p.profile;
        let world = |v: Vec2, z: f32| xf.transform_point(Vec3::new(v.x, v.y, z));
        // Side quads from the near ring to the far one.
        for i in 0..n {
            let j = (i + 1) % n;
            let quad = [
                world(near[i], p.z0),
                world(near[j], p.z0),
                world(far[j], p.z1),
                world(far[i], p.z1),
            ];
            if (far[i] - far[j]).length_squared() < 1e-8 {
                // A cone's tip: a triangle.
                self.face(&quad[..3], None, paint);
            } else {
                self.face(&quad, None, paint);
            }
        }
        // Caps: the near one faces -Z, the far one +Z.
        let cap: Vec<Vec3> = near.iter().rev().map(|&v| world(v, p.z0)).collect();
        self.face(&cap, None, paint);
        if p.taper > 1e-3 {
            let cap: Vec<Vec3> = far.iter().map(|&v| world(v, p.z1)).collect();
            self.face(&cap, None, paint);
        }
    }

    /// A box of `size`, centred on the origin before `xf`.
    pub fn cuboid(&mut self, xf: Transform, size: Vec3, paint: Paint) {
        let profile = rect(size.x, size.y);
        self.prism(
            xf,
            &Prism {
                profile: &profile,
                z0: -size.z * 0.5,
                z1: size.z * 0.5,
                taper: 1.0,
            },
            paint,
        );
    }

    /// A box from `lo` to `hi` in the builder's frame.
    pub fn block(&mut self, lo: Vec3, hi: Vec3, paint: Paint) {
        let xf = Transform::from_translation((lo + hi) * 0.5);
        self.cuboid(xf, hi - lo, paint);
    }

    /// A cylinder of `sides` along local Z, from `z0` to `z1`, tapering to
    /// `taper` of its radius. Sides are capped at 6.
    #[allow(clippy::too_many_arguments)]
    pub fn cylinder(
        &mut self,
        xf: Transform,
        radius: f32,
        z0: f32,
        z1: f32,
        taper: f32,
        sides: u32,
        paint: Paint,
    ) {
        let profile = polygon(radius, sides.min(6));
        self.prism(
            xf,
            &Prism {
                profile: &profile,
                z0,
                z1,
                taper,
            },
            paint,
        );
    }

    /// A barrel of `radius` from `from` to `to`, with 6 sides.
    pub fn barrel(&mut self, from: Vec3, to: Vec3, radius: f32, paint: Paint) {
        let d = to - from;
        let len = d.length();
        if len < 1e-4 {
            return;
        }
        let xf = Transform::from_translation(from)
            .with_rotation(Quat::from_rotation_arc(Vec3::Z, d / len));
        self.cylinder(xf, radius, 0.0, len, 1.0, 8, paint);
    }

    /// A wedge: the side profile `profile` (in X and Y, counter-clockwise
    /// seen from +Z) extruded across `width` in Z.
    pub fn wedge(&mut self, xf: Transform, profile: &[Vec2], width: f32, paint: Paint) {
        self.prism(
            xf,
            &Prism {
                profile,
                z0: -width * 0.5,
                z1: width * 0.5,
                taper: 1.0,
            },
            paint,
        );
    }

    /// Appends another builder's geometry, placed by `xf`.
    pub fn merge(&mut self, other: &MeshBuilder, xf: Transform) {
        let base = self.positions.len() as u32;
        for k in 0..other.positions.len() {
            let p = xf.transform_point(Vec3::from(other.positions[k]));
            let n = (xf.rotation * Vec3::from(other.normals[k])).normalize_or_zero();
            let [tx, ty, tz, w] = other.tangents[k];
            let t = xf.rotation * Vec3::new(tx, ty, tz);
            self.positions.push(p.to_array());
            self.normals.push(n.to_array());
            // UVs stay as projected in the other builder's frame.
            self.uvs.push(other.uvs[k]);
            self.uv_b.push(other.uv_b[k]);
            self.tangents.push([t.x, t.y, t.z, w]);
            self.colours.push(other.colours[k]);
        }
        self.indices.extend(other.indices.iter().map(|&i| i + base));
        self.parts.extend(other.parts.iter().map(|part| Part {
            xf: xf * part.xf,
            ..*part
        }));
    }

    /// A low-detail copy: plain boxes round the `max_parts` parts with
    /// the most surface, 24 vertices each.
    pub fn low_detail(&self, max_parts: usize) -> MeshBuilder {
        let mut parts = self.parts.clone();
        parts.sort_by(|a, b| b.area().total_cmp(&a.area()));
        let mut b = MeshBuilder::new();
        for part in parts.iter().take(max_parts) {
            b.cuboid(part.xf, part.size.max(Vec3::splat(0.05)), part.paint);
        }
        b
    }

    /// The axis-aligned bounds of everything added, as (min, max).
    #[cfg(test)]
    pub fn bounds(&self) -> (Vec3, Vec3) {
        self.positions.iter().fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(lo, hi), &p| (lo.min(Vec3::from(p)), hi.max(Vec3::from(p))),
        )
    }

    pub fn build(self) -> Mesh {
        Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_1, self.uv_b)
        .with_inserted_attribute(Mesh::ATTRIBUTE_TANGENT, self.tangents)
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, self.colours)
        .with_inserted_indices(Indices::U32(self.indices))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::mesh::VertexAttributeValues;

    fn attr(m: &Mesh, a: bevy::mesh::MeshVertexAttribute) -> &VertexAttributeValues {
        m.attribute(a).expect("attribute present")
    }

    fn f3(v: &VertexAttributeValues) -> Vec<Vec3> {
        match v {
            VertexAttributeValues::Float32x3(v) => v.iter().map(|&a| Vec3::from(a)).collect(),
            _ => panic!("not Float32x3"),
        }
    }

    /// Every triangle of a closed convex part faces away from its centre,
    /// and each face normal agrees with its vertex normals.
    fn check_outward(b: MeshBuilder, centre: Vec3) {
        let m = b.build();
        let pos = f3(attr(&m, Mesh::ATTRIBUTE_POSITION));
        let nrm = f3(attr(&m, Mesh::ATTRIBUTE_NORMAL));
        let Some(Indices::U32(idx)) = m.indices() else {
            panic!("u32 indices")
        };
        assert!(idx.iter().all(|&i| (i as usize) < pos.len()));
        for t in idx.chunks(3) {
            let [a, b, c] = [pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]];
            let n = (b - a).cross(c - a);
            if n.length() < 1e-6 {
                continue;
            }
            let mid = (a + b + c) / 3.0;
            assert!(n.dot(mid - centre) > 0.0, "triangle {t:?} faces inward");
            for &i in t {
                assert!(nrm[i as usize].dot(n) > 0.0, "vertex normal disagrees");
                assert!((nrm[i as usize].length() - 1.0).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn box_faces_outward() {
        let mut b = MeshBuilder::new();
        b.cuboid(Transform::default(), Vec3::new(4.0, 2.0, 3.0), Paint::HULL);
        let (lo, hi) = b.bounds();
        assert!((lo - Vec3::new(-2.0, -1.0, -1.5)).length() < 1e-5);
        assert!((hi - Vec3::new(2.0, 1.0, 1.5)).length() < 1e-5);
        check_outward(b, Vec3::ZERO);
    }

    #[test]
    fn rotated_cylinder_and_cone_face_outward() {
        let mut b = MeshBuilder::new();
        let xf = Transform::from_rotation(z_to_x() * Quat::from_rotation_z(0.3));
        b.cylinder(xf, 1.0, -2.0, 2.0, 1.0, 12, Paint::DARK);
        check_outward(b, Vec3::ZERO);
        let mut b = MeshBuilder::new();
        b.cylinder(
            Transform::from_rotation(z_to_y()),
            1.0,
            0.0,
            2.0,
            0.0,
            6,
            Paint::DARK,
        );
        check_outward(b, Vec3::new(0.0, 0.5, 0.0));
    }

    #[test]
    fn wedge_faces_outward() {
        let mut b = MeshBuilder::new();
        let side = [
            Vec2::new(-2.0, 0.0),
            Vec2::new(2.0, 0.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(-2.0, 1.0),
        ];
        b.wedge(Transform::default(), &side, 2.0, Paint::HULL);
        check_outward(b, Vec3::new(-0.2, 0.5, 0.0));
    }

    #[test]
    fn uvs_tangents_and_layers_are_consistent() {
        let mut b = MeshBuilder::new();
        b.cuboid(
            Transform::default(),
            Vec3::splat(4.0),
            Paint::STRIPE.scaled(0.5),
        );
        let m = b.build();
        let VertexAttributeValues::Float32x2(uv) = attr(&m, Mesh::ATTRIBUTE_UV_0) else {
            panic!()
        };
        // A 4 m face at 0.5 tiles per metre spans 2 tiles.
        let (lo, hi) = uv.iter().fold((f32::MAX, f32::MIN), |(lo, hi), u| {
            (lo.min(u[0]), hi.max(u[0]))
        });
        assert!((hi - lo - 2.0).abs() < 1e-4);
        let VertexAttributeValues::Float32x2(lb) = attr(&m, Mesh::ATTRIBUTE_UV_1) else {
            panic!()
        };
        assert!(lb.iter().all(|l| l[0] == Layer::Stripe as u8 as f32));
        let VertexAttributeValues::Float32x4(t) = attr(&m, Mesh::ATTRIBUTE_TANGENT) else {
            panic!()
        };
        let n = f3(attr(&m, Mesh::ATTRIBUTE_NORMAL));
        for (t, n) in t.iter().zip(&n) {
            let tv = Vec3::new(t[0], t[1], t[2]);
            assert!((tv.length() - 1.0).abs() < 1e-4);
            assert!(tv.dot(*n).abs() < 1e-4, "tangent not in the face plane");
            assert!(t[3] == 1.0 || t[3] == -1.0);
        }
    }

    #[test]
    fn merge_offsets_indices() {
        let mut a = MeshBuilder::new();
        a.cuboid(Transform::default(), Vec3::ONE, Paint::HULL);
        let mut b = MeshBuilder::new();
        b.cuboid(Transform::default(), Vec3::ONE, Paint::HULL);
        let n = a.vertex_count();
        a.merge(&b, Transform::from_xyz(5.0, 0.0, 0.0));
        assert_eq!(a.vertex_count(), 2 * n);
        let (lo, hi) = a.bounds();
        assert!(lo.x < -0.49 && hi.x > 5.49);
        check_outward_pair(a);
    }

    fn check_outward_pair(b: MeshBuilder) {
        let m = b.build();
        let pos = f3(attr(&m, Mesh::ATTRIBUTE_POSITION));
        let Some(Indices::U32(idx)) = m.indices() else {
            panic!()
        };
        assert!(idx.iter().all(|&i| (i as usize) < pos.len()));
        assert_eq!(idx.len() % 3, 0);
    }

    #[test]
    fn low_detail_keeps_the_largest_parts_as_boxes() {
        let mut b = MeshBuilder::new();
        b.block(Vec3::ZERO, Vec3::new(4.0, 2.0, 3.0), Paint::HULL);
        b.cylinder(
            Transform::from_xyz(0.0, 3.0, 0.0),
            0.2,
            0.0,
            1.0,
            1.0,
            8,
            Paint::DETAIL,
        );
        let mut part = MeshBuilder::new();
        part.block(Vec3::ZERO, Vec3::splat(1.0), Paint::TRIM);
        b.merge(&part, Transform::from_xyz(10.0, 0.0, 0.0));
        let one = b.low_detail(1);
        assert_eq!(one.vertex_count(), 24);
        // The largest part's box is the block itself.
        let (lo, hi) = one.bounds();
        assert!(lo.abs_diff_eq(Vec3::ZERO, 1e-4) && hi.abs_diff_eq(Vec3::new(4.0, 2.0, 3.0), 1e-4));
        let all = b.low_detail(10);
        assert_eq!(all.vertex_count(), 3 * 24);
        // The merged part keeps its placement.
        assert!(all.bounds().1.x > 10.9);
    }
}
