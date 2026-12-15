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
//! Geometry follows the Part-1 canvas rules: a sample is low-pass when its
//! coordinate **on the reference grid** is even (T.800 F.3, F.4). For a
//! plane anchored at the origin every resolution starts at coordinate 0, so
//! the low-pass samples are at indices 0, 2, 4 … ; that is what
//! [`forward_53`], [`inverse_53`] and the 9/7 pair compute. [`forward_53_at`]
//! and [`inverse_53_at`] take the plane's origin and are the reversible
//! transform for a plane anywhere on the grid: level `l` works on
//! `[ceil(x0 / 2^l), ceil(x1 / 2^l))` by the same in y, and a line that
//! starts on an odd coordinate starts with a high-pass sample. The 9/7 pair
//! exists at the origin only (the reader rejects irreversible streams).
//!
//! Each decomposition level runs the **vertical pass first, then the
//! horizontal pass** — the same order as `OpenJPH`'s line pipeline, which
//! matters for bit-exactness because integer lifting steps do not commute
//! across axes.
//!
//! Layout is the standard in-place Mallat arrangement: level `l` transforms
//! the current LL region (top-left `w_l x h_l`), leaving `[LL | HL]` over
//! `[LH | HH]`. The low part always comes first. At an origin it holds as
//! many samples as the line has even coordinates, which is `floor(n / 2)`
//! and not `ceil(n / 2)` when the line starts on an odd one.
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

/// The span `[start, end)` of one axis after `level` decompositions. A decomposition keeps the
/// samples at even coordinates and renumbers them by halving, so both ends are halved rounding
/// up (T.800 eq. B-14). Halving one level at a time needs no shift by a level count, so a
/// coordinate near `usize::MAX` cannot overflow.
#[must_use]
pub const fn level_span(start: usize, end: usize, level: u8) -> (usize, usize) {
    let mut s = start;
    let mut e = end;
    let mut i = 0;
    while i < level {
        s = s.div_ceil(2);
        e = e.div_ceil(2);
        i += 1;
    }
    (s, e)
}

/// The inverse update step, `d - ((a + b + 2) >> 2)`, in wrapping arithmetic.
///
/// The decoder lifts coefficients it took from a codestream, and a hostile one can declare
/// magnitudes up to 2^31, which a valid stream never reaches. Wrapping is what the SIMD kernels'
/// vector bodies and a build without overflow checks already do, so every lane and every build
/// gives the same samples and none of them panics. For a valid stream it is plain `-` and `+`.
#[inline]
pub(crate) const fn undo_update(d: i32, a: i32, b: i32) -> i32 {
    d.wrapping_sub(a.wrapping_add(b).wrapping_add(2) >> 2)
}

/// The inverse predict step, `d + ((a + b) >> 1)`, wrapping as [`undo_update`] does.
#[inline]
pub(crate) const fn undo_predict(d: i32, a: i32, b: i32) -> i32 {
    d.wrapping_add(a.wrapping_add(b) >> 1)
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
    low[0] = undo_update(low[0], high[0], high[0]);
    for i in 1..nh {
        low[i] = undo_update(low[i], high[i - 1], high[i]);
    }
    if nl > nh {
        low[nh] = undo_update(low[nh], high[nh - 1], high[nh - 1]);
    }
    // Undo predict.
    for i in 0..nl - 1 {
        high[i] = undo_predict(high[i], low[i], low[i + 1]);
    }
    if nh == nl {
        high[nh - 1] = undo_predict(high[nh - 1], low[nh - 1], low[nh - 1]);
    }
    let (pairs, _) = x.as_chunks_mut::<2>();
    for ((pair, &l), &h) in pairs.iter_mut().zip(low.iter()).zip(high.iter()) {
        *pair = [l, h];
    }
    if nl > nh {
        x[n - 1] = low[nh];
    }
}

/// [`ana_53`] for a signal whose first sample is at an **odd** coordinate. The samples at
/// indices 0, 2, 4 … are then the odd coordinates and become the high band, so `high` gets
/// `ceil(n / 2)` samples and `low` gets `n / 2`:
/// `d[i] = x[2i] - ((x[2i-1] + x[2i+1]) >> 1)`,
/// `s[i] = x[2i+1] + ((d[i] + d[i+1] + 2) >> 2)`, with the same symmetric extension.
pub(crate) fn ana_53_odd(x: &[i32], low: &mut [i32], high: &mut [i32]) {
    let n = x.len();
    if n == 1 {
        // A single sample at an odd coordinate is a high-pass sample and is doubled
        // (T.800 F.4.8: `Y = 2X`), where an even one passes through.
        high[0] = 2 * x[0];
        return;
    }
    let nl = n / 2;
    let nh = n.div_ceil(2);
    let (low, high) = (&mut low[..nl], &mut high[..nh]);
    // Predict: the first sample has no left neighbor and mirrors `x[1]`. Only an odd-length
    // signal's last high sample lacks a right neighbor, and it mirrors `x[n - 2]`.
    high[0] = x[0] - ((x[1] + x[1]) >> 1);
    for i in 1..nl {
        high[i] = x[2 * i] - ((x[2 * i - 1] + x[2 * i + 1]) >> 1);
    }
    if nh > nl {
        high[nl] = x[n - 1] - ((x[n - 2] + x[n - 2]) >> 1);
    }
    // Update: only an even-length signal's last low sample lacks a right detail, and it
    // mirrors `d[nh - 1]`.
    for i in 0..nh - 1 {
        low[i] = x[2 * i + 1] + ((high[i] + high[i + 1] + 2) >> 2);
    }
    if nh == nl {
        low[nl - 1] = x[n - 1] + ((high[nh - 1] + high[nh - 1] + 2) >> 2);
    }
}

/// Inverse of [`ana_53_odd`]. Lifts in place, leaving the reconstructed samples in `high`
/// (indices 0, 2, 4 …) and `low`.
pub(crate) fn syn_53_odd(low: &mut [i32], high: &mut [i32], x: &mut [i32]) {
    let n = x.len();
    if n == 1 {
        // T.800 F.3.6: a single sample at an odd coordinate is halved.
        x[0] = high[0] >> 1;
        return;
    }
    let nl = n / 2;
    let nh = n.div_ceil(2);
    let (low, high) = (&mut low[..nl], &mut high[..nh]);
    // Undo update.
    for i in 0..nh - 1 {
        low[i] = undo_update(low[i], high[i], high[i + 1]);
    }
    if nh == nl {
        low[nl - 1] = undo_update(low[nl - 1], high[nh - 1], high[nh - 1]);
    }
    // Undo predict.
    high[0] = undo_predict(high[0], low[0], low[0]);
    for i in 1..nl {
        high[i] = undo_predict(high[i], low[i - 1], low[i]);
    }
    if nh > nl {
        high[nl] = undo_predict(high[nl], low[nl - 1], low[nl - 1]);
    }
    let (pairs, _) = x.as_chunks_mut::<2>();
    for ((pair, &h), &l) in pairs.iter_mut().zip(high.iter()).zip(low.iter()) {
        *pair = [h, l];
    }
    if nh > nl {
        x[n - 1] = high[nl];
    }
}

/// Analysis of one line into `out` as `[low | high]`, the low band being the samples at even
/// coordinates: `odd` says the line's first sample is at an odd one.
fn ana_53_line(x: &[i32], odd: bool, out: &mut [i32]) {
    let n = x.len();
    let (low, high) = out.split_at_mut(if odd { n / 2 } else { n.div_ceil(2) });
    if odd {
        ana_53_odd(x, low, high);
    } else {
        ana_53(x, low, high);
    }
}

/// Inverse of [`ana_53_line`]: `bands` holds `[low | high]` and is lifted in place.
fn syn_53_line(bands: &mut [i32], odd: bool, x: &mut [i32]) {
    let n = x.len();
    let (low, high) = bands.split_at_mut(if odd { n / 2 } else { n.div_ceil(2) });
    if odd {
        syn_53_odd(low, high, x);
    } else {
        syn_53(low, high, x);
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
fn lift_97(low: &mut [f32], high: &mut [f32], n: usize, coeff: f32, high_from_low: bool) {
    let nl = n.div_ceil(2);
    let nh = n / 2;
    // The mirrored boundary samples are peeled off, as in `ana_53`, so the interiors carry no
    // clamps.
    let (low, high) = (&mut low[..nl], &mut high[..nh]);
    if high_from_low {
        // high[i] += coeff * (low[i] + low[i+1]) with symmetric extension. Only an even-length
        // signal's last high sample lacks `low[i+1]`, and it mirrors `low[nh - 1]`.
        for i in 0..nl - 1 {
            high[i] += coeff * (low[i] + low[i + 1]);
        }
        if nh == nl {
            high[nh - 1] += coeff * (low[nh - 1] + low[nh - 1]);
        }
    } else {
        // low[i] += coeff * (high[i-1] + high[i]) with symmetric extension. The first mirrors
        // `high[0]`, and an odd-length signal's last mirrors `high[nh - 1]`.
        low[0] += coeff * (high[0] + high[0]);
        for i in 1..nh {
            low[i] += coeff * (high[i - 1] + high[i]);
        }
        if nl > nh {
            low[nh] += coeff * (high[nh - 1] + high[nh - 1]);
        }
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

/// The spans `[x0, x1)` and `[y0, y1)` a `width x height` plane at `origin` covers.
fn spans(
    origin: (usize, usize),
    width: usize,
    height: usize,
) -> Result<((usize, usize), (usize, usize))> {
    match (origin.0.checked_add(width), origin.1.checked_add(height)) {
        (Some(x1), Some(y1)) => Ok(((origin.0, x1), (origin.1, y1))),
        _ => Err(Error::InvalidArgument {
            message: "plane origin plus its size overflows".into(),
        }),
    }
}

/// [`forward_53`] for a plane whose first sample is at `origin = (x0, y0)` on the reference
/// grid. This is the scalar reference for a transform at any origin.
///
/// Level `l` works on `[ceil(x0 / 2^l), ceil(x1 / 2^l))` by the same in y, at the plane's top
/// left. In each line the samples at even coordinates are the low band and are stored first; a
/// one-sample line at an odd coordinate is doubled. A level whose region is empty ends the
/// transform. At origin (0, 0) the result is that of [`forward_53`].
///
/// # Errors
/// [`Error::InvalidArgument`] on geometry mismatch, or when the origin plus the size overflows.
pub fn forward_53_at(
    plane: &mut [i32],
    origin: (usize, usize),
    width: usize,
    height: usize,
    levels: u8,
) -> Result<()> {
    check_geometry(plane.len(), width, height)?;
    let (xs, ys) = spans(origin, width, height)?;
    let mut line = vec![0i32; width.max(height)];
    let mut bands = vec![0i32; width.max(height)];
    for l in 0..levels {
        let (x0, x1) = level_span(xs.0, xs.1, l);
        let (y0, y1) = level_span(ys.0, ys.1, l);
        let (w, h) = (x1 - x0, y1 - y0);
        if w == 0 || h == 0 {
            break;
        }
        // Vertical pass first, as in `forward_53`.
        for x in 0..w {
            for y in 0..h {
                line[y] = plane[y * width + x];
            }
            ana_53_line(&line[..h], y0 % 2 == 1, &mut bands[..h]);
            for y in 0..h {
                plane[y * width + x] = bands[y];
            }
        }
        // Horizontal pass.
        for y in 0..h {
            let row = &mut plane[y * width..y * width + w];
            line[..w].copy_from_slice(row);
            ana_53_line(&line[..w], x0 % 2 == 1, row);
        }
    }
    Ok(())
}

/// Inverse of [`forward_53_at`]: a one-sample line at an odd coordinate is halved.
///
/// # Errors
/// [`Error::InvalidArgument`] on geometry mismatch, or when the origin plus the size overflows.
pub fn inverse_53_at(
    plane: &mut [i32],
    origin: (usize, usize),
    width: usize,
    height: usize,
    levels: u8,
) -> Result<()> {
    check_geometry(plane.len(), width, height)?;
    let (xs, ys) = spans(origin, width, height)?;
    let mut line = vec![0i32; width.max(height)];
    let mut bands = vec![0i32; width.max(height)];
    for l in (0..levels).rev() {
        let (x0, x1) = level_span(xs.0, xs.1, l);
        let (y0, y1) = level_span(ys.0, ys.1, l);
        let (w, h) = (x1 - x0, y1 - y0);
        if w == 0 || h == 0 {
            continue;
        }
        // Horizontal synthesis first (inverse order of the analysis).
        for y in 0..h {
            let row = &mut plane[y * width..y * width + w];
            bands[..w].copy_from_slice(row);
            syn_53_line(&mut bands[..w], x0 % 2 == 1, row);
        }
        // Vertical synthesis.
        for x in 0..w {
            for y in 0..h {
                bands[y] = plane[y * width + x];
            }
            syn_53_line(&mut bands[..h], y0 % 2 == 1, &mut line[..h]);
            for y in 0..h {
                plane[y * width + x] = line[y];
            }
        }
    }
    Ok(())
}

/// Applies `levels` 9/7 decompositions in place over an `f32` plane.
///
/// # Errors
/// [`Error::InvalidArgument`] on geometry mismatch.
pub fn forward_97(plane: &mut [f32], width: usize, height: usize, levels: u8) -> Result<()> {
    check_geometry(plane.len(), width, height)?;
    let mut col = vec![0f32; width.max(height)];
    let mut low = vec![0f32; width.max(height).div_ceil(2)];
    let mut high = vec![0f32; width.max(height) / 2 + 1];
    for l in 0..levels {
        let (w, h) = level_dims(width, height, l);
        if w == 1 && h == 1 {
            break;
        }
        if h > 1 {
            for x in 0..w {
                for y in 0..h {
                    col[y] = plane[y * width + x];
                }
                ana_97_1d(&col[..h], &mut low, &mut high);
                let nl = h.div_ceil(2);
                for y in 0..nl {
                    plane[y * width + x] = low[y];
                }
                for y in 0..h / 2 {
                    plane[(nl + y) * width + x] = high[y];
                }
            }
        }
        if w > 1 {
            for y in 0..h {
                col[..w].copy_from_slice(&plane[y * width..y * width + w]);
                ana_97_1d(&col[..w], &mut low, &mut high);
                let nl = w.div_ceil(2);
                plane[y * width..y * width + nl].copy_from_slice(&low[..nl]);
                plane[y * width + nl..y * width + w].copy_from_slice(&high[..w / 2]);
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
    let mut sig = vec![0f32; width.max(height)];
    let mut low = vec![0f32; width.max(height).div_ceil(2)];
    let mut high = vec![0f32; width.max(height) / 2 + 1];
    for l in (0..levels).rev() {
        let (w, h) = level_dims(width, height, l);
        if w == 1 && h == 1 {
            continue;
        }
        if w > 1 {
            for y in 0..h {
                let nl = w.div_ceil(2);
                low[..nl].copy_from_slice(&plane[y * width..y * width + nl]);
                high[..w / 2].copy_from_slice(&plane[y * width + nl..y * width + w]);
                syn_97_1d(&mut sig[..w], &mut low, &mut high);
                plane[y * width..y * width + w].copy_from_slice(&sig[..w]);
            }
        }
        if h > 1 {
            for x in 0..w {
                let nl = h.div_ceil(2);
                for y in 0..nl {
                    low[y] = plane[y * width + x];
                }
                for y in 0..h / 2 {
                    high[y] = plane[(nl + y) * width + x];
                }
                syn_97_1d(&mut sig[..h], &mut low, &mut high);
                for y in 0..h {
                    plane[y * width + x] = sig[y];
                }
            }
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
    let nl = n.div_ceil(2);
    let nh = n / 2;
    for i in 0..nl {
        low[i] = x[2 * i];
    }
    for i in 0..nh {
        high[i] = x[2 * i + 1];
    }
    lift_97(low, high, n, ALPHA, true);
    lift_97(low, high, n, BETA, false);
    lift_97(low, high, n, GAMMA, true);
    lift_97(low, high, n, DELTA, false);
}

/// 1D 9/7 synthesis: undo the four lifting steps then interleave.
fn syn_97_1d(x: &mut [f32], low: &mut [f32], high: &mut [f32]) {
    let n = x.len();
    if n == 1 {
        x[0] = low[0];
        return;
    }
    let nl = n.div_ceil(2);
    let nh = n / 2;
    lift_97(low, high, n, -DELTA, false);
    lift_97(low, high, n, -GAMMA, true);
    lift_97(low, high, n, -BETA, false);
    lift_97(low, high, n, -ALPHA, true);
    for i in 0..nl {
        x[2 * i] = low[i];
    }
    for i in 0..nh {
        x[2 * i + 1] = high[i];
    }
}

pub(crate) fn check_geometry(len: usize, width: usize, height: usize) -> Result<()> {
    // `checked_mul`: an area past `usize::MAX` is no buffer's, and must not wrap to a small one.
    if width == 0 || height == 0 || width.checked_mul(height).is_none_or(|area| len < area) {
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
        assert!(forward_53_at(&mut p, (1, 1), 3, 3, 1).is_err());
        assert!(inverse_53_at(&mut p, (1, 1), 0, 8, 1).is_err());
        // An origin the plane's far edge cannot be computed from.
        assert!(forward_53_at(&mut p, (usize::MAX, 0), 4, 2, 1).is_err());
        assert!(inverse_53_at(&mut p, (0, usize::MAX - 1), 4, 2, 1).is_err());
        // A width times height past `usize::MAX`, which would wrap to 0 and pass.
        let huge = usize::MAX / 2 + 1;
        let mut empty: Vec<i32> = Vec::new();
        assert!(forward_53(&mut empty, huge, 2, 0).is_err());
        assert!(forward_53_at(&mut empty, (0, 0), huge, 2, 0).is_err());
        assert!(inverse_53_at(&mut empty, (1, 1), 2, huge, 0).is_err());
        assert!(simd::inverse_53_at(&mut empty, (1, 1), huge, 2, 0).is_err());
    }

    /// Plane sizes the transform at an origin is swept over: degenerate lines, both parities
    /// of both sides, and sizes that take five levels.
    const SIZES: [(usize, usize); 10] = [
        (1, 1),
        (1, 9),
        (9, 1),
        (2, 2),
        (2, 3),
        (5, 4),
        (17, 33),
        (37, 21),
        (64, 48),
        (65, 33),
    ];

    /// Origins: the four parities, odd and even ones that change parity from level to level,
    /// and coordinates at the edge of 16 bits.
    const ORIGINS: [(usize, usize); 8] = [
        (0, 0),
        (1, 0),
        (0, 1),
        (1, 1),
        (5, 3),
        (6, 10),
        (13, 6),
        (32767, 65535),
    ];

    fn ramp(w: usize, h: usize) -> Vec<i32> {
        (0..i32::try_from(w * h).unwrap())
            .map(|i| (i * 7 % 509) - 254)
            .collect()
    }

    #[test]
    fn level_span_halves_rounding_up() {
        assert_eq!(level_span(5, 42, 0), (5, 42));
        assert_eq!(level_span(5, 42, 1), (3, 21));
        assert_eq!(level_span(5, 42, 2), (2, 11));
        assert_eq!(level_span(5, 42, 3), (1, 6));
        // An empty span stays empty, and the last coordinate does not overflow.
        assert_eq!(level_span(5, 6, 1), (3, 3));
        assert_eq!(level_span(5, 6, 9), (1, 1));
        assert_eq!(
            level_span(usize::MAX - 1, usize::MAX, 1),
            (usize::MAX / 2, usize::MAX / 2 + 1)
        );
    }

    #[test]
    fn at_the_origin_the_transform_is_the_anchored_one() {
        for (w, h) in SIZES {
            for levels in 0..=5 {
                let plane = ramp(w, h);
                let mut want = plane.clone();
                forward_53(&mut want, w, h, levels).unwrap();
                let mut got = plane.clone();
                forward_53_at(&mut got, (0, 0), w, h, levels).unwrap();
                assert_eq!(got, want, "forward {w}x{h} L{levels}");
                let mut back = want.clone();
                inverse_53(&mut back, w, h, levels).unwrap();
                inverse_53_at(&mut got, (0, 0), w, h, levels).unwrap();
                assert_eq!(got, back, "inverse {w}x{h} L{levels}");
            }
        }
    }

    #[test]
    fn roundtrips_at_every_origin() {
        for (w, h) in SIZES {
            for origin in ORIGINS {
                for levels in 0..=5 {
                    let plane = ramp(w, h);
                    let mut p = plane.clone();
                    forward_53_at(&mut p, origin, w, h, levels).unwrap();
                    inverse_53_at(&mut p, origin, w, h, levels).unwrap();
                    assert_eq!(p, plane, "{w}x{h} at {origin:?} L{levels}");
                }
            }
        }
    }

    #[test]
    fn an_origin_on_the_coarsest_grid_changes_nothing() {
        // Moving the plane by a multiple of 2^levels keeps the parity of every level.
        for (w, h) in SIZES {
            for levels in 0..=5u8 {
                let step = 1usize << levels;
                for origin in [(step, 0), (0, 3 * step), (2 * step, 5 * step), (1024, 512)] {
                    let mut want = ramp(w, h);
                    forward_53(&mut want, w, h, levels).unwrap();
                    let mut got = ramp(w, h);
                    forward_53_at(&mut got, origin, w, h, levels).unwrap();
                    assert_eq!(got, want, "{w}x{h} at {origin:?} L{levels}");
                }
            }
        }
    }

    #[test]
    fn lines_at_an_odd_coordinate_start_with_a_detail() {
        let forward = |x: &[i32], x0: usize| {
            let mut p = x.to_vec();
            forward_53_at(&mut p, (x0, 0), x.len(), 1, 1).unwrap();
            p
        };
        // One sample: it passes through at an even coordinate and is doubled at an odd one.
        assert_eq!(forward(&[7], 2), [7]);
        assert_eq!(forward(&[7], 1), [14]);
        // Two samples. At 0: d = 4 - 10, s = 10 + ((2d + 2) >> 2). At 1: d = 10 - 4,
        // s = 4 + ((2d + 2) >> 2).
        assert_eq!(forward(&[10, 4], 0), [7, -6]);
        assert_eq!(forward(&[10, 4], 1), [7, 6]);
        // Three samples at 1 hold one even coordinate: one low sample, then two details.
        // d0 = 10 - 4, d1 = 1 - 4, s = 4 + ((d0 + d1 + 2) >> 2).
        assert_eq!(forward(&[10, 4, 1], 1), [5, 6, -3]);
        // The same samples at 0 hold two: s0 = 10 + ((2d + 2) >> 2), s1 = 1 + ((2d + 2) >> 2)
        // with d = 4 - ((10 + 1) >> 1).
        assert_eq!(forward(&[10, 4, 1], 0), [10, 1, -1]);
        // Columns follow the same rule from the origin's y.
        let mut col = vec![10, 4, 1];
        forward_53_at(&mut col, (0, 1), 1, 3, 1).unwrap();
        assert_eq!(col, [5, 6, -3]);
        // A single sample at an odd coordinate in both axes is doubled twice, and halved back.
        let mut one = vec![7];
        forward_53_at(&mut one, (1, 1), 1, 1, 1).unwrap();
        assert_eq!(one, [28]);
        inverse_53_at(&mut one, (1, 1), 1, 1, 1).unwrap();
        assert_eq!(one, [7]);
    }

    #[test]
    fn a_region_that_empties_ends_the_transform() {
        // [5, 6) is one odd coordinate: level 1 has no sample left, so more levels do nothing.
        for levels in 1..=4 {
            let mut one = vec![9];
            forward_53_at(&mut one, (5, 0), 1, 1, levels).unwrap();
            assert_eq!(one, [18], "L{levels}");
            inverse_53_at(&mut one, (5, 0), 1, 1, levels).unwrap();
            assert_eq!(one, [9], "L{levels}");
        }
        // [2, 3) is even at level 0 and odd at level 1: one level passes it through, two
        // double it.
        let mut one = vec![9];
        forward_53_at(&mut one, (2, 0), 1, 1, 1).unwrap();
        assert_eq!(one, [9]);
        forward_53_at(&mut one, (2, 0), 1, 1, 2).unwrap();
        assert_eq!(one, [18]);
    }

    #[test]
    fn dc_plane_at_an_odd_origin_has_zero_details() {
        // [5, 21) x [3, 19): 8 even coordinates per axis at level 0, 4 at level 1.
        let mut p = vec![100i32; 16 * 16];
        forward_53_at(&mut p, (5, 3), 16, 16, 2).unwrap();
        for y in 0..16 {
            for x in 0..16 {
                let want = if x < 4 && y < 4 { 100 } else { 0 };
                assert_eq!(p[y * 16 + x], want, "({x}, {y})");
            }
        }
    }

    #[test]
    fn the_low_band_holds_the_even_coordinates() {
        // [5, 42) has 18 even coordinates and 19 odd ones, where 37 samples at 0 have 19 and
        // 18. A ramp is reproduced by the low band and leaves no detail between two
        // neighbors, so the split shows in where the zeros are.
        let line: Vec<i32> = (0..37).map(|i| 4 * i).collect();
        let mut at_5 = line.clone();
        forward_53_at(&mut at_5, (5, 0), 37, 1, 1).unwrap();
        // Low sample j is the sample at coordinate 6 + 2j, index 1 + 2j. The first and the
        // last detail have one neighbor only and are not zero; they move the low samples
        // next to them.
        for j in 1..17 {
            assert_eq!(at_5[j], line[1 + 2 * j], "low {j}");
        }
        assert_eq!((at_5[18], at_5[36]), (-4, 4), "{at_5:?}");
        assert!(at_5[19..36].iter().all(|&d| d == 0), "{at_5:?}");
        // At 0 every detail has both neighbors.
        let mut at_0 = line.clone();
        forward_53_at(&mut at_0, (0, 0), 37, 1, 1).unwrap();
        for j in 0..19 {
            assert_eq!(at_0[j], line[2 * j], "low {j}");
        }
        assert!(at_0[19..37].iter().all(|&d| d == 0), "{at_0:?}");
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(256))]

        #[test]
        fn prop_roundtrips_at_any_origin(
            w in 1usize..24,
            h in 1usize..24,
            x0 in 0usize..70_000,
            y0 in 0usize..70_000,
            levels in 0u8..7,
            seed in proptest::prelude::any::<u64>(),
        ) {
            let mut state = seed | 1;
            let plane: Vec<i32> = (0..w * h)
                .map(|_| {
                    state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                    i32::try_from((state >> 33) & 0xFFFF).unwrap() - 0x8000
                })
                .collect();
            let mut p = plane.clone();
            forward_53_at(&mut p, (x0, y0), w, h, levels).unwrap();
            // The same plane one coarsest-grid cell further has the same coefficients.
            let step = 1usize << levels;
            let mut moved = plane.clone();
            forward_53_at(&mut moved, (x0 + step, y0 + 3 * step), w, h, levels).unwrap();
            proptest::prop_assert_eq!(&moved, &p);
            inverse_53_at(&mut p, (x0, y0), w, h, levels).unwrap();
            proptest::prop_assert_eq!(p, plane);
        }
    }
}
