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

/// Relief of the test map's rolling noise, as a fraction of the map's
/// extent, up to [`NOISE_MAX_M`]. Small maps get gentle hills rather than
/// cliffs, so noise alone stays below the navigation grid's slope limit.
const NOISE_RELIEF_PER_M: f32 = 0.03;
const NOISE_MAX_M: f32 = 300.0;

/// One ridge per this much map area, in square metres.
const RIDGE_AREA_M2: f32 = 6.0e6;
/// Ridge length and spacing scale with the map up to this extent.
const RIDGE_FULL_SCALE_M: f32 = 8_000.0;
/// Width of a ridge's flat crest, either side of its axis.
const RIDGE_CREST_M: f32 = 5.0;
/// Gaps in a ridge ramp up to full height over this distance.
const RIDGE_RAMP_M: f32 = 30.0;
/// Ridge ends taper over this distance.
const RIDGE_TAPER_M: f32 = 150.0;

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
        h.write_u32x2(cols, rows);
        h.write_column(&heights, |h, &v| h.write_u16(v));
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

    /// Generates a test map: fractal value noise with steep ridges.
    ///
    /// The noise's largest octave has a wavelength of up to 5,120 m (less
    /// on small maps), and each further octave halves the wavelength and
    /// amplitude, down to 40 m. Its relief grows with the map, up to
    /// 300 m. On top of it sit straight ridges with cliff-like flanks
    /// (slope 2), too steep for land units, broken by gaps every few
    /// hundred metres, so paths must find a way round or through. Every
    /// random value comes from the counter-based generator, so the map
    /// depends only on `seed` and the size.
    pub fn generate_test_map(seed: u64, cols: u32, rows: u32) -> Self {
        assert!(cols >= 2 && rows >= 2, "a heightmap needs 2 × 2 samples");
        let extent = (cols.max(rows) - 1) as f32 * SAMPLE_SPACING_M;
        let size = Vec2::new(
            (cols - 1) as f32 * SAMPLE_SPACING_M,
            (rows - 1) as f32 * SAMPLE_SPACING_M,
        );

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
        let relief = (extent * NOISE_RELIEF_PER_M).min(NOISE_MAX_M);
        let noise_scale = relief / total_amplitude;
        let ridges = Ridge::generate(seed, size);

        let mut heights = vec![0u16; cols as usize * rows as usize];
        heights
            .par_chunks_mut(cols as usize)
            .enumerate()
            .for_each(|(row, out)| {
                let y = row as f32 * SAMPLE_SPACING_M;
                let mut line: Vec<f32> = (0..cols)
                    .map(|col| {
                        let x = col as f32 * SAMPLE_SPACING_M;
                        let mut n = 0.0f32;
                        for o in &octaves {
                            n += o.sample(x, y);
                        }
                        n * noise_scale
                    })
                    .collect();
                for r in ridges.iter().filter(|r| r.lo.y <= y && y <= r.hi.y) {
                    let c0 = (r.lo.x / SAMPLE_SPACING_M).max(0.0) as usize;
                    let c1 = ((r.hi.x / SAMPLE_SPACING_M) as usize + 1).min(cols as usize);
                    for (col, h) in line.iter_mut().enumerate().take(c1).skip(c0) {
                        *h += r.height_at(Vec2::new(col as f32 * SAMPLE_SPACING_M, y));
                    }
                }
                for (h, m) in out.iter_mut().zip(line) {
                    // Adding 0.5 and truncating rounds to nearest.
                    let m = m.clamp(0.0, TEST_MAP_MAX_HEIGHT_M);
                    *h = (m / METRES_PER_UNIT + 0.5) as u16;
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

/// A straight ridge with a flat crest, linear flanks and gaps.
struct Ridge {
    centre: Vec2,
    /// Unit vector along the ridge.
    axis: Vec2,
    half_length: f32,
    height: f32,
    flank: f32,
    /// Centres of the gaps, along the axis from the centre.
    gaps: Vec<f32>,
    gap_half_width: f32,
    /// Bounding box.
    lo: Vec2,
    hi: Vec2,
}

impl Ridge {
    fn generate(seed: u64, size: Vec2) -> Vec<Self> {
        let count = (size.x * size.y / RIDGE_AREA_M2 + 0.5) as u64;
        let scale = (size.x.max(size.y) / RIDGE_FULL_SCALE_M).min(1.0);
        (0..count)
            .map(|k| {
                let r = |j: u32| rand_f32(seed, j, k, rng::stream::TERRAIN_RIDGE);
                let centre = Vec2::new(r(0) * size.x, r(1) * size.y);
                let angle = r(2) * std::f32::consts::PI;
                let axis = Vec2::new(libm::cosf(angle), libm::sinf(angle));
                let half_length = (1_500.0 + 2_500.0 * r(3)) * scale * 0.5;
                let height = (60.0 + 50.0 * r(4)) * scale.max(0.3);
                let flank = height * 0.5;
                let spacing = (500.0 + 400.0 * r(5)) * scale.max(0.3);
                let gap_half_width = (80.0 + 60.0 * r(6)) * 0.5;
                let mut gaps = Vec::new();
                let mut s = -half_length + spacing * (0.3 + 0.4 * r(7));
                while s < half_length {
                    gaps.push(s);
                    s += spacing;
                }
                let reach = half_length + RIDGE_CREST_M + flank;
                let ext = Vec2::new(axis.x.abs(), axis.y.abs()) * half_length
                    + Vec2::new(RIDGE_CREST_M + flank, RIDGE_CREST_M + flank);
                debug_assert!(ext.x <= reach + 1.0 && ext.y <= reach + 1.0);
                Self {
                    centre,
                    axis,
                    half_length,
                    height,
                    flank,
                    gaps,
                    gap_half_width,
                    lo: centre - ext,
                    hi: centre + ext,
                }
            })
            .collect()
    }

    fn height_at(&self, p: Vec2) -> f32 {
        let d = p - self.centre;
        let along = d.dot(self.axis);
        let across = (d.x * self.axis.y - d.y * self.axis.x).abs();
        let cross = 1.0 - ((across - RIDGE_CREST_M) / self.flank).clamp(0.0, 1.0);
        if cross <= 0.0 {
            return 0.0;
        }
        let mut lengthwise =
            smoothstep(((self.half_length - along.abs()) / RIDGE_TAPER_M).clamp(0.0, 1.0));
        for &g in &self.gaps {
            let x = ((along - g).abs() - self.gap_half_width) / RIDGE_RAMP_M;
            lengthwise = lengthwise.min(smoothstep(x.clamp(0.0, 1.0)));
        }
        self.height * cross * lengthwise
    }
}

/// One octave of value noise: random values on a square lattice, blended
/// with a smoothstep.
pub(crate) struct Octave {
    inv_wavelength: f32,
    amplitude: f32,
    stride: usize,
    values: Vec<f32>,
}

impl Octave {
    pub(crate) fn new(seed: u64, index: u64, wavelength: f32, amplitude: f32, extent: f32) -> Self {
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

    pub(crate) fn sample(&self, x: f32, y: f32) -> f32 {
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

pub(crate) fn smoothstep(t: f32) -> f32 {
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
