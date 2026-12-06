//! Terrain heightmap and a seeded test-map generator.

use rayon::prelude::*;

use crate::hash::StateHasher;
use crate::math::Vec2;
use crate::rng::{self, rand_f32};

/// Distance between neighbouring samples, in metres.
pub const SAMPLE_SPACING_M: f32 = 10.0;

/// Height of one `u16` step, in metres.
///
/// 1/64 m is a power of two, so converting a stored height to metres is
/// exact. The range is 0 m to just under 1,024 m.
pub const METRES_PER_UNIT: f32 = 1.0 / 64.0;

/// Highest point the test-map generator produces, in metres.
pub const TEST_MAP_MAX_HEIGHT_M: f32 = 400.0;

/// A grid of `u16` heights at [`SAMPLE_SPACING_M`] spacing.
///
/// Sample `(col, row)` sits at `(col * 10 m, row * 10 m)`, so the map covers
/// `[0, (cols - 1) * 10] × [0, (rows - 1) * 10]` metres.
#[derive(Clone, Debug)]
pub struct Heightmap {
    cols: u32,
    rows: u32,
    heights: Vec<u16>,
    digest: u64,
}

impl Heightmap {
    /// Builds a heightmap from row-major samples.
    ///
    /// # Panics
    ///
    /// If either side has fewer than 2 samples, or `heights` has the wrong
    /// length.
    pub fn from_raw(cols: u32, rows: u32, heights: Vec<u16>) -> Self {
        assert!(cols >= 2 && rows >= 2, "a heightmap needs 2 × 2 samples");
        assert_eq!(heights.len(), cols as usize * rows as usize);
        let mut h = StateHasher::new();
        h.write_u32(cols);
        h.write_u32(rows);
        for &v in &heights {
            h.write_u16(v);
        }
        Self {
            cols,
            rows,
            heights,
            digest: h.finish(),
        }
    }

    /// A flat map at height zero.
    pub fn flat(cols: u32, rows: u32) -> Self {
        Self::from_raw(cols, rows, vec![0; cols as usize * rows as usize])
    }

    /// Generates a test map of fractal value noise.
    ///
    /// The largest octave has a wavelength of up to 5,120 m (less on small
    /// maps), and each further octave halves the wavelength and amplitude,
    /// down to 40 m. Every lattice value comes from the counter-based
    /// generator, so the map depends only on `seed` and the size.
    pub fn generate_test_map(seed: u64, cols: u32, rows: u32) -> Self {
        assert!(cols >= 2 && rows >= 2, "a heightmap needs 2 × 2 samples");
        let extent = (cols.max(rows) - 1) as f32 * SAMPLE_SPACING_M;

        let mut wavelength = 5120.0f32;
        while wavelength > 80.0 && wavelength > extent * 0.5 {
            wavelength *= 0.5;
        }
        let mut octaves = Vec::new();
        let mut amplitude = 1.0f32;
        let mut total_amplitude = 0.0f32;
        let mut index = 0u64;
        while wavelength >= 40.0 {
            octaves.push(Octave::new(seed, index, wavelength, amplitude, extent));
            total_amplitude += amplitude;
            wavelength *= 0.5;
            amplitude *= 0.5;
            index += 1;
        }
        let scale = TEST_MAP_MAX_HEIGHT_M / (total_amplitude * METRES_PER_UNIT);

        let mut heights = vec![0u16; cols as usize * rows as usize];
        heights
            .par_chunks_mut(cols as usize)
            .enumerate()
            .for_each(|(row, out)| {
                let y = row as f32 * SAMPLE_SPACING_M;
                for (col, h) in out.iter_mut().enumerate() {
                    let x = col as f32 * SAMPLE_SPACING_M;
                    let mut n = 0.0f32;
                    for o in &octaves {
                        n += o.sample(x, y);
                    }
                    // `n` is in [0, total_amplitude), so this stays in range.
                    // Adding 0.5 and truncating rounds to nearest.
                    *h = (n * scale + 0.5) as u16;
                }
            });
        Self::from_raw(cols, rows, heights)
    }

    pub fn cols(&self) -> u32 {
        self.cols
    }

    pub fn rows(&self) -> u32 {
        self.rows
    }

    pub fn heights(&self) -> &[u16] {
        &self.heights
    }

    /// The stored height at a sample, in `u16` steps.
    pub fn raw(&self, col: u32, row: u32) -> u16 {
        self.heights[row as usize * self.cols as usize + col as usize]
    }

    /// The far corner of the map, in metres. The near corner is the origin.
    pub fn extent(&self) -> Vec2 {
        Vec2::new(
            (self.cols - 1) as f32 * SAMPLE_SPACING_M,
            (self.rows - 1) as f32 * SAMPLE_SPACING_M,
        )
    }

    /// Clamps a point into the map bounds.
    pub fn clamp(&self, p: Vec2) -> Vec2 {
        p.clamp(Vec2::ZERO, self.extent())
    }

    /// Terrain height in metres at `p`, by bilinear interpolation. Points
    /// outside the map are clamped to its edge.
    pub fn sample(&self, p: Vec2) -> f32 {
        let p = self.clamp(p);
        let gx = p.x / SAMPLE_SPACING_M;
        let gy = p.y / SAMPLE_SPACING_M;
        // `gx` and `gy` are not negative, so truncation is floor.
        let ix = (gx as u32).min(self.cols - 2);
        let iy = (gy as u32).min(self.rows - 2);
        let fx = gx - ix as f32;
        let fy = gy - iy as f32;
        let cols = self.cols as usize;
        let i = iy as usize * cols + ix as usize;
        let h00 = f32::from(self.heights[i]);
        let h10 = f32::from(self.heights[i + 1]);
        let h01 = f32::from(self.heights[i + cols]);
        let h11 = f32::from(self.heights[i + cols + 1]);
        let a = h00 + (h10 - h00) * fx;
        let b = h01 + (h11 - h01) * fx;
        (a + (b - a) * fy) * METRES_PER_UNIT
    }

    /// A hash of the size and every sample, computed once at construction.
    pub fn digest(&self) -> u64 {
        self.digest
    }
}

/// One octave of value noise: random values on a square lattice, blended
/// with a smoothstep.
struct Octave {
    inv_wavelength: f32,
    amplitude: f32,
    stride: usize,
    values: Vec<f32>,
}

impl Octave {
    fn new(seed: u64, index: u64, wavelength: f32, amplitude: f32, extent: f32) -> Self {
        // Two extra lattice points cover the far edge and rounding.
        let stride = (extent / wavelength) as usize + 2;
        let mut values = Vec::with_capacity(stride * stride);
        for j in 0..stride as u64 {
            for i in 0..stride as u64 {
                values.push(rand_f32(
                    seed,
                    0,
                    (j << 32) | i,
                    rng::stream::TERRAIN + index,
                ));
            }
        }
        Self {
            inv_wavelength: 1.0 / wavelength,
            amplitude,
            stride,
            values,
        }
    }

    fn sample(&self, x: f32, y: f32) -> f32 {
        let u = x * self.inv_wavelength;
        let v = y * self.inv_wavelength;
        let i = (u as usize).min(self.stride - 2);
        let j = (v as usize).min(self.stride - 2);
        let tx = smoothstep(u - i as f32);
        let ty = smoothstep(v - j as f32);
        let k = j * self.stride + i;
        let v00 = self.values[k];
        let v10 = self.values[k + 1];
        let v01 = self.values[k + self.stride];
        let v11 = self.values[k + self.stride + 1];
        let a = v00 + (v10 - v00) * tx;
        let b = v01 + (v11 - v01) * tx;
        (a + (b - a) * ty) * self.amplitude
    }
}

fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bilinear_sampling() {
        // 2 × 2 samples: heights 0, 64, 128, 192 steps = 0, 1, 2, 3 m.
        let map = Heightmap::from_raw(2, 2, vec![0, 64, 128, 192]);
        assert_eq!(map.sample(Vec2::new(0.0, 0.0)), 0.0);
        assert_eq!(map.sample(Vec2::new(10.0, 0.0)), 1.0);
        assert_eq!(map.sample(Vec2::new(0.0, 10.0)), 2.0);
        assert_eq!(map.sample(Vec2::new(10.0, 10.0)), 3.0);
        assert_eq!(map.sample(Vec2::new(5.0, 5.0)), 1.5);
        // Outside the map clamps to the edge.
        assert_eq!(map.sample(Vec2::new(-5.0, 50.0)), 2.0);
    }

    #[test]
    fn test_map_is_seeded() {
        let a = Heightmap::generate_test_map(1, 65, 65);
        let b = Heightmap::generate_test_map(1, 65, 65);
        let c = Heightmap::generate_test_map(2, 65, 65);
        assert_eq!(a.heights(), b.heights());
        assert_eq!(a.digest(), b.digest());
        assert_ne!(a.digest(), c.digest());
    }

    #[test]
    fn test_map_in_range_and_not_flat() {
        let map = Heightmap::generate_test_map(9, 201, 151);
        let max = TEST_MAP_MAX_HEIGHT_M / METRES_PER_UNIT;
        let hs = map.heights();
        assert!(hs.iter().all(|&h| f32::from(h) <= max));
        let lo = hs.iter().min().unwrap();
        let hi = hs.iter().max().unwrap();
        assert!(hi - lo > 1000, "range {lo}..{hi} is too flat");
    }
}
