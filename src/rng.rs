//! Deterministic randomness.
//!
//! The cell simulation uses a *stateless* hash of (seed, tick, x, y, salt), so
//! the random number a cell sees does not depend on which thread processed it
//! or in what order - this is what makes the multithreaded update
//! bit-for-bit reproducible.

#[inline(always)]
pub fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}

#[inline(always)]
pub fn cell_hash(seed: u64, tick: u64, x: usize, y: usize, salt: u64) -> u64 {
    mix64(
        seed ^ tick.wrapping_mul(0x9E3779B97F4A7C15)
            ^ (x as u64).wrapping_mul(0xC2B2AE3D27D4EB4F)
            ^ (y as u64).wrapping_mul(0x165667B19E3779F9)
            ^ salt.wrapping_mul(0xD6E8FEB86659FD93),
    )
}

/// Small sequential RNG (SplitMix64) for level generation and entities.
#[derive(Clone, Debug)]
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng { state: seed ^ 0x5DEECE66D }
    }
    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E3779B97F4A7C15);
        mix64(self.state)
    }
    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }
    /// Uniform in [lo, hi] inclusive.
    #[inline]
    pub fn range(&mut self, lo: i32, hi: i32) -> i32 {
        if hi <= lo {
            return lo;
        }
        lo + (self.next_u64() % ((hi - lo + 1) as u64)) as i32
    }
    #[inline]
    pub fn chance(&mut self, p: f32) -> bool {
        self.f32() < p
    }
    #[inline]
    pub fn f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / (1u32 << 24) as f32
    }
}
