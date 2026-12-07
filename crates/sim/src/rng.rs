//! Counter-based random numbers.
//!
//! Each value is a pure function of (match seed, tick, entity ID, stream).
//! There is no generator state, so parallel phases can draw numbers in any
//! order and still get the same results.

/// Stream numbers keep unrelated uses of the generator apart.
pub mod stream {
    /// Test-map generation. One stream per noise octave, from this base.
    pub const TERRAIN: u64 = 0x1000;
    /// Test-map ridges.
    pub const TERRAIN_RIDGE: u64 = 0x1800;
    /// Weapon spread. One stream per weapon slot, from this base.
    pub const WEAPON_SPREAD: u64 = 0x2000;
    /// When each of a defeated player's units and structures is
    /// destroyed, keyed by the defeat tick.
    pub const DEFEAT: u64 = 0x3000;
    /// Blip keys, keyed by the viewer in place of the tick.
    pub const BLIP_KEY: u64 = 0x4000;
    /// How a dying aircraft falls. A few streams from this base.
    pub const FALL: u64 = 0x5000;
}

/// The splitmix64 finaliser: a bijective 64-bit mixing function.
#[inline]
pub const fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Returns a random `u64` for the given key.
///
/// The key parts are folded in one at a time, each followed by a full mix,
/// so that swapping two parts gives an unrelated value.
#[inline]
pub const fn rand_u64(seed: u64, tick: u32, entity: u64, stream: u64) -> u64 {
    const GOLDEN: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut h = mix64(seed ^ GOLDEN);
    h = mix64(h ^ (tick as u64).wrapping_add(GOLDEN));
    h = mix64(h ^ entity.wrapping_add(GOLDEN.wrapping_mul(2)));
    mix64(h ^ stream.wrapping_add(GOLDEN.wrapping_mul(3)))
}

/// Returns a random `f32` in `[0, 1)` for the given key.
#[inline]
pub fn rand_f32(seed: u64, tick: u32, entity: u64, stream: u64) -> f32 {
    unit_f32(rand_u64(seed, tick, entity, stream))
}

/// Maps the top 24 bits of `bits` to an `f32` in `[0, 1)`. The conversion
/// is exact, because an `f32` has a 24-bit significand.
#[inline]
pub fn unit_f32(bits: u64) -> f32 {
    (bits >> 40) as f32 * (1.0 / (1u32 << 24) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_range() {
        assert_eq!(unit_f32(0), 0.0);
        assert!(unit_f32(u64::MAX) < 1.0);
        for i in 0..10_000 {
            let v = rand_f32(7, i, 3, 1);
            assert!((0.0..1.0).contains(&v));
        }
    }

    #[test]
    fn key_parts_matter() {
        let base = rand_u64(1, 2, 3, 4);
        assert_ne!(base, rand_u64(2, 2, 3, 4));
        assert_ne!(base, rand_u64(1, 3, 3, 4));
        assert_ne!(base, rand_u64(1, 2, 4, 4));
        assert_ne!(base, rand_u64(1, 2, 3, 5));
        assert_ne!(rand_u64(0, 0, 1, 2), rand_u64(0, 0, 2, 1));
    }

    #[test]
    fn known_value() {
        // Pins the generator: a change here changes every replay.
        assert_eq!(rand_u64(0, 0, 0, 0), 4_489_601_421_257_606_716);
        assert_eq!(mix64(0), 0);
        assert_eq!(mix64(1), 0x5692_161D_100B_05E5);
    }

    #[test]
    fn roughly_uniform() {
        let mut buckets = [0u32; 10];
        let n = 100_000;
        for i in 0..n {
            let v = rand_f32(42, 0, i, 0);
            buckets[(v * 10.0) as usize] += 1;
        }
        for b in buckets {
            assert!((9_000..11_000).contains(&b), "bucket count {b}");
        }
    }
}
