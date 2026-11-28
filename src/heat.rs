//! Heat diffusion kernel (explicit Jacobi step), scalar + AVX2 SIMD.
//!
//! For every cell `a` with 4-neighbours `n`:
//!
//! ```text
//!   s   = sum_n k[n] * (T[n] - T[a])
//!   dT  = (k[a] * s) >> 19                    // conduction
//!       + ((AMBIENT - T[a]) * loss[a]) >> 12  // radiative loss to ambient
//! ```
//!
//! `k` and `loss` are per-material tables. Integer-only arithmetic means
//! the AVX2 and scalar paths produce bit-identical results (verified by a
//! unit test), which keeps the simulation deterministic on any CPU.
//!
//! The AVX2 path looks up the per-material coefficients with `pshufb`
//! (two 16-entry tables + blend for 32 materials), widens to i32 lanes and
//! processes 8 cells per iteration.

use crate::material::AMBIENT;

pub const T_MIN: i32 = -273;
pub const T_MAX: i32 = 4000;

#[derive(Clone, Copy)]
pub struct HeatTables {
    pub k: [u8; 32],
    pub loss: [u8; 32],
}

/// One cell, with full boundary handling (edges are insulating).
#[inline(always)]
pub unsafe fn heat_cell(mat: *const u8, temp: *const i16, w: usize, h: usize, x: usize, y: usize, tb: &HeatTables) -> i16 {
    let i = y * w + x;
    let tc = *temp.add(i) as i32;
    let ma = *mat.add(i) as usize;
    let kc = tb.k[ma] as i32;
    let mut s = 0i32;
    if x > 0 {
        let j = i - 1;
        s += tb.k[*mat.add(j) as usize] as i32 * (*temp.add(j) as i32 - tc);
    }
    if x + 1 < w {
        let j = i + 1;
        s += tb.k[*mat.add(j) as usize] as i32 * (*temp.add(j) as i32 - tc);
    }
    if y > 0 {
        let j = i - w;
        s += tb.k[*mat.add(j) as usize] as i32 * (*temp.add(j) as i32 - tc);
    }
    if y + 1 < h {
        let j = i + w;
        s += tb.k[*mat.add(j) as usize] as i32 * (*temp.add(j) as i32 - tc);
    }
    let dt = (kc * s) >> 19;
    let amb = ((AMBIENT as i32 - tc) * tb.loss[ma] as i32) >> 12;
    (tc + dt + amb).clamp(T_MIN, T_MAX) as i16
}

/// Scalar row span [x0, x1).
pub unsafe fn heat_span_scalar(
    mat: *const u8, temp: *const i16, out: *mut i16, w: usize, h: usize, y: usize, x0: usize, x1: usize, tb: &HeatTables,
) {
    for x in x0..x1 {
        *out.add(y * w + x) = heat_cell(mat, temp, w, h, x, y, tb);
    }
}

#[cfg(target_arch = "x86_64")]
mod avx2 {
    use super::*;
    use std::arch::x86_64::*;

    #[inline(always)]
    unsafe fn lut8(tlo: __m128i, thi: __m128i, m: __m128i) -> __m256i {
        let lo = _mm_shuffle_epi8(tlo, m);
        let hi = _mm_shuffle_epi8(thi, m);
        let b16 = _mm_set1_epi8(16);
        let sel = _mm_cmpeq_epi8(_mm_and_si128(m, b16), b16);
        _mm256_cvtepu8_epi32(_mm_blendv_epi8(lo, hi, sel))
    }

    #[inline(always)]
    unsafe fn ld_t(p: *const i16) -> __m256i {
        _mm256_cvtepi16_epi32(_mm_loadu_si128(p as *const __m128i))
    }

    #[inline(always)]
    unsafe fn ld_m(p: *const u8) -> __m128i {
        _mm_loadl_epi64(p as *const __m128i)
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn heat_span(
        mat: *const u8, temp: *const i16, out: *mut i16, w: usize, h: usize, y: usize, x0: usize, x1: usize, tb: &HeatTables,
    ) {
        // Interior rows only use the vector path; neighbours must exist.
        if y == 0 || y + 1 >= h {
            return heat_span_scalar(mat, temp, out, w, h, y, x0, x1, tb);
        }
        let mut x = x0;
        // left edge cell scalar
        while x < x1 && x == 0 {
            *out.add(y * w + x) = heat_cell(mat, temp, w, h, x, y, tb);
            x += 1;
        }
        let k_lo = _mm_loadu_si128(tb.k.as_ptr() as *const __m128i);
        let k_hi = _mm_loadu_si128(tb.k.as_ptr().add(16) as *const __m128i);
        let l_lo = _mm_loadu_si128(tb.loss.as_ptr() as *const __m128i);
        let l_hi = _mm_loadu_si128(tb.loss.as_ptr().add(16) as *const __m128i);
        let amb = _mm256_set1_epi32(AMBIENT as i32);
        let tmin = _mm256_set1_epi32(T_MIN);
        let tmax = _mm256_set1_epi32(T_MAX);
        while x + 8 <= x1 && x + 8 < w {
            let i = y * w + x;
            let mc = ld_m(mat.add(i));
            let kc = lut8(k_lo, k_hi, mc);
            let lc = lut8(l_lo, l_hi, mc);
            let kl = lut8(k_lo, k_hi, ld_m(mat.add(i - 1)));
            let kr = lut8(k_lo, k_hi, ld_m(mat.add(i + 1)));
            let ku = lut8(k_lo, k_hi, ld_m(mat.add(i - w)));
            let kd = lut8(k_lo, k_hi, ld_m(mat.add(i + w)));
            let tc = ld_t(temp.add(i));
            let tl = ld_t(temp.add(i - 1));
            let tr = ld_t(temp.add(i + 1));
            let tu = ld_t(temp.add(i - w));
            let td = ld_t(temp.add(i + w));
            let mut s = _mm256_mullo_epi32(kl, _mm256_sub_epi32(tl, tc));
            s = _mm256_add_epi32(s, _mm256_mullo_epi32(kr, _mm256_sub_epi32(tr, tc)));
            s = _mm256_add_epi32(s, _mm256_mullo_epi32(ku, _mm256_sub_epi32(tu, tc)));
            s = _mm256_add_epi32(s, _mm256_mullo_epi32(kd, _mm256_sub_epi32(td, tc)));
            let dt = _mm256_srai_epi32(_mm256_mullo_epi32(kc, s), 19);
            let da = _mm256_srai_epi32(_mm256_mullo_epi32(_mm256_sub_epi32(amb, tc), lc), 12);
            let mut nt = _mm256_add_epi32(tc, _mm256_add_epi32(dt, da));
            nt = _mm256_min_epi32(_mm256_max_epi32(nt, tmin), tmax);
            let packed = _mm256_permute4x64_epi64(_mm256_packs_epi32(nt, nt), 0b00_00_10_00);
            _mm_storeu_si128(out.add(i) as *mut __m128i, _mm256_castsi256_si128(packed));
            x += 8;
        }
        while x < x1 {
            *out.add(y * w + x) = heat_cell(mat, temp, w, h, x, y, tb);
            x += 1;
        }
    }
}

/// Global switch to force the scalar kernel (used by the determinism test to
/// prove SIMD and scalar produce identical simulations).
pub static FORCE_SCALAR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub type SpanFn = unsafe fn(*const u8, *const i16, *mut i16, usize, usize, usize, usize, usize, &HeatTables);

/// Pick the best kernel for this CPU (once).
pub fn select_kernel(force_scalar: bool) -> (SpanFn, &'static str) {
    #[cfg(target_arch = "x86_64")]
    {
        let force = force_scalar || FORCE_SCALAR.load(std::sync::atomic::Ordering::Relaxed);
        if !force && std::is_x86_feature_detected!("avx2") {
            return (avx2::heat_span as SpanFn, "avx2");
        }
    }
    let _ = force_scalar;
    (heat_span_scalar as SpanFn, "scalar")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::*;
    use crate::rng::Rng;

    #[test]
    fn simd_matches_scalar() {
        let (w, h) = (77usize, 13usize);
        let mut r = Rng::new(7);
        let mat: Vec<u8> = (0..w * h).map(|_| r.range(0, COUNT as i32 - 1) as u8).collect();
        let temp: Vec<i16> = (0..w * h).map(|_| r.range(-273, 4000) as i16).collect();
        let tb = HeatTables { k: thermal_k_table(), loss: ambient_loss_table() };
        let mut a = vec![0i16; w * h];
        let mut b = vec![0i16; w * h];
        let (f, _) = select_kernel(false);
        for y in 0..h {
            unsafe {
                heat_span_scalar(mat.as_ptr(), temp.as_ptr(), a.as_mut_ptr(), w, h, y, 0, w, &tb);
                f(mat.as_ptr(), temp.as_ptr(), b.as_mut_ptr(), w, h, y, 0, w, &tb);
            }
        }
        assert_eq!(a, b);
    }
}
