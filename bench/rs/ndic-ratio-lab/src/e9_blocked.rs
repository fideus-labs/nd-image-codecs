//! Blocked encoder row sums for E9 (`:fir<R>` variants).
//!
//! The encoder knows every sample, so it is free to pick the order in which it
//! visits them. Per sample nothing changes: intercept, then the taps by
//! `(dz, dy, dx)`, then the current row west-most first, each product and each
//! sum rounded to float32, no FMA. So the residual words are those of
//! `forward_fast`, bit for bit. What changes is the work across samples:
//!
//! - **Planes as images.** The deep box lies in one plane (`x–z` or `y–z`).
//!   The encoder walks the chunk plane by plane, with the plane's rows (one per
//!   `z`) contiguous, so the 14 earlier rows are 14 KiB in L1 instead of 14
//!   cache-aliased rows spread over 14 slices. Only the few planes the stencil
//!   reaches are kept, in a ring.
//! - **`R` output rows at once.** Rows `z..z+R` read mostly the same source
//!   samples with different weights: one loaded vector feeds `R` multiply-adds.
//! - **No scalar tails.** The wide segment of a row is computed in whole
//!   vectors, overrunning into cells written after it. The few-sample segments
//!   at the row's two ends (smaller stencils) run as one vector each, both ends
//!   together, in a scratch tile.
//! - **Zero-weight padding.** A few taps that only one of the rows has are given
//!   to all rows, with weight 0, when that saves a switch of kernels. This is
//!   exact: `src` is finite, so the product is `±0`, and adding `±0` changes a
//!   sum only if the sum is `-0`, which a rounded-to-nearest sum that starts
//!   from anything but `-0` never becomes.

use std::arch::x86_64::{
    __m256, _mm256_add_ps, _mm256_loadu_ps, _mm256_mul_ps, _mm256_permute2f128_ps, _mm256_set1_ps, _mm256_setzero_ps, _mm256_shuffle_ps, _mm256_storeu_ps,
    _mm256_unpackhi_ps, _mm256_unpacklo_ps,
};
use std::time::Instant;

use super::{Coeffs, NONE, Off, Resid, clean, fold_row, reach_of, runs};
use crate::{Shape, pool};

/// Output rows per tile, at most.
pub(super) const RMAX: usize = 4;
/// Vector width in samples.
pub(super) const W: usize = 8;
/// Shortest run of steps worth its own phase when some output row sits it out;
/// shorter runs are padded with zero weights.
const PAD: usize = 12;

/// Consecutive steps of a program that feed the same output rows.
pub(super) struct Phase {
    /// The output rows fed.
    pub(super) rows: Vec<usize>,
    /// Source offsets, relative to output row 0.
    pub(super) offs: Vec<isize>,
    /// `rows.len()` weights per step.
    pub(super) w: Vec<f32>,
}

/// The taps of `r` output rows (`z..z+r`) merged into one walk over the source.
pub(super) struct Prog {
    pub(super) phases: Vec<Phase>,
    pub(super) lo: isize,
    pub(super) hi: isize,
}

impl Prog {
    /// Steps sorted by source position `(z, y, x)`: each row's own taps keep
    /// their normative order, only the interleaving across rows is new. `pad`:
    /// allow zero-weight steps (not when the intercept is `-0`).
    /// Only sources on slices before `end` (relative to output row 0's) count.
    pub(super) fn new(taps: &[(Off, f32)], r: usize, pad: bool, end: isize, flat: impl Fn(Off) -> isize) -> Self {
        let mut ev: Vec<(Off, usize, f32)> =
            (0..r).flat_map(|i| taps.iter().map(move |&((dz, dy, dx), w)| ((dz + i as isize, dy, dx), i, w))).filter(|e| e.0.0 < end).collect();
        ev.sort_by_key(|e| (e.0, e.1));
        // One step per source position: offset, rows fed (bit mask), weights.
        let mut steps: Vec<(isize, u8, [f32; RMAX])> = Vec::new();
        let mut last = None;
        for (d, i, w) in ev {
            if last != Some(d) {
                steps.push((flat(d), 0, [0.0; RMAX]));
                last = Some(d);
            }
            let s = steps.last_mut().unwrap();
            s.1 |= 1 << i;
            s.2[i] = w;
        }
        if pad {
            let mut a = 0;
            while a < steps.len() {
                let b = a + steps[a..].iter().take_while(|s| s.1 == steps[a].1).count();
                if b - a < PAD {
                    steps[a..b].iter_mut().for_each(|s| s.1 = (1 << r) - 1);
                }
                a = b;
            }
        }
        let mut phases: Vec<Phase> = Vec::new();
        let mut mask = 0;
        for &(o, m, w) in &steps {
            if m != mask {
                phases.push(Phase { rows: (0..r).filter(|i| m >> i & 1 == 1).collect(), offs: Vec::new(), w: Vec::new() });
                mask = m;
            }
            let p = phases.last_mut().unwrap();
            p.offs.push(o);
            p.w.extend(p.rows.iter().map(|&i| w[i]));
        }
        let lo = steps.iter().map(|s| s.0).min().unwrap_or(0);
        let hi = steps.iter().map(|s| s.0).max().unwrap_or(0);
        Self { phases, lo, hi }
    }

    /// Multiply-adds per output vector, plus what each phase costs to enter.
    pub(super) fn cost(&self) -> usize {
        self.phases.iter().map(|p| (p.offs.len() + 3) * p.rows.len()).sum()
    }
}

/// `N` output rows, `8 V` samples: every step of a phase.
///
/// # Safety
/// AVX2. `src + off` must be readable and each `acc` writable for `8 V` floats;
/// `w` holds `N` weights per offset.
#[inline]
#[target_feature(enable = "avx2")]
#[allow(clippy::needless_range_loop)]
unsafe fn block<const N: usize, const V: usize>(acc: [*mut f32; N], src: *const f32, offs: &[isize], w: *const f32) {
    // SAFETY: the caller's contract.
    unsafe {
        let mut a = [[_mm256_setzero_ps(); V]; N];
        for i in 0..N {
            for v in 0..V {
                a[i][v] = _mm256_loadu_ps(acc[i].add(W * v));
            }
        }
        let mut wp = w;
        for &o in offs {
            let p = src.offset(o);
            let mut ws: [__m256; N] = [_mm256_setzero_ps(); N];
            for (i, q) in ws.iter_mut().enumerate() {
                *q = _mm256_set1_ps(*wp.add(i));
            }
            wp = wp.add(N);
            for v in 0..V {
                let x = _mm256_loadu_ps(p.add(W * v));
                for i in 0..N {
                    a[i][v] = _mm256_add_ps(a[i][v], _mm256_mul_ps(ws[i], x));
                }
            }
        }
        for i in 0..N {
            for v in 0..V {
                _mm256_storeu_ps(acc[i].add(W * v), a[i][v]);
            }
        }
    }
}

/// One phase over `nv` vectors, in blocks of `V` vectors (at most 8).
///
/// # Safety
/// As [`block`], for `8 nv` floats.
#[target_feature(enable = "avx2")]
unsafe fn phase<const N: usize, const V: usize>(acc: [*mut f32; N], src: *const f32, p: &Phase, nv: usize) {
    assert_eq!(p.w.len(), N * p.offs.len());
    let w = p.w.as_ptr();
    let mut v = 0;
    // SAFETY: every block lies inside the `nv` vectors.
    unsafe {
        while v < nv {
            let at = acc.map(|a| a.add(W * v));
            let s = src.add(W * v);
            let left = (nv - v).min(V);
            match left {
                1 => block::<N, 1>(at, s, &p.offs, w),
                2 => block::<N, 2>(at, s, &p.offs, w),
                3 => block::<N, 3>(at, s, &p.offs, w),
                4 => block::<N, 4>(at, s, &p.offs, w),
                5 => block::<N, 5>(at, s, &p.offs, w),
                6 => block::<N, 6>(at, s, &p.offs, w),
                7 => block::<N, 7>(at, s, &p.offs, w),
                8 => block::<N, 8>(at, s, &p.offs, w),
                _ => unreachable!("V <= 8"),
            }
            v += left;
        }
    }
}

/// One phase over two vectors, `gap` samples apart in the source, side by side
/// in `acc`.
///
/// # Safety
/// AVX2. `src + off` and `src + off + gap` must be readable for 8 floats, each
/// `acc` writable for 16.
#[target_feature(enable = "avx2")]
#[allow(clippy::needless_range_loop)]
unsafe fn ends<const N: usize>(acc: [*mut f32; N], src: *const f32, gap: usize, p: &Phase) {
    assert_eq!(p.w.len(), N * p.offs.len());
    // SAFETY: the caller's contract; `w` holds `N` weights per offset.
    unsafe {
        let mut a = [[_mm256_setzero_ps(); 2]; N];
        for i in 0..N {
            a[i] = [_mm256_loadu_ps(acc[i]), _mm256_loadu_ps(acc[i].add(W))];
        }
        let mut wp = p.w.as_ptr();
        for &o in &p.offs {
            let s = src.offset(o);
            let x = [_mm256_loadu_ps(s), _mm256_loadu_ps(s.add(gap))];
            for i in 0..N {
                let w = _mm256_set1_ps(*wp.add(i));
                a[i] = [_mm256_add_ps(a[i][0], _mm256_mul_ps(w, x[0])), _mm256_add_ps(a[i][1], _mm256_mul_ps(w, x[1]))];
            }
            wp = wp.add(N);
        }
        for i in 0..N {
            _mm256_storeu_ps(acc[i], a[i][0]);
            _mm256_storeu_ps(acc[i].add(W), a[i][1]);
        }
    }
}

/// The plain row sums of `fir_avx2` for one output row, which the decoder can
/// use too, without its slow tails: the vectors left over after the 64-sample
/// blocks run together (one alone waits on its own additions), and the last
/// few samples run as one vector.
pub(super) fn row_sums(acc: &mut [f32], src: &[f32], base: usize, taps: &[(isize, f32)]) {
    assert!(std::arch::is_x86_feature_detected!("avx2"));
    let n = acc.len();
    let lo = taps.iter().map(|t| t.0).min().unwrap_or(0);
    let hi = taps.iter().map(|t| t.0).max().unwrap_or(0);
    assert!(base as isize + lo >= 0 && (base as isize + hi) as usize + n <= src.len());
    let whole = n / W * W;
    let mut j = 0;
    while j < whole {
        let v = ((whole - j) / W).min(8);
        // SAFETY: AVX2 is present; `j + 8 v <= n`, and every tap's window of
        // `n` samples lies inside `src` (asserted above).
        unsafe {
            let (a, s) = (acc.as_mut_ptr().add(j), src.as_ptr().add(base + j));
            match v {
                1 => row_block::<1>(a, s, taps),
                2 => row_block::<2>(a, s, taps),
                3 => row_block::<3>(a, s, taps),
                4 => row_block::<4>(a, s, taps),
                5 => row_block::<5>(a, s, taps),
                6 => row_block::<6>(a, s, taps),
                7 => row_block::<7>(a, s, taps),
                _ => row_block::<8>(a, s, taps),
            }
        }
        j += v * W;
    }
    if j == n {
        return;
    }
    if (base as isize + hi) as usize + j + W <= src.len() {
        let mut t = [0f32; W];
        t[..n - j].copy_from_slice(&acc[j..]);
        // SAFETY: AVX2 is present; `t` holds one vector and every tap's vector
        // lies inside `src` (just checked). The extra lanes are dropped.
        unsafe { row_block::<1>(t.as_mut_ptr(), src.as_ptr().add(base + j), taps) };
        acc[j..].copy_from_slice(&t[..n - j]);
    } else {
        for &(o, w) in taps {
            let st = (base as isize + o) as usize + j;
            for (a, &v) in acc[j..].iter_mut().zip(&src[st..]) {
                *a += w * v;
            }
        }
    }
}

/// `8 V` samples of one row, every tap.
///
/// # Safety
/// AVX2. `src + offset` must be readable and `acc` writable for `8 V` floats.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn row_block<const V: usize>(acc: *mut f32, src: *const f32, taps: &[(isize, f32)]) {
    // SAFETY: the caller's contract.
    unsafe {
        let mut a: [__m256; V] = std::array::from_fn(|v| _mm256_loadu_ps(acc.add(W * v)));
        for &(o, w) in taps {
            let (p, w) = (src.offset(o), _mm256_set1_ps(w));
            for (v, a) in a.iter_mut().enumerate() {
                *a = _mm256_add_ps(*a, _mm256_mul_ps(w, _mm256_loadu_ps(p.add(W * v))));
            }
        }
        for (v, a) in a.iter().enumerate() {
            _mm256_storeu_ps(acc.add(W * v), *a);
        }
    }
}

/// What a program runs over.
#[derive(Clone, Copy)]
pub(super) enum Span {
    /// This many vectors in a row.
    Row(usize),
    /// Two vectors this many samples apart, side by side in the accumulators.
    Ends(usize),
}

/// Runs a program: rows `i` of `acc` (`stride` apart, from `at`) get their taps
/// added over `span`; `base` is output row 0's first sample in `src`.
pub(super) fn sums(p: &Prog, acc: &mut [f32], stride: usize, at: usize, src: &[f32], base: usize, span: Span) {
    assert!(std::arch::is_x86_feature_detected!("avx2"));
    let (width, reach) = match span {
        Span::Row(nv) => (W * nv, W * nv),
        Span::Ends(gap) => (2 * W, gap + W),
    };
    assert!(width <= stride && base as isize + p.lo >= 0 && (base as isize + p.hi) as usize + reach <= src.len());
    for ph in &p.phases {
        for &r in &ph.rows {
            assert!(at + r * stride + width <= acc.len());
        }
        // SAFETY: AVX2 is present; source and accumulator ranges are asserted
        // above; the rows of a phase are distinct and `stride >= width` apart.
        unsafe {
            let a = acc.as_mut_ptr().add(at);
            let s = src.as_ptr().add(base);
            let q = |i: usize| a.add(ph.rows[i] * stride);
            match (ph.rows.len(), span) {
                (1, Span::Row(nv)) => phase::<1, 8>([q(0)], s, ph, nv),
                (2, Span::Row(nv)) => phase::<2, 5>([q(0), q(1)], s, ph, nv),
                (3, Span::Row(nv)) => phase::<3, 3>([q(0), q(1), q(2)], s, ph, nv),
                (4, Span::Row(nv)) => phase::<4, 2>([q(0), q(1), q(2), q(3)], s, ph, nv),
                (1, Span::Ends(g)) => ends([q(0)], s, g, ph),
                (2, Span::Ends(g)) => ends([q(0), q(1)], s, g, ph),
                (3, Span::Ends(g)) => ends([q(0), q(1), q(2)], s, g, ph),
                (4, Span::Ends(g)) => ends([q(0), q(1), q(2), q(3)], s, g, ph),
                _ => unreachable!("at most RMAX rows"),
            }
        }
    }
}

/// `forward_fast` for float32 taps, blocked: the same words. `lines_y`: walk
/// `y–z` planes (rows along `y`), for the `y–z` box; else `x–z` planes.
#[allow(clippy::too_many_arguments)]
pub(super) fn forward(
    vals: &[u32],
    s: &Shape,
    stencils: &[Vec<Off>],
    coeffs: &[Coeffs],
    used: &[bool],
    lines_y: bool,
    rows: usize,
    r: Resid,
    tz: u32,
) -> (Vec<u32>, f64) {
    let rmax = rows.clamp(1, RMAX);
    // Row axis (samples), plane axis.
    let (len, planes) = if lines_y { (s.ny, s.nx) } else { (s.nx, s.ny) };
    let split = |d: Off| if lines_y { (d.1, d.2) } else { (d.2, d.1) };
    // A spare vector per row: segments are written in whole vectors.
    let stride = len.next_multiple_of(W) + W;
    let plane = stride * s.nz;
    // Planes filled (and, for y–z, transposed back) at a time.
    let batch = if lines_y { 16 } else { 1 };
    let live: Vec<usize> = (0..stencils.len()).filter(|&k| used[k]).collect();
    // (dz, before / after along the row, before / after across planes)
    let reaches: Vec<_> = stencils
        .iter()
        .map(|c| {
            let q = reach_of(c, s);
            if lines_y { (q.dz, q.dy_neg, q.dy_pos, q.dx_neg, q.dx_pos) } else { (q.dz, q.dx_neg, q.dx_pos, q.dy_neg, q.dy_pos) }
        })
        .collect();
    let before = live.iter().map(|&k| reaches[k].3).max().unwrap_or(0);
    let after = live.iter().map(|&k| reaches[k].4).max().unwrap_or(0);
    // The ring of source planes: a batch, and what it reaches either side.
    let ring = (before + after).div_ceil(batch) * batch + batch;
    let mut src = pool::zeroed::<f32>(ring * plane + W);
    // progs[slot][stencil][rows - 1]
    let progs: Vec<Vec<Vec<Prog>>> = (0..ring)
        .map(|slot| {
            let flat = |d: Off| {
                let (along, across) = split(d);
                let to = (slot as isize + across).rem_euclid(ring as isize);
                (to - slot as isize) * plane as isize + d.0 * stride as isize + along
            };
            (0..stencils.len())
                .map(|k| {
                    let taps: Vec<(Off, f32)> = stencils[k].iter().zip(&coeffs[k].taps).map(|(&d, &w)| (d, w as f32)).collect();
                    let pad = (coeffs[k].intercept as f32).to_bits() != (-0.0f32).to_bits();
                    (1..=if used[k] { rmax } else { 0 }).map(|n| Prog::new(&taps, n, pad, isize::MAX, flat)).collect()
                })
                .collect()
        })
        .collect();

    let mut out = pool::dirty::<u32>(vals.len());
    // Guesses: a tile of rows. For y–z, a batch of planes of residual words,
    // to transpose back.
    let mut acc = pool::zeroed::<f32>(rmax * stride);
    let mut words = pool::zeroed::<u32>(if lines_y { batch * plane } else { 0 });
    // Whether the batch of planes from this ring slot is all finite: its floats
    // are then the input's own bits.
    let mut finite = vec![true; ring];
    let mut raw = vec![0u32; len];
    let mut tile = [0f32; 2 * W * RMAX];
    // Segments of at most one vector (at most two per stencil: a row's ends).
    let narrow = |(a, b, k): (usize, usize, u8)| k != NONE && b - a <= W;
    let mut which = vec![NONE; len];
    let mut rs = Vec::new();
    let mut fir_ns = 0u128;
    let mut filled = 0;
    for p in 0..planes {
        while filled < planes && filled <= p + after {
            let e = (filled + batch).min(planes);
            let dst = &mut src[(filled % ring) * plane..];
            finite[filled % ring] = if lines_y {
                load_columns(vals, s, filled..e, dst, plane, stride)
            } else {
                (0..s.nz).fold(true, |ok, z| ok & load_row(&vals[(z * s.ny + filled) * s.nx..][..s.nx], &mut dst[z * stride..][..s.nx]))
            };
            filled = e;
        }
        let slot = p % ring;
        let mut z = 0;
        while z < s.nz {
            // The segments of this row hold until the next stencil comes in reach.
            which.fill(NONE);
            for &k in live.iter().rev() {
                let (dz, a0, a1, c0, c1) = reaches[k];
                if z >= dz && p >= c0 && p + c1 < planes && a0 + a1 < len {
                    which[a0..len - a1].fill(k as u8);
                }
            }
            runs(&which, &mut rs);
            let end = live.iter().map(|&k| reaches[k].0).filter(|&dz| dz > z).min().unwrap_or(s.nz).min(s.nz);
            while z < end {
                let n = (end - z).min(rmax);
                let base = slot * plane + z * stride;
                let t = Instant::now();
                // Wide segments first (they may overrun to the right), then the
                // cells of the narrow ones.
                for &(a, b, k) in rs.iter().filter(|&&q| !narrow(q) && q.2 != NONE) {
                    let k = usize::from(k);
                    let nv = (b - a).div_ceil(W);
                    for i in 0..n {
                        acc[i * stride + a..][..W * nv].fill(coeffs[k].intercept as f32);
                    }
                    sums(&progs[slot][k][n - 1], &mut acc, stride, a, &src, base + a, Span::Row(nv));
                }
                for (i, &(a, b, k)) in rs.iter().enumerate().filter(|(_, q)| narrow(**q)) {
                    // The same stencil at the other end of the row rides along.
                    if rs[..i].iter().any(|&q| narrow(q) && q.2 == k) {
                        continue;
                    }
                    let (a2, b2, _) = rs[i + 1..].iter().copied().find(|&q| narrow(q) && q.2 == k).unwrap_or((a, b, k));
                    let k = usize::from(k);
                    tile[..2 * W * n].fill(coeffs[k].intercept as f32);
                    sums(&progs[slot][k][n - 1], &mut tile, 2 * W, 0, &src, base + a, Span::Ends(a2 - a));
                    for i in 0..n {
                        let (row, got) = (&mut acc[i * stride..][..stride], &tile[2 * W * i..][..2 * W]);
                        row[a..b].copy_from_slice(&got[..b - a]);
                        row[a2..b2].copy_from_slice(&got[W..W + b2 - a2]);
                    }
                }
                for &(a, b, _) in rs.iter().filter(|q| q.2 == NONE) {
                    // As `fallback`: previous slice, else x − 1, else y − 1.
                    for i in 0..n {
                        for j in a..b {
                            let (y, x) = if lines_y { (j, p) } else { (p, j) };
                            acc[i * stride + j] = if z + i > 0 {
                                src[base + i * stride + j - stride]
                            } else if x > 0 {
                                clean(vals[y * s.nx + x - 1])
                            } else if y > 0 {
                                clean(vals[(y - 1) * s.nx + x])
                            } else {
                                0.0
                            };
                        }
                    }
                }
                fir_ns += t.elapsed().as_nanos();
                for i in 0..n {
                    let q = ((z + i) * s.ny + p) * s.nx;
                    let own: &[u32] = if finite[slot / batch * batch] {
                        bytemuck::cast_slice(&src[base + i * stride..][..len])
                    } else if lines_y {
                        for (y, v) in raw.iter_mut().enumerate() {
                            *v = vals[((z + i) * s.ny + y) * s.nx + p];
                        }
                        &raw
                    } else {
                        &vals[q..q + s.nx]
                    };
                    let to = if lines_y { &mut words[(p % batch) * plane + (z + i) * stride..][..len] } else { &mut out[q..q + s.nx] };
                    fold_row(r, tz, own, &acc[i * stride..][..len], to);
                }
                z += n;
            }
        }
        if lines_y && ((p + 1) % batch == 0 || p + 1 == planes) {
            store_columns(&words, &mut out, s, p - p % batch..p + 1, plane, stride);
        }
    }
    pool::give(src);
    pool::give(acc);
    pool::give(words);
    (out, fir_ns as f64 / 1e6)
}

/// Transposes an 8 × 8 block of 32-bit words.
#[inline]
#[target_feature(enable = "avx2")]
pub(super) fn transpose8(r: [__m256; 8]) -> [__m256; 8] {
    let (a0, a1) = (_mm256_unpacklo_ps(r[0], r[1]), _mm256_unpackhi_ps(r[0], r[1]));
    let (a2, a3) = (_mm256_unpacklo_ps(r[2], r[3]), _mm256_unpackhi_ps(r[2], r[3]));
    let (a4, a5) = (_mm256_unpacklo_ps(r[4], r[5]), _mm256_unpackhi_ps(r[4], r[5]));
    let (a6, a7) = (_mm256_unpacklo_ps(r[6], r[7]), _mm256_unpackhi_ps(r[6], r[7]));
    let (b0, b1) = (_mm256_shuffle_ps::<0x44>(a0, a2), _mm256_shuffle_ps::<0xEE>(a0, a2));
    let (b2, b3) = (_mm256_shuffle_ps::<0x44>(a1, a3), _mm256_shuffle_ps::<0xEE>(a1, a3));
    let (b4, b5) = (_mm256_shuffle_ps::<0x44>(a4, a6), _mm256_shuffle_ps::<0xEE>(a4, a6));
    let (b6, b7) = (_mm256_shuffle_ps::<0x44>(a5, a7), _mm256_shuffle_ps::<0xEE>(a5, a7));
    [
        _mm256_permute2f128_ps::<0x20>(b0, b4),
        _mm256_permute2f128_ps::<0x20>(b1, b5),
        _mm256_permute2f128_ps::<0x20>(b2, b6),
        _mm256_permute2f128_ps::<0x20>(b3, b7),
        _mm256_permute2f128_ps::<0x31>(b0, b4),
        _mm256_permute2f128_ps::<0x31>(b1, b5),
        _mm256_permute2f128_ps::<0x31>(b2, b6),
        _mm256_permute2f128_ps::<0x31>(b3, b7),
    ]
}

/// `dst[j * dj + i] = src[i * si + j]` for `i < ni`, `j < nj`.
pub(super) fn transpose_into(src: &[u32], si: usize, dst: &mut [u32], dj: usize, ni: usize, nj: usize) {
    assert!(std::arch::is_x86_feature_detected!("avx2"));
    assert!(ni > 0 && nj > 0 && (ni - 1) * si + nj <= src.len() && (nj - 1) * dj + ni <= dst.len());
    let (vi, vj) = (ni / W * W, nj / W * W);
    for i in (0..vi).step_by(W) {
        for j in (0..vj).step_by(W) {
            // SAFETY: AVX2 is present; the 8 × 8 block at `(i, j)` lies inside
            // both slices (asserted above).
            unsafe {
                let r = transpose8(std::array::from_fn(|k| _mm256_loadu_ps(src.as_ptr().add((i + k) * si + j).cast())));
                for (k, &q) in r.iter().enumerate() {
                    _mm256_storeu_ps(dst.as_mut_ptr().add((j + k) * dj + i).cast(), q);
                }
            }
        }
    }
    for i in 0..ni {
        for j in if i < vi { vj } else { 0 }..nj {
            dst[j * dj + i] = src[i * si + j];
        }
    }
}

/// A row of the input as finite floats; whether it was all finite.
#[inline]
fn load_row(from: &[u32], to: &mut [f32]) -> bool {
    let mut bad = 0u32;
    for (t, &b) in to.iter_mut().zip(from) {
        *t = clean(b);
        bad |= u32::from(b & 0x7F80_0000 == 0x7F80_0000);
    }
    bad == 0
}

/// Columns `xs` (at most 16) of every slice into `y–z` planes, rows along
/// `y`, as finite floats; whether they were all finite.
fn load_columns(vals: &[u32], s: &Shape, xs: std::ops::Range<usize>, dst: &mut [f32], plane: usize, stride: usize) -> bool {
    let n = xs.len();
    let mut buf = vec![0f32; 16 * s.ny];
    let mut ok = true;
    for z in 0..s.nz {
        for (y, to) in buf.chunks_exact_mut(16).enumerate() {
            ok &= load_row(&vals[(z * s.ny + y) * s.nx..][..s.nx][xs.clone()], &mut to[..n]);
        }
        transpose_into(bytemuck::cast_slice(&buf), 16, bytemuck::cast_slice_mut(&mut dst[z * stride..]), plane, s.ny, n);
    }
    ok
}

/// Words of the `y–z` planes `xs` back to rows along `x`.
fn store_columns(words: &[u32], out: &mut [u32], s: &Shape, xs: std::ops::Range<usize>, plane: usize, stride: usize) {
    for z in 0..s.nz {
        transpose_into(&words[z * stride..], plane, &mut out[z * s.sz() + xs.start..], s.nx, xs.len(), s.ny);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Fast, fast_of, forward_fast, inverse_fast};
    use super::*;
    use crate::predict::Neigh;

    /// Blocked words equal the plain row FIR's, and both decoders invert them.
    fn check(s: Shape, n: Neigh, r: Resid, intercept: f64, special: bool) {
        let mut seed = 12345u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(seed >> 8) / f64::from(1u32 << 24) - 0.5
        };
        let vals: Vec<u32> = (0..s.len())
            .map(|i| match i % 97 {
                5 if special => f32::NAN.to_bits(),
                6 if special => f32::NEG_INFINITY.to_bits(),
                7 if special => (-0.0f32).to_bits(),
                _ if r == Resid::Int => ((rnd() * 1000.0).round() as f32 + 0.0).to_bits(),
                _ => (rnd() as f32).to_bits(),
            })
            .collect();
        let mut chain = vec![n.resolve(&s).offsets()];
        chain.extend(n.fallbacks(&s).into_iter().map(|f| f.resolve(&s).offsets()));
        let used: Vec<bool> = chain.iter().map(|c| s.nz > reach_of(c, &s).dz).collect();
        let coeffs: Vec<Coeffs> = chain.iter().map(|c| Coeffs { intercept, taps: c.iter().map(|_| f64::from(rnd() as f32) * 0.1).collect() }).collect();
        let fast: Vec<Fast<f32>> = chain.iter().zip(&coeffs).zip(&used).map(|((c, k), &u)| fast_of(c, k, &s, u)).collect();
        let want = forward_fast(&vals, &s, &fast, r, 0).0;
        for rows in 1..=RMAX {
            for lines_y in [false, true] {
                let got = forward(&vals, &s, &chain, &coeffs, &used, lines_y, rows, r, 0).0;
                assert!(got == want, "{s:?} {n:?} rows {rows} lines_y {lines_y}");
            }
        }
        for whole in [false, true] {
            assert!(inverse_fast(&want, &s, &fast, r, 0, whole).0 == vals, "{s:?} {n:?} decode {whole}");
            for slices in 1..=RMAX {
                let mut out = vec![0; want.len()];
                if super::super::multi::inverse_into(&want, &mut out, &s, &chain, &fast, r, 0, slices).is_some() {
                    assert!(out == vals, "{s:?} {n:?} multi {slices}");
                } else {
                    assert!(special || s.nx < 32 || s.ny < 8 || intercept.to_bits() == (-0.0f64).to_bits(), "{s:?} {n:?} multi did not run");
                }
            }
            if let Some(d) = super::super::wave::inverse(&want, &s, &chain, &fast, r, 0) {
                assert!(d.0 == vals, "{s:?} {n:?} wave");
            } else {
                assert!(special || intercept.to_bits() == (-0.0f64).to_bits() || matches!(n, Neigh::Ridge { yz: true, .. }), "{s:?} {n:?} wave did not run");
            }
        }
    }

    #[test]
    fn same_words_as_the_plain_row_fir() {
        let bx = |yz| Neigh::Ridge { depth: 14, width: 8, yz, cone: false };
        for s in [Shape::new(33, 27, 41), Shape::new(20, 40, 64), Shape::new(17, 19, 17), Shape::new(9, 9, 9), Shape::new(3, 5, 4), Shape::new(1, 6, 30), Shape::new(16, 1, 40), Shape::new(16, 40, 2), Shape::new(1, 9, 50), Shape::new(20, 30, 70)] {
            for n in [Neigh::S19, Neigh::P6, bx(false), bx(true)] {
                for (intercept, special) in [(0.25, false), (0.0, true), (-0.0, false)] {
                    check(s, n, Resid::Smag, intercept, special);
                }
                check(s, n, Resid::Int, 3.5, false);
            }
        }
    }
}
