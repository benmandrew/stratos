//! A builder for low-poly meshes made of parametric parts.
//!
//! There are two kinds of part. A *prism* is a convex profile in its local
//! XY plane, extruded along local Z, optionally tapered towards its far
//! end: boxes, wedges, cylinders, cones and frustums. Each face gets its
//! own vertices, so edges stay hard. A *loft* is a smooth skin over a row
//! of rings, which may be concave and may bend: shells, domes and tubes.
//!
//! A part can belong to a joint, which moves it: see [`super::rig`].
//!
//! UVs are box-projected in the mesh's own frame, in metres times the
//! paint's scale, so panel lines run on across faces and parts. A second
//! UV channel carries the paint's texture layer and glow, and the vertex
//! colour carries its shade. Tangents follow the U direction, for normal
//! mapping.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, MeshVertexAttribute, PrimitiveTopology, VertexFormat};
use bevy::prelude::*;

use super::rig::{Joint, Part as RigPart, Rig};

/// Each vertex's joint and [`RigPart`], as the instance shader reads them.
pub const ATTRIBUTE_RIG: MeshVertexAttribute =
    MeshVertexAttribute::new("Vertex_Rig", 0x5354_5241, VertexFormat::Float32x2);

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
    /// Raised armour plates with cut corners and bolts between them.
    Armour = 6,
    /// Smooth panels with a thin square grid of seams.
    Panel = 7,
}

/// Number of [`Layer`]s.
pub const LAYERS: u32 = 8;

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

    /// Brood armour: near black, with a bronze tint.
    pub const BRONZE: Self = Self::new(Layer::Armour, [0.026, 0.017, 0.01]);
    /// Brood frames, limbs and tools: darker and plain.
    pub const IRON: Self = Self::new(Layer::Plate, [0.016, 0.0145, 0.014]);
    /// Bare metal, for rams, axles and cutting edges.
    pub const STEEL: Self = Self::new(Layer::Plate, [0.075, 0.066, 0.056]);

    /// Lattice panels: a warm off-white.
    pub const PALE: Self = Self::new(Layer::Panel, [0.6, 0.57, 0.5]);
    /// Lattice frames, wheels and rails: a cool mid grey, unworn.
    pub const FRAME: Self = Self::new(Layer::Panel, [0.12, 0.125, 0.13]);

    /// The same paint, emitting `glow` times the team colour.
    pub const fn glowing(self, glow: f32) -> Self {
        Self { glow, ..self }
    }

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
    /// Each part's bounding box, for the low-detail mesh.
    parts: Vec<Part>,
    rigs: Vec<[f32; 2]>,
    /// The joint and part that faces are added to.
    on: [f32; 2],
    /// The joints, and how they move.
    pub rig: Rig,
}

/// A box round one part: `size`, centred on the origin before `xf`. A
/// loft brings a coarse copy of itself, drawn in place of the box.
#[derive(Clone)]
struct Part {
    xf: Transform,
    size: Vec3,
    paint: Paint,
    coarse: Option<std::sync::Arc<MeshBuilder>>,
}

/// Rings and points round each ring that a loft's coarse copy keeps.
const COARSE_RINGS: usize = 4;
const COARSE_SIDES: usize = 6;

impl Part {
    /// How much the part shows from afar: its surface, with lights, which
    /// tell whose it is, counted for more. Parts are ranked by it.
    fn weight(&self) -> f32 {
        self.area() * if self.paint.glow > 0.0 { 4.0 } else { 1.0 }
    }

    /// Half the box's surface area.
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

    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    /// Adds a joint, for [`Self::attach`].
    pub fn joint(&mut self, joint: Joint) -> usize {
        self.rig.joints.push(joint);
        self.rig.joints.len() - 1
    }

    /// Adds later faces to `part` of `joint`, until the next call.
    pub fn attach(&mut self, joint: usize, part: RigPart) {
        self.on = [joint as f32, f32::from(part as u8)];
    }

    /// Fixes everything added so far to the body, as it stands.
    pub fn freeze(&mut self) {
        self.rigs.fill([0.0; 2]);
        self.rig = Rig::default();
        self.detach();
    }

    /// Adds later faces to the body.
    pub fn detach(&mut self) {
        self.on = [0.0; 2];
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
            self.rigs.push(self.on);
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
            coarse: None,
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

    /// Adds a smooth skin over `rings`, each a closed row of the same
    /// number of points, all wound the same way. A ring may shrink to a
    /// point, which closes the end; an open end gets no cap. U runs along
    /// the loft and V round it, a whole number of tiles.
    pub fn loft(&mut self, rings: &[Vec<Vec3>], paint: Paint) {
        self.skin(rings, paint);
        let (lo, hi) = rings.iter().flatten().fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(lo, hi), &p| (lo.min(p), hi.max(p)),
        );
        let every = |n: usize, keep: usize| -> Vec<usize> {
            let keep = keep.min(n);
            (0..keep).map(|k| k * (n - 1) / (keep - 1).max(1)).collect()
        };
        let sides = rings[0].len();
        let keep = COARSE_SIDES.min(sides);
        // An open end is capped, so the copy never shows its inside. A
        // shell open at one end gives up a ring for it; a girder or an
        // arch, open at both, needs them all to keep its bend.
        let open = |ring: &Vec<Vec3>| ring.iter().any(|p| p.distance(ring[0]) > 1e-3);
        let one_end = open(&rings[0]) != open(&rings[rings.len() - 1]);
        let count = COARSE_RINGS - usize::from(one_end);
        let coarse_rings: Vec<Vec<Vec3>> = every(rings.len(), count)
            .into_iter()
            .map(|i| (0..keep).map(|k| rings[i][k * sides / keep]).collect())
            .collect();
        let mut coarse = MeshBuilder::new();
        coarse.skin(&coarse_rings, paint);
        let centre = |ring: &Vec<Vec3>| ring.iter().sum::<Vec3>() / ring.len() as f32;
        let last = coarse_rings.len() - 1;
        for (end, next) in [(0, 1), (last, last - 1)] {
            let (end, next) = (&coarse_rings[end], &coarse_rings[next]);
            if open(end) {
                coarse.face_outward(end, centre(end) - centre(next), paint);
            }
        }
        self.parts.push(Part {
            xf: Transform::default(),
            size: hi - lo,
            paint,
            coarse: Some(std::sync::Arc::new(coarse)),
        });
    }

    /// Adds a box to the low-detail mesh alone.
    pub fn coarse_box(&mut self, lo: Vec3, hi: Vec3, paint: Paint) {
        self.parts.push(Part {
            xf: Transform::from_translation((lo + hi) * 0.5),
            size: hi - lo,
            paint,
            coarse: None,
        });
    }

    /// The vertices and triangles of [`Self::loft`].
    fn skin(&mut self, rings: &[Vec<Vec3>], paint: Paint) {
        let (rows, n) = (rings.len(), rings[0].len());
        assert!(rows >= 2 && n >= 3 && rings.iter().all(|r| r.len() == n));
        let centres: Vec<Vec3> = rings
            .iter()
            .map(|r| r.iter().sum::<Vec3>() / n as f32)
            .collect();
        let at = |i: usize, k: usize| rings[i][k % n];
        let along = |i: usize, k: usize| at((i + 1).min(rows - 1), k) - at(i.saturating_sub(1), k);
        // Normals from both grid directions. Where a ring is a point, they
        // follow the loft's own direction there.
        let mut out = 0.0;
        let mut normals = vec![[Vec3::ZERO; 2]; rows * n];
        for i in 0..rows {
            for k in 0..n {
                let around = at(i, k + 1) - at(i, k + n - 1);
                let normal = around.cross(along(i, k)).normalize_or_zero();
                out += normal.dot(at(i, k) - centres[i]);
                normals[i * n + k] = [normal, around];
            }
        }
        let sign = if out >= 0.0 { 1.0 } else { -1.0 };
        let round = rings
            .iter()
            .map(|r| (0..n).map(|k| r[k].distance(r[(k + 1) % n])).sum::<f32>())
            .fold(0.0, f32::max);
        let tiles = (round * paint.scale).round().max(1.0);
        let base = self.positions.len() as u32;
        let mut length = 0.0;
        for i in 0..rows {
            if i > 0 {
                length += centres[i].distance(centres[i - 1]);
            }
            for k in 0..=n {
                let p = at(i, k);
                let [normal, around] = normals[i * n + k % n];
                let normal = if normal == Vec3::ZERO {
                    let j = if i == 0 { 1 } else { i - 1 };
                    (centres[i] - centres[j]).normalize_or(Vec3::Y)
                } else {
                    normal * sign
                };
                let t = along(i, k);
                let t = (t - normal * normal.dot(t)).normalize_or(normal.any_orthonormal_vector());
                // The bitangent runs against V.
                let w = if normal.cross(t).dot(around) > 0.0 {
                    -1.0
                } else {
                    1.0
                };
                self.positions.push(p.to_array());
                self.normals.push(normal.to_array());
                self.uvs
                    .push([length * paint.scale, k as f32 / n as f32 * tiles]);
                self.uv_b.push([f32::from(paint.layer as u8), paint.glow]);
                self.tangents.push([t.x, t.y, t.z, w]);
                let [r, g, b] = paint.shade;
                self.colours.push([r, g, b, 1.0]);
                self.rigs.push(self.on);
            }
        }
        let row = n as u32 + 1;
        for i in 0..rows - 1 {
            for k in 0..n {
                let a = base + i as u32 * row + k as u32;
                let (b, c, d) = (a + 1, a + row + 1, a + row);
                let mut tri = |a: u32, b: u32, c: u32| {
                    let p = |i: u32| Vec3::from(self.positions[i as usize]);
                    if (p(b) - p(a)).cross(p(c) - p(a)).length_squared() < 1e-12 {
                        return;
                    }
                    if sign > 0.0 {
                        self.indices.extend_from_slice(&[a, b, c]);
                    } else {
                        self.indices.extend_from_slice(&[a, c, b]);
                    }
                };
                tri(a, b, c);
                tri(a, c, d);
            }
        }
    }

    /// A box from `lo` to `hi` with its edges rounded by `radius`.
    pub fn module(&mut self, lo: Vec3, hi: Vec3, radius: f32, paint: Paint) {
        let (centre, half) = ((lo + hi) * 0.5, (hi - lo) * 0.5);
        let radius = radius.min(half.min_element() * 0.95);
        // A rounded rectangle in Y and Z, drawn in by `inset` all round.
        let ring = |x: f32, inset: f32| -> Vec<Vec3> {
            let (h, w) = (half.y - radius, half.z - radius);
            let r = radius - inset;
            [(h, w), (h, -w), (-h, -w), (-h, w)]
                .into_iter()
                .enumerate()
                .flat_map(|(k, (y, z))| {
                    (0..3).map(move |i| {
                        // A quarter turn round each corner, in three points.
                        let a = (k as f32 + 0.5 * i as f32) * std::f32::consts::FRAC_PI_2;
                        Vec3::new(x, y + r * a.sin(), z + r * a.cos())
                    })
                })
                .map(|p| p + Vec3::new(0.0, centre.y, centre.z))
                .collect()
        };
        let cut = radius * 0.7;
        let (x0, x1) = (lo.x, hi.x);
        self.skin(
            &[
                ring(x0, cut),
                ring(x0 + radius * 0.35, cut * 0.35),
                ring(x0 + radius, 0.0),
                ring(x1 - radius, 0.0),
                ring(x1 - radius * 0.35, cut * 0.35),
                ring(x1, cut),
            ],
            paint,
        );
        self.face_outward(&ring(x0, cut), -Vec3::X, paint);
        self.face_outward(&ring(x1, cut), Vec3::X, paint);
        self.coarse_box(lo, hi, paint);
    }

    /// A hard-edged hull through `rings`, each a closed convex row of the
    /// same number of points, with flat faces between them. `caps` closes
    /// the first and last ring. From afar it is its bounding box.
    pub fn hull(&mut self, rings: &[Vec<Vec3>], caps: [bool; 2], paint: Paint) {
        let centre = |ring: &[Vec3]| ring.iter().sum::<Vec3>() / ring.len() as f32;
        for pair in rings.windows(2) {
            let (p, q) = (&pair[0], &pair[1]);
            let middle = (centre(p) + centre(q)) * 0.5;
            for i in 0..p.len() {
                let j = (i + 1) % p.len();
                let quad = [p[i], p[j], q[j], q[i]];
                self.face_outward(&quad, centre(&quad) - middle, paint);
            }
        }
        let last = rings.len() - 1;
        for (cap, end, other) in [(caps[0], 0, last), (caps[1], last, 0)] {
            if cap {
                let out = centre(&rings[end]) - centre(&rings[other]);
                self.face_outward(&rings[end], out, paint);
            }
        }
        let (lo, hi) = rings.iter().flatten().fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(lo, hi), &p| (lo.min(p), hi.max(p)),
        );
        self.coarse_box(lo, hi, paint);
    }

    /// A straight beam from `from` to `to`, `size` wide and high at the
    /// start and `taper` of that at the end, its top kept upward.
    pub fn beam(&mut self, from: Vec3, to: Vec3, size: Vec2, taper: f32, paint: Paint) {
        let d = to - from;
        let along = d.normalize();
        let up = (Vec3::Y - along * along.y).normalize_or(Vec3::X);
        let turn = Quat::from_mat3(&Mat3::from_cols(up.cross(along), up, along));
        self.prism(
            Transform::from_translation(from).with_rotation(turn),
            &Prism {
                profile: &rect(size.x, size.y),
                z0: 0.0,
                z1: d.length(),
                taper,
            },
            paint,
        );
    }

    /// Adds a flat convex polygon facing `out`, whichever way it winds.
    pub fn face_outward(&mut self, verts: &[Vec3], out: Vec3, paint: Paint) {
        let turn: Vec3 = (1..verts.len() - 1)
            .map(|k| (verts[k] - verts[0]).cross(verts[k + 1] - verts[0]))
            .sum();
        if turn.dot(out) >= 0.0 {
            self.face(verts, None, paint);
        } else {
            let rev: Vec<Vec3> = verts.iter().rev().copied().collect();
            self.face(&rev, None, paint);
        }
    }

    /// A smooth tube through `points`, each with its radius; a radius of 0
    /// closes the end to a tip.
    pub fn tube(&mut self, points: &[(Vec3, f32)], sides: usize, paint: Paint) {
        let n = points.len();
        let dir = |i: usize| {
            (points[(i + 1).min(n - 1)].0 - points[i.saturating_sub(1)].0).normalize_or(Vec3::X)
        };
        let mut side = dir(0).any_orthonormal_vector();
        let rings: Vec<Vec<Vec3>> = (0..n)
            .map(|i| {
                // Carry the frame along, so the tube does not twist.
                let d = dir(i);
                side = (side - d * d.dot(side)).normalize_or(d.any_orthonormal_vector());
                let up = d.cross(side);
                (0..sides)
                    .map(|k| {
                        let a = k as f32 / sides as f32 * std::f32::consts::TAU;
                        points[i].0 + (side * a.cos() + up * a.sin()) * points[i].1
                    })
                    .collect()
            })
            .collect();
        self.loft(&rings, paint);
    }

    /// A band `width` wide round the closed path `path` (in X and Y,
    /// counter-clockwise seen from +Z), centred on `z`: a track. V runs
    /// along the path, a whole number of `ribs` round it, so the texture
    /// can run without a seam. Returns its tiles per metre.
    pub fn belt(
        &mut self,
        path: &[Vec2],
        z: f32,
        width: f32,
        ribs_per_m: f32,
        paint: Paint,
    ) -> f32 {
        /// Ribs in one tile of [`Layer::Tread`].
        const RIBS: f32 = 16.0;
        let n = path.len();
        let round: f32 = (0..n).map(|k| path[k].distance(path[(k + 1) % n])).sum();
        let scale = (round * ribs_per_m).round().max(1.0) / RIBS / round;
        let base = self.positions.len() as u32;
        let mut s = 0.0;
        for k in 0..=n {
            let p = path[k % n];
            let d = (path[(k + 1) % n] - path[(k + n - 1) % n]).normalize();
            for e in [-0.5, 0.5] {
                self.positions.push([p.x, p.y, z + e * width]);
                self.normals.push([d.y, -d.x, 0.0]);
                self.uvs.push([e * width * scale, s * scale]);
                self.uv_b.push([f32::from(paint.layer as u8), paint.glow]);
                self.tangents.push([0.0, 0.0, 1.0, 1.0]);
                let [r, g, b] = paint.shade;
                self.colours.push([r, g, b, 1.0]);
                self.rigs.push(self.on);
            }
            s += p.distance(path[(k + 1) % n]);
        }
        for k in 0..n as u32 {
            let a = base + 2 * k;
            self.indices
                .extend_from_slice(&[a, a + 2, a + 3, a, a + 3, a + 1]);
        }
        scale
    }

    /// Appends another builder's geometry, placed by `xf`. Its joints, if
    /// it has any, must not be moved.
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
            let [j, part] = other.rigs[k];
            self.rigs.push([j + self.rig.joints.len() as f32, part]);
        }
        self.rig.joints.extend_from_slice(&other.rig.joints);
        self.indices.extend(other.indices.iter().map(|&i| i + base));
        self.parts.extend(other.parts.iter().map(|part| Part {
            xf: xf * part.xf,
            ..part.clone()
        }));
    }

    /// A low-detail copy of the `max_parts` parts that show most: plain
    /// boxes of 24 vertices, or a loft's coarse copy of at most 40.
    pub fn low_detail(&self, max_parts: usize) -> MeshBuilder {
        let mut parts = self.parts.clone();
        parts.sort_by(|a, b| b.weight().total_cmp(&a.weight()));
        let mut b = MeshBuilder::new();
        for part in parts.iter().take(max_parts) {
            if let Some(coarse) = &part.coarse {
                b.merge(coarse, part.xf);
                continue;
            }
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
        .with_inserted_attribute(ATTRIBUTE_RIG, self.rigs)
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

    /// A bent, capped tube with a hollow along one side.
    fn bent() -> MeshBuilder {
        let mut b = MeshBuilder::new();
        let ring = |x: f32, r: f32| -> Vec<Vec3> {
            (0..10)
                .map(|k| {
                    let a = k as f32 / 10.0 * std::f32::consts::TAU;
                    let r = if k == 7 { r * 0.6 } else { r };
                    Vec3::new(x, x * x * 0.1 + r * a.sin(), r * a.cos())
                })
                .collect()
        };
        b.loft(
            &[
                ring(0.0, 0.0),
                ring(1.0, 1.0),
                ring(2.0, 1.2),
                ring(4.0, 0.0),
            ],
            Paint::BRONZE,
        );
        b
    }

    #[test]
    fn lofts_are_smooth_closed_and_face_out() {
        let m = bent().build();
        let pos = f3(attr(&m, Mesh::ATTRIBUTE_POSITION));
        let nrm = f3(attr(&m, Mesh::ATTRIBUTE_NORMAL));
        let Some(Indices::U32(idx)) = m.indices() else {
            panic!("u32 indices")
        };
        // The signed volume is positive when triangles face outward.
        let volume: f32 = idx
            .chunks(3)
            .map(|t| {
                let [a, b, c] = [pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]];
                a.dot(b.cross(c)) / 6.0
            })
            .sum();
        assert!(volume > 1.0, "volume {volume}");
        // Each edge is shared by two triangles, once welded.
        let key = |i: u32| {
            let p = pos[i as usize] * 1e3;
            [p.x.round() as i32, p.y.round() as i32, p.z.round() as i32]
        };
        let mut edges = std::collections::HashMap::new();
        for t in idx.chunks(3) {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                let (a, b) = (key(a), key(b));
                *edges.entry((a.min(b), a.max(b))).or_insert(0) += 1;
            }
        }
        assert!(edges.values().all(|&n| n == 2), "open or doubled edges");
        for n in &nrm {
            assert!((n.length() - 1.0).abs() < 1e-3);
        }
    }

    #[test]
    fn a_loft_keeps_its_shape_far_away() {
        let b = bent();
        let far = b.low_detail(12);
        assert!(far.vertex_count() <= 28);
        let ((lo, hi), (flo, fhi)) = (b.bounds(), far.bounds());
        let size = hi - lo;
        assert!((fhi - flo).cmpge(size * 0.7).all(), "{flo} to {fhi}");
    }

    #[test]
    fn a_belt_wraps_whole_ribs() {
        let mut b = MeshBuilder::new();
        let path = polygon(1.0, 12);
        let scale = b.belt(&path, 0.0, 0.5, 2.0, Paint::TREAD);
        let last = b.uvs.last().expect("vertices")[1];
        let ribs = last * 16.0;
        assert!((ribs - ribs.round()).abs() < 1e-3, "{ribs} ribs");
        assert!(scale > 0.0);
        let Some(Indices::U32(idx)) = b.build().indices().cloned() else {
            panic!("u32 indices")
        };
        assert_eq!(idx.len(), 12 * 6);
    }

    #[test]
    fn a_module_is_a_rounded_box() {
        let mut b = MeshBuilder::new();
        let (lo, hi) = (Vec3::new(-2.0, 1.0, -1.0), Vec3::new(3.0, 2.0, 1.5));
        b.module(lo, hi, 0.3, Paint::PALE);
        let (blo, bhi) = b.bounds();
        assert!(blo.abs_diff_eq(lo, 1e-4) && bhi.abs_diff_eq(hi, 1e-4));
        check_outward(b, (lo + hi) * 0.5);
    }
}
