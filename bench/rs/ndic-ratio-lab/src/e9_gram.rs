//! Fast least-squares fit for the fast predictor (encoder only, not normative).
//!
//! - **Direct sampling.** Sample positions come from a low-discrepancy
//!   sequence over the interior box, in runs of consecutive `x`, so the chunk
//!   is never scanned, no stride can alias with the row length, and a tap's
//!   values for a whole run are one contiguous copy.
//! - **float32 Gram kernel.** The batch is held variable by variable; the
//!   lower triangle is summed in 4 × 3 blocks of dot products (AVX2 + FMA,
//!   float32 within a batch, float64 across batches).
//! - **One Gram matrix per chain.** The smaller stencils are subsets of the
//!   box, so their normal equations are submatrices of the box's.

use super::{Coeffs, Off, Reach};
use crate::Shape;
use std::time::Instant;

/// Equations per batch (a multiple of 8).
const M: usize = 256;

/// Weights of the equations. Code length grows with the logarithm of the
/// miss, not its square, so a run of samples counts by the inverse of its
/// typical squared miss: otherwise a few samples on gold beads or chunk-wide
/// artefacts decide the taps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    /// Plain least squares.
    Equal,
    /// `1 / mean (v - W)²` per run; the first pilot's weights.
    Activity,
    /// `1 / mean squared miss` per run, the miss taken from a pilot fit on
    /// other samples: a pilot of the first 19 taps (activity weights), then
    /// this many pilots of the whole stencil, each weighted by the one before
    /// (iteratively reweighted least squares).
    Miss(u8),
}

/// Taps of the pilot fit: the 19 neighbours lead every stencil.
const PILOT: usize = 19;
/// Equations of that pilot.
const PILOT_EQS: usize = 4096;
/// Equations per unknown of a whole-stencil pilot.
const PILOT_K: usize = 10;

/// Milliseconds spent gathering, multiplying and solving.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Split {
    /// Sampling: statistics and copying the equations' values.
    pub gather: f64,
    /// The Gram matrix.
    pub gram: f64,
    /// Cholesky and back-substitution.
    pub solve: f64,
}

/// Normal equations of one stencil on standardised values. Variable 0 is the
/// intercept, `1..=k` the taps, `k + 1` the target.
pub(super) struct Normal {
    k: usize,
    /// Row length of `g` (variables padded to a multiple of 12).
    np: usize,
    /// Lower triangle valid.
    g: Vec<f64>,
    mean: f64,
    scale: f64,
    eqs: usize,
}

#[inline(always)]
fn clean(b: u32) -> f32 {
    if b & 0x7f80_0000 == 0x7f80_0000 { 0.0 } else { f32::from_bits(b) }
}

/// Start positions of `m` runs of `run` samples inside the box all taps reach.
/// Slices are visited in order; `y` and `x` follow the two-dimensional
/// golden-ratio (R2) sequence.
fn starts(s: &Shape, gate: &Reach, eqs: usize, run: usize) -> (Vec<usize>, usize) {
    let nz = s.nz.saturating_sub(gate.dz);
    let ny = s.ny.saturating_sub(gate.dy_neg + gate.dy_pos);
    let nx = s.nx.saturating_sub(gate.dx_neg + gate.dx_pos);
    if nz == 0 || ny == 0 || nx == 0 {
        return (Vec::new(), run);
    }
    let run = run.min(nx);
    let m = eqs.min(nz * ny * nx).div_ceil(run);
    let px = nx - run + 1;
    let v = (0..m)
        .map(|j| {
            let f = (j as f64 + 0.5) / m as f64;
            let u = (j as f64 * 0.754_877_666_246_692_7 + 0.5).fract();
            let v = (j as f64 * 0.569_840_290_998_053_2 + 0.5).fract();
            let z = gate.dz + ((f * nz as f64) as usize).min(nz - 1);
            let y = gate.dy_neg + ((u * ny as f64) as usize).min(ny - 1);
            let x = gate.dx_neg + ((v * px as f64) as usize).min(px - 1);
            (z * s.ny + y) * s.nx + x
        })
        .collect();
    (v, run)
}

impl Normal {
    /// Samples about `eqs` equations of the stencil `reach` from the interior
    /// of `gate` and sums their products.
    pub(super) fn build(vals: &[u32], s: &Shape, reach: &Reach, gate: &Reach, eqs: usize, run: usize, weight: Weight, t: &mut Split) -> Self {
        let t0 = Instant::now();
        let k = reach.offs.len();
        let nv = k + 2;
        let np = nv.div_ceil(12) * 12;
        let (st, run) = starts(s, gate, eqs, run);
        let (mut sum, mut sum2) = (0.0f64, 0.0f64);
        for &i in &st {
            for &b in &vals[i..i + run] {
                let v = f64::from(clean(b));
                sum += v;
                sum2 += v * v;
            }
        }
        let cnt = (st.len() * run).max(1) as f64;
        let mean = sum / cnt;
        let var = sum2 / cnt - mean * mean;
        let scale = if var > 0.0 { 1.0 / var.sqrt() } else { 1.0 };
        let (m32, s32) = (mean as f32, scale as f32);
        // The float32 values really used, so the intercept is exact for them.
        let (mean, scale) = (f64::from(m32), f64::from(s32));
        t.gather += t0.elapsed().as_secs_f64() * 1e3;
        let west = reach.offs.iter().position(|&o| o == -1);
        // The pilot's intercept and taps on standardised values.
        let pilot = match weight {
            Weight::Miss(rounds) if k > PILOT => {
                let (np, ne, w) = match rounds.checked_sub(1) {
                    Some(r) => (k, PILOT_K * (k + 1), Weight::Miss(r)),
                    None => (PILOT, PILOT_EQS, Weight::Activity),
                };
                let small = Reach { offs: reach.offs[..np].to_vec(), ..*reach };
                let n = Self::build(vals, s, &small, gate, ne, run, w, t);
                let all: Vec<usize> = (0..np).collect();
                let c = n.solve(&all, t).0;
                let tap_sum: f64 = c.taps.iter().sum();
                Some((((c.intercept - mean + mean * tap_sum) * scale) as f32, c.taps.iter().map(|&t| t as f32).collect::<Vec<f32>>()))
            }
            _ => None,
        };
        let mut miss = vec![0.0f32; M];
        let mut floor = None;
        let mut g = vec![0.0f64; np * np];
        let mut cols = vec![0.0f32; np * M];
        let mut filled = 0;
        let mut ws = vec![0.0f32; M];
        let per = (M / run).max(1);
        // Every batch spans all slices, so the first one can set the floor.
        let nb = st.len().div_ceil(per).max(1);
        let st: Vec<usize> = (0..nb).flat_map(|b| st.iter().skip(b).step_by(nb).copied()).collect();
        for batch in st.chunks(per) {
            let t0 = Instant::now();
            let len = batch.len() * run;
            if len != filled || weight != Weight::Equal {
                cols.fill(0.0);
                cols[..len].fill(1.0);
                filled = len;
            }
            for (a, col) in cols[M..nv * M].chunks_exact_mut(M).enumerate() {
                let o = reach.offs.get(a).copied().unwrap_or(0);
                for (&i, dst) in batch.iter().zip(col.chunks_exact_mut(run)) {
                    let q = (i as isize + o) as usize;
                    for (d, &b) in dst.iter_mut().zip(&vals[q..q + run]) {
                        *d = (clean(b) - m32) * s32;
                    }
                }
            }
            if weight != Weight::Equal {
                miss[..len].copy_from_slice(&cols[(nv - 1) * M..(nv - 1) * M + len]);
                if let Some((c0, taps)) = &pilot {
                    miss.iter_mut().for_each(|m| *m -= c0);
                    for (a, &w) in taps.iter().enumerate() {
                        for (m, &v) in miss.iter_mut().zip(&cols[(a + 1) * M..(a + 2) * M]) {
                            *m -= w * v;
                        }
                    }
                } else if let Some(a) = west {
                    for (m, &v) in miss.iter_mut().zip(&cols[(a + 1) * M..(a + 2) * M]) {
                        *m -= v;
                    }
                }
                let ms: Vec<f32> = miss[..len].chunks_exact(run).map(|r| r.iter().map(|m| m * m).sum::<f32>() / run as f32).collect();
                // A tenth of the first batch's median keeps flat runs from
                // taking over.
                let fl = *floor.get_or_insert_with(|| {
                    let mut v = ms.clone();
                    v.sort_unstable_by(f32::total_cmp);
                    0.1 * v[v.len() / 2] + 1e-12
                });
                for (w, &m) in ws.chunks_exact_mut(run).zip(&ms) {
                    w.fill((fl / (m + fl)).sqrt());
                }
                for c in cols[..nv * M].chunks_exact_mut(M) {
                    c.iter_mut().zip(&ws).for_each(|(v, w)| *v *= w);
                }
            }
            let t1 = Instant::now();
            syrk(&cols, np, &mut g);
            t.gather += (t1 - t0).as_secs_f64() * 1e3;
            t.gram += t1.elapsed().as_secs_f64() * 1e3;
        }
        Self { k, np, g, mean, scale, eqs: st.len() * run }
    }

    /// The full symmetric matrix over intercept, taps and target, and its size.
    pub(super) fn full(&self) -> (usize, Vec<f64>) {
        let m = self.k + 2;
        (m, (0..m * m).map(|i| self.g[(i / m).max(i % m) * self.np + (i / m).min(i % m)]).collect())
    }

    /// The least-squares coefficients of the stencil made of taps `sub`
    /// (indices into the built stencil), and its mean squared residual on the
    /// equations, in standardised units.
    pub(super) fn solve(&self, sub: &[usize], t: &mut Split) -> (Coeffs, f64) {
        let t0 = Instant::now();
        let n = sub.len() + 1;
        let var = |a: usize| if a == 0 { 0 } else { sub[a - 1] + 1 };
        let at = |a: usize, b: usize| self.g[a.max(b) * self.np + a.min(b)];
        let tgt = self.k + 1;
        let b: Vec<f64> = (0..n).map(|a| at(tgt, var(a))).collect();
        let mut a0 = vec![0.0f64; n * n];
        for i in 0..n {
            for j in 0..=i {
                a0[i * n + j] = at(var(i), var(j));
            }
        }
        let diag = (0..n).map(|i| a0[i * n + i]).sum::<f64>() / n as f64;
        let mut sol = vec![0.0; n];
        for r in [1e-9, 1e-7, 1e-6, 1e-5, 1e-4, 1e-3, 1e-2] {
            let mut l = a0.clone();
            for i in 0..n {
                l[i * n + i] += r * diag + 1e-300;
            }
            if cholesky(&mut l, n) {
                sol = substitute(&l, &b, n);
                break;
            }
        }
        let taps = sol[1..].to_vec();
        let tap_sum: f64 = taps.iter().map(|&t| f64::from(t as f32)).sum();
        let intercept = self.mean + sol[0] / self.scale - self.mean * tap_sum;
        let sse = at(tgt, tgt) - sol.iter().zip(&b).map(|(c, b)| c * b).sum::<f64>();
        let mse = if self.eqs > 0 { sse.max(0.0) / self.eqs as f64 } else { f64::INFINITY };
        t.solve += t0.elapsed().as_secs_f64() * 1e3;
        (Coeffs { intercept, taps }.quantized(), mse)
    }
}

/// Where each offset of `small` sits in `big`; `None` unless all do.
pub(super) fn subset(big: &[Off], small: &[Off]) -> Option<Vec<usize>> {
    small.iter().map(|o| big.iter().position(|b| b == o)).collect()
}

/// In-place lower Cholesky factor by rows; `false` when not definite.
fn cholesky(a: &mut [f64], n: usize) -> bool {
    for i in 0..n {
        let (done, rest) = a.split_at_mut(i * n);
        let row = &mut rest[..n];
        for j in 0..i {
            let lj = &done[j * n..j * n + j + 1];
            row[j] = (row[j] - dot(&row[..j], &lj[..j])) / lj[j];
        }
        let d = row[i] - dot(&row[..i], &row[..i]);
        if d <= 0.0 || !d.is_finite() {
            return false;
        }
        row[i] = d.sqrt();
    }
    true
}

fn substitute(l: &[f64], b: &[f64], n: usize) -> Vec<f64> {
    let mut x = b.to_vec();
    for i in 0..n {
        x[i] = (x[i] - dot(&l[i * n..i * n + i], &x[..i])) / l[i * n + i];
    }
    for i in (0..n).rev() {
        let (head, tail) = x.split_at_mut(i);
        tail[0] /= l[i * n + i];
        for (h, &v) in head.iter_mut().zip(&l[i * n..i * n + i]) {
            *h -= v * tail[0];
        }
    }
    x
}

#[inline]
fn dot(a: &[f64], b: &[f64]) -> f64 {
    let mut acc = [0.0f64; 8];
    let (mut ca, mut cb) = (a.chunks_exact(8), b.chunks_exact(8));
    for (x, y) in (&mut ca).zip(&mut cb) {
        for j in 0..8 {
            acc[j] += x[j] * y[j];
        }
    }
    acc.iter().sum::<f64>() + ca.remainder().iter().zip(cb.remainder()).map(|(x, y)| x * y).sum::<f64>()
}

/// Adds `X Xᵀ` (lower triangle; some entries above it are also written) to
/// `g`, `X` being `np` variables of `M` values each.
fn syrk(x: &[f32], np: usize, g: &mut [f64]) {
    assert!(np % 12 == 0 && x.len() == np * M && g.len() == np * np);
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
        // SAFETY: AVX2 and FMA are present; sizes asserted above.
        unsafe { syrk_avx2(x, np, g) };
        return;
    }
    for i in 0..np {
        for j in 0..=i {
            let mut acc = [0.0f32; 8];
            for (a, b) in x[i * M..(i + 1) * M].chunks_exact(8).zip(x[j * M..(j + 1) * M].chunks_exact(8)) {
                for l in 0..8 {
                    acc[l] += a[l] * b[l];
                }
            }
            g[i * np + j] += acc.iter().map(|&v| f64::from(v)).sum::<f64>();
        }
    }
}

/// # Safety
/// Needs AVX2 and FMA, `np` a multiple of 12, `x.len() == np * M` and
/// `g.len() == np * np`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn syrk_avx2(x: &[f32], np: usize, g: &mut [f64]) {
    use std::arch::x86_64::{
        __m256, _mm_add_ps, _mm256_castps256_ps128, _mm256_cvtps_pd, _mm256_add_pd, _mm256_extractf128_ps, _mm256_fmadd_ps,
        _mm256_hadd_ps, _mm256_loadu_pd, _mm256_loadu_ps, _mm256_setzero_ps, _mm256_storeu_pd,
    };
    let (xp, gp) = (x.as_ptr(), g.as_mut_ptr());
    // Twelve j variables at a time stay in L1 (as do the four i variables),
    // so each block of dot products reloads at most four rows from L2.
    let blocks = (0..np).step_by(12).flat_map(|jb| {
        (jb..np).step_by(4).flat_map(move |i| (jb..(jb + 12).min(i + 4)).step_by(3).map(move |j| (i, j)))
    });
    {
        for (i, j) in blocks {
            // SAFETY: i + 4 <= np; j < i + 4 <= np with j and np multiples of
            // 3, so j + 3 <= np; every load is M values of one variable and
            // every store four rows of `g` in column j..j + 3.
            unsafe {
                let mut acc: [[__m256; 4]; 3] = [[_mm256_setzero_ps(); 4]; 3];
                let (pi, pj) = (xp.add(i * M), xp.add(j * M));
                let mut t = 0;
                while t < M {
                    for (b, row) in acc.iter_mut().enumerate() {
                        let vj = _mm256_loadu_ps(pj.add(b * M + t));
                        for (a, r) in row.iter_mut().enumerate() {
                            *r = _mm256_fmadd_ps(vj, _mm256_loadu_ps(pi.add(a * M + t)), *r);
                        }
                    }
                    t += 8;
                }
                for (b, r) in acc.iter().enumerate() {
                    let h = _mm256_hadd_ps(_mm256_hadd_ps(r[0], r[1]), _mm256_hadd_ps(r[2], r[3]));
                    let four = _mm_add_ps(_mm256_castps256_ps128(h), _mm256_extractf128_ps::<1>(h));
                    let mut v = [0.0f64; 4];
                    _mm256_storeu_pd(v.as_mut_ptr(), _mm256_add_pd(_mm256_loadu_pd(v.as_ptr()), _mm256_cvtps_pd(four)));
                    for (a, &q) in v.iter().enumerate() {
                        *gp.add((i + a) * np + j + b) += q;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syrk_matches_plain_sums() {
        let np = 24;
        let x: Vec<f32> = (0..np * M).map(|i| ((i * 7919 % 1009) as f32 - 504.0) / 256.0).collect();
        let mut g = vec![0.0f64; np * np];
        syrk(&x, np, &mut g);
        for i in 0..np {
            for j in 0..=i {
                let want: f64 = (0..M).map(|t| f64::from(x[i * M + t]) * f64::from(x[j * M + t])).sum();
                assert!((g[i * np + j] - want).abs() < 1e-2, "{i} {j}");
            }
        }
    }

    #[test]
    fn recovers_a_linear_field() {
        // v = 3 + 0.5·W + 0.25·N, plus input at the edges.
        let s = Shape::new(1, 64, 61);
        let mut f = vec![0f32; 64 * 61];
        let mut seed = 1u32;
        for i in 0..f.len() {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let e = (seed >> 16) as f32 / 65536.0;
            f[i] = if i % 61 == 0 || i < 61 { e * 20.0 } else { 3.0 + 0.5 * f[i - 1] + 0.25 * f[i - 61] };
        }
        let bits: Vec<u32> = f.iter().map(|v| v.to_bits()).collect();
        let reach = Reach { offs: vec![-1, -61], dz: 0, dy_neg: 1, dy_pos: 0, dx_neg: 1, dx_pos: 0 };
        let mut t = Split::default();
        for w in [Weight::Equal, Weight::Activity] {
        let n = Normal::build(&bits, &s, &reach, &reach, 2000, 16, w, &mut t);
        let (c, mse) = n.solve(&[0, 1], &mut t);
        assert!((c.taps[0] - 0.5).abs() < 1e-3 && (c.taps[1] - 0.25).abs() < 1e-3, "{c:?}");
        assert!((c.intercept - 3.0).abs() < 1e-2 && mse < 1e-6, "{c:?} {mse}");
        }
    }
}
