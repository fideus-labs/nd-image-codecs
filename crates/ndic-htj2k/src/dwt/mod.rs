//! In-plane 2D discrete wavelet transform (T.800 Annex F).
//!
//! Two kernels, applied to each 2D plane before HT block coding:
//!
//! - **Le Gall 5/3** ([`forward_53`], [`inverse_53`]): integer lifting,
//!   bit-exact reversible;
//! - **CDF 9/7** ([`forward_97`], [`inverse_97`]): real-valued lifting for
//!   the lossy path. The `K` scaling factor is *not* applied here — like
//!   `OpenJPH`, it is absorbed into the per-subband quantization step.
//!
//! Geometry follows the Part-1 canvas rules for images anchored at the
//! origin: every resolution starts at coordinate 0, so even (low-pass)
//! samples are at indices 0, 2, 4 … . Each decomposition level runs the
//! **vertical pass first, then the horizontal pass** — the same order as
//! `OpenJPH`'s line pipeline, which matters for bit-exactness because
//! integer lifting steps do not commute across axes.
//!
//! Layout is the standard in-place Mallat arrangement: level `l` transforms
//! the current LL region (top-left `w_l x h_l`), leaving `[LL | HL]` over
//! `[LH | HH]`.
//!
//! # Float evaluation order in the 9/7 path
//!
//! [`lift_97`] uses IEEE-strict `+` and `*`. Rust 1.98's `algebraic_add` /
//! `algebraic_mul` — which license the backend to reassociate and contract —
//! were tried here and **reverted after measurement**. Recorded so the
//! experiment is not repeated:
//!
//! - The lifting loops are **elementwise, with no carried reduction**, so
//!   there is no accumulator chain to reassociate. The only transformation the
//!   permission enables is contracting `x + coeff * y` into an FMA.
//! - That contraction needs FMA in the target feature set, and this workspace
//!   builds for the **baseline `x86-64`** target, which has none. On the
//!   shipped profile the algebraic and strict forms compiled to *identical*
//!   instructions and produced *bit-identical* output over 1 M samples.
//! - Under `-C target-cpu=native` the contraction does happen (6 scalar float
//!   ops become 4) and shifts results by ~5.5e-7 of peak coefficient
//!   magnitude — comfortably inside the irreversible quantization step, and in
//!   fact slightly *more* accurate, since an FMA rounds once instead of twice.
//!   It still produced **no measurable speedup**: the loop is bound by the
//!   symmetric-extension index clamps and bounds checks, not by float
//!   throughput.
//! - The strict form vectorizes. Each lifting loop peels its mirrored
//!   boundary samples, so the interior is clamp-free and stride-1, which is
//!   what vectorization needs. Arithmetic permission plays no part in it.
//!
//! The **reversible 5/3 kernel above is integer lifting** and is out of scope
//! for any of this: its bit-exactness is a correctness requirement, not a
//! tolerance.

pub mod simd;

extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;

use ndic_core::{Error, Result};

/// Returns the LL dimensions after `level` decompositions (ceil division).
#[must_use]
pub const fn level_dims(width: usize, height: usize, level: u8) -> (usize, usize) {
    let mut w = width;
    let mut h = height;
    let mut i = 0;
    while i < level {
        w = w.div_ceil(2);
        h = h.div_ceil(2);
        i += 1;
    }
    (w, h)
}

/// One reversible 5/3 analysis of a 1D signal (origin at even parity):
/// evens to `low`, odds to `high`, in place over `buf[..n]` split buffers.
///
/// T.800 F.4.8.2.1 with symmetric extension:
/// `d[i] = x[2i+1] - ((x[2i] + x[2i+2]) >> 1)`,
/// `s[i] = x[2i] + ((d[i-1] + d[i] + 2) >> 2)`.
pub(crate) fn ana_53(x: &[i32], low: &mut [i32], high: &mut [i32]) {
    let n = x.len();
    if n == 1 {
        // Single even sample: passes through unchanged (T.800 eq. F-9).
        low[0] = x[0];
        return;
    }
    let nl = n.div_ceil(2);
    let nh = n / 2;
    // The mirrored boundary samples are peeled off both loops, so the interiors carry no clamps.
    let (low, high) = (&mut low[..nl], &mut high[..nh]);
    // Predict: odd samples become the high band. Only an even-length signal's last odd sample
    // lacks a right neighbor, and it mirrors `x[n - 2]`.
    for i in 0..(n - 1) / 2 {
        high[i] = x[2 * i + 1] - ((x[2 * i] + x[2 * i + 2]) >> 1);
    }
    if nh == nl {
        high[nh - 1] = x[n - 1] - ((x[n - 2] + x[n - 2]) >> 1);
    }
    // Update: even samples become the low band. The first mirrors `d[0]`, and an odd-length
    // signal's last mirrors `d[nh - 1]`.
    low[0] = x[0] + ((high[0] + high[0] + 2) >> 2);
    for i in 1..nh {
        low[i] = x[2 * i] + ((high[i - 1] + high[i] + 2) >> 2);
    }
    if nl > nh {
        low[nh] = x[2 * nh] + ((high[nh - 1] + high[nh - 1] + 2) >> 2);
    }
}

/// Inverse of [`ana_53`]. Lifts in place, leaving the reconstructed even and
/// odd samples in `low` and `high`.
pub(crate) fn syn_53(low: &mut [i32], high: &mut [i32], x: &mut [i32]) {
    let n = x.len();
    if n == 1 {
        x[0] = low[0];
        return;
    }
    let nl = n.div_ceil(2);
    let nh = n / 2;
    // Boundary samples are peeled as in `ana_53`, and both steps are undone in place on the
    // contiguous bands before a single interleave.
    let (low, high) = (&mut low[..nl], &mut high[..nh]);
    // Undo update.
    low[0] -= (high[0] + high[0] + 2) >> 2;
    for i in 1..nh {
        low[i] -= (high[i - 1] + high[i] + 2) >> 2;
    }
    if nl > nh {
        low[nh] -= (high[nh - 1] + high[nh - 1] + 2) >> 2;
    }
    // Undo predict.
    for i in 0..nl - 1 {
        high[i] += (low[i] + low[i + 1]) >> 1;
    }
    if nh == nl {
        high[nh - 1] += (low[nh - 1] + low[nh - 1]) >> 1;
    }
    let (pairs, _) = x.as_chunks_mut::<2>();
    for ((pair, &l), &h) in pairs.iter_mut().zip(low.iter()).zip(high.iter()) {
        *pair = [l, h];
    }
    if nl > nh {
        x[n - 1] = low[nh];
    }
}

/// The four 9/7 lifting multipliers (T.800 Table F.4, analysis order).
const ALPHA: f32 = -1.586_134_3;
const BETA: f32 = -0.052_980_118;
const GAMMA: f32 = 0.882_911_1;
const DELTA: f32 = 0.443_506_85;

/// One irreversible 9/7 lifting step over de-interleaved buffers.
///
/// The multiply-accumulate stays on IEEE-strict `+` / `*`. Rust 1.98's
/// `f32::algebraic_mul` / `algebraic_add` were measured here and reverted —
/// see the module header for the numbers and the reason.
#[inline]
fn lift_97(low: &mut [f32], high: &mut [f32], stride: usize, coeff: f32, high_from_low: bool) {
    // A sample spans one value on a row or one value per column in a strip.
    // Peel the mirrored samples so the interior stays contiguous across columns.
    let add = |out: &mut [f32], left: &[f32], right: &[f32]| {
        for ((v, &l), &r) in out.iter_mut().zip(left).zip(right) {
            *v += coeff * (l + r);
        }
    };
    let nl = low.len();
    let nh = high.len();
    if high_from_low {
        add(&mut high[..nl - stride], low, &low[stride..]);
        if nh == nl {
            let last = &low[nl - stride..];
            add(&mut high[nh - stride..], last, last);
        }
    } else {
        add(&mut low[..stride], high, high);
        add(&mut low[stride..nh], high, &high[stride..]);
        if nl > nh {
            let last = &high[nh - stride..];
            add(&mut low[nh..], last, last);
        }
    }
}

#[inline]
fn steps_97(low: &mut [f32], high: &mut [f32], stride: usize, inverse: bool) {
    if inverse {
        lift_97(low, high, stride, -DELTA, false);
        lift_97(low, high, stride, -GAMMA, true);
        lift_97(low, high, stride, -BETA, false);
        lift_97(low, high, stride, -ALPHA, true);
    } else {
        lift_97(low, high, stride, ALPHA, true);
        lift_97(low, high, stride, BETA, false);
        lift_97(low, high, stride, GAMMA, true);
        lift_97(low, high, stride, DELTA, false);
    }
}

/// Applies `levels` 5/3 decompositions in place over `plane`.
///
/// # Errors
/// [`Error::InvalidArgument`] on geometry mismatch.
pub fn forward_53(plane: &mut [i32], width: usize, height: usize, levels: u8) -> Result<()> {
    check_geometry(plane.len(), width, height)?;
    let mut scratch = Scratch::new(width, height);
    for l in 0..levels {
        let (w, h) = level_dims(width, height, l);
        if w == 1 && h == 1 {
            break;
        }
        // Vertical pass first (matches the reference line pipeline).
        if h > 1 {
            for x in 0..w {
                scratch.gather_col(plane, width, x, h);
                let (sig, low, high) = scratch.split(h);
                ana_53(sig, low, high);
                scratch.scatter_col_split(plane, width, x, h);
            }
        } else {
            // A single row at an odd vertical position would double; at the
            // origin the row is even and passes through (T.800 eq. F-9).
        }
        // Horizontal pass.
        if w > 1 {
            for y in 0..h {
                scratch.gather_row(plane, width, y, w);
                let (sig, low, high) = scratch.split(w);
                ana_53(sig, low, high);
                scratch.scatter_row_split(plane, width, y, w);
            }
        }
    }
    Ok(())
}

/// Inverse of [`forward_53`].
///
/// # Errors
/// [`Error::InvalidArgument`] on geometry mismatch.
pub fn inverse_53(plane: &mut [i32], width: usize, height: usize, levels: u8) -> Result<()> {
    check_geometry(plane.len(), width, height)?;
    let mut scratch = Scratch::new(width, height);
    for l in (0..levels).rev() {
        let (w, h) = level_dims(width, height, l);
        if w == 1 && h == 1 {
            continue;
        }
        // Horizontal synthesis first (inverse order of the analysis).
        if w > 1 {
            for y in 0..h {
                scratch.gather_row_split(plane, width, y, w);
                let (sig, low, high) = scratch.split(w);
                syn_53(low, high, sig);
                scratch.scatter_row(plane, width, y, w);
            }
        }
        // Vertical synthesis.
        if h > 1 {
            for x in 0..w {
                scratch.gather_col_split(plane, width, x, h);
                let (sig, low, high) = scratch.split(h);
                syn_53(low, high, sig);
                scratch.scatter_col(plane, width, x, h);
            }
        }
    }
    Ok(())
}

/// Pack adjacent columns together so each row contributes up to one 64-byte run.
const STRIP: usize = 16;

/// The vertical pass packs directly into low and high bands. The row stride
/// stays at the original plane width as the active region shrinks.
fn columns_97(
    plane: &mut [f32],
    width: usize,
    w: usize,
    h: usize,
    scratch: &mut [f32],
    inverse: bool,
) {
    let nl = h.div_ceil(2);
    for x in (0..w).step_by(STRIP) {
        let lanes = STRIP.min(w - x);
        let strip = &mut scratch[..h * lanes];
        // Row y of the signal belongs to row y/2 of its even or odd band.
        let band = |y: usize| y / 2 + (y % 2) * nl;
        for y in 0..h {
            let src = y * width + x;
            let dst = if inverse { y } else { band(y) } * lanes;
            strip[dst..dst + lanes].copy_from_slice(&plane[src..src + lanes]);
        }
        let (low, high) = strip.split_at_mut(nl * lanes);
        steps_97(low, high, lanes, inverse);
        for y in 0..h {
            let src = if inverse { band(y) } else { y } * lanes;
            let dst = y * width + x;
            plane[dst..dst + lanes].copy_from_slice(&strip[src..src + lanes]);
        }
    }
}

/// Applies `levels` 9/7 decompositions in place over an `f32` plane.
///
/// # Errors
/// [`Error::InvalidArgument`] on geometry mismatch.
pub fn forward_97(plane: &mut [f32], width: usize, height: usize, levels: u8) -> Result<()> {
    check_geometry(plane.len(), width, height)?;
    let mut scratch = vec![0f32; width.max(height * width.min(STRIP))];
    for l in 0..levels {
        let (w, h) = level_dims(width, height, l);
        if w == 1 && h == 1 {
            break;
        }
        if h > 1 {
            columns_97(plane, width, w, h, &mut scratch, false);
        }
        if w > 1 {
            for row in plane.chunks_exact_mut(width).take(h) {
                let (low, high) = scratch[..w].split_at_mut(w.div_ceil(2));
                ana_97_1d(&row[..w], low, high);
                row[..w].copy_from_slice(&scratch[..w]);
            }
        }
    }
    Ok(())
}

/// Inverse of [`forward_97`].
///
/// # Errors
/// [`Error::InvalidArgument`] on geometry mismatch.
pub fn inverse_97(plane: &mut [f32], width: usize, height: usize, levels: u8) -> Result<()> {
    check_geometry(plane.len(), width, height)?;
    let mut scratch = vec![0f32; width.max(height * width.min(STRIP))];
    for l in (0..levels).rev() {
        let (w, h) = level_dims(width, height, l);
        if w > 1 {
            for row in plane.chunks_exact_mut(width).take(h) {
                scratch[..w].copy_from_slice(&row[..w]);
                let (low, high) = scratch[..w].split_at_mut(w.div_ceil(2));
                syn_97_1d(&mut row[..w], low, high);
            }
        }
        if h > 1 {
            columns_97(plane, width, w, h, &mut scratch, true);
        }
    }
    Ok(())
}

/// 1D 9/7 analysis: de-interleave then four lifting steps.
fn ana_97_1d(x: &[f32], low: &mut [f32], high: &mut [f32]) {
    let n = x.len();
    if n == 1 {
        low[0] = x[0];
        return;
    }
    let (pairs, tail) = x.as_chunks::<2>();
    for ((l, h), &[even, odd]) in low.iter_mut().zip(high.iter_mut()).zip(pairs) {
        *l = even;
        *h = odd;
    }
    if let [last] = tail {
        low[pairs.len()] = *last;
    }
    steps_97(low, high, 1, false);
}

/// 1D 9/7 synthesis: undo the four lifting steps then interleave.
fn syn_97_1d(x: &mut [f32], low: &mut [f32], high: &mut [f32]) {
    let n = x.len();
    if n == 1 {
        x[0] = low[0];
        return;
    }
    steps_97(low, high, 1, true);
    let (pairs, tail) = x.as_chunks_mut::<2>();
    for ((pair, &even), &odd) in pairs.iter_mut().zip(low.iter()).zip(high.iter()) {
        *pair = [even, odd];
    }
    if let [last] = tail {
        *last = low[pairs.len()];
    }
}

pub(crate) fn check_geometry(len: usize, width: usize, height: usize) -> Result<()> {
    if width == 0 || height == 0 || len < width * height {
        return Err(Error::InvalidArgument {
            message: "plane buffer smaller than width * height".into(),
        });
    }
    Ok(())
}

/// Reusable gather/scatter buffers for the line-oriented integer passes.
pub(crate) struct Scratch {
    /// Interleaved signal.
    sig: Vec<i32>,
    /// De-interleaved low band.
    low: Vec<i32>,
    /// De-interleaved high band.
    high: Vec<i32>,
}

impl Scratch {
    pub(crate) fn new(width: usize, height: usize) -> Self {
        let m = width.max(height);
        Self {
            sig: vec![0; m],
            low: vec![0; m.div_ceil(2)],
            high: vec![0; m / 2 + 1],
        }
    }

    pub(crate) fn split(&mut self, n: usize) -> (&mut [i32], &mut [i32], &mut [i32]) {
        (
            &mut self.sig[..n],
            &mut self.low[..n.div_ceil(2)],
            &mut self.high[..n / 2],
        )
    }

    fn gather_col(&mut self, plane: &[i32], width: usize, x: usize, h: usize) {
        for y in 0..h {
            self.sig[y] = plane[y * width + x];
        }
    }

    fn scatter_col_split(&self, plane: &mut [i32], width: usize, x: usize, h: usize) {
        let nl = h.div_ceil(2);
        for y in 0..nl {
            plane[y * width + x] = self.low[y];
        }
        for y in 0..h / 2 {
            plane[(nl + y) * width + x] = self.high[y];
        }
    }

    fn gather_col_split(&mut self, plane: &[i32], width: usize, x: usize, h: usize) {
        let nl = h.div_ceil(2);
        for y in 0..nl {
            self.low[y] = plane[y * width + x];
        }
        for y in 0..h / 2 {
            self.high[y] = plane[(nl + y) * width + x];
        }
    }

    fn scatter_col(&self, plane: &mut [i32], width: usize, x: usize, h: usize) {
        for y in 0..h {
            plane[y * width + x] = self.sig[y];
        }
    }

    pub(crate) fn gather_row(&mut self, plane: &[i32], width: usize, y: usize, w: usize) {
        self.sig[..w].copy_from_slice(&plane[y * width..y * width + w]);
    }

    pub(crate) fn scatter_row_split(&self, plane: &mut [i32], width: usize, y: usize, w: usize) {
        let nl = w.div_ceil(2);
        plane[y * width..y * width + nl].copy_from_slice(&self.low[..nl]);
        plane[y * width + nl..y * width + w].copy_from_slice(&self.high[..w / 2]);
    }

    pub(crate) fn gather_row_split(&mut self, plane: &[i32], width: usize, y: usize, w: usize) {
        let nl = w.div_ceil(2);
        self.low[..nl].copy_from_slice(&plane[y * width..y * width + nl]);
        self.high[..w / 2].copy_from_slice(&plane[y * width + nl..y * width + w]);
    }

    pub(crate) fn scatter_row(&self, plane: &mut [i32], width: usize, y: usize, w: usize) {
        plane[y * width..y * width + w].copy_from_slice(&self.sig[..w]);
    }
}

#[cfg(test)]
#[allow(clippy::cast_precision_loss)] // small test values fit f32 exactly
mod tests {
    use super::*;

    fn roundtrip_53(plane: &[i32], w: usize, h: usize, levels: u8) {
        let mut p = plane.to_vec();
        forward_53(&mut p, w, h, levels).unwrap();
        inverse_53(&mut p, w, h, levels).unwrap();
        assert_eq!(p, plane, "{w}x{h} levels={levels}");
    }

    #[test]
    fn dc_plane_transforms_to_dc_ll() {
        let mut p = vec![100i32; 16 * 16];
        forward_53(&mut p, 16, 16, 2).unwrap();
        // LL (4x4 top-left) holds the DC value; all detail bands are zero.
        for y in 0..16 {
            for x in 0..16 {
                let want = if x < 4 && y < 4 { 100 } else { 0 };
                assert_eq!(p[y * 16 + x], want, "({x}, {y})");
            }
        }
    }

    #[test]
    fn impulse_at_origin_stays_in_ll() {
        let mut p = vec![0i32; 8 * 8];
        p[0] = 1;
        forward_53(&mut p, 8, 8, 1).unwrap();
        assert_eq!(p[0], 1);
        assert_eq!(p.iter().filter(|&&v| v != 0).count(), 1);
    }

    #[test]
    fn roundtrips_fixed_planes() {
        let ramp: Vec<i32> = (0..64 * 48).map(|i| i % 251 - 125).collect();
        for levels in 0..=5 {
            roundtrip_53(&ramp, 64, 48, levels);
        }
        // Odd sizes, degenerate rows/columns.
        let odd: Vec<i32> = (0..33 * 17).map(|i| (i * 7 % 509) - 254).collect();
        roundtrip_53(&odd, 33, 17, 5);
        roundtrip_53(&odd[..31], 31, 1, 3);
        roundtrip_53(&odd[..31], 1, 31, 3);
        roundtrip_53(&odd[..1], 1, 1, 5);
        roundtrip_53(&odd[..2], 2, 1, 1);
        roundtrip_53(&odd[..3], 3, 1, 2);
    }

    #[test]
    fn roundtrips_extreme_values() {
        // 16-bit extremes with 5 levels stay within i32 (precision budget).
        let extremes: Vec<i32> = (0..64 * 64)
            .map(|i| if i % 2 == 0 { 32767 } else { -32768 })
            .collect();
        roundtrip_53(&extremes, 64, 64, 5);
    }

    #[test]
    fn dwt97_roundtrips_within_tolerance() {
        let plane: Vec<f32> = (0..40 * 24)
            .map(|i| ((i * 13) % 257) as f32 - 128.0)
            .collect();
        let mut p = plane.clone();
        forward_97(&mut p, 40, 24, 3).unwrap();
        inverse_97(&mut p, 40, 24, 3).unwrap();
        for (i, (&want, &got)) in plane.iter().zip(p.iter()).enumerate() {
            assert!((want - got).abs() < 1e-2, "sample {i}: {want} vs {got}");
        }
    }

    #[test]
    fn dwt97_strips_match_independent_columns_bit_for_bit() {
        for w in [1, STRIP - 1, STRIP, STRIP + 1, 2 * STRIP + 3] {
            let width = w + 5; // A smaller LL region keeps the plane's stride.
            for h in [2usize, 3, 8, 17] {
                let input: Vec<_> = (0..width * h)
                    .map(|i| (i * 71 % 113) as f32 - 57.5)
                    .collect();
                for inverse in [false, true] {
                    let mut actual = input.clone();
                    let mut scratch = vec![0.0; h * STRIP];
                    columns_97(&mut actual, width, w, h, &mut scratch, inverse);
                    let mut expected = input.clone();
                    for x in 0..w {
                        let mut col: Vec<_> =
                            input.iter().skip(x).step_by(width).copied().collect();
                        if inverse {
                            inverse_97(&mut col, h, 1, 1).unwrap();
                        } else {
                            forward_97(&mut col, h, 1, 1).unwrap();
                        }
                        for (y, value) in col.into_iter().enumerate() {
                            expected[y * width + x] = value;
                        }
                    }
                    assert!(
                        actual
                            .iter()
                            .zip(expected)
                            .all(|(a, b)| a.to_bits() == b.to_bits()),
                        "{w}x{h}, inverse={inverse}"
                    );
                }
            }
        }
    }

    #[test]
    fn dwt97_roundtrips_odd_rows_and_columns() {
        for (w, h) in [(7, 1), (1, 7), (7, 5)] {
            let plane: Vec<_> = (0..w * h).map(|i| i as f32 - 10.0).collect();
            let mut p = plane.clone();
            forward_97(&mut p, w, h, 3).unwrap();
            inverse_97(&mut p, w, h, 3).unwrap();
            for (&want, &got) in plane.iter().zip(&p) {
                assert!((want - got).abs() < 1e-2);
            }
        }
    }

    #[test]
    fn level_dims_ceil() {
        assert_eq!(level_dims(65, 33, 1), (33, 17));
        assert_eq!(level_dims(65, 33, 5), (3, 2));
        assert_eq!(level_dims(1, 1, 5), (1, 1));
    }

    #[test]
    fn rejects_bad_geometry() {
        let mut p = vec![0i32; 8];
        assert!(forward_53(&mut p, 3, 3, 1).is_err());
        assert!(forward_53(&mut p, 0, 8, 1).is_err());
    }
}
