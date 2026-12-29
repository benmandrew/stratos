//! Light worked out once from the heightmap: where the terrain shades
//! itself from the sun, how much sky each point sees, and where fog lies
//! in the valleys. One texel per terrain vertex.

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use rayon::prelude::*;
use sim::Heightmap;
use sim::heightmap::{METRES_PER_UNIT, SAMPLE_SPACING_M};

use crate::terrain::STRIDE;

/// Metres between texels.
pub const TEXEL_M: f32 = SAMPLE_SPACING_M * STRIDE as f32;
/// Directions in which a point looks for its horizon.
const DIRECTIONS: usize = 12;
/// How far along each direction it looks, in texels.
const REACH: [f32; 6] = [1.0, 2.0, 4.0, 8.0, 16.0, 32.0];
/// Half the width of the square over which the valley fog's level is
/// averaged, in texels, and how far below that average its top lies.
const FOG_REACH: usize = 45;
const FOG_BELOW_M: f32 = 14.0;

/// A grid of values, row 0 to the south.
struct Grid {
    cols: usize,
    rows: usize,
    at: Vec<f32>,
}

impl Grid {
    fn heights(map: &Heightmap) -> Self {
        let cols = ((map.cols() - 1) / STRIDE + 1) as usize;
        let rows = ((map.rows() - 1) / STRIDE + 1) as usize;
        let at = (0..rows * cols)
            .map(|k| {
                let c = ((k % cols) as u32 * STRIDE).min(map.cols() - 1);
                let r = ((k / cols) as u32 * STRIDE).min(map.rows() - 1);
                f32::from(map.raw(c, r)) * METRES_PER_UNIT
            })
            .collect();
        Self { cols, rows, at }
    }

    /// Bilinear, clamped to the edges.
    fn sample(&self, x: f32, y: f32) -> f32 {
        let x = x.clamp(0.0, (self.cols - 1) as f32);
        let y = y.clamp(0.0, (self.rows - 1) as f32);
        let (i, j) = (x as usize, y as usize);
        let (i1, j1) = ((i + 1).min(self.cols - 1), (j + 1).min(self.rows - 1));
        let (u, v) = (x - i as f32, y - j as f32);
        let g = |i: usize, j: usize| self.at[j * self.cols + i];
        (g(i, j) * (1.0 - u) + g(i1, j) * u) * (1.0 - v)
            + (g(i, j1) * (1.0 - u) + g(i1, j1) * u) * v
    }

    fn mean(&self) -> f32 {
        (self.at.iter().map(|&h| f64::from(h)).sum::<f64>() / self.at.len() as f64) as f32
    }
}

/// The height below which each point is in the terrain's shadow, for a
/// sun towards `to_sun` (x east, y north, z up). One sweep away from the
/// sun: a point's shadow is that of the point one step nearer the sun, or
/// that point's own height if higher, less the ray's fall over the step.
fn shadow_heights(g: &Grid, to_sun: Vec3) -> Vec<f32> {
    let (dx, dy) = (to_sun.x, to_sun.y);
    let along_x = dx.abs() >= dy.abs();
    let major = if along_x { dx } else { dy };
    // The step towards the sun moves 1 along the major axis and `minor`
    // along the other.
    let minor = if along_x { dy } else { dx } / major.abs();
    let fall = (1.0 + minor * minor).sqrt() * TEXEL_M * to_sun.z / dx.hypot(dy);
    let (n, m) = if along_x {
        (g.cols, g.rows)
    } else {
        (g.rows, g.cols)
    };
    let index = |k: usize, l: usize| {
        if along_x {
            l * g.cols + k
        } else {
            k * g.cols + l
        }
    };
    const LOW: f32 = -1.0e4;
    let mut out = vec![LOW; g.at.len()];
    let mut before: Vec<f32> = vec![LOW; m];
    for step in 0..n {
        let k = if major > 0.0 { n - 1 - step } else { step };
        let line: Vec<f32> = (0..m)
            .map(|l| {
                let at = l as f32 + minor;
                if step == 0 || at < 0.0 || at > (m - 1) as f32 {
                    return LOW;
                }
                let i = at as usize;
                let j = (i + 1).min(m - 1);
                let t = at - i as f32;
                before[i] * (1.0 - t) + before[j] * t - fall
            })
            .collect();
        for (l, &s) in line.iter().enumerate() {
            let i = index(k, l);
            out[i] = s;
            before[l] = s.max(g.at[i]);
        }
    }
    out
}

/// The share of the sky each point sees over the ground round it, 0 to 1.
fn openness(g: &Grid) -> Vec<f32> {
    let dirs: [Vec2; DIRECTIONS] = std::array::from_fn(|k| {
        Vec2::from_angle(k as f32 / DIRECTIONS as f32 * std::f32::consts::TAU)
    });
    let mut out = vec![0.0; g.at.len()];
    out.par_chunks_mut(g.cols).enumerate().for_each(|(j, row)| {
        for (i, o) in row.iter_mut().enumerate() {
            let h = g.at[j * g.cols + i];
            let mut sum = 0.0;
            for d in dirs {
                let slope = REACH.iter().fold(0.0f32, |s, &r| {
                    let rise = g.sample(i as f32 + d.x * r, j as f32 + d.y * r) - h;
                    s.max(rise / (r * TEXEL_M))
                });
                // The square of the horizon's sine, for a sky weighted by
                // the cosine to straight up.
                sum += 1.0 - slope * slope / (1.0 + slope * slope);
            }
            *o = sum / DIRECTIONS as f32;
        }
    });
    out
}

/// The mean over a square of half-width `r` about each point, clipped at
/// the edges.
fn box_blur(g: &Grid, r: usize) -> Vec<f32> {
    // One line, by a running sum.
    let line = |src: &[f32], out: &mut [f32]| {
        let n = src.len();
        let mut sums = Vec::with_capacity(n + 1);
        sums.push(0.0f64);
        for &v in src {
            sums.push(sums[sums.len() - 1] + f64::from(v));
        }
        for (i, o) in out.iter_mut().enumerate() {
            let (a, b) = (i.saturating_sub(r), (i + r + 1).min(n));
            *o = ((sums[b] - sums[a]) / (b - a) as f64) as f32;
        }
    };
    let across = |src: &[f32], cols: usize| {
        let mut out = vec![0.0; src.len()];
        out.par_chunks_mut(cols)
            .zip(src.par_chunks(cols))
            .for_each(|(o, s)| line(s, o));
        out
    };
    let flip = |src: &[f32], cols: usize| -> Vec<f32> {
        let rows = src.len() / cols;
        (0..src.len())
            .map(|k| src[(k % rows) * cols + k / rows])
            .collect()
    };
    let a = across(&g.at, g.cols);
    let b = across(&flip(&a, g.cols), g.rows);
    flip(&b, g.rows)
}

/// `x` as a half float, for |x| below 65,504. Subnormals round to zero.
pub fn half(x: f32) -> u16 {
    let bits = x.to_bits();
    let sign = (bits >> 16 & 0x8000) as u16;
    // Round the mantissa from 23 bits to 10.
    let rounded = (bits & 0x7fff_ffff) + 0x1000;
    let exp = (rounded >> 23) as i32 - 112;
    if exp <= 0 {
        return sign;
    }
    sign | ((exp.min(30) as u16) << 10) | (rounded >> 13 & 0x3ff) as u16
}

/// A baked map: the texture, and what the shader needs to read it.
pub struct Bake {
    pub image: Image,
    /// The shader's `grid`: see `lighting.wesl`.
    pub grid: Vec4,
    /// Half a texel, in UV.
    pub half_texel: Vec2,
    /// The lowest ground, in metres.
    pub lowest: f32,
}

/// Bakes a map for a sun towards `to_sun`, in the simulation's axes.
pub fn bake(map: &Heightmap, to_sun: Vec3) -> Bake {
    let g = Grid::heights(map);
    let mean = g.mean();
    let shadow = shadow_heights(&g, to_sun);
    let open = openness(&g);
    let level = box_blur(&g, FOG_REACH);
    // Relative to the mean, where half floats are finest.
    let data: Vec<u8> = (0..g.at.len())
        .flat_map(|k| {
            [
                (shadow[k] - mean).max(-2_000.0),
                open[k],
                level[k] - FOG_BELOW_M - mean,
                g.at[k] - mean,
            ]
        })
        .flat_map(|v| half(v).to_le_bytes())
        .collect();
    let mut image = Image::new(
        Extent3d {
            width: g.cols as u32,
            height: g.rows as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba16Float,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.sampler = ImageSampler::linear();
    let size = Vec2::new(g.cols as f32, g.rows as f32);
    let scale = 1.0 / (size * TEXEL_M);
    Bake {
        image,
        grid: Vec4::new(scale.x, scale.y, mean, 0.0),
        half_texel: 0.5 / size,
        lowest: g.at.iter().copied().fold(f32::INFINITY, f32::min),
    }
}

/// Side of the cloud noise, in texels.
const NOISE_PX: u32 = 256;

/// Smooth noise that tiles, in one channel.
pub fn noise() -> Image {
    let hash = |x: u32, y: u32, seed: u32| {
        let mut h = x
            .wrapping_mul(0x8da6_b343)
            .wrapping_add(y.wrapping_mul(0xd816_3841))
            .wrapping_add(seed.wrapping_mul(0xcb1a_b31f));
        h = (h ^ h >> 13).wrapping_mul(0x5bd1_e995);
        ((h ^ h >> 15) & 0xffff) as f32 / 65_535.0
    };
    let octave = |x: u32, y: u32, n: u32| {
        let cell = NOISE_PX / n;
        let (i, j) = (x / cell, y / cell);
        let s = |p: u32| {
            let t = ((p % cell) as f32 + 0.5) / cell as f32;
            t * t * (3.0 - 2.0 * t)
        };
        let (u, v) = (s(x), s(y));
        let at = |i: u32, j: u32| hash(i % n, j % n, n);
        let a = at(i, j) * (1.0 - u) + at(i + 1, j) * u;
        let b = at(i, j + 1) * (1.0 - u) + at(i + 1, j + 1) * u;
        a * (1.0 - v) + b * v
    };
    let data = (0..NOISE_PX * NOISE_PX)
        .map(|k| {
            let (x, y) = (k % NOISE_PX, k / NOISE_PX);
            let v = [(4, 0.45), (8, 0.28), (16, 0.17), (32, 0.1)]
                .iter()
                .map(|&(n, w)| octave(x, y, n) * w)
                .sum::<f32>();
            (v.clamp(0.0, 1.0) * 255.0).round() as u8
        })
        .collect();
    let mut image = Image::new(
        Extent3d {
            width: NOISE_PX,
            height: NOISE_PX,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::R8Unorm,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        ..default()
    });
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flat grid with a wall 100 m high along column `wall`.
    fn walled(wall: usize) -> Grid {
        let (cols, rows) = (40, 12);
        let at = (0..cols * rows)
            .map(|k| if k % cols == wall { 100.0 } else { 0.0 })
            .collect();
        Grid { cols, rows, at }
    }

    #[test]
    fn a_wall_shades_the_side_away_from_the_sun() {
        let g = walled(20);
        // From the west, 45° up: the shadow of 100 m is 5 texels long.
        let s = shadow_heights(&g, Vec3::new(-1.0, 0.0, 1.0));
        let row = &s[5 * g.cols..6 * g.cols];
        assert!((row[21] - 80.0).abs() < 1e-3, "{}", row[21]);
        assert!(row[24] > 0.0 && row[26] < 0.0);
        assert!(row[..20].iter().all(|&h| h < 0.0), "lit towards the sun");
        // From the east, the other side.
        let s = shadow_heights(&g, Vec3::new(1.0, 0.0, 1.0));
        let row = &s[5 * g.cols..6 * g.cols];
        assert!(row[16] > 0.0 && row[21] < 0.0);
        // From the south, along the wall: open ground stays lit.
        let s = shadow_heights(&g, Vec3::new(0.0, -1.0, 1.0));
        assert!(s[5 * g.cols + 10] < 0.0);
        // Diagonally, longer by the root of 2 per column.
        let s = shadow_heights(&g, Vec3::new(-1.0, -1.0, std::f32::consts::SQRT_2));
        assert!((s[8 * g.cols + 21] - (100.0 - 20.0 * std::f32::consts::SQRT_2)).abs() < 1e-3);
    }

    #[test]
    fn walls_hide_the_sky() {
        let g = walled(20);
        let o = openness(&g);
        let at = |c: usize| o[6 * g.cols + c];
        assert!(at(19) < 0.75 && at(19) > 0.3, "{}", at(19));
        assert!(at(19) < at(17) && at(17) < at(2));
        assert_eq!(at(20), 1.0, "the wall's top sees all of it");
    }

    #[test]
    fn a_box_blur_averages() {
        let g = Grid {
            cols: 5,
            rows: 3,
            at: (0..15).map(|k| k as f32).collect(),
        };
        let b = box_blur(&g, 1);
        assert_eq!(b[7], 7.0);
        // A corner averages the four in reach: 0, 1, 5 and 6.
        assert_eq!(b[0], 3.0);
        let all = box_blur(&g, 10);
        assert!(all.iter().all(|&v| (v - 7.0).abs() < 1e-5));
    }

    #[test]
    fn halves_round_to_nearest() {
        for (x, want) in [
            (0.0, 0x0000),
            (1.0, 0x3c00),
            (-2.0, 0xc000),
            (0.5, 0x3800),
            (65_504.0, 0x7bff),
            (0.333_251_95, 0x3555),
        ] {
            assert_eq!(half(x), want, "{x}");
        }
        // The mantissa's carry reaches the exponent.
        assert_eq!(half(1.999_99), 0x4000);
    }

    #[test]
    fn bakes_cover_the_map() {
        let map = Heightmap::generate_test_map(3, 101, 101);
        let b = bake(&map, Vec3::new(-1.0, -1.0, 0.8));
        assert_eq!(b.image.texture_descriptor.size.width, 51);
        // The far corner's UV is the centre of the last texel.
        let u = 1_000.0 * b.grid.x + b.half_texel.x;
        assert!((u - 50.5 / 51.0).abs() < 1e-5);
    }
}
