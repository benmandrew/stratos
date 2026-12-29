//! Particles: short-lived quads, camera-facing or lying on the ground,
//! kept in capped pools and drawn in three layers: a glowing (additive) one
//! for flashes and fire, a blended one for smoke, and one for track marks
//! on the ground, which is drawn before the others. Each layer is a single entity whose mesh is
//! rewritten from its pool, every frame or, for the slowly fading track
//! marks, every tick, so no entity is spawned or
//! despawned per effect. A full pool recycles its oldest particle.
//! Ground particles are drawn before the rest of their layer, so smoke
//! above a scorch covers it.
//! Particles are close-view only: the layers hide at strategic zoom.

use std::collections::VecDeque;

use bevy::asset::{RenderAssetUsages, embedded_asset};
use bevy::camera::visibility::NoFrustumCulling;
use bevy::image::Image;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, Extent3d, TextureDimension, TextureFormat};
use bevy::shader::ShaderRef;

use crate::camera::RtsCamera;
use crate::lighting::{EnvMaps, EnvParams};

/// The particles' material: unlit, and faded where a quad nears the
/// ground, so that smoke does not end in a hard line.
pub type SoftMaterial = ExtendedMaterial<StandardMaterial, SoftExt>;

/// The light every lit shader shares: see [`crate::lighting`].
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct SoftExt {
    #[uniform(105)]
    #[reflect(ignore)]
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

impl MaterialExtension for SoftExt {
    fn fragment_shader() -> ShaderRef {
        "embedded://client/fx/soft.wesl".into()
    }
}

/// Height over which a particle fades into the ground, in its radii.
const SOFT_RADII: f32 = 0.6;

/// Glowing particles kept at most: muzzle flashes, explosions, sparks.
pub const MAX_GLOW: usize = 4_096;
/// Smoke particles kept at most.
pub const MAX_SMOKE: usize = 6_144;
/// Puffs of tall smoke columns kept at most. They have a pool of their
/// own, so that the short-lived smoke of a battle does not push them out.
pub const MAX_COLUMN_PUFFS: usize = 1_792;
/// Lengths of track marks kept at most.
pub const MAX_TRACKS: usize = 6_144;
/// Seconds between two updates of the track marks' mesh.
const TRACKS_EVERY: f32 = 0.1;
/// Side of the generated particle textures, in pixels.
const TEXTURE_PX: u32 = 64;
/// Fewest quads a layer's mesh holds, so small changes in the particle
/// count do not resize it.
const MIN_QUADS: usize = 64;

pub struct ParticlesPlugin;

impl Plugin for ParticlesPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "soft.wesl");
        app.add_plugins(MaterialPlugin::<SoftMaterial>::default())
            .insert_resource(Particles::default())
            .add_systems(Startup, spawn_layers)
            .add_systems(PostUpdate, draw_particles);
    }
}

/// One particle. It moves from `pos` with `vel`, slowed by `drag`, grows
/// from `size[0]` to `size[1]` (radius in metres), and fades from
/// `colour[0]` to `colour[1]` over `life` seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Particle {
    pub pos: Vec3,
    pub vel: Vec3,
    /// Per second; 0 keeps the velocity.
    pub drag: f32,
    /// Downward acceleration in m/s².
    pub fall: f32,
    /// Seconds of real time.
    pub born: f32,
    pub life: f32,
    pub size: [f32; 2],
    pub colour: [LinearRgba; 2],
    /// Fraction of the life over which the particle fades in.
    pub fade_in: f32,
    /// The quad's angle on screen, in radians.
    pub spin: f32,
    /// A world direction to stretch the quad along, its length the
    /// stretch factor; zero for a round particle. A ground quad is
    /// stretched along the ground.
    pub stretch: Vec3,
    /// The ground's unit normal, for a quad that lies flat on the ground
    /// instead of facing the camera; zero for a camera-facing quad.
    pub ground: Vec3,
}

impl Default for Particle {
    fn default() -> Self {
        Self {
            pos: Vec3::ZERO,
            vel: Vec3::ZERO,
            drag: 0.0,
            fall: 0.0,
            born: 0.0,
            life: 1.0,
            size: [1.0, 1.0],
            colour: [LinearRgba::WHITE, LinearRgba::NONE],
            fade_in: 0.0,
            spin: 0.0,
            stretch: Vec3::ZERO,
            ground: Vec3::ZERO,
        }
    }
}

impl Particle {
    pub fn alive(&self, now: f32) -> bool {
        now - self.born < self.life
    }

    /// Its centre `t` seconds after it was born.
    pub fn at(&self, t: f32) -> Vec3 {
        self.pos + self.vel * (t / (1.0 + self.drag * t)) - Vec3::Y * (0.5 * self.fall * t * t)
    }

    /// Centre, radius and colour at time `now`.
    fn state(&self, now: f32) -> (Vec3, f32, LinearRgba) {
        let t = (now - self.born).max(0.0);
        let u = (t / self.life).clamp(0.0, 1.0);
        let pos = self.at(t);
        // Fast growth that slows down.
        let grow = 1.0 - (1.0 - u) * (1.0 - u);
        let r = self.size[0] + (self.size[1] - self.size[0]) * grow;
        let mut c = self.colour[0].mix(&self.colour[1], u);
        if self.fade_in > 0.0 {
            c.alpha *= (u / self.fade_in).min(1.0);
        }
        (pos, r, c)
    }
}

/// A first-in, first-out pool with a fixed capacity: when full, a new
/// item replaces the oldest.
#[derive(Clone, Debug)]
pub struct Pool<T> {
    items: VecDeque<T>,
    cap: usize,
}

impl<T> Pool<T> {
    pub fn new(cap: usize) -> Self {
        Self {
            items: VecDeque::with_capacity(cap),
            cap,
        }
    }

    /// Adds an item, dropping the oldest if the pool is full. Returns
    /// whether one was dropped.
    pub fn push(&mut self, item: T) -> bool {
        if self.cap == 0 {
            return true;
        }
        let full = self.items.len() >= self.cap;
        if full {
            self.items.pop_front();
        }
        self.items.push_back(item);
        full
    }

    /// Keeps only the items for which `keep` holds, in order.
    pub fn retain(&mut self, keep: impl FnMut(&T) -> bool) {
        self.items.retain(keep);
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.cap
    }

    /// Oldest first.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &T> {
        self.items.iter()
    }
}

/// The particle pools.
#[derive(Resource)]
pub struct Particles {
    pub glow: Pool<Particle>,
    pub smoke: Pool<Particle>,
    /// Puffs of smoke columns, drawn with the smoke.
    pub columns: Pool<Particle>,
    /// Track marks, all of them on the ground.
    pub tracks: Pool<Particle>,
}

impl Default for Particles {
    fn default() -> Self {
        Self {
            glow: Pool::new(MAX_GLOW),
            smoke: Pool::new(MAX_SMOKE),
            columns: Pool::new(MAX_COLUMN_PUFFS),
            tracks: Pool::new(MAX_TRACKS),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LayerKind {
    Glow,
    Smoke,
    Tracks,
}

/// A layer's entity: its mesh, and how many quads the mesh holds.
#[derive(Component)]
struct Layer {
    kind: LayerKind,
    mesh: Handle<Mesh>,
    quads: usize,
    /// When the mesh was last written, in seconds.
    written: f32,
}

fn spawn_layers(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<SoftMaterial>>,
    env: Res<EnvMaps>,
    mut images: ResMut<Assets<Image>>,
    mut warm: ResMut<crate::warm_up::WarmUp>,
) {
    // The bias sorts track marks before the other layers, which cover them.
    for (kind, texture, alpha_mode, depth_bias) in [
        (LayerKind::Glow, glow_texture(), AlphaMode::Add, 0.0),
        (LayerKind::Smoke, smoke_texture(), AlphaMode::Blend, 0.0),
        (LayerKind::Tracks, tread_texture(), AlphaMode::Blend, -1.0),
    ] {
        let mesh = meshes.add(quad_mesh(MIN_QUADS));
        let material = materials.add(SoftMaterial {
            base: StandardMaterial {
                base_color: Color::WHITE,
                base_color_texture: Some(images.add(texture)),
                alpha_mode,
                depth_bias,
                unlit: true,
                cull_mode: None,
                fog_enabled: false,
                ..default()
            },
            extension: SoftExt {
                env: env.params,
                bake: env.bake.clone(),
                noise: env.noise.clone(),
                sky: env.sky.clone(),
            },
        });
        warm.add(&mesh, material.clone());
        commands.spawn((
            Mesh3d(mesh.clone()),
            MeshMaterial3d(material),
            Transform::IDENTITY,
            Visibility::Hidden,
            NoFrustumCulling,
            Layer {
                kind,
                mesh,
                quads: MIN_QUADS,
                written: f32::NEG_INFINITY,
            },
        ));
    }
}

/// An empty mesh of `quads` degenerate quads.
fn quad_mesh(quads: usize) -> Mesh {
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    );
    write_quads(&mut mesh, QuadBuffers::with_quads(quads));
    mesh.insert_indices(quad_indices(quads));
    mesh
}

/// Two triangles per quad.
fn quad_indices(quads: usize) -> Indices {
    let mut idx = Vec::with_capacity(quads * 6);
    for q in 0..quads as u32 {
        let b = q * 4;
        idx.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
    }
    Indices::U32(idx)
}

/// Vertex data for one frame of a layer.
#[derive(Default)]
struct QuadBuffers {
    positions: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    /// x: metres above the ground over which the quad fades out.
    softness: Vec<[f32; 2]>,
    colours: Vec<[f32; 4]>,
}

impl QuadBuffers {
    /// `quads` degenerate quads.
    fn with_quads(quads: usize) -> Self {
        let mut b = Self::default();
        b.reserve(quads);
        b.pad(quads);
        b
    }

    fn reserve(&mut self, quads: usize) {
        self.positions.reserve(quads * 4);
        self.uvs.reserve(quads * 4);
        self.softness.reserve(quads * 4);
        self.colours.reserve(quads * 4);
    }

    fn quads(&self) -> usize {
        self.positions.len() / 4
    }

    fn push(&mut self, corners: [Vec3; 4], colour: LinearRgba, soft: f32) {
        const UV: [[f32; 2]; 4] = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
        for (p, uv) in corners.into_iter().zip(UV) {
            self.positions.push(p.to_array());
            self.uvs.push(uv);
            self.softness.push([soft, 0.0]);
            self.colours.push(colour.to_f32_array());
        }
    }

    /// Fills up to `quads` with degenerate, transparent quads.
    fn pad(&mut self, quads: usize) {
        while self.quads() < quads {
            self.push([Vec3::ZERO; 4], LinearRgba::NONE, 0.0);
        }
    }
}

fn write_quads(mesh: &mut Mesh, b: QuadBuffers) {
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, b.positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, b.uvs);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, b.softness);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, b.colours);
}

/// The quads a layer's mesh holds for `n` particles: a power of two, so
/// the mesh is resized rarely.
fn mesh_quads(n: usize, cap: usize) -> usize {
    n.next_power_of_two().clamp(MIN_QUADS, cap.max(MIN_QUADS))
}

/// How far a ground quad floats above the ground, in metres, so the
/// terrain does not cut through it.
const GROUND_LIFT: f32 = 0.4;

/// The corners of a particle's quad, facing a camera at `eye` whose right
/// and up are `right` and `up`. The quad is pulled towards the camera by
/// most of its radius, so the ground does not cut through it. A ground
/// particle's quad lies in the plane of its ground normal instead.
fn corners(c: Vec3, r: f32, p: &Particle, t: f32, eye: Vec3, right: Vec3, up: Vec3) -> [Vec3; 4] {
    if p.ground != Vec3::ZERO {
        let n = p.ground;
        let c = c + n * GROUND_LIFT;
        if p.stretch != Vec3::ZERO {
            let along = p.stretch - n * p.stretch.dot(n);
            let ax = along * r;
            let ay = n.cross(along).normalize_or_zero() * r;
            return [c - ax - ay, c + ax - ay, c + ax + ay, c - ax + ay];
        }
        let side = if n.x.abs() < 0.9 { Vec3::X } else { Vec3::Z };
        let e1 = n.cross(side).normalize();
        let e2 = n.cross(e1);
        let (s, k) = p.spin.sin_cos();
        let ax = (e1 * k + e2 * s) * r;
        let ay = (e2 * k - e1 * s) * r;
        return [c - ax - ay, c + ax - ay, c + ax + ay, c - ax + ay];
    }
    let to_eye = eye - c;
    let d = to_eye.length();
    let c = if d > 1e-3 {
        c + to_eye * ((0.7 * r).min(0.5 * d) / d)
    } else {
        c
    };
    let view = (c - eye).normalize_or_zero();
    let along = p.stretch - view * p.stretch.dot(view);
    let (ax, ay) = if along.length_squared() > 1e-6 {
        let dir = along.normalize();
        let side = view.cross(dir).normalize_or_zero();
        (dir * (r * p.stretch.length()), side * r)
    } else {
        let a = p.spin + 0.3 * t;
        let (s, k) = a.sin_cos();
        ((right * k + up * s) * r, (up * k - right * s) * r)
    };
    [c - ax - ay, c + ax - ay, c + ax + ay, c - ax + ay]
}

fn draw_particles(
    time: Res<Time<Real>>,
    rts: Res<RtsCamera>,
    camera: Single<&Transform, With<Camera>>,
    mut particles: ResMut<Particles>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut layers: Query<(&mut Layer, &mut Visibility)>,
) {
    let now = time.elapsed_secs();
    particles.glow.retain(|p| p.alive(now));
    particles.smoke.retain(|p| p.alive(now));
    particles.columns.retain(|p| p.alive(now));
    particles.tracks.retain(|p| p.alive(now));
    let none = Pool::new(0);
    let eye = camera.translation;
    let right = camera.rotation * Vec3::X;
    let up = camera.rotation * Vec3::Y;
    for (mut layer, mut visibility) in &mut layers {
        // The columns, which stand far above the rest, are drawn last.
        let (pool, over) = match layer.kind {
            LayerKind::Glow => (&particles.glow, &none),
            LayerKind::Smoke => (&particles.smoke, &particles.columns),
            LayerKind::Tracks => (&particles.tracks, &none),
        };
        if rts.is_strategic() || (pool.is_empty() && over.is_empty()) {
            visibility.set_if_neq(Visibility::Hidden);
            continue;
        }
        visibility.set_if_neq(Visibility::Inherited);
        if layer.kind == LayerKind::Tracks && now - layer.written < TRACKS_EVERY {
            continue;
        }
        layer.written = now;
        let quads = mesh_quads(pool.len() + over.len(), pool.capacity() + over.capacity());
        let mut b = QuadBuffers::with_quads(0);
        b.reserve(quads);
        // Ground particles first, under everything else; then newest
        // first, so the older, higher smoke is drawn over it.
        let ground = pool.iter().rev().filter(|p| p.ground != Vec3::ZERO);
        let air = pool.iter().rev().filter(|p| p.ground == Vec3::ZERO);
        for p in ground.chain(air).chain(over.iter().rev()) {
            let (c, r, colour) = p.state(now);
            let soft = if p.ground == Vec3::ZERO {
                SOFT_RADII * r
            } else {
                0.0
            };
            b.push(corners(c, r, p, now - p.born, eye, right, up), colour, soft);
        }
        b.pad(quads);
        let Some(mut mesh) = meshes.get_mut(&layer.mesh) else {
            continue;
        };
        write_quads(&mut mesh, b);
        if layer.quads != quads {
            mesh.insert_indices(quad_indices(quads));
            layer.quads = quads;
        }
    }
}

/// A small integer hash, for the textures' noise.
fn hash2(x: u32, y: u32, seed: u32) -> f32 {
    let mut h = x
        .wrapping_mul(0x8da6_b343)
        .wrapping_add(y.wrapping_mul(0xd816_3841))
        .wrapping_add(seed.wrapping_mul(0xcb1a_b31f));
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h & 0xffff) as f32 / 65_535.0
}

/// Smooth value noise with cells of `cell` pixels, wrapping at the
/// texture's edge.
fn value_noise(x: f32, y: f32, cell: f32, seed: u32) -> f32 {
    let n = (TEXTURE_PX as f32 / cell) as u32;
    let (fx, fy) = (x / cell, y / cell);
    let (ix, iy) = (fx.floor() as u32, fy.floor() as u32);
    let (tx, ty) = (fx - fx.floor(), fy - fy.floor());
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let at = |i: u32, j: u32| hash2(i % n, j % n, seed);
    let top = at(ix, iy) + (at(ix + 1, iy) - at(ix, iy)) * s(tx);
    let bottom = at(ix, iy + 1) + (at(ix + 1, iy + 1) - at(ix, iy + 1)) * s(tx);
    top + (bottom - top) * s(ty)
}

/// A square texture from `f`, which maps the pixel's position and its
/// distance from the centre (1 at the edge) to sRGB grey and alpha.
fn texture(f: impl Fn(f32, f32, f32) -> (f32, f32)) -> Image {
    let n = TEXTURE_PX;
    let mut data = Vec::with_capacity((n * n * 4) as usize);
    let half = n as f32 * 0.5;
    for y in 0..n {
        for x in 0..n {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = ((px - half).hypot(py - half) / half).min(1.0);
            let (grey, alpha) = f(px, py, d);
            let g = (grey.clamp(0.0, 1.0) * 255.0).round() as u8;
            data.extend_from_slice(&[g, g, g, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8]);
        }
    }
    Image::new(
        Extent3d {
            width: n,
            height: n,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    )
}

/// A soft round glow with a hot centre.
fn glow_texture() -> Image {
    texture(|_, _, d| {
        let core = (-d * d * 14.0).exp();
        let halo = (1.0 - d).max(0.0).powi(2);
        (1.0, (0.65 * core + 0.55 * halo).min(1.0))
    })
}

/// A lumpy puff, lighter at the top-left and fading to a soft edge.
fn smoke_texture() -> Image {
    texture(|x, y, d| {
        let n = 0.65 * value_noise(x, y, 16.0, 1) + 0.35 * value_noise(x, y, 8.0, 2);
        let edge =
            (1.0 - smoothstep(0.3, 0.95, d + 0.2 * (n - 0.5))) * (1.0 - smoothstep(0.85, 1.0, d));
        let shade = 0.75 + 0.25 * (1.0 - (x + y) / (2.0 * TEXTURE_PX as f32)) + 0.15 * (n - 0.5);
        (shade, edge * (0.55 + 0.45 * n))
    })
}

/// Two bands of tread marks along x, repeating along it without a seam.
fn tread_texture() -> Image {
    texture(|x, y, _| {
        let n = TEXTURE_PX as f32;
        // From 0 at the quad's middle line to 1 at its outer edge.
        let out = (y / n * 2.0 - 1.0).abs();
        let band = smoothstep(0.58, 0.66, out) * (1.0 - smoothstep(0.92, 1.0, out));
        let cleat = 0.5 + 0.5 * (x / n * 8.0 * std::f32::consts::TAU).cos();
        let worn = 0.75 + 0.5 * (value_noise(x, y, 8.0, 5) - 0.5);
        (1.0, band * (0.6 + 0.4 * cleat) * worn)
    })
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_never_exceeds_its_cap() {
        let mut pool = Pool::new(8);
        for i in 0..100 {
            pool.push(i);
            assert!(pool.len() <= 8);
        }
        assert_eq!(pool.len(), 8);
    }

    #[test]
    fn full_pool_recycles_the_oldest() {
        let mut pool = Pool::new(3);
        assert!(!pool.push(1));
        assert!(!pool.push(2));
        assert!(!pool.push(3));
        assert!(pool.push(4));
        assert!(pool.push(5));
        assert_eq!(pool.iter().copied().collect::<Vec<_>>(), [3, 4, 5]);
    }

    #[test]
    fn retain_keeps_order() {
        let mut pool = Pool::new(10);
        for i in 0..10 {
            pool.push(i);
        }
        pool.retain(|&i| i % 3 != 0);
        assert_eq!(pool.iter().copied().collect::<Vec<_>>(), [1, 2, 4, 5, 7, 8]);
        // Freed room is used before anything is recycled.
        for i in 10..14 {
            assert!(!pool.push(i));
        }
        assert!(pool.push(14));
        assert_eq!(pool.iter().next(), Some(&2));
    }

    #[test]
    fn zero_capacity_pool_stays_empty() {
        let mut pool = Pool::new(0);
        pool.push(1);
        assert!(pool.is_empty());
    }

    #[test]
    fn particles_expire_and_dead_ones_are_dropped() {
        let mut particles = Particles::default();
        for k in 0..10 {
            particles.glow.push(Particle {
                born: 0.0,
                life: 0.1 * (k + 1) as f32,
                ..default()
            });
        }
        let now = 0.55;
        particles.glow.retain(|p| p.alive(now));
        assert_eq!(particles.glow.len(), 5);
    }

    #[test]
    fn particle_grows_moves_and_fades() {
        let p = Particle {
            pos: Vec3::ZERO,
            vel: Vec3::Y * 10.0,
            life: 2.0,
            size: [1.0, 3.0],
            colour: [LinearRgba::WHITE, LinearRgba::NONE],
            fade_in: 0.25,
            ..default()
        };
        let (c0, r0, k0) = p.state(0.0);
        let (c1, r1, k1) = p.state(1.0);
        let (_, r2, k2) = p.state(2.0);
        assert_eq!(c0, Vec3::ZERO);
        assert!((c1.y - 10.0).abs() < 1e-4);
        assert!(r0 < r1 && r1 < r2 && (r2 - 3.0).abs() < 1e-4);
        assert_eq!(k0.alpha, 0.0, "fades in");
        assert!(k1.alpha > 0.0 && k2.alpha.abs() < 1e-6);
    }

    #[test]
    fn mesh_size_is_bounded_by_the_cap() {
        assert_eq!(mesh_quads(0, MAX_GLOW), MIN_QUADS);
        assert_eq!(mesh_quads(65, MAX_GLOW), 128);
        assert_eq!(mesh_quads(MAX_GLOW, MAX_GLOW), MAX_GLOW);
        let b = QuadBuffers::with_quads(MIN_QUADS);
        assert_eq!(b.positions.len(), MIN_QUADS * 4);
        let Indices::U32(idx) = quad_indices(5) else {
            unreachable!()
        };
        assert_eq!(idx.len(), 30);
        assert!(idx.iter().all(|&i| i < 20));
    }

    #[test]
    fn quads_face_the_camera() {
        let eye = Vec3::new(0.0, 0.0, 100.0);
        let p = Particle::default();
        let q = corners(Vec3::ZERO, 2.0, &p, 0.0, eye, Vec3::X, Vec3::Y);
        let normal = (q[1] - q[0]).cross(q[3] - q[0]).normalize();
        assert!(normal.dot(Vec3::Z).abs() > 0.999);
        // Pulled towards the camera by 0.7 of its radius.
        let centre = (q[0] + q[2]) * 0.5;
        assert!((centre.z - 1.4).abs() < 1e-4);
        // A stretched quad is longer along its stretch.
        let s = Particle {
            stretch: Vec3::X * 3.0,
            ..default()
        };
        let q = corners(Vec3::ZERO, 1.0, &s, 0.0, eye, Vec3::X, Vec3::Y);
        assert!(((q[1] - q[0]).length() - 6.0).abs() < 1e-4);
        assert!(((q[3] - q[0]).length() - 2.0).abs() < 1e-4);
    }

    #[test]
    fn ground_quads_lie_on_the_ground() {
        let eye = Vec3::new(30.0, 50.0, 40.0);
        let n = Vec3::new(0.3, 1.0, -0.2).normalize();
        let p = Particle {
            ground: n,
            spin: 0.7,
            ..default()
        };
        let q = corners(Vec3::ZERO, 2.0, &p, 0.0, eye, Vec3::X, Vec3::Y);
        let normal = (q[1] - q[0]).cross(q[3] - q[0]).normalize();
        assert!(normal.dot(n).abs() > 0.999);
        // Square, of side twice the radius, floating just above the ground.
        assert!(((q[1] - q[0]).length() - 4.0).abs() < 1e-4);
        assert!(((q[3] - q[0]).length() - 4.0).abs() < 1e-4);
        let centre = (q[0] + q[2]) * 0.5;
        assert!((centre - n * GROUND_LIFT).length() < 1e-4);
    }

    #[test]
    fn stretched_ground_quads_lie_along_the_way() {
        let n = Vec3::new(-0.2, 1.0, 0.1).normalize();
        let p = Particle {
            ground: n,
            stretch: Vec3::X * 3.0,
            ..default()
        };
        let q = corners(Vec3::ZERO, 2.0, &p, 0.0, Vec3::Y * 90.0, Vec3::X, Vec3::Z);
        let (long, wide) = (q[1] - q[0], q[3] - q[0]);
        assert!(long.dot(n).abs() < 1e-4 && wide.dot(n).abs() < 1e-4);
        assert!((wide.length() - 4.0).abs() < 1e-4);
        assert!(long.length() > 11.0 && long.x > 0.9 * long.length());
    }

    #[test]
    fn track_marks_are_two_bands() {
        let data = tread_texture().data.expect("pixels");
        let n = TEXTURE_PX as usize;
        let row = |y: usize| {
            (0..n)
                .map(|x| u32::from(data[(y * n + x) * 4 + 3]))
                .sum::<u32>()
        };
        assert_eq!(row(n / 2), 0, "clear between the tracks");
        assert!(row(n / 10) > 60 * n as u32 && row(n - 1 - n / 10) > 60 * n as u32);
    }

    #[test]
    fn textures_are_soft_edged() {
        for image in [glow_texture(), smoke_texture()] {
            let data = image.data.expect("pixels");
            let n = TEXTURE_PX as usize;
            let alpha = |x: usize, y: usize| data[(y * n + x) * 4 + 3];
            assert_eq!(alpha(0, 0), 0, "transparent corner");
            assert!(alpha(n / 2, n / 2) > 100, "solid centre");
        }
    }
}
