//! Wavefront decoder for E9 (`:w` variants).
//!
//! The current slice's taps make each sample wait for its west neighbour. Rows
//! are independent of each other up to those taps, so eight rows are decoded
//! together, row `l` running `l · lag` samples behind row 0: one AVX2 vector
//! holds one sample of each. Taps on earlier slices are summed beforehand, for
//! whole rows. Per sample the sum is the normative one (intercept, taps by
//! `(dz, dy, dx)`), so any scalar decoder gives the same bits.
//!
//! Near a row's ends the lanes sit in different stencils of the chain. They
//! then share one tap list with a weight per lane, 0 where a stencil lacks the
//! tap. This is exact: every value is finite, and adding `±0` changes only a
//! sum of `-0`, which cannot arise unless the intercept is `-0` (rejected).

use std::arch::x86_64::{
    __m256, __m256i, _mm256_add_epi32, _mm256_add_ps, _mm256_and_ps, _mm256_and_si256, _mm256_andnot_si256, _mm256_blendv_epi8, _mm256_blendv_ps,
    _mm256_castps_si256, _mm256_castsi256_ps, _mm256_cmpeq_epi32, _mm256_cvtepi32_ps, _mm256_cvttps_epi32, _mm256_loadu_ps, _mm256_max_ps, _mm256_min_ps,
    _mm256_movemask_epi8, _mm256_mul_ps, _mm256_or_ps, _mm256_or_si256, _mm256_permutevar8x32_ps, _mm256_set1_epi32, _mm256_set1_ps, _mm256_setr_epi32,
    _mm256_setzero_si256, _mm256_sll_epi32, _mm256_srli_epi32, _mm256_storeu_ps, _mm256_sub_epi32, _mm256_xor_si256, _mm_cvtsi32_si128,
};
use std::time::Instant;

use super::blocked::{row_sums, transpose8};
use super::{Fast, Layout, NONE, Off, Resid, inverse_row, runs};
use crate::{Shape, pool};

/// Rows decoded together.
const L: usize = 8;
type Lanes = [f32; L];

/// Everything that depends only on which stencils a row can use.
struct Plan {
    mask: u32,
    /// Row sums of the earlier slices.
    layout: Layout,
    /// `per[t]`: index of step `t`'s weights.
    per: Vec<u32>,
    /// Weights, one vector per tap, for each distinct step.
    w: Vec<Lanes>,
    /// Lanes that take the row sum as it is (no stencil), all bits set.
    bare: Vec<Lanes>,
}

/// Decodes a chunk; `None` when this decoder does not apply (the caller then
/// uses the plain one): a non-finite sample, a fold or a stencil it lacks.
pub(super) fn inverse(res: &[u32], s: &Shape, stencils: &[Vec<Off>], chain: &[Fast<f32>], r: Resid, tz: u32) -> Option<(Vec<u32>, f64)> {
    let mut out = pool::dirty::<u32>(res.len());
    match inverse_into(res, &mut out, s, stencils, chain, r, tz) {
        Some(ms) => Some((out, ms)),
        None => {
            pool::give(out);
            None
        }
    }
}

/// As [`inverse`], into `out` (whatever it holds). `out` is unspecified after a `None`.
pub(super) fn inverse_into(res: &[u32], out: &mut [u32], s: &Shape, stencils: &[Vec<Off>], chain: &[Fast<f32>], r: Resid, tz: u32) -> Option<f64> {
    assert_eq!(res.len(), out.len());
    let int = r == Resid::Int;
    if !(int && tz == 0 || r == Resid::Smag) || !std::arch::is_x86_feature_detected!("avx2") {
        return None;
    }
    if chain.iter().any(|f| f.used && f.intercept.to_bits() == (-0.0f32).to_bits()) {
        return None;
    }
    // The current slice's taps of every stencil, in normative order.
    let mut taps: Vec<(isize, isize)> = stencils.iter().zip(chain).filter(|(_, f)| f.used).flat_map(|(o, _)| o).filter(|o| o.0 == 0).map(|o| (o.1, o.2)).collect();
    taps.sort_unstable();
    taps.dedup();
    let up = taps.iter().map(|t| -t.0).max().unwrap_or(0) as usize;
    if up >= L {
        return None;
    }
    // Row `y - k` must be past `x + dx` before this step.
    let lag = taps.iter().filter(|t| t.0 < 0).map(|t| ((t.1 + 1).max(0) as usize).div_ceil(t.0.unsigned_abs())).max().unwrap_or(0);
    let pad = (taps.iter().map(|t| t.1.unsigned_abs()).max().unwrap_or(0) + L * (lag + 1)).next_multiple_of(L);
    let steps = (s.nx + (L - 1) * lag).next_multiple_of(L);
    let width = pad + steps + pad;
    // The earlier slices' taps only; the current slice's go through the lanes.
    let sz = s.sz() as isize;
    let split = |f: &Fast<f32>, o: &[Off]| -> Vec<(isize, f32)> { f.vec[..o.iter().filter(|o| o.0 < 0).count()].to_vec() };
    let behind: Vec<Vec<(isize, f32)>> = chain.iter().zip(stencils).map(|(f, o)| split(f, o)).collect();
    // Weight of current-slice tap `(dy, dx)` in stencil `k`.
    let weight = |k: usize, t: (isize, isize)| -> f32 {
        let flat = t.0 * s.nx as isize + t.1;
        chain[k].vec[behind[k].len()..].iter().chain(&chain[k].ser).find(|e| e.0 == flat).map_or(0.0, |e| e.1)
    };
    let plan = |mask: u32| -> Plan {
        let mut which = vec![NONE; s.nx];
        for (k, f) in chain.iter().enumerate().rev() {
            if mask >> k & 1 == 1 {
                which[f.reach.dx_neg..s.nx - f.reach.dx_pos].fill(k as u8);
            }
        }
        let mut keys: Vec<[u8; L]> = Vec::new();
        let per = (0..steps)
            .map(|t| {
                // 254: outside the row, value 0 whatever the weights.
                let key: [u8; L] = std::array::from_fn(|l| t.checked_sub(l * lag).and_then(|x| which.get(x)).copied().unwrap_or(254));
                keys.iter().rposition(|k| *k == key).unwrap_or_else(|| {
                    keys.push(key);
                    keys.len() - 1
                }) as u32
            })
            .collect();
        let w = keys.iter().flat_map(|k| taps.iter().map(|&t| k.map(|k| if k >= 254 { 0.0 } else { weight(usize::from(k), t) }))).collect();
        let bare = keys.iter().map(|k| k.map(|k| f32::from_bits(if k >= 254 { u32::MAX } else { 0 }))).collect();
        Plan { mask, layout: Layout::new(chain, s.nx, mask, true), per, w, bare }
    };
    let mask_of = |z: usize, y: usize| -> u32 {
        chain.iter().enumerate().fold(0, |m, (k, f)| {
            let c = &f.reach;
            m | u32::from(f.used && z >= c.dz && y >= c.dy_neg && y + c.dy_pos < s.ny && c.dx_neg + c.dx_pos < s.nx) << k
        })
    };
    // hist[k * width + pad + t]: lane `l` = the sample `k` rows above lane
    // `l`'s own row, at its `x = t - l · lag`.
    let mut hist = pool::zeroed::<Lanes>((up + 1) * width);
    let offs: Vec<isize> = taps.iter().map(|&(dy, dx)| -dy * width as isize + dx).collect();
    let mut plans: Vec<Plan> = Vec::new();
    // Guesses and residuals of the eight rows, padded with zeros.
    let mut acc = pool::zeroed::<f32>(L * width);
    let mut words = pool::zeroed::<u32>(L * width);
    let mut one = vec![0f32; s.nx];
    let mut which = vec![NONE; s.nx];
    let mut rs = Vec::new();
    let mut fir_ns = 0u128;
    for z in 0..s.nz {
        let mut y = 0;
        while y < s.ny {
            let mask = mask_of(z, y);
            if z == 0 || y < up || y + L > s.ny || (1..L).any(|l| mask_of(z, y + l) != mask) {
                super::which_row(chain, s, z, y, &mut which);
                runs(&which, &mut rs);
                if !inverse_row(res, out, s, chain, &rs, &mut one, (z, y), r, tz) {
                    return None;
                }
                y += 1;
                continue;
            }
            let at = plans.iter().position(|p| p.mask == mask).unwrap_or_else(|| {
                plans.push(plan(mask));
                plans.len() - 1
            });
            let p = &plans[at];
            let base = (z * s.ny + y) * s.nx;
            let t0 = Instant::now();
            {
                let src: &[f32] = bytemuck::cast_slice(&*out);
                for l in 0..L {
                    let i = base + l * s.nx;
                    let a = &mut acc[l * width + pad..][..s.nx];
                    for &(k, x0, x1) in &p.layout.calls {
                        a[x0..x1].fill(chain[k].intercept);
                        row_sums(&mut a[x0..x1], src, i + x0, &behind[k]);
                    }
                    for &(x0, x1) in &p.layout.none {
                        a[x0..x1].copy_from_slice(&src[(i as isize - sz) as usize + x0..][..x1 - x0]);
                    }
                    words[l * width + pad..][..s.nx].copy_from_slice(&res[i..i + s.nx]);
                }
                // Lanes whose upper neighbours were decoded before this group.
                for k in 1..=up {
                    for l in 0..k {
                        let row = &src[base + l * s.nx - k * s.nx..][..s.nx];
                        for (h, &v) in hist[k * width + pad + l * lag..].iter_mut().zip(row) {
                            h[l] = v;
                        }
                    }
                }
            }
            fir_ns += t0.elapsed().as_nanos();
            // SAFETY: AVX2 is present; the buffers have the sizes `Group` asks for.
            let ok = unsafe {
                let g = Group { width, pad, steps, lag, up, offs: &offs, plan: p, tz: tz as i32 };
                if int { g.run::<true>(&mut acc, &words, &mut hist) } else { g.run::<false>(&mut acc, &words, &mut hist) }
            };
            if !ok {
                return None;
            }
            for l in 0..L {
                out[base + l * s.nx..][..s.nx].copy_from_slice(bytemuck::cast_slice(&acc[l * width + pad..][..s.nx]));
                // The padding held a neighbour's zeros and must stay zero.
            }
            y += L;
        }
    }
    pool::give(hist);
    pool::give(acc);
    pool::give(words);
    Some(fir_ns as f64 / 1e6)
}

struct Group<'a> {
    width: usize,
    pad: usize,
    steps: usize,
    lag: usize,
    up: usize,
    offs: &'a [isize],
    plan: &'a Plan,
    tz: i32,
}

impl Group<'_> {
    /// Decodes the eight rows in place of their guesses in `acc`. `false`: a
    /// sample is not finite.
    ///
    /// # Safety
    /// AVX2.
    #[target_feature(enable = "avx2")]
    unsafe fn run<const INT: bool>(&self, acc: &mut [f32], words: &[u32], hist: &mut [Lanes]) -> bool {
        let &Self { width, pad, steps, lag, up, offs, plan, tz } = self;
        let n = offs.len();
        assert!(acc.len() == L * width && words.len() == L * width && hist.len() == (up + 1) * width);
        assert!(plan.per.len() == steps && steps % L == 0 && pad >= (L - 1) * lag + L && up * lag + steps <= pad + steps);
        assert!(plan.per.iter().all(|&i| (i as usize + 1) * n <= plan.w.len() && (i as usize) < plan.bare.len()));
        let ends = (pad as isize, (pad + steps - 1) as isize);
        assert!(offs.iter().all(|&o| ends.0 + o >= 0 && ((ends.1 + o) as usize) < hist.len()));
        let sign = _mm256_set1_epi32(i32::MIN);
        let one = _mm256_set1_epi32(1);
        let exp = _mm256_set1_epi32(0x7F80_0000);
        let half = _mm256_set1_epi32(if tz == 0 { 0 } else { 1 << (tz - 1) });
        let keep = _mm256_set1_epi32(-1 << tz);
        let shift = _mm_cvtsi32_si128(tz);
        // rot[k]: lane `l` from lane `l - k`; from[k]: lanes `l >= k`.
        let rot: [__m256i; L] = std::array::from_fn(|k| {
            let i = |l: usize| ((l + L - k) % L) as i32;
            _mm256_setr_epi32(i(0), i(1), i(2), i(3), i(4), i(5), i(6), i(7))
        });
        let from: [__m256i; L] = std::array::from_fn(|k| {
            let i = |l: usize| if l >= k { -1 } else { 0 };
            _mm256_setr_epi32(i(0), i(1), i(2), i(3), i(4), i(5), i(6), i(7))
        });
        let mut bad = _mm256_setzero_si256();
        let h0 = hist.as_mut_ptr();
        for t0 in (0..steps).step_by(L) {
            // SAFETY: row `l` is read and written at `pad + t0 - l · lag ..+ 8`,
            // inside its `width` cells (`pad >= 7 lag + 8`); `hist` indices are
            // asserted above; `w` and `bare` hold every index of `per`.
            unsafe {
                let row = |l: usize| l * width + pad + t0 - l * lag;
                let (ap, wp) = (acc.as_mut_ptr(), words.as_ptr());
                let a = transpose8(std::array::from_fn(|l| _mm256_loadu_ps(ap.add(row(l)))));
                let r = transpose8(std::array::from_fn(|l| _mm256_loadu_ps(wp.add(row(l)).cast())));
                let mut x = [_mm256_castsi256_ps(bad); L];
                for j in 0..L {
                    let t = t0 + j;
                    let key = *plan.per.get_unchecked(t) as usize;
                    let w = plan.w.as_ptr().add(key * n);
                    let h = h0.add(pad + t);
                    let mut p: __m256 = a[j];
                    for (i, &o) in offs.iter().enumerate() {
                        let v = _mm256_loadu_ps(h.offset(o).cast());
                        p = _mm256_add_ps(p, _mm256_mul_ps(_mm256_loadu_ps(w.add(i).cast()), v));
                    }
                    p = _mm256_blendv_ps(p, a[j], _mm256_loadu_ps(plan.bare.as_ptr().add(key).cast()));
                    // A guess that is not finite counts as 0.
                    let p = _mm256_castps_si256(p);
                    let p = _mm256_andnot_si256(_mm256_cmpeq_epi32(_mm256_and_si256(p, exp), exp), p);
                    let q = _mm256_castps_si256(r[j]);
                    // Zigzag: (q >> 1) ^ -(q & 1).
                    let d = _mm256_xor_si256(_mm256_srli_epi32::<1>(q), _mm256_sub_epi32(_mm256_setzero_si256(), _mm256_and_si256(q, one)));
                    let v = if INT {
                        // Round half away from zero, within ±2^24, as the fold.
                        let lim = _mm256_set1_ps(16_777_216.0);
                        let f = _mm256_castsi256_ps(p);
                        let f = _mm256_max_ps(_mm256_min_ps(f, lim), _mm256_sub_lim(lim));
                        let up = _mm256_or_ps(_mm256_set1_ps(0.499_999_97), _mm256_and_ps(f, _mm256_castsi256_ps(sign)));
                        _mm256_castps_si256(_mm256_cvtepi32_ps(_mm256_add_epi32(_mm256_cvttps_epi32(_mm256_add_ps(f, up)), d)))
                    } else {
                        let g = _mm256_and_si256(_mm256_add_epi32(p, half), keep);
                        let s = _mm256_and_si256(g, sign);
                        let same = _mm256_or_si256(s, _mm256_andnot_si256(sign, _mm256_add_epi32(g, _mm256_sll_epi32(d, shift))));
                        let flip = _mm256_or_si256(_mm256_xor_si256(s, sign), _mm256_andnot_si256(sign, _mm256_sll_epi32(q, shift)));
                        _mm256_castps_si256(_mm256_blendv_ps(_mm256_castsi256_ps(same), _mm256_castsi256_ps(flip), _mm256_castsi256_ps(q)))
                    };
                    bad = _mm256_or_si256(bad, _mm256_cmpeq_epi32(_mm256_and_si256(v, exp), exp));
                    x[j] = _mm256_castsi256_ps(v);
                    _mm256_storeu_ps(h.cast(), x[j]);
                    for k in 1..=up {
                        // What the rows `k` below will read, `k · lag` steps on.
                        let to = h.add(k * width + k * lag);
                        let old = _mm256_castps_si256(_mm256_loadu_ps(to.cast()));
                        let new = _mm256_castps_si256(_mm256_permutevar8x32_ps(x[j], rot[k]));
                        _mm256_storeu_ps(to.cast(), _mm256_castsi256_ps(_mm256_blendv_epi8(old, new, from[k])));
                    }
                }
                let x = transpose8(x);
                for (l, &v) in x.iter().enumerate() {
                    _mm256_storeu_ps(ap.add(row(l)), v);
                }
            }
        }
        _mm256_movemask_epi8(bad) == 0
    }
}

/// `-lim`.
#[inline]
#[target_feature(enable = "avx2")]
fn _mm256_sub_lim(lim: __m256) -> __m256 {
    _mm256_mul_ps(lim, _mm256_set1_ps(-1.0))
}
