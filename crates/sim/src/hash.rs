//! State hashing.
//!
//! The state is hashed as a stream of 64-bit words. Floats enter through
//! `f32::to_bits`, so the hash sees exact bit patterns, and narrow fields
//! are packed into words by the caller where that is cheap. `std` hashers
//! are not used, because their output is not guaranteed to stay the same
//! across Rust versions.
//!
//! Large columns are split into chunks of [`CHUNK_ROWS`] rows. The chunks
//! are hashed in parallel, each from a fresh hasher, and their digests are
//! fed to the parent hasher in chunk order. Chunk boundaries depend only on
//! the row count, so the result does not depend on the thread count.

use rayon::prelude::*;

/// Rows per chunk when hashing a column in parallel.
pub const CHUNK_ROWS: usize = 2_048;

const SEED: u64 = 0x243F_6A88_85A3_08D3;
const PRIME: u64 = 0x9E37_79B9_7F4A_7C15;

/// A word-wise 64-bit hasher. Each word is folded in by a xor, an odd
/// multiply and a xor-shift, each of which is invertible, so no step loses
/// state. [`finish`](Self::finish) applies a full avalanche.
#[derive(Clone, Debug)]
pub struct StateHasher {
    state: u64,
}

impl Default for StateHasher {
    fn default() -> Self {
        Self::new()
    }
}

impl StateHasher {
    pub const fn new() -> Self {
        Self { state: SEED }
    }

    #[inline]
    pub fn write_u64(&mut self, v: u64) {
        let h = (self.state ^ v).wrapping_mul(PRIME);
        self.state = h ^ (h >> 29);
    }

    #[inline]
    pub fn write_u8(&mut self, v: u8) {
        self.write_u64(u64::from(v));
    }

    #[inline]
    pub fn write_u16(&mut self, v: u16) {
        self.write_u64(u64::from(v));
    }

    #[inline]
    pub fn write_u32(&mut self, v: u32) {
        self.write_u64(u64::from(v));
    }

    /// Two `u32`s in one word.
    #[inline]
    pub fn write_u32x2(&mut self, a: u32, b: u32) {
        self.write_u64(u64::from(a) | u64::from(b) << 32);
    }

    #[inline]
    pub fn write_f32(&mut self, v: f32) {
        self.write_u32(v.to_bits());
    }

    /// Two `f32`s in one word.
    #[inline]
    pub fn write_f32x2(&mut self, a: f32, b: f32) {
        self.write_u32x2(a.to_bits(), b.to_bits());
    }

    /// Hashes a column: its length, then the digest of each chunk of
    /// [`CHUNK_ROWS`] rows, in order. `row` writes one row into a hasher.
    /// Chunks are hashed in parallel.
    pub fn write_column<T: Sync>(&mut self, col: &[T], row: impl Fn(&mut Self, &T) + Sync) {
        self.write_u64(col.len() as u64);
        let digests: Vec<u64> = col
            .par_chunks(CHUNK_ROWS)
            .map(|chunk| {
                let mut h = Self::new();
                for x in chunk {
                    row(&mut h, x);
                }
                h.finish()
            })
            .collect();
        for d in digests {
            self.write_u64(d);
        }
    }

    pub const fn finish(&self) -> u64 {
        crate::rng::mix64(self.state ^ PRIME)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values() {
        // Pins the hash: a change here changes every recorded hash.
        let h = StateHasher::new();
        assert_eq!(h.finish(), crate::rng::mix64(SEED ^ PRIME));
        let mut h = StateHasher::new();
        h.write_u64(1);
        h.write_u64(2);
        assert_eq!(h.finish(), 0x3BF6_59CD_409F_2672);
    }

    #[test]
    fn order_and_values_matter() {
        let hash = |words: &[u64]| {
            let mut h = StateHasher::new();
            for &w in words {
                h.write_u64(w);
            }
            h.finish()
        };
        let base = hash(&[1, 2, 3]);
        assert_ne!(base, hash(&[2, 1, 3]));
        assert_ne!(base, hash(&[1, 2, 4]));
        assert_ne!(base, hash(&[1, 2, 3, 0]));
        assert_ne!(hash(&[0]), hash(&[]));
        assert_ne!(hash(&[0, 0]), hash(&[0]));
    }

    #[test]
    fn packed_writes() {
        let mut a = StateHasher::new();
        a.write_f32x2(1.0, -2.0);
        let mut b = StateHasher::new();
        b.write_u64(u64::from(1.0f32.to_bits()) | u64::from((-2.0f32).to_bits()) << 32);
        assert_eq!(a.finish(), b.finish());
    }

    /// A column hashes to its length followed by each chunk's digest,
    /// whatever the thread count.
    #[test]
    fn columns_match_serial_on_any_thread_count() {
        let col: Vec<u32> = (0..10_000u32)
            .map(|i| i.wrapping_mul(2_654_435_761))
            .collect();
        let mut serial = StateHasher::new();
        serial.write_u64(col.len() as u64);
        for chunk in col.chunks(CHUNK_ROWS) {
            let mut h = StateHasher::new();
            for &x in chunk {
                h.write_u32(x);
            }
            serial.write_u64(h.finish());
        }
        for threads in [1, 3, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            let mut h = StateHasher::new();
            pool.install(|| h.write_column(&col, |h, &x| h.write_u32(x)));
            assert_eq!(h.finish(), serial.finish(), "{threads} threads");
        }
        // A change in any row changes the hash.
        let mut changed = col.clone();
        changed[9_999] ^= 1;
        let mut h = StateHasher::new();
        h.write_column(&changed, |h, &x| h.write_u32(x));
        assert_ne!(h.finish(), serial.finish());
    }
}
