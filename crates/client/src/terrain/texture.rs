//! Generated terrain textures: one tileable square per [`Layer`], built at
//! start-up as two array textures with full mip chains.
//!
//! - Detail (linear): for grass, dirt, rock and snow, RGB is a colour
//!   multiplier with mean 1, stored halved so it can reach 2. The shader
//!   multiplies it into the layer's base colour, so the far view, where
//!   detail fades out, keeps the same mean colour. Alpha is a height used
//!   to blend layers. The macro layer stores three independent smooth
//!   noises in RGB, used at kilometre scale.
//! - Normal (linear): tangent-space normals from each layer's height.
//!
//! Generation is a pure function of the layer, so every run, and every
//! platform, gets the same bytes.

use std::f32::consts::TAU;

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, TextureDataOrder, TextureDimension, TextureFormat, TextureViewDescriptor,
    TextureViewDimension,
};

/// Texels along each side of a layer.
pub const SIZE: u32 = 256;

/// Mip levels from `SIZE` down to 1 texel.
pub const MIPS: u32 = SIZE.ilog2() + 1;

/// The layers, in array order. The shader indexes them by number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Grass,
    Dirt,
    Rock,
    Snow,
    Macro,
}

pub const LAYERS: [Layer; 5] = [
    Layer::Grass,
    Layer::Dirt,
    Layer::Rock,
    Layer::Snow,
    Layer::Macro,
];

/// One layer's base level, row by row: colour (multiplier, or raw noise
/// for the macro layer) and height in [0, 1].
pub struct Pattern {
    pub colour: Vec<[f32; 3]>,
    pub height: Vec<f32>,
}

/// A 32-bit hash of a few integers.
fn hash(a: u32, b: u32, c: u32) -> u32 {
    let mut h =
        a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77) ^ c.wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^ (h >> 15)
}

/// A hash as a value in [0, 1).
fn unit(a: u32, b: u32, c: u32) -> f32 {
    (hash(a, b, c) >> 8) as f32 / (1u32 << 24) as f32
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn smoothstep(lo: f32, hi: f32, x: f32) -> f32 {
    smooth(((x - lo) / (hi - lo)).clamp(0.0, 1.0))
}

/// Smooth value noise in [0, 1] with `cells` cells across the tile,
/// wrapping.
fn noise(x: f32, y: f32, cells: u32, seed: u32) -> f32 {
    let (fx, fy) = (x * cells as f32, y * cells as f32);
    let (ix, iy) = (fx.floor() as i64, fy.floor() as i64);
    let (tx, ty) = (smooth(fx - ix as f32), smooth(fy - iy as f32));
    let c = i64::from(cells);
    let at = |i: i64, j: i64| unit(i.rem_euclid(c) as u32, j.rem_euclid(c) as u32, seed);
    let a = at(ix, iy) + (at(ix + 1, iy) - at(ix, iy)) * tx;
    let b = at(ix, iy + 1) + (at(ix + 1, iy + 1) - at(ix, iy + 1)) * tx;
    a + (b - a) * ty
}

/// Fractal noise in [0, 1]: `octaves` octaves from `cells` cells up,
/// each with twice the cells and half the amplitude.
fn fbm(x: f32, y: f32, cells: u32, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut total, mut amp) = (0.0, 0.0, 1.0);
    for o in 0..octaves {
        sum += amp * noise(x, y, cells << o, seed.wrapping_add(o * 7919));
        total += amp;
        amp *= 0.5;
    }
    sum / total
}

/// Cellular noise over an `n` × `n` grid of jittered points, wrapping:
/// distances in cells to the nearest and second-nearest point, and the
/// nearest point's hash.
fn cells(x: f32, y: f32, n: u32, seed: u32) -> (f32, f32, u32) {
    let (fx, fy) = (x * n as f32, y * n as f32);
    let (ix, iy) = (fx.floor() as i64, fy.floor() as i64);
    let c = i64::from(n);
    let (mut d1, mut d2, mut id) = (f32::MAX, f32::MAX, 0);
    for dj in -1..=1 {
        for di in -1..=1 {
            let (i, j) = (ix + di, iy + dj);
            let (wi, wj) = (i.rem_euclid(c) as u32, j.rem_euclid(c) as u32);
            let px = i as f32 + 0.15 + 0.7 * unit(wi, wj, seed);
            let py = j as f32 + 0.15 + 0.7 * unit(wi, wj, seed + 1);
            let d = ((px - fx).powi(2) + (py - fy).powi(2)).sqrt();
            if d < d1 {
                d2 = d1;
                d1 = d;
                id = hash(wi, wj, seed + 2);
            } else if d < d2 {
                d2 = d;
            }
        }
    }
    (d1, d2, id)
}

/// Grass: mottled clumps over fine blades, with dry patches.
fn grass(x: f32, y: f32) -> ([f32; 3], f32) {
    let clumps = fbm(x, y, 8, 4, 10);
    let blades = noise(x, y, 128, 11);
    let dry = smoothstep(0.45, 0.7, fbm(x, y, 8, 3, 12));
    let lum = 0.75 + 0.3 * clumps + 0.3 * blades;
    let c = [
        lum * (1.0 + 0.12 * dry),
        lum * (1.0 + 0.03 * dry),
        lum * (1.0 - 0.18 * dry),
    ];
    (c, 0.55 * clumps + 0.45 * blades)
}

/// Dirt: packed earth with scattered pebbles.
fn dirt(x: f32, y: f32) -> ([f32; 3], f32) {
    let ground = fbm(x, y, 8, 5, 20);
    let (d, _, id) = cells(x, y, 20, 21);
    let size = 0.22 + 0.18 * (id >> 8) as f32 / (1u32 << 24) as f32;
    let pebble = (1.0 - d / size).max(0.0).sqrt();
    let on = smoothstep(0.0, 0.15, pebble);
    let lum = (0.75 + 0.5 * ground) * (1.0 + 0.2 * on);
    // Pebbles are greyer than the earth round them.
    let c = [lum * (1.0 - 0.1 * on), lum, lum * (1.0 + 0.15 * on)];
    (c, 0.45 * ground + 0.55 * pebble)
}

/// Rock: strata along the tile's rows, bent by noise, broken by cracks.
/// The side projections keep rows level, so strata run horizontally on
/// cliffs.
fn rock(x: f32, y: f32) -> ([f32; 3], f32) {
    let bend = fbm(x, y, 4, 3, 30);
    let s = ((y * 9.0 + 0.6 * bend) * TAU).sin();
    let bands = 0.5 + 0.5 * s * s.abs();
    let grain = fbm(x, y, 16, 4, 31);
    let (d1, d2, _) = cells(x, y, 5, 32);
    let crack = smoothstep(0.0, 0.06, d2 - d1);
    let tint = fbm(x, y, 2, 2, 33);
    let lum = (0.65 + 0.3 * bands + 0.35 * grain) * (0.55 + 0.45 * crack);
    let c = [lum * (1.0 + 0.06 * tint), lum, lum * (1.0 - 0.06 * tint)];
    (c, (0.45 * bands + 0.4 * grain + 0.15) * (0.4 + 0.6 * crack))
}

/// Snow: smooth drifts, a little blue in the hollows.
fn snow(x: f32, y: f32) -> ([f32; 3], f32) {
    let h = fbm(x, y, 4, 5, 40);
    let lum = 0.9 + 0.2 * h;
    let hollow = 1.0 - h;
    (
        [
            lum * (1.0 - 0.05 * hollow),
            lum,
            lum * (1.0 + 0.06 * hollow),
        ],
        h,
    )
}

/// Macro: three independent smooth noises, and a fourth as height.
fn macro_noise(x: f32, y: f32) -> ([f32; 3], f32) {
    (
        [
            fbm(x, y, 3, 5, 50),
            fbm(x, y, 3, 5, 51),
            fbm(x, y, 3, 5, 52),
        ],
        fbm(x, y, 3, 5, 53),
    )
}

/// The base level of `layer`. Detail layers are scaled so that their mean
/// luminance is 1.
pub fn pattern(layer: Layer) -> Pattern {
    let f = match layer {
        Layer::Grass => grass,
        Layer::Dirt => dirt,
        Layer::Rock => rock,
        Layer::Snow => snow,
        Layer::Macro => macro_noise,
    };
    let n = (SIZE * SIZE) as usize;
    let mut out = Pattern {
        colour: Vec::with_capacity(n),
        height: Vec::with_capacity(n),
    };
    for j in 0..SIZE {
        for i in 0..SIZE {
            let (x, y) = (i as f32 / SIZE as f32, j as f32 / SIZE as f32);
            let (c, h) = f(x, y);
            out.colour.push(c);
            out.height.push(h.clamp(0.0, 1.0));
        }
    }
    if layer != Layer::Macro {
        let mean = out
            .colour
            .iter()
            .map(|c| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2])
            .sum::<f32>()
            / n as f32;
        for c in &mut out.colour {
            *c = c.map(|v| (v / mean).clamp(0.0, 2.0));
        }
    }
    out
}

/// How strongly each layer's height bends its normals.
fn normal_strength(layer: Layer) -> f32 {
    match layer {
        Layer::Grass => 2.0,
        Layer::Dirt => 3.0,
        Layer::Rock => 5.0,
        Layer::Snow => 3.0,
        Layer::Macro => 0.0,
    }
}

/// Tangent-space normals from a wrapping height field, scaled by
/// `strength`. U runs along +X texels and V down the rows, so +Y in
/// tangent space is up the tile, against the rows.
pub fn normals(height: &[f32], strength: f32) -> Vec<Vec3> {
    let s = SIZE as usize;
    let at = |i: usize, j: usize| height[(j % s) * s + (i % s)];
    let mut out = Vec::with_capacity(s * s);
    for j in 0..s {
        for i in 0..s {
            let dx = at(i + 1, j) - at(i + s - 1, j);
            let dy = at(i, j + s - 1) - at(i, j + 1);
            out.push(Vec3::new(-dx * strength, -dy * strength, 1.0).normalize());
        }
    }
    out
}

/// Halves a square RGBA float image by averaging 2 × 2 blocks.
fn halve(level: &[[f32; 4]], size: usize) -> Vec<[f32; 4]> {
    let h = size / 2;
    let mut out = Vec::with_capacity(h * h);
    for j in 0..h {
        for i in 0..h {
            let mut sum = [0.0; 4];
            for (di, dj) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let p = level[(2 * j + dj) * size + 2 * i + di];
                for c in 0..4 {
                    sum[c] += p[c] * 0.25;
                }
            }
            out.push(sum);
        }
    }
    out
}

/// The full mip chain of a square image, base level first.
fn mip_chain(base: Vec<[f32; 4]>) -> Vec<Vec<[f32; 4]>> {
    let mut chain = vec![base];
    let mut size = SIZE as usize;
    while size > 1 {
        let next = halve(chain.last().expect("a level"), size);
        chain.push(next);
        size /= 2;
    }
    chain
}

fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// The detail and normal arrays' bytes, layer by layer, each layer with
/// its mips from largest to smallest.
pub fn texture_bytes() -> (Vec<u8>, Vec<u8>) {
    let mut detail = Vec::new();
    let mut normal = Vec::new();
    for layer in LAYERS {
        let p = pattern(layer);
        let scale = if layer == Layer::Macro { 1.0 } else { 0.5 };
        let base: Vec<[f32; 4]> = p
            .colour
            .iter()
            .zip(&p.height)
            .map(|(c, &h)| [c[0] * scale, c[1] * scale, c[2] * scale, h])
            .collect();
        for level in mip_chain(base) {
            for t in level {
                detail.extend(t.map(byte));
            }
        }
        let base: Vec<[f32; 4]> = normals(&p.height, normal_strength(layer))
            .iter()
            .map(|n| [n.x, n.y, n.z, 1.0])
            .collect();
        for level in mip_chain(base) {
            for t in level {
                // Averaged normals shorten; renormalising keeps the
                // flattening that hides detail too fine for the mip.
                let n = Vec3::new(t[0], t[1], t[2]).normalize_or(Vec3::Z);
                let b = |v: f32| byte(v * 0.5 + 0.5);
                normal.extend_from_slice(&[b(n.x), b(n.y), b(n.z), 255]);
            }
        }
    }
    (detail, normal)
}

/// An array image from layer-major bytes with full mips, sampled with
/// wrapping, trilinear and anisotropic filtering.
fn array_image(data: Vec<u8>) -> Image {
    let size = Extent3d {
        width: SIZE,
        height: SIZE,
        depth_or_array_layers: LAYERS.len() as u32,
    };
    let mut image = Image::new_fill(
        size,
        TextureDimension::D2,
        &[0, 0, 0, 0],
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.data = Some(data);
    image.data_order = TextureDataOrder::LayerMajor;
    image.texture_descriptor.mip_level_count = MIPS;
    image.texture_view_descriptor = Some(TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2Array),
        ..default()
    });
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        anisotropy_clamp: 16,
        ..default()
    });
    image
}

/// The detail and normal array images.
pub fn texture_images() -> (Image, Image) {
    let (detail, normal) = texture_bytes();
    (array_image(detail), array_image(normal))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bytes per layer, all mips included.
    fn layer_bytes() -> usize {
        (0..MIPS)
            .map(|m| ((SIZE >> m) * (SIZE >> m) * 4) as usize)
            .sum()
    }

    #[test]
    fn generation_is_deterministic_and_sized() {
        let (d1, n1) = texture_bytes();
        let (d2, n2) = texture_bytes();
        assert_eq!(d1, d2);
        assert_eq!(n1, n2);
        assert_eq!(d1.len(), layer_bytes() * LAYERS.len());
        assert_eq!(n1.len(), d1.len());
    }

    #[test]
    fn layer_order_matches_the_shader() {
        let index = |l: Layer| LAYERS.iter().position(|&k| k == l);
        assert_eq!(index(Layer::Grass), Some(0));
        assert_eq!(index(Layer::Dirt), Some(1));
        assert_eq!(index(Layer::Rock), Some(2));
        assert_eq!(index(Layer::Snow), Some(3));
        assert_eq!(index(Layer::Macro), Some(4));
    }

    #[test]
    fn detail_layers_have_mean_one_and_fit_the_encoding() {
        for layer in &LAYERS[..4] {
            let p = pattern(*layer);
            let n = p.colour.len() as f32;
            let lum = p
                .colour
                .iter()
                .map(|c| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2])
                .sum::<f32>()
                / n;
            assert!((lum - 1.0).abs() < 0.01, "{layer:?} mean {lum}");
            let max = p.colour.iter().flatten().fold(0.0f32, |a, &b| a.max(b));
            assert!(max < 2.0, "{layer:?} reaches {max}");
            // Some contrast, but not so much that a layer turns black.
            let min = p.colour.iter().flatten().fold(2.0f32, |a, &b| a.min(b));
            assert!((0.2..0.95).contains(&min), "{layer:?} falls to {min}");
        }
    }

    #[test]
    fn tiles_wrap_without_seams() {
        // Across the wrap, colour and height change no more than between
        // neighbouring texels inside the tile.
        let s = SIZE as usize;
        for layer in LAYERS {
            let p = pattern(layer);
            let value = |k: usize| {
                let c = p.colour[k];
                [c[0], c[1], c[2], p.height[k]]
            };
            let step = |a: usize, b: usize| {
                let (va, vb) = (value(a), value(b));
                (0..4).map(|c| (va[c] - vb[c]).abs()).fold(0.0, f32::max)
            };
            let mut inner_x = 0.0f32;
            let mut inner_y = 0.0f32;
            for j in 1..s {
                for i in 1..s {
                    inner_x = inner_x.max(step(j * s + i, j * s + i - 1));
                    inner_y = inner_y.max(step(j * s + i, (j - 1) * s + i));
                }
            }
            for k in 0..s {
                let across_x = step(k * s, k * s + s - 1);
                let across_y = step(k, (s - 1) * s + k);
                assert!(across_x <= inner_x + 1e-5, "{layer:?} seam in x");
                assert!(across_y <= inner_y + 1e-5, "{layer:?} seam in y");
            }
        }
    }

    #[test]
    fn normals_are_unit_and_face_out() {
        for layer in LAYERS {
            let p = pattern(layer);
            for n in normals(&p.height, normal_strength(layer)) {
                assert!((n.length() - 1.0).abs() < 1e-4);
                assert!(n.z > 0.0);
            }
        }
    }

    #[test]
    fn smallest_mip_is_the_mean() {
        // The far view fades detail to the base colour, which matches the
        // 1 × 1 mip only if the mean multiplier is about 1 (stored 0.5).
        let (detail, _) = texture_bytes();
        let per_layer = layer_bytes();
        for k in 0..4 {
            let last = &detail[(k + 1) * per_layer - 4..(k + 1) * per_layer];
            for &b in &last[..3] {
                assert!((110..=145).contains(&b), "layer {k} mean byte {b}");
            }
        }
    }
}
