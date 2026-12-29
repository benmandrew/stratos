//! The generated texture atlas: one tileable square per [`Layer`], built at
//! start-up from a height pattern, as two array textures with full mip
//! chains.
//!
//! - Albedo (sRGB): a detail multiplier near white, darker in panel lines
//!   and vents, with faint per-panel tint and wear. Alpha is the team
//!   colour mask.
//! - Normal (linear): from the height pattern's slopes, in tangent space.
//!
//! Generation is a pure function of the layer, so every run, and every
//! platform, gets the same bytes.

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, TextureDataOrder, TextureDimension, TextureFormat, TextureViewDescriptor,
    TextureViewDimension,
};

use super::mesh::{LAYERS, Layer};

/// Texels along each side of a layer.
pub const SIZE: u32 = 256;

/// Mip levels from `SIZE` down to 1 texel.
pub const MIPS: u32 = SIZE.ilog2() + 1;

/// One layer's base level: albedo multiplier (linear RGB), mask and
/// height, row by row.
pub struct Pattern {
    pub albedo: Vec<[f32; 3]>,
    pub mask: Vec<f32>,
    pub height: Vec<f32>,
}

/// A 32-bit hash of a few integers, for noise and per-panel variation.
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

/// Smooth value noise with `cells` cells across the tile, wrapping.
fn noise(x: f32, y: f32, cells: u32, seed: u32) -> f32 {
    let (fx, fy) = (x * cells as f32, y * cells as f32);
    let (ix, iy) = (fx.floor() as i64, fy.floor() as i64);
    let (tx, ty) = (fx - ix as f32, fy - iy as f32);
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let c = i64::from(cells);
    let at = |i: i64, j: i64| unit(i.rem_euclid(c) as u32, j.rem_euclid(c) as u32, seed);
    let a = at(ix, iy) + (at(ix + 1, iy) - at(ix, iy)) * s(tx);
    let b = at(ix, iy + 1) + (at(ix + 1, iy + 1) - at(ix, iy + 1)) * s(tx);
    a + (b - a) * s(ty)
}

/// Distance in texels from (x, y) to the nearest line of a grid of
/// `n` cells, and the cell index, with every other row offset by half a
/// cell when `stagger`.
fn grid(x: f32, y: f32, nx: u32, ny: u32, stagger: bool) -> (f32, u32, u32) {
    let size = SIZE as f32;
    let row = (y * ny as f32).floor();
    let shift = if stagger && row as u32 % 2 == 1 {
        0.5
    } else {
        0.0
    };
    let fx = x * nx as f32 + shift;
    let col = fx.floor();
    let dx = (fx - col).min(1.0 - (fx - col)) * size / nx as f32;
    let fy = y * ny as f32;
    let dy = (fy - row).min(1.0 - (fy - row)) * size / ny as f32;
    (dx.min(dy), (col as u32) % nx, row as u32)
}

/// A groove profile: 0 on the line, rising to 1 at `width` texels.
fn groove(d: f32, width: f32) -> f32 {
    (d / width).clamp(0.0, 1.0)
}

/// Plates: a staggered 2 × 2 grid of panels with grooved seams, rivets
/// inside each corner, per-panel tint, and wear.
fn plates(x: f32, y: f32, nx: u32, ny: u32, seed: u32) -> ([f32; 3], f32) {
    let (d, col, row) = grid(x, y, nx, ny, true);
    let seam = groove(d, 2.0);
    let tint = 0.94 + 0.06 * unit(col, row, seed);
    // Rivets: small bumps 6 texels in from each seam corner.
    let size = SIZE as f32;
    let (cw, ch) = (size / nx as f32, size / ny as f32);
    let shift = if row % 2 == 1 { 0.5 } else { 0.0 };
    let lx = ((x * nx as f32 + shift).fract()) * cw;
    let ly = ((y * ny as f32).fract()) * ch;
    let mut rivet: f32 = 0.0;
    for (cx, cy) in [
        (6.0, 6.0),
        (cw - 6.0, 6.0),
        (6.0, ch - 6.0),
        (cw - 6.0, ch - 6.0),
    ] {
        let r = ((lx - cx).powi(2) + (ly - cy).powi(2)).sqrt();
        rivet = rivet.max((1.0 - r / 2.2).max(0.0));
    }
    let grime = 0.9 + 0.1 * noise(x, y, 8, seed + 1);
    let scratch = if noise(x, y, 32, seed + 2) > 0.82 {
        1.06
    } else {
        1.0
    };
    let line = 0.55 + 0.45 * seam;
    let v = tint * grime * scratch * line * (1.0 + 0.15 * rivet);
    let h = seam * 0.8 + rivet * 0.6 + noise(x, y, 16, seed + 3) * 0.1;
    ([v, v, v], h)
}

/// Vent slats across the middle half of the tile, over small panels.
fn vents(x: f32, y: f32) -> ([f32; 3], f32) {
    let (mut c, mut h) = plates(x, y, 4, 4, 11);
    if (0.25..0.75).contains(&x) && (0.3..0.7).contains(&y) {
        let slat = (y * 32.0).fract();
        let s = (slat * std::f32::consts::TAU).sin();
        let v = 0.35 + 0.35 * (s * 0.5 + 0.5);
        c = [v, v, v];
        h = 0.3 + 0.4 * s;
    }
    (c, h)
}

/// Scales: rows of rounded plates, each lying over the one behind it.
/// They point along -U, so on a loft from tail to nose they lie like a
/// lizard's.
fn scales(x: f32, y: f32) -> ([f32; 3], f32) {
    const ROWS: f32 = 6.0;
    const COLS: f32 = 6.0;
    // The front-most scale over this point: try the rows from the front.
    let row = (x * ROWS).floor() as i32;
    for ahead in (0..3).rev() {
        let r = row + ahead;
        let shift = if r.rem_euclid(2) == 1 { 0.5 } else { 0.0 };
        let c = (y * COLS + shift).floor();
        // Offsets from the scale's middle, in rows and columns.
        let dv = y * COLS + shift - c - 0.5;
        let du = x * ROWS - r as f32;
        // A rounded edge, 1.35 rows behind the scale's front.
        let edge = 1.35 * (1.0 - (2.0 * dv).powi(2)).max(0.0).sqrt() - 0.35 + du - 0.0;
        if edge <= 0.0 || du > 1.0 {
            continue;
        }
        let id = unit(
            r.rem_euclid(ROWS as i32) as u32,
            (c as i32).rem_euclid(COLS as i32) as u32,
            21,
        );
        let rim = groove(edge, 0.16);
        // A ridge down the middle, and wear on the raised edge.
        let ridge = (1.0 - dv.abs() * 5.0).max(0.0);
        let worn = if edge < 0.3 && edge > 0.14 { 1.25 } else { 1.0 };
        let v = (0.45 + 0.5 * rim) * (0.85 + 0.15 * id) * worn + 0.08 * ridge;
        let h = 0.35 + 0.65 * (1.0 - (edge * 0.6).min(1.0)) * rim + 0.12 * ridge;
        return ([v.min(1.0); 3], h);
    }
    ([0.3; 3], 0.0)
}

/// Clean panels: a square grid of thin seams, one panel in a few with a
/// small dark label, and hardly any wear.
fn panels(x: f32, y: f32) -> ([f32; 3], f32) {
    let (d, col, row) = grid(x, y, 3, 3, false);
    let seam = groove(d, 1.5);
    let tint = 0.97 + 0.03 * unit(col, row, 31);
    let (lx, ly) = ((x * 3.0).fract(), (y * 3.0).fract());
    let label = unit(col, row, 32) < 0.35
        && (0.12..0.4).contains(&lx)
        && (0.14..0.3).contains(&ly)
        && (lx * 40.0).fract() < 0.65;
    let v = tint * (0.5 + 0.5 * seam) * if label { 0.45 } else { 1.0 };
    ([v; 3], seam)
}

/// The base level of `layer`.
pub fn pattern(layer: Layer) -> Pattern {
    let n = (SIZE * SIZE) as usize;
    let mut out = Pattern {
        albedo: Vec::with_capacity(n),
        mask: Vec::with_capacity(n),
        height: Vec::with_capacity(n),
    };
    for j in 0..SIZE {
        for i in 0..SIZE {
            let (x, y) = (
                (i as f32 + 0.5) / SIZE as f32,
                (j as f32 + 0.5) / SIZE as f32,
            );
            let (albedo, mask, height) = match layer {
                Layer::Plate => {
                    let (c, h) = plates(x, y, 2, 2, 1);
                    (c, 0.0, h)
                }
                Layer::Detail => {
                    let (c, h) = vents(x, y);
                    (c, 0.0, h)
                }
                Layer::Stripe => {
                    let (c, h) = plates(x, y, 2, 2, 5);
                    // A band through the middle of the tile, with a thin
                    // dark edge.
                    let d = (y - 0.5).abs();
                    let mask = if d < 0.09 { 1.0 } else { 0.0 };
                    let edge = if (0.09..0.105).contains(&d) { 0.6 } else { 1.0 };
                    (c.map(|v| v * edge), mask, h)
                }
                Layer::Trim => {
                    let (c, h) = plates(x, y, 2, 4, 7);
                    // Brighten, so the team colour reads.
                    (c.map(|v| (v * 1.08).min(1.0)), 1.0, h)
                }
                Layer::Tread => {
                    let rib = (y * 16.0).fract();
                    let s = (rib * std::f32::consts::TAU).sin();
                    let pin = if (x * 4.0).fract() < 0.1 { 0.6 } else { 1.0 };
                    let v = (0.55 + 0.45 * (s * 0.5 + 0.5)) * pin;
                    ([v, v, v], 0.0, 0.5 + 0.5 * s)
                }
                Layer::Scale => {
                    let (c, h) = scales(x, y);
                    (c, 0.0, h)
                }
                Layer::Panel => {
                    let (c, h) = panels(x, y);
                    (c, 0.0, h)
                }
                Layer::Glow => ([1.0; 3], 1.0, 0.5),
            };
            out.albedo.push(albedo);
            out.mask.push(mask);
            out.height.push(height);
        }
    }
    out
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

fn srgb_encode(linear: f32) -> u8 {
    let l = linear.clamp(0.0, 1.0);
    let s = if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0 + 0.5) as u8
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

/// The albedo and normal arrays' bytes, layer by layer, each layer with
/// its mips from largest to smallest.
pub fn atlas_bytes() -> (Vec<u8>, Vec<u8>) {
    let mut albedo = Vec::new();
    let mut normal = Vec::new();
    for k in 0..LAYERS {
        let layer = layer_of(k);
        let p = pattern(layer);
        let base: Vec<[f32; 4]> = p
            .albedo
            .iter()
            .zip(&p.mask)
            .map(|(c, &m)| [c[0], c[1], c[2], m])
            .collect();
        for level in mip_chain(base) {
            for t in level {
                albedo.extend_from_slice(&[
                    srgb_encode(t[0]),
                    srgb_encode(t[1]),
                    srgb_encode(t[2]),
                    (t[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                ]);
            }
        }
        let strength = if layer == Layer::Glow { 0.0 } else { 3.0 };
        let base: Vec<[f32; 4]> = normals(&p.height, strength)
            .iter()
            .map(|n| [n.x, n.y, n.z, 1.0])
            .collect();
        for level in mip_chain(base) {
            for t in level {
                let n = Vec3::new(t[0], t[1], t[2]).normalize_or(Vec3::Z);
                let b = |v: f32| ((v * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                normal.extend_from_slice(&[b(n.x), b(n.y), b(n.z), 255]);
            }
        }
    }
    (albedo, normal)
}

/// The largest mips of both arrays, layer after layer, for exports.
pub fn base_levels() -> (Vec<u8>, Vec<u8>) {
    let (albedo, normal) = atlas_bytes();
    let base = (SIZE * SIZE * 4) as usize;
    let layer = albedo.len() / LAYERS as usize;
    let take = |bytes: &[u8]| {
        bytes
            .chunks(layer)
            .flat_map(|l| l[..base].to_vec())
            .collect()
    };
    (take(&albedo), take(&normal))
}

pub fn layer_of(k: u32) -> Layer {
    match k {
        0 => Layer::Plate,
        1 => Layer::Detail,
        2 => Layer::Stripe,
        3 => Layer::Trim,
        4 => Layer::Tread,
        6 => Layer::Scale,
        7 => Layer::Panel,
        _ => Layer::Glow,
    }
}

/// An array image from layer-major bytes with full mips, sampled with
/// wrapping and trilinear filtering.
fn array_image(data: Vec<u8>, format: TextureFormat) -> Image {
    let size = Extent3d {
        width: SIZE,
        height: SIZE,
        depth_or_array_layers: LAYERS,
    };
    let mut image = Image::new_fill(
        size,
        TextureDimension::D2,
        &[0, 0, 0, 0],
        format,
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
        anisotropy_clamp: 8,
        ..default()
    });
    image
}

/// The albedo and normal array images.
pub fn atlas_images() -> (Image, Image) {
    let (albedo, normal) = atlas_bytes();
    (
        array_image(albedo, TextureFormat::Rgba8UnormSrgb),
        array_image(normal, TextureFormat::Rgba8Unorm),
    )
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
        let (a1, n1) = atlas_bytes();
        let (a2, n2) = atlas_bytes();
        assert_eq!(a1, a2);
        assert_eq!(n1, n2);
        assert_eq!(a1.len(), layer_bytes() * LAYERS as usize);
        assert_eq!(n1.len(), a1.len());
    }

    #[test]
    fn mask_coverage_by_layer() {
        let cover = |l: Layer| {
            let p = pattern(l);
            p.mask.iter().sum::<f32>() / p.mask.len() as f32
        };
        assert_eq!(cover(Layer::Plate), 0.0);
        assert_eq!(cover(Layer::Detail), 0.0);
        assert_eq!(cover(Layer::Tread), 0.0);
        let stripe = cover(Layer::Stripe);
        assert!((0.15..0.25).contains(&stripe), "stripe covers {stripe}");
        assert_eq!(cover(Layer::Trim), 1.0);
        assert_eq!(cover(Layer::Glow), 1.0);
    }

    #[test]
    fn tiles_wrap_without_seams() {
        // The first and last columns and rows differ by no more than
        // neighbouring texels inside the tile do.
        for k in 0..LAYERS {
            let p = pattern(layer_of(k));
            let s = SIZE as usize;
            let max_step = |a: usize, b: usize| (p.albedo[a][0] - p.albedo[b][0]).abs();
            let inner = (1..s)
                .flat_map(|j| (1..s).map(move |i| (i, j)))
                .map(|(i, j)| max_step(j * s + i, j * s + i - 1))
                .fold(0.0, f32::max);
            for j in 0..s {
                assert!(max_step(j * s, j * s + s - 1) <= inner + 1e-6);
            }
        }
    }

    #[test]
    fn normals_are_unit_and_face_out() {
        let p = pattern(Layer::Plate);
        for n in normals(&p.height, 3.0) {
            assert!((n.length() - 1.0).abs() < 1e-4);
            assert!(n.z > 0.0);
        }
    }
}
