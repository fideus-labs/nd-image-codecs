//! SIMD lane for the reversible 5/3 DWT.
//!
//! The scalar [`super::forward_53`] is the conformance oracle; this lane is
//! **bit-identical** to it (differential tests enforce) but restructures the
//! vertical pass to operate on whole rows — contiguous memory the lifting
//! kernels stream through with NEON on aarch64, AVX2 on x86-64 (runtime
//! detected), or an autovectorizable portable loop elsewhere. Each level runs
//! vertical and horizontal lifting as one pass down the rows, so every row is
//! read once while it is in cache instead of once per lifting step. The
//! horizontal step splits each row into its bands and lifts them in place,
//! short bands through the same kernels.
//!
//! Mirrors `OpenJPH`'s per-ISA `ojph_transform_*` translation units; lane
//! selection happens once per transform call, never in inner loops.
//!
//! [`forward_53`] and [`inverse_53`] transform a plane anchored at the canvas
//! origin. [`inverse_53_at`] is the inverse for a plane anywhere on the
//! reference grid, bit-identical to [`super::inverse_53_at`]; the decoder
//! calls it. A level that starts on an odd coordinate in either axis starts
//! with a high-pass sample there. That is decided **outside the kernels**: a
//! row kernel computes `dst op= f(a, b)` on three rows and does not know
//! which rows it is given, so parity only changes which rows and which band
//! each call receives. There is no forward lane at an origin, because the
//! writer only encodes planes at the origin.
//!
//! `unsafe` lives only in the two `core::arch` lanes below, each of which
//! carries its own narrowly scoped `allow(unsafe_code)`. Everything else in
//! this file — the row splitter, the vertical passes, the de/interleave, the
//! public entry points — is covered by the workspace `deny`.

extern crate alloc;

use alloc::vec;

use ndic_core::Result;

use super::{check_geometry, level_dims, level_span, undo_predict, undo_update};

/// A row-lifting kernel: combines two neighbor rows into a destination row.
type RowKernel = fn(dst: &mut [i32], a: &[i32], b: &[i32]);

/// The four 5/3 row kernels of one lane.
#[derive(Clone, Copy)]
struct Kernels {
    /// `dst -= (a + b) >> 1` — forward predict.
    predict_sub: RowKernel,
    /// `dst += (a + b + 2) >> 2` — forward update.
    update_add: RowKernel,
    /// `dst -= (a + b + 2) >> 2` — inverse update, wrapping: see [`super::undo_update`].
    update_sub: RowKernel,
    /// `dst += (a + b) >> 1` — inverse predict, wrapping.
    predict_add: RowKernel,
}

/// Portable kernels; the chunked loops autovectorize on most targets.
#[cfg_attr(target_arch = "aarch64", allow(dead_code))] // NEON is baseline there
mod portable {
    pub fn predict_sub(dst: &mut [i32], a: &[i32], b: &[i32]) {
        for ((d, &x), &y) in dst.iter_mut().zip(a).zip(b) {
            *d -= (x + y) >> 1;
        }
    }
    pub fn update_add(dst: &mut [i32], a: &[i32], b: &[i32]) {
        for ((d, &x), &y) in dst.iter_mut().zip(a).zip(b) {
            *d += (x + y + 2) >> 2;
        }
    }
    pub fn update_sub(dst: &mut [i32], a: &[i32], b: &[i32]) {
        for ((d, &x), &y) in dst.iter_mut().zip(a).zip(b) {
            *d = crate::dwt::undo_update(*d, x, y);
        }
    }
    pub fn predict_add(dst: &mut [i32], a: &[i32], b: &[i32]) {
        for ((d, &x), &y) in dst.iter_mut().zip(a).zip(b) {
            *d = crate::dwt::undo_predict(*d, x, y);
        }
    }
    pub const KERNELS: super::Kernels = super::Kernels {
        predict_sub,
        update_add,
        update_sub,
        predict_add,
    };
}

/// NEON kernels (aarch64 baseline — always available).
///
/// `unsafe` is unavoidable here: `vld1q_s32` / `vst1q_s32` take raw pointers,
/// and `core::simd` — the only safe alternative — is still unstable in 1.98.
/// The scope is this module and nothing else.
#[cfg(target_arch = "aarch64")]
#[allow(unsafe_code)]
mod neon {
    use core::arch::aarch64::{
        int32x4_t, vaddq_s32, vdupq_n_s32, vld1q_s32, vshrq_n_s32, vst1q_s32, vsubq_s32,
    };

    #[inline]
    unsafe fn rows(
        dst: &mut [i32],
        a: &[i32],
        b: &[i32],
        step: impl Fn(int32x4_t, int32x4_t, int32x4_t) -> int32x4_t,
        tail: impl Fn(i32, i32, i32) -> i32,
    ) {
        let len = dst.len();
        let mut i = 0;
        // SAFETY: NEON is part of the aarch64 baseline ABI; all loads and
        // stores stay within `..len - 3` of equally sized slices.
        unsafe {
            while i + 4 <= len {
                let vd = vld1q_s32(dst.as_ptr().add(i));
                let va = vld1q_s32(a.as_ptr().add(i));
                let vb = vld1q_s32(b.as_ptr().add(i));
                vst1q_s32(dst.as_mut_ptr().add(i), step(vd, va, vb));
                i += 4;
            }
        }
        while i < len {
            dst[i] = tail(dst[i], a[i], b[i]);
            i += 1;
        }
    }

    pub fn predict_sub(dst: &mut [i32], a: &[i32], b: &[i32]) {
        // SAFETY: see `rows`.
        unsafe {
            rows(
                dst,
                a,
                b,
                |d, x, y| vsubq_s32(d, vshrq_n_s32::<1>(vaddq_s32(x, y))),
                |d, x, y| d - ((x + y) >> 1),
            );
        }
    }
    pub fn update_add(dst: &mut [i32], a: &[i32], b: &[i32]) {
        // SAFETY: see `rows`.
        unsafe {
            rows(
                dst,
                a,
                b,
                |d, x, y| {
                    vaddq_s32(
                        d,
                        vshrq_n_s32::<2>(vaddq_s32(vaddq_s32(x, y), vdupq_n_s32(2))),
                    )
                },
                |d, x, y| d + ((x + y + 2) >> 2),
            );
        }
    }
    pub fn update_sub(dst: &mut [i32], a: &[i32], b: &[i32]) {
        // SAFETY: see `rows`.
        unsafe {
            rows(
                dst,
                a,
                b,
                |d, x, y| {
                    vsubq_s32(
                        d,
                        vshrq_n_s32::<2>(vaddq_s32(vaddq_s32(x, y), vdupq_n_s32(2))),
                    )
                },
                crate::dwt::undo_update,
            );
        }
    }
    pub fn predict_add(dst: &mut [i32], a: &[i32], b: &[i32]) {
        // SAFETY: see `rows`.
        unsafe {
            rows(
                dst,
                a,
                b,
                |d, x, y| vaddq_s32(d, vshrq_n_s32::<1>(vaddq_s32(x, y))),
                crate::dwt::undo_predict,
            );
        }
    }
    pub const KERNELS: super::Kernels = super::Kernels {
        predict_sub,
        update_add,
        update_sub,
        predict_add,
    };
}

/// AVX2 kernels (x86-64, runtime detected).
///
/// `unsafe` is unavoidable here for the same reason as [`neon`], plus the
/// `#[target_feature(enable = "avx2")]` contract that callers must satisfy by
/// runtime detection. The scope is this module and nothing else.
#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
mod avx2 {
    use core::arch::x86_64::{
        __m256i, _mm256_add_epi32, _mm256_loadu_si256, _mm256_set1_epi32, _mm256_srai_epi32,
        _mm256_storeu_si256, _mm256_sub_epi32,
    };

    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn rows(
        dst: &mut [i32],
        a: &[i32],
        b: &[i32],
        step: impl Fn(__m256i, __m256i, __m256i) -> __m256i,
        tail: impl Fn(i32, i32, i32) -> i32,
    ) {
        let len = dst.len();
        let mut i = 0;
        // SAFETY: caller guarantees AVX2; unaligned intrinsics; all loads
        // and stores stay within `..len - 7` of equally sized slices.
        unsafe {
            while i + 8 <= len {
                let vd = _mm256_loadu_si256(dst.as_ptr().add(i).cast());
                let va = _mm256_loadu_si256(a.as_ptr().add(i).cast());
                let vb = _mm256_loadu_si256(b.as_ptr().add(i).cast());
                _mm256_storeu_si256(dst.as_mut_ptr().add(i).cast(), step(vd, va, vb));
                i += 8;
            }
        }
        while i < len {
            dst[i] = tail(dst[i], a[i], b[i]);
            i += 1;
        }
    }

    macro_rules! kernel {
        ($name:ident, $step:expr, $tail:expr) => {
            pub fn $name(dst: &mut [i32], a: &[i32], b: &[i32]) {
                // SAFETY: selected only after is_x86_feature_detected!("avx2").
                unsafe { rows(dst, a, b, $step, $tail) }
            }
        };
    }
    kernel!(
        predict_sub,
        |d, x, y| _mm256_sub_epi32(d, _mm256_srai_epi32::<1>(_mm256_add_epi32(x, y))),
        |d, x, y| d - ((x + y) >> 1)
    );
    kernel!(
        update_add,
        |d, x, y| _mm256_add_epi32(
            d,
            _mm256_srai_epi32::<2>(_mm256_add_epi32(
                _mm256_add_epi32(x, y),
                _mm256_set1_epi32(2)
            ))
        ),
        |d, x, y| d + ((x + y + 2) >> 2)
    );
    kernel!(
        update_sub,
        |d, x, y| _mm256_sub_epi32(
            d,
            _mm256_srai_epi32::<2>(_mm256_add_epi32(
                _mm256_add_epi32(x, y),
                _mm256_set1_epi32(2)
            ))
        ),
        crate::dwt::undo_update
    );
    kernel!(
        predict_add,
        |d, x, y| _mm256_add_epi32(d, _mm256_srai_epi32::<1>(_mm256_add_epi32(x, y))),
        crate::dwt::undo_predict
    );
    pub const KERNELS: super::Kernels = super::Kernels {
        predict_sub,
        update_add,
        update_sub,
        predict_add,
    };
}

/// Selects the best lane for this machine (resolved per call, cached by the
/// feature-detection macro; never queried in inner loops).
fn kernels() -> Kernels {
    #[cfg(target_arch = "aarch64")]
    {
        neon::KERNELS
    }
    #[cfg(all(target_arch = "x86_64", feature = "std"))]
    {
        if std::arch::is_x86_feature_detected!("avx2") {
            avx2::KERNELS
        } else {
            portable::KERNELS
        }
    }
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", feature = "std"))))]
    {
        portable::KERNELS
    }
}

/// The active lane's name, for diagnostics and benchmarks.
#[must_use]
pub fn lane_name() -> &'static str {
    #[cfg(target_arch = "aarch64")]
    {
        "neon"
    }
    #[cfg(all(target_arch = "x86_64", feature = "std"))]
    {
        if std::arch::is_x86_feature_detected!("avx2") {
            "avx2"
        } else {
            "portable"
        }
    }
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", feature = "std"))))]
    {
        "portable"
    }
}

/// Bands at least this long lift through plain indexed loops, which LLVM vectorizes 16 samples at
/// a time while reusing each loaded vector for both neighbors. A shorter band would leave most of
/// such a loop to its scalar remainder, so it lifts through the lane's 4-wide row kernel instead.
const LONG_BAND: usize = 128;

/// One lifting step along a band, `dst[i] = step(dst[i], src[i], src[i + 1])`, where `kernel`
/// computes the same step on short bands.
#[inline]
fn lift_band(dst: &mut [i32], src: &[i32], kernel: RowKernel, step: impl Fn(i32, i32, i32) -> i32) {
    let len = dst.len();
    let src = &src[..=len];
    if len >= LONG_BAND {
        for i in 0..len {
            dst[i] = step(dst[i], src[i], src[i + 1]);
        }
    } else {
        kernel(dst, &src[..len], &src[1..]);
    }
}

/// Horizontal 5/3 analysis of `src` into `dst` as `[low | high]`, bit-identical to
/// [`super::ana_53`]. The samples split into their bands once, and both lifting steps then run on
/// the contiguous bands, so no load is strided.
fn analyze_row(kern: &Kernels, src: &[i32], dst: &mut [i32]) {
    let n = src.len();
    if n == 1 {
        dst[0] = src[0];
        return;
    }
    let nl = n.div_ceil(2);
    let nh = n / 2;
    let (low, high) = dst[..n].split_at_mut(nl);
    let (pairs, odd) = src.as_chunks::<2>();
    for ((l, h), &[even, odd]) in low.iter_mut().zip(high.iter_mut()).zip(pairs) {
        *l = even;
        *h = odd;
    }
    if let [last] = odd {
        low[nh] = *last;
    }
    // Predict. Only an even-length signal's last high sample lacks a right neighbor, and it
    // mirrors `low[nh - 1]`.
    lift_band(&mut high[..nl - 1], low, kern.predict_sub, |d, a, b| {
        d - ((a + b) >> 1)
    });
    if nh == nl {
        high[nh - 1] -= (low[nh - 1] + low[nh - 1]) >> 1;
    }
    // Update. The first low sample mirrors `high[0]`, and an odd-length signal's last mirrors
    // `high[nh - 1]`.
    low[0] += (high[0] + high[0] + 2) >> 2;
    lift_band(&mut low[1..nh], high, kern.update_add, |d, a, b| {
        d + ((a + b + 2) >> 2)
    });
    if nl > nh {
        low[nh] += (high[nh - 1] + high[nh - 1] + 2) >> 2;
    }
}

/// Inverse of [`analyze_row`], bit-identical to [`super::syn_53`]. Both steps are undone in place
/// on the `[low | high]` bands of `src`, then the bands interleave into `dst`.
fn synthesize_row(kern: &Kernels, src: &mut [i32], dst: &mut [i32]) {
    let n = dst.len();
    if n == 1 {
        dst[0] = src[0];
        return;
    }
    let nl = n.div_ceil(2);
    let nh = n / 2;
    let (low, high) = src[..n].split_at_mut(nl);
    // Undo update, mirroring as in `analyze_row`.
    low[0] = undo_update(low[0], high[0], high[0]);
    lift_band(&mut low[1..nh], high, kern.update_sub, undo_update);
    if nl > nh {
        low[nh] = undo_update(low[nh], high[nh - 1], high[nh - 1]);
    }
    // Undo predict.
    lift_band(&mut high[..nl - 1], low, kern.predict_add, undo_predict);
    if nh == nl {
        high[nh - 1] = undo_predict(high[nh - 1], low[nh - 1], low[nh - 1]);
    }
    let (pairs, odd) = dst.as_chunks_mut::<2>();
    for ((pair, &l), &h) in pairs.iter_mut().zip(low.iter()).zip(high.iter()) {
        *pair = [l, h];
    }
    if let [last] = odd {
        *last = low[nh];
    }
}

/// [`synthesize_row`] for a row whose first sample is at an odd coordinate, bit-identical to
/// [`super::syn_53_odd`]. The high band then holds the first sample and `ceil(n / 2)` of them,
/// so the two bands exchange their roles at the ends: every low sample has a detail on its left
/// and only an even-length row's last one lacks its right detail, while the first high sample
/// mirrors `low[0]`.
fn synthesize_row_odd(kern: &Kernels, src: &mut [i32], dst: &mut [i32]) {
    let n = dst.len();
    if n == 1 {
        // A single sample at an odd coordinate is a high-pass sample and is halved.
        dst[0] = src[0] >> 1;
        return;
    }
    let nl = n / 2;
    let nh = n.div_ceil(2);
    let (low, high) = src[..n].split_at_mut(nl);
    // Undo update.
    lift_band(&mut low[..nh - 1], high, kern.update_sub, undo_update);
    if nh == nl {
        low[nl - 1] = undo_update(low[nl - 1], high[nh - 1], high[nh - 1]);
    }
    // Undo predict.
    high[0] = undo_predict(high[0], low[0], low[0]);
    lift_band(&mut high[1..nl], low, kern.predict_add, undo_predict);
    if nh > nl {
        high[nl] = undo_predict(high[nl], low[nl - 1], low[nl - 1]);
    }
    let (pairs, odd) = dst.as_chunks_mut::<2>();
    for ((pair, &h), &l) in pairs.iter_mut().zip(high.iter()).zip(low.iter()) {
        *pair = [h, l];
    }
    if let [last] = odd {
        *last = high[nl];
    }
}

/// One forward level over the `w x h` region at the plane's top left, vertical then horizontal,
/// in one pass down the rows. Pair `j` predicts detail row `2j + 1` from the original even rows
/// around it, updates even row `2j` from the now-final details around it, and each finished row
/// leaves at once through the horizontal analysis while it is still in cache. Low row `j` lands in
/// place, on a row the pass has already read past. High rows wait in `high`, since their home in
/// the bottom half is still unread input.
fn forward_level(
    plane: &mut [i32],
    width: usize,
    (w, h): (usize, usize),
    kern: &Kernels,
    high: &mut [i32],
    row0: &mut [i32],
) {
    let row = |r: usize| r * width;
    // Horizontal analysis of `src` into `dst` as [low | high].
    let analyze = |src: &[i32], dst: &mut [i32]| analyze_row(kern, src, dst);
    if h == 1 {
        if w > 1 {
            analyze(&plane[..w], &mut row0[..w]);
            plane[..w].copy_from_slice(&row0[..w]);
        }
        return;
    }
    let nl = h.div_ceil(2);
    let nh = h / 2;
    for j in 0..nl {
        // Predict: d(2j+1) -= (row(2j) + row(2j+2 | mirror)) >> 1, before row 2j is updated.
        if 2 * j + 1 < h {
            let down = if 2 * j + 2 < h { 2 * j + 2 } else { 2 * j };
            let (above, dst, below) =
                split_three(plane, row(2 * j), row(2 * j + 1), row(down), w, width);
            (kern.predict_sub)(dst, above, below);
        }
        // Update: s(2j) += (d(2j-1 | mirror) + d(2j+1 | mirror) + 2) >> 2.
        let dl = if j == 0 { 1 } else { 2 * j - 1 };
        let dr = if 2 * j + 1 < h { 2 * j + 1 } else { 2 * nh - 1 };
        let (above, dst, below) = split_three(plane, row(dl), row(2 * j), row(dr), w, width);
        (kern.update_add)(dst, above, below);
        // Detail row 2j - 1 has served its last update.
        if j > 0 {
            analyze(
                &plane[row(2 * j - 1)..row(2 * j - 1) + w],
                &mut high[(j - 1) * w..j * w],
            );
        }
        if j == 0 {
            analyze(&plane[..w], &mut row0[..w]);
            plane[..w].copy_from_slice(&row0[..w]);
        } else {
            let (head, tail) = plane.split_at_mut(row(2 * j));
            analyze(&tail[..w], &mut head[row(j)..row(j) + w]);
        }
    }
    if nh == nl {
        analyze(
            &plane[row(2 * nh - 1)..row(2 * nh - 1) + w],
            &mut high[(nh - 1) * w..nh * w],
        );
    }
    for i in 0..nh {
        plane[row(nl + i)..row(nl + i) + w].copy_from_slice(&high[i * w..(i + 1) * w]);
    }
}

/// Inverse of [`forward_level`], also one pass. High rows go through the horizontal synthesis
/// into `high` first. Pairs then run from the bottom up, so output rows `2j` and `2j + 1` only
/// overwrite low rows already consumed: even row `2j` is synthesized from low row `j` and the
/// update undone from the details around it, then odd row `2j + 1` is predicted back from the
/// finished even rows around it.
fn inverse_level(
    plane: &mut [i32],
    width: usize,
    (w, h): (usize, usize),
    kern: &Kernels,
    high: &mut [i32],
    row0: &mut [i32],
) {
    let row = |r: usize| r * width;
    // Horizontal synthesis of `src`, split as [low | high] and lifted in place, into `dst`.
    let synthesize = |src: &mut [i32], dst: &mut [i32]| synthesize_row(kern, src, dst);
    if h == 1 {
        if w > 1 {
            synthesize(&mut plane[..w], &mut row0[..w]);
            plane[..w].copy_from_slice(&row0[..w]);
        }
        return;
    }
    let nl = h.div_ceil(2);
    let nh = h / 2;
    for i in 0..nh {
        synthesize(
            &mut plane[row(nl + i)..row(nl + i) + w],
            &mut high[i * w..(i + 1) * w],
        );
    }
    for j in (0..nl).rev() {
        if j == 0 {
            synthesize(&mut plane[..w], &mut row0[..w]);
            plane[..w].copy_from_slice(&row0[..w]);
        } else {
            let (head, tail) = plane.split_at_mut(row(2 * j));
            synthesize(&mut head[row(j)..row(j) + w], &mut tail[..w]);
        }
        // Undo update: s(2j) -= (d(2j-1 | mirror) + d(2j+1 | mirror) + 2) >> 2, where detail row
        // 2i + 1 waits in `high` row i.
        let dl = j.saturating_sub(1);
        let dr = if 2 * j + 1 < h { j } else { nh - 1 };
        (kern.update_sub)(
            &mut plane[row(2 * j)..row(2 * j) + w],
            &high[dl * w..(dl + 1) * w],
            &high[dr * w..(dr + 1) * w],
        );
        // Undo predict: d(2j+1) += (row(2j) + row(2j+2 | mirror)) >> 1, once both are final.
        if 2 * j + 1 < h {
            let down = if 2 * j + 2 < h { 2 * j + 2 } else { 2 * j };
            plane[row(2 * j + 1)..row(2 * j + 1) + w].copy_from_slice(&high[j * w..(j + 1) * w]);
            let (above, dst, below) =
                split_three(plane, row(2 * j), row(2 * j + 1), row(down), w, width);
            (kern.predict_add)(dst, above, below);
        }
    }
}

/// [`inverse_level`] for a region whose first column (`x_odd`) or first row (`y_odd`) is at an
/// odd coordinate. With neither it computes what [`inverse_level`] computes.
///
/// The Mallat layout is unchanged, low rows first, but with `y_odd` there are `h / 2` of them
/// and the output starts with a detail row: low row `j` is output row `2j + 1` and high row `i`
/// is output row `2i`. The pass is the same one, from the bottom up. Low row `j` goes through
/// the horizontal synthesis into its output row, the update is undone from the details around
/// it, and the detail row below it is then predicted back from the two finished rows around
/// *it*. An output row is never a low row still to be read, since `2j + 1 > j`. The top detail
/// row has no row above and comes last, mirroring the row below.
fn inverse_level_at(
    plane: &mut [i32],
    width: usize,
    (w, h): (usize, usize),
    (x_odd, y_odd): (bool, bool),
    kern: &Kernels,
    high: &mut [i32],
    row0: &mut [i32],
) {
    let row = |r: usize| r * width;
    // Horizontal synthesis of `src`, split as [low | high] and lifted in place, into `dst`.
    let synthesize = |src: &mut [i32], dst: &mut [i32]| {
        if x_odd {
            synthesize_row_odd(kern, src, dst);
        } else {
            synthesize_row(kern, src, dst);
        }
    };
    if h == 1 {
        synthesize(&mut plane[..w], &mut row0[..w]);
        plane[..w].copy_from_slice(&row0[..w]);
        if y_odd {
            // A single row at an odd coordinate is a detail row and is halved, after the
            // horizontal synthesis as everywhere else.
            for v in &mut plane[..w] {
                *v >>= 1;
            }
        }
        return;
    }
    let p = usize::from(y_odd);
    let nl = (h + 1 - p) / 2;
    let nh = h - nl;
    for i in 0..nh {
        synthesize(
            &mut plane[row(nl + i)..row(nl + i) + w],
            &mut high[i * w..(i + 1) * w],
        );
    }
    for j in (0..nl).rev() {
        // Low row j is output row r.
        let r = 2 * j + p;
        if r == j {
            synthesize(&mut plane[..w], &mut row0[..w]);
            plane[..w].copy_from_slice(&row0[..w]);
        } else {
            let (head, tail) = plane.split_at_mut(row(r));
            synthesize(&mut head[row(j)..row(j) + w], &mut tail[..w]);
        }
        // Undo update: s(r) -= (d(r-1 | mirror) + d(r+1 | mirror) + 2) >> 2. The detail rows
        // wait in `high`: the one above is row j + p - 1 of it, the one below row j + p.
        let below = j + p;
        let (da, db) = match (below.checked_sub(1), below < nh) {
            (Some(above), true) => (above, below),
            (Some(above), false) => (above, above),
            (None, _) => (below, below),
        };
        (kern.update_sub)(
            &mut plane[row(r)..row(r) + w],
            &high[da * w..(da + 1) * w],
            &high[db * w..(db + 1) * w],
        );
        // Undo predict on the detail row below: d(r+1) += (row(r) + row(r+2 | mirror)) >> 1,
        // now that both are final.
        if below < nh {
            let down = if r + 2 < h { r + 2 } else { r };
            plane[row(r + 1)..row(r + 1) + w].copy_from_slice(&high[below * w..(below + 1) * w]);
            let (above, dst, under) = split_three(plane, row(r), row(r + 1), row(down), w, width);
            (kern.predict_add)(dst, above, under);
        }
    }
    if y_odd {
        // The top detail row: d(0) += (row(1) + row(1)) >> 1.
        plane[..w].copy_from_slice(&high[..w]);
        let (above, dst, under) = split_three(plane, row(1), 0, row(1), w, width);
        (kern.predict_add)(dst, above, under);
    }
}

/// Borrows three `w`-long rows at distinct offsets: `(a, dst, b)`.
/// `a` and `b` may alias each other (mirror rows) but never `dst`.
fn split_three(
    plane: &mut [i32],
    a_off: usize,
    d_off: usize,
    b_off: usize,
    w: usize,
    width: usize,
) -> (&[i32], &mut [i32], &[i32]) {
    debug_assert!(a_off != d_off && b_off != d_off);
    debug_assert!(a_off.abs_diff(d_off) >= width && b_off.abs_diff(d_off) >= width);
    let len = plane.len();
    assert!(a_off + w <= len && d_off + w <= len && b_off + w <= len);
    // Cut the mutable row out of the plane first. Every source row starts at
    // least one full stride away from it, so each lands wholly in `before` or
    // wholly in `after` — which is what makes the split expressible safely.
    // `a` and `b` may still be the same row (the mirror cases); they only have
    // to be disjoint from `dst`, and two shared borrows of one piece are fine.
    let (before, rest) = plane.split_at_mut(d_off);
    let (dst, after) = rest.split_at_mut(w);
    let (before, after): (&[i32], &[i32]) = (before, after);
    let a = if a_off < d_off {
        &before[a_off..a_off + w]
    } else {
        &after[a_off - d_off - w..a_off - d_off]
    };
    let b = if b_off < d_off {
        &before[b_off..b_off + w]
    } else {
        &after[b_off - d_off - w..b_off - d_off]
    };
    (a, dst, b)
}

/// SIMD-lane forward 5/3, bit-identical to [`super::forward_53`].
///
/// # Errors
/// [`ndic_core::Error::InvalidArgument`] on geometry mismatch.
pub fn forward_53(plane: &mut [i32], width: usize, height: usize, levels: u8) -> Result<()> {
    check_geometry(plane.len(), width, height)?;
    let k = kernels();
    // The largest level's high rows, reused by every level below it.
    let mut high = vec![0i32; (height / 2) * width];
    let mut row0 = vec![0i32; width];
    for l in 0..levels {
        let (w, h) = level_dims(width, height, l);
        if w == 1 && h == 1 {
            break;
        }
        forward_level(plane, width, (w, h), &k, &mut high, &mut row0);
    }
    Ok(())
}

/// SIMD-lane inverse 5/3, bit-identical to [`super::inverse_53`].
///
/// # Errors
/// [`ndic_core::Error::InvalidArgument`] on geometry mismatch.
pub fn inverse_53(plane: &mut [i32], width: usize, height: usize, levels: u8) -> Result<()> {
    check_geometry(plane.len(), width, height)?;
    let k = kernels();
    let mut high = vec![0i32; (height / 2) * width];
    let mut row0 = vec![0i32; width];
    for l in (0..levels).rev() {
        let (w, h) = level_dims(width, height, l);
        if w == 1 && h == 1 {
            continue;
        }
        inverse_level(plane, width, (w, h), &k, &mut high, &mut row0);
    }
    Ok(())
}

/// SIMD-lane inverse 5/3 for a plane whose first sample is at `origin = (x0, y0)` on the
/// reference grid, bit-identical to [`super::inverse_53_at`].
///
/// At origin (0, 0) this is [`inverse_53`]. Otherwise every level whose region starts on even
/// coordinates in both axes runs the same level pass as [`inverse_53`], and only the others
/// take the pass that handles an odd start. A level whose region is empty is skipped.
///
/// # Errors
/// [`ndic_core::Error::InvalidArgument`] on geometry mismatch, or when the origin plus the size
/// overflows.
pub fn inverse_53_at(
    plane: &mut [i32],
    origin: (usize, usize),
    width: usize,
    height: usize,
    levels: u8,
) -> Result<()> {
    if origin == (0, 0) {
        return inverse_53(plane, width, height, levels);
    }
    check_geometry(plane.len(), width, height)?;
    let ((_, x1), (_, y1)) = super::spans(origin, width, height)?;
    let k = kernels();
    // With an odd first row a level has one more high row than low rows.
    let mut high = vec![0i32; height.div_ceil(2) * width];
    let mut row0 = vec![0i32; width];
    for l in (0..levels).rev() {
        let (x0, x1) = level_span(origin.0, x1, l);
        let (y0, y1) = level_span(origin.1, y1, l);
        let (w, h) = (x1 - x0, y1 - y0);
        if w == 0 || h == 0 {
            continue;
        }
        let odd = (x0 % 2 == 1, y0 % 2 == 1);
        if odd == (false, false) {
            if w > 1 || h > 1 {
                inverse_level(plane, width, (w, h), &k, &mut high, &mut row0);
            }
        } else {
            inverse_level_at(plane, width, (w, h), odd, &k, &mut high, &mut row0);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lcg_plane(w: usize, h: usize, seed: u64) -> alloc::vec::Vec<i32> {
        let mut state = seed | 1;
        (0..w * h)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
                {
                    ((state >> 33) & 0x1FFFF) as i32 - 0x10000
                }
            })
            .collect()
    }

    #[test]
    fn matches_scalar_bit_exactly() {
        for (w, h) in [
            (1usize, 1usize),
            (2, 2),
            (3, 5),
            (7, 1),
            (1, 9),
            (64, 64),
            (65, 33),
            (256, 100),
            (129, 77),
            (300, 9),
            (517, 6),
        ] {
            for levels in 0..=5u8 {
                let plane = lcg_plane(w, h, (w * 31 + h) as u64);
                let mut scalar = plane.clone();
                super::super::forward_53(&mut scalar, w, h, levels).unwrap();
                let mut lane = plane.clone();
                forward_53(&mut lane, w, h, levels).unwrap();
                assert_eq!(lane, scalar, "forward {w}x{h} L{levels} ({})", lane_name());

                let mut back = lane.clone();
                inverse_53(&mut back, w, h, levels).unwrap();
                assert_eq!(back, plane, "inverse {w}x{h} L{levels}");

                // Cross: SIMD inverse of the scalar forward.
                let mut cross = scalar.clone();
                inverse_53(&mut cross, w, h, levels).unwrap();
                assert_eq!(cross, plane, "cross inverse {w}x{h} L{levels}");
            }
        }
    }

    /// Plane sizes for the lane at an origin: degenerate lines, and rows whose bands fall on
    /// both sides of `LONG_BAND` at one level or another.
    const SIZES: [(usize, usize); 14] = [
        (1, 1),
        (1, 9),
        (7, 1),
        (2, 2),
        (2, 3),
        (3, 5),
        (37, 21),
        (64, 64),
        (65, 33),
        (129, 77),
        (256, 100),
        (259, 5),
        (300, 9),
        (517, 6),
    ];

    const ORIGINS: [(usize, usize); 9] = [
        (0, 0),
        (1, 0),
        (0, 1),
        (1, 1),
        (5, 3),
        (6, 10),
        (13, 6),
        (32, 96),
        (32767, 65535),
    ];

    #[test]
    fn inverse_at_an_origin_matches_scalar_bit_exactly() {
        for (w, h) in SIZES {
            for origin in ORIGINS {
                for levels in 0..=5u8 {
                    let plane = lcg_plane(w, h, (w * 31 + h + origin.0 * 7 + origin.1) as u64);
                    // The inverse of a real transform gives back the plane.
                    let mut coeffs = plane.clone();
                    super::super::forward_53_at(&mut coeffs, origin, w, h, levels).unwrap();
                    let mut lane = coeffs.clone();
                    inverse_53_at(&mut lane, origin, w, h, levels).unwrap();
                    assert_eq!(lane, plane, "{w}x{h} at {origin:?} L{levels}");
                    // Arbitrary coefficients, which no forward transform produced, synthesize
                    // to the same samples in both lanes.
                    let mut scalar = plane.clone();
                    super::super::inverse_53_at(&mut scalar, origin, w, h, levels).unwrap();
                    let mut lane = plane.clone();
                    inverse_53_at(&mut lane, origin, w, h, levels).unwrap();
                    assert_eq!(
                        lane,
                        scalar,
                        "arbitrary {w}x{h} at {origin:?} L{levels} ({})",
                        lane_name()
                    );
                }
            }
        }
    }

    #[test]
    fn inverse_at_an_origin_rejects_bad_geometry() {
        let mut p = alloc::vec![0i32; 8];
        // A plane whose size disagrees with its buffer, off the origin.
        assert!(matches!(
            inverse_53_at(&mut p, (1, 1), 3, 3, 1),
            Err(ndic_core::Error::InvalidArgument { .. })
        ));
        // An origin the plane's far edge cannot be computed from, on either axis.
        for origin in [(usize::MAX, 0), (0, usize::MAX - 1)] {
            assert!(
                matches!(
                    inverse_53_at(&mut p, origin, 4, 2, 1),
                    Err(ndic_core::Error::InvalidArgument { ref message }) if message.contains("overflows")
                ),
                "{origin:?}"
            );
        }
        assert_eq!(
            p,
            alloc::vec![0i32; 8],
            "a rejected plane is left untouched"
        );
    }

    #[test]
    fn inverse_at_the_origin_is_the_anchored_inverse() {
        for (w, h) in SIZES {
            for levels in 0..=5u8 {
                let plane = lcg_plane(w, h, (w * 31 + h) as u64);
                let mut want = plane.clone();
                inverse_53(&mut want, w, h, levels).unwrap();
                let mut got = plane.clone();
                inverse_53_at(&mut got, (0, 0), w, h, levels).unwrap();
                assert_eq!(got, want, "{w}x{h} L{levels}");
                // An origin on the coarsest grid takes the same level pass at every level.
                let step = 1usize << levels;
                let mut moved = plane.clone();
                inverse_53_at(&mut moved, (3 * step, step), w, h, levels).unwrap();
                assert_eq!(moved, want, "{w}x{h} L{levels} moved");
            }
        }
    }

    #[test]
    fn level_pass_with_even_parity_is_the_anchored_level_pass() {
        let k = kernels();
        for (w, h) in SIZES {
            let plane = lcg_plane(w, h, (w * 131 + h) as u64);
            let mut high = vec![0i32; h.div_ceil(2) * w];
            let mut row0 = vec![0i32; w];
            let mut want = plane.clone();
            inverse_level(&mut want, w, (w, h), &k, &mut high, &mut row0);
            let mut got = plane.clone();
            inverse_level_at(
                &mut got,
                w,
                (w, h),
                (false, false),
                &k,
                &mut high,
                &mut row0,
            );
            assert_eq!(got, want, "{w}x{h}");
        }
    }

    /// A plane of coefficients over the whole `i32` range, as a hostile codestream can declare,
    /// with both extremes at its corners.
    fn wild_plane(w: usize, h: usize, seed: u64) -> alloc::vec::Vec<i32> {
        let mut state = seed | 1;
        let mut plane: alloc::vec::Vec<i32> = (0..w * h)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
                {
                    (state >> 32) as i32
                }
            })
            .collect();
        plane[0] = i32::MAX;
        plane[w * h - 1] = i32::MIN;
        plane
    }

    #[test]
    fn inverse_kernels_wrap_in_every_lane() {
        // The vector bodies wrap. The scalar tails and the portable lane must wrap too, or a
        // sample past the last full vector, or any sample on a target without SIMD, panics where
        // overflow is checked.
        let lanes = [("portable", portable::KERNELS), (lane_name(), kernels())];
        for len in 0..=20 {
            let a = wild_plane(len + 1, 1, len as u64);
            let b = wild_plane(len + 1, 1, 7 * len as u64 + 3);
            let d = wild_plane(len + 1, 1, 13 * len as u64 + 5);
            let (a, b, d) = (&a[..len], &b[..len], &d[..len]);
            for (name, k) in lanes {
                let mut got = d.to_vec();
                (k.update_sub)(&mut got, a, b);
                let want: alloc::vec::Vec<i32> =
                    (0..len).map(|i| undo_update(d[i], a[i], b[i])).collect();
                assert_eq!(got, want, "{name} update_sub, {len} samples");
                let mut got = d.to_vec();
                (k.predict_add)(&mut got, a, b);
                let want: alloc::vec::Vec<i32> =
                    (0..len).map(|i| undo_predict(d[i], a[i], b[i])).collect();
                assert_eq!(got, want, "{name} predict_add, {len} samples");
            }
        }
    }

    #[test]
    fn inverse_of_wild_coefficients_wraps_alike_in_both_lanes() {
        // Coefficients over the whole `i32` range overflow the lifting: both lanes wrap, at the
        // origin and at an offset of either parity, so they still agree bit for bit and neither
        // panics where overflow is checked.
        for (w, h) in SIZES {
            for origin in ORIGINS {
                for levels in 0..=5u8 {
                    let plane = wild_plane(w, h, (w * 29 + h + origin.0 * 5 + origin.1) as u64);
                    let mut scalar = plane.clone();
                    super::super::inverse_53_at(&mut scalar, origin, w, h, levels).unwrap();
                    let mut lane = plane.clone();
                    inverse_53_at(&mut lane, origin, w, h, levels).unwrap();
                    assert_eq!(
                        lane,
                        scalar,
                        "{w}x{h} at {origin:?} L{levels} ({})",
                        lane_name()
                    );
                }
            }
        }
    }

    #[test]
    fn level_pass_leaves_the_rest_of_a_wider_plane_alone() {
        // A level below the first works on the top-left region of a plane with a wider stride.
        let k = kernels();
        let (width, height) = (41usize, 23usize);
        for (w, h) in [(1usize, 1usize), (1, 6), (6, 1), (20, 11), (21, 12)] {
            for odd in [(true, false), (false, true), (true, true)] {
                let plane = lcg_plane(width, height, (w * 17 + h) as u64);
                let mut got = plane.clone();
                let mut high = vec![0i32; height.div_ceil(2) * width];
                let mut row0 = vec![0i32; width];
                inverse_level_at(&mut got, width, (w, h), odd, &k, &mut high, &mut row0);
                for y in 0..height {
                    for x in 0..width {
                        if x >= w || y >= h {
                            assert_eq!(got[y * width + x], plane[y * width + x], "({x}, {y})");
                        }
                    }
                }
                // The region itself is what the scalar lane computes on a compact copy, at an
                // origin with this parity.
                let mut compact: alloc::vec::Vec<i32> = (0..h)
                    .flat_map(|y| plane[y * width..y * width + w].to_vec())
                    .collect();
                let origin = (usize::from(odd.0), usize::from(odd.1));
                super::super::inverse_53_at(&mut compact, origin, w, h, 1).unwrap();
                for y in 0..h {
                    assert_eq!(
                        got[y * width..y * width + w],
                        compact[y * w..(y + 1) * w],
                        "{w}x{h} {odd:?} row {y}"
                    );
                }
            }
        }
    }
}
