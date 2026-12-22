//! Fast coder for every E9 stencil, several slices at once.
//!
//! `:v<R>` decodes the words of the float32 variants, same bits as the plain
//! decoder. `:i<R>` encodes and decodes with the earlier slices in 16-bit
//! integers ([`I16`]), which gives other words.
//!
//! - **`R` slices per pass.** Only the taps on the nearest slices need samples
//!   that are not decoded yet. The normative order puts the far slices first,
//!   so for the rows `y` of slices `z..z+R` the sum over slices before `z` is a
//!   prefix of each row's sum. The `R` prefixes read mostly the same source
//!   vectors and are computed together. The slices of a pass are decoded one
//!   group of eight rows behind each other.
//! - **A ring of the last slices**, laid out so that rows of consecutive slices
//!   do not compete for the same cache sets.
//! - **A stencil across the rows** (the y–z box) reads hundreds of rows. Its far
//!   sums run over a second ring, with the slices transposed, a whole pass at a
//!   time, and are turned back; the order of each sum stays.
//! - **Eight staggered rows.** The current slice's taps make a sample wait for
//!   its west neighbour, so eight rows are decoded together, row `l` running
//!   `l · lag` samples behind row 0: one vector holds one sample of each. Taps
//!   on rows above the group come first in the normative order and are summed
//!   for whole rows before.
//! - **One history.** The vectors of past steps lie one after the other. Lane
//!   `l`'s neighbour `k` rows up is lane `l - k`, `k · lag` steps back: a load
//!   that starts `k` floats early has it in the right lane.
//! - **Every row in vectors**, at the chunk's edges and in the first slice too:
//!   each lane has its own weights, and the last group overlaps the one before.

use std::arch::x86_64::{
    __m256, __m256i, _mm_cvtsi32_si128, _mm_loadu_si128, _mm256_add_epi32, _mm256_add_ps, _mm256_and_ps, _mm256_and_si256, _mm256_andnot_si256,
    _mm256_blendv_ps, _mm256_castps_si256, _mm256_castsi128_si256, _mm256_castsi256_ps, _mm256_cmpeq_epi32, _mm256_cvtepi32_ps, _mm256_cvtps_epi32,
    _mm256_cvttps_epi32, _mm256_inserti128_si256, _mm256_loadu_ps, _mm256_loadu_si256, _mm256_madd_epi16, _mm256_max_ps, _mm256_min_ps,
    _mm256_movemask_epi8, _mm256_mul_ps, _mm256_or_ps, _mm256_or_si256, _mm256_packs_epi32, _mm256_permute2x128_si256, _mm256_permute4x64_epi64,
    _mm256_set1_epi32, _mm256_set1_ps, _mm256_setzero_ps, _mm256_setzero_si256, _mm256_sll_epi32, _mm256_srli_epi32, _mm256_storeu_ps,
    _mm256_storeu_si256, _mm256_sub_epi32, _mm256_sub_ps, _mm256_unpackhi_epi32, _mm256_unpacklo_epi32, _mm256_xor_si256,
};

use super::blocked::{Phase, Prog, RMAX, row_sums, transpose_into as turn, transpose8};
use super::{Fast, NONE, Off, Resid, fold_row, runs, to_pred_bits};
use crate::{Shape, pool};

/// Rows decoded together.
const L: usize = 8;
/// Samples per block of the slice sums.
const B: usize = 16;
/// Cells before a row in the ring (a pair of taps may start one before the row).
const LEFT: usize = 16;
/// Lane key of a sample outside its row.
const OUTSIDE: u8 = 254;
/// A stencil that reads more rows than this is worth transposing for.
const TALL: usize = 64;

/// One sample of each row, or their weights; aligned, so that a load never
/// straddles two cache lines.
#[derive(Clone, Copy, Default)]
#[repr(C, align(32))]
struct Lanes([f32; L]);

type Taps = Vec<(Off, f32)>;

// ---------------------------------------------------------------------------
// Arithmetic of the earlier slices

/// How the earlier slices are summed.
///
/// # Safety
/// The kernels need AVX2, `src + off` readable for a block (and one sample
/// more) and each `acc` writable for a block; `w` holds `N` weights per offset.
trait Slices {
    /// A sample in the ring.
    type S: bytemuck::Pod + Default;
    /// A running sum.
    type A: bytemuck::Pod + Default;
    /// The weights of stencil `k`, by source offset.
    fn weights(&self, k: usize) -> &Taps;
    /// What a sum of stencil `k` starts from.
    fn start(&self, k: usize) -> Self::A;
    fn store(&self, from: &[f32], to: &mut [Self::S]);
    unsafe fn block<const N: usize, const V: usize>(acc: [*mut Self::A; N], src: *const Self::S, offs: &[isize], w: *const f32);
    /// Two runs of eight samples, `gap` apart, in one block.
    unsafe fn ends<const N: usize>(acc: [*mut Self::A; N], src: *const Self::S, gap: usize, offs: &[isize], w: *const f32);
    /// A block of sums in the order of its samples, and back.
    fn unmix(from: &[Self::A; B]) -> [Self::A; B];
    fn mix(from: &[Self::A; B]) -> [Self::A; B];
    /// The same for a block of two runs of eight.
    fn unmix_ends(from: &[Self::A; B]) -> [Self::A; B];
    fn mix_ends(from: &[Self::A; B]) -> [Self::A; B];
    /// A block of sums as float32 guesses.
    unsafe fn emit(&self, k: usize, from: &[Self::A; B], to: *mut f32);
}

/// float32, by the normative order.
struct F32 {
    taps: Vec<Taps>,
    intercept: Vec<f32>,
}

impl Slices for F32 {
    type S = f32;
    type A = f32;

    fn weights(&self, k: usize) -> &Taps {
        &self.taps[k]
    }

    fn start(&self, k: usize) -> f32 {
        self.intercept[k]
    }

    fn store(&self, from: &[f32], to: &mut [f32]) {
        to.copy_from_slice(from);
    }

    #[inline(always)]
    #[allow(clippy::needless_range_loop)]
    unsafe fn block<const N: usize, const V: usize>(acc: [*mut f32; N], src: *const f32, offs: &[isize], w: *const f32) {
        // SAFETY: the caller's contract.
        unsafe {
            let mut a = [[[_mm256_setzero_ps(); 2]; V]; N];
            for i in 0..N {
                for v in 0..V {
                    a[i][v] = [_mm256_loadu_ps(acc[i].add(B * v)), _mm256_loadu_ps(acc[i].add(B * v + 8))];
                }
            }
            let mut wp = w;
            for &o in offs {
                let p = src.offset(o);
                let mut ws = [_mm256_setzero_ps(); N];
                for (i, q) in ws.iter_mut().enumerate() {
                    *q = _mm256_set1_ps(*wp.add(i));
                }
                wp = wp.add(N);
                for v in 0..V {
                    for h in 0..2 {
                        let x = _mm256_loadu_ps(p.add(B * v + 8 * h));
                        for i in 0..N {
                            a[i][v][h] = _mm256_add_ps(a[i][v][h], _mm256_mul_ps(ws[i], x));
                        }
                    }
                }
            }
            for i in 0..N {
                for v in 0..V {
                    _mm256_storeu_ps(acc[i].add(B * v), a[i][v][0]);
                    _mm256_storeu_ps(acc[i].add(B * v + 8), a[i][v][1]);
                }
            }
        }
    }

    #[inline(always)]
    #[allow(clippy::needless_range_loop)]
    unsafe fn ends<const N: usize>(acc: [*mut f32; N], src: *const f32, gap: usize, offs: &[isize], w: *const f32) {
        // SAFETY: the caller's contract.
        unsafe {
            let mut a = acc.map(|a| [_mm256_loadu_ps(a), _mm256_loadu_ps(a.add(8))]);
            let mut wp = w;
            for &o in offs {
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
                _mm256_storeu_ps(acc[i].add(8), a[i][1]);
            }
        }
    }

    fn unmix(from: &[f32; B]) -> [f32; B] {
        *from
    }

    fn mix(from: &[f32; B]) -> [f32; B] {
        *from
    }

    fn unmix_ends(from: &[f32; B]) -> [f32; B] {
        *from
    }

    fn mix_ends(from: &[f32; B]) -> [f32; B] {
        *from
    }

    #[inline(always)]
    unsafe fn emit(&self, _: usize, from: &[f32; B], to: *mut f32) {
        // SAFETY: both hold a block.
        unsafe { to.copy_from_nonoverlapping(from.as_ptr(), B) };
    }
}

/// `Q = round((v − c) · a)`, limited to ±32767: the side information of a chunk.
#[derive(Clone, Copy, Debug)]
pub struct Scale {
    c: f32,
    a: f32,
}

impl Scale {
    /// `None`: a sample is not finite.
    fn of(vals: &[f32], int: bool) -> Option<Self> {
        let mut lo = [f32::INFINITY; B];
        let mut hi = [f32::NEG_INFINITY; B];
        let mut odd = [0u32; B];
        let mut step = |v: &[f32]| {
            for (i, &v) in v.iter().enumerate() {
                lo[i] = if v < lo[i] { v } else { lo[i] };
                hi[i] = if v > hi[i] { v } else { hi[i] };
                odd[i] |= u32::from(v.to_bits() & 0x7F80_0000 == 0x7F80_0000);
            }
        };
        let blocks = vals.chunks_exact(B);
        let rest = blocks.remainder();
        blocks.for_each(&mut step);
        step(rest);
        if odd.iter().any(|&o| o != 0) {
            return None;
        }
        let (lo, hi) = (lo.into_iter().fold(f32::INFINITY, f32::min), hi.into_iter().fold(f32::NEG_INFINITY, f32::max));
        if int && lo >= -32767.0 && hi <= 32767.0 || lo == hi {
            return Some(Self { c: if int { 0.0 } else { lo }, a: 1.0 });
        }
        let (mut n, mut sum, mut sq) = (0f64, 0f64, 0f64);
        for &v in vals.iter().step_by(vals.len() / 65_536 + 1) {
            let v = f64::from(v);
            (n, sum, sq) = (n + 1.0, sum + v, sq + v * v);
        }
        let c = sum / n;
        let sd = (sq / n - c * c).max(0.0).sqrt();
        // The whole range, unless a few far samples would stretch it: they are cut.
        let range = (f64::from(hi) - c).max(c - f64::from(lo));
        let range = if sd > 0.0 { range.min(64.0 * sd) } else { range };
        let q = Self { c: c as f32, a: (32767.0 / range) as f32 };
        (q.c.is_finite() && q.a.is_normal()).then_some(q)
    }
}

/// 16-bit integers. The guess of sample `x` is, in this order and in float32,
/// `b + S · g`, then the current slice's taps by `(dy, dx)`. `S` is the sum
/// over the earlier slices' taps of `W · Q`, exact in 32-bit integers, `W` the
/// tap times `2^s`, rounded. `s`, `b` and `g` follow from the float32 taps.
///
/// One instruction does 16 products where float32 does 8, half the bytes are
/// read, and the sum is the same in every order.
struct I16 {
    scale: Scale,
    /// Pairs of taps `(dx, dx + 1)`, `dx` even (`dy` when the ring is turned), by the first one's offset; both
    /// weights in the bits of a float32 (which is only ever copied).
    pairs: Vec<Taps>,
    /// `(b, g)`.
    line: Vec<(f32, f32)>,
}

impl I16 {
    fn new(taps: &[Taps], intercept: &[f32], scale: Scale, turned: bool) -> Option<Self> {
        let mut out = Self { scale, pairs: Vec::new(), line: Vec::new() };
        for (taps, &intercept) in taps.iter().zip(intercept) {
            let (sum, top) = taps.iter().fold((0f64, 0f64), |(s, m), t| (s + f64::from(t.1).abs(), m.max(f64::from(t.1).abs())));
            // |S| < 2^31 whatever the samples, and every weight in 16 bits.
            let s = if sum > 0.0 { (32_000.0 / top).log2().min((64_000.0 / sum).log2()).floor().clamp(-30.0, 30.0) } else { 0.0 };
            let unit = s.exp2();
            let mut pairs: Vec<(Off, [i16; 2])> = Vec::new();
            let mut total = 0f64;
            for &((dz, dy, dx), w) in taps {
                let w = (f64::from(w) * unit).round();
                total += w;
                let (along, d) = if turned { (dy, (dz, dy.div_euclid(2) * 2, dx)) } else { (dx, (dz, dy, dx.div_euclid(2) * 2)) };
                let at = pairs.iter().rposition(|p| p.0 == d).unwrap_or_else(|| {
                    pairs.push((d, [0; 2]));
                    pairs.len() - 1
                });
                pairs[at].1[along.rem_euclid(2) as usize] = w as i16;
            }
            out.pairs.push(pairs.into_iter().map(|(d, [a, b])| (d, f32::from_bits(u32::from(a as u16) | u32::from(b as u16) << 16))).collect());
            let b = (f64::from(intercept) + f64::from(scale.c) * total / unit) as f32;
            let g = (1.0 / (f64::from(scale.a) * unit)) as f32;
            if !(sum.is_finite() && b.is_finite() && g.is_normal()) {
                return None;
            }
            out.line.push((b, g));
        }
        Some(out)
    }

    /// # Safety
    /// AVX2; a block each.
    #[inline(always)]
    unsafe fn quantise(&self, from: *const f32, to: *mut i16) {
        // SAFETY: the caller's contract.
        unsafe {
            let (c, a, lim, neg) = (_mm256_set1_ps(self.scale.c), _mm256_set1_ps(self.scale.a), _mm256_set1_ps(32767.0), _mm256_set1_ps(-32767.0));
            let q = |v: __m256| _mm256_cvtps_epi32(_mm256_max_ps(_mm256_min_ps(_mm256_mul_ps(_mm256_sub_ps(v, c), a), lim), neg));
            let p = _mm256_packs_epi32(q(_mm256_loadu_ps(from)), q(_mm256_loadu_ps(from.add(8))));
            _mm256_storeu_si256(to.cast(), _mm256_permute4x64_epi64::<0b11_01_10_00>(p));
        }
    }
}

/// Sums: the even samples of a block, then the odd ones.
impl Slices for I16 {
    type S = i16;
    type A = i32;

    fn weights(&self, k: usize) -> &Taps {
        &self.pairs[k]
    }

    fn start(&self, _: usize) -> i32 {
        0
    }

    fn store(&self, from: &[f32], to: &mut [i16]) {
        assert!(std::arch::is_x86_feature_detected!("avx2") && from.len() == to.len());
        let whole = from.len() / B * B;
        for j in (0..whole).step_by(B) {
            // SAFETY: AVX2 is present; `j + 16 <= whole`.
            unsafe { self.quantise(from.as_ptr().add(j), to.as_mut_ptr().add(j)) };
        }
        if whole < from.len() {
            let (mut f, mut t) = ([0f32; B], [0i16; B]);
            f[..from.len() - whole].copy_from_slice(&from[whole..]);
            // SAFETY: AVX2 is present; both hold a block.
            unsafe { self.quantise(f.as_ptr(), t.as_mut_ptr()) };
            to[whole..].copy_from_slice(&t[..from.len() - whole]);
        }
    }

    #[inline(always)]
    #[allow(clippy::needless_range_loop)]
    unsafe fn block<const N: usize, const V: usize>(acc: [*mut i32; N], src: *const i16, offs: &[isize], w: *const f32) {
        // SAFETY: the caller's contract.
        unsafe {
            let mut a = [[[_mm256_setzero_si256(); 2]; V]; N];
            for i in 0..N {
                for v in 0..V {
                    a[i][v] = [_mm256_loadu_si256(acc[i].add(B * v).cast()), _mm256_loadu_si256(acc[i].add(B * v + 8).cast())];
                }
            }
            let mut wp: *const i32 = w.cast();
            for &o in offs {
                let p = src.offset(o);
                let mut ws = [_mm256_setzero_si256(); N];
                for (i, q) in ws.iter_mut().enumerate() {
                    *q = _mm256_set1_epi32(*wp.add(i));
                }
                wp = wp.add(N);
                for v in 0..V {
                    for h in 0..2 {
                        let x = _mm256_loadu_si256(p.add(B * v + h).cast());
                        for i in 0..N {
                            a[i][v][h] = _mm256_add_epi32(a[i][v][h], _mm256_madd_epi16(ws[i], x));
                        }
                    }
                }
            }
            for i in 0..N {
                for v in 0..V {
                    _mm256_storeu_si256(acc[i].add(B * v).cast(), a[i][v][0]);
                    _mm256_storeu_si256(acc[i].add(B * v + 8).cast(), a[i][v][1]);
                }
            }
        }
    }

    #[inline(always)]
    #[allow(clippy::needless_range_loop)]
    unsafe fn ends<const N: usize>(acc: [*mut i32; N], src: *const i16, gap: usize, offs: &[isize], w: *const f32) {
        // SAFETY: the caller's contract.
        unsafe {
            let two = |p: *const i16| -> __m256i {
                _mm256_inserti128_si256::<1>(_mm256_castsi128_si256(_mm_loadu_si128(p.cast())), _mm_loadu_si128(p.add(gap).cast()))
            };
            let mut a = acc.map(|a| [_mm256_loadu_si256(a.cast()), _mm256_loadu_si256(a.add(8).cast())]);
            let mut wp: *const i32 = w.cast();
            for &o in offs {
                let s = src.offset(o);
                let x = [two(s), two(s.add(1))];
                for i in 0..N {
                    let w = _mm256_set1_epi32(*wp.add(i));
                    a[i] = [_mm256_add_epi32(a[i][0], _mm256_madd_epi16(w, x[0])), _mm256_add_epi32(a[i][1], _mm256_madd_epi16(w, x[1]))];
                }
                wp = wp.add(N);
            }
            for i in 0..N {
                _mm256_storeu_si256(acc[i].cast(), a[i][0]);
                _mm256_storeu_si256(acc[i].add(8).cast(), a[i][1]);
            }
        }
    }

    #[inline(always)]
    fn unmix(from: &[i32; B]) -> [i32; B] {
        std::array::from_fn(|i| from[i / 2 + 8 * (i % 2)])
    }

    #[inline(always)]
    fn mix(from: &[i32; B]) -> [i32; B] {
        std::array::from_fn(|i| from[(2 * i) % B + i / 8])
    }

    /// Cell of sample `i`: four even ones of either run, then the odd ones.
    fn unmix_ends(from: &[i32; B]) -> [i32; B] {
        std::array::from_fn(|i| from[i % 8 / 2 + 4 * (i / 8) + 8 * (i % 2)])
    }

    fn mix_ends(from: &[i32; B]) -> [i32; B] {
        std::array::from_fn(|c| from[(c % 4) * 2 + 8 * (c / 4 % 2) + c / 8])
    }

    #[inline(always)]
    unsafe fn emit(&self, k: usize, from: &[i32; B], to: *mut f32) {
        let (b, g) = self.line[k];
        // SAFETY: AVX2 by the caller's contract; both hold a block.
        unsafe {
            let (e, o) = (_mm256_loadu_si256(from.as_ptr().cast()), _mm256_loadu_si256(from.as_ptr().add(8).cast()));
            let (lo, hi) = (_mm256_unpacklo_epi32(e, o), _mm256_unpackhi_epi32(e, o));
            let (b, g) = (_mm256_set1_ps(b), _mm256_set1_ps(g));
            let f = |v: __m256i| _mm256_add_ps(b, _mm256_mul_ps(_mm256_cvtepi32_ps(v), g));
            _mm256_storeu_ps(to, f(_mm256_permute2x128_si256::<0x20>(lo, hi)));
            _mm256_storeu_ps(to.add(8), f(_mm256_permute2x128_si256::<0x31>(lo, hi)));
        }
    }
}

// ---------------------------------------------------------------------------
// Rows and their stencils

/// Row segments `(x0, x1, stencil)` for a set of usable stencils.
/// `turned`: along `y`.
fn segments(chain: &[Fast<f32>], n: usize, mask: u32, turned: bool) -> Vec<(usize, usize, u8)> {
    let mut which = vec![NONE; n];
    for (k, f) in chain.iter().enumerate().rev() {
        if mask >> k & 1 == 1 {
            let c = &f.reach;
            let (a, b) = if turned { (c.dy_neg, c.dy_pos) } else { (c.dx_neg, c.dx_pos) };
            which[a..n - b].fill(k as u8);
        }
    }
    let mut rs = Vec::new();
    runs(&which, &mut rs);
    rs
}

/// A run of one stencil in a row, or two runs of at most 8 samples.
struct Item {
    k: usize,
    a: usize,
    b: usize,
    /// The other run of a pair.
    pair: Option<(usize, usize)>,
    /// First cell and blocks in a row of sums.
    at: usize,
    blocks: usize,
}

/// What a row with some set of usable stencils computes.
struct Row {
    mask: u32,
    items: Vec<Item>,
    none: Vec<(usize, usize)>,
}

impl Row {
    fn new(chain: &[Fast<f32>], n: usize, mask: u32, turned: bool) -> Self {
        let seg = segments(chain, n, mask, turned);
        let short = |&(a, b, k): &(usize, usize, u8)| k != NONE && b - a <= 8;
        let (mut items, mut at): (Vec<Item>, usize) = (Vec::new(), 0);
        for (i, q) in seg.iter().enumerate().filter(|(_, q)| q.2 != NONE) {
            let &(a, b, k) = q;
            if short(q) && seg[..i].iter().any(|p| short(p) && p.2 == k) {
                continue;
            }
            // The same stencil at the other end of the row rides along.
            let pair = if short(q) { Some(seg[i + 1..].iter().find(|p| short(p) && p.2 == k).map_or((a, b), |p| (p.0, p.1))) } else { None };
            let blocks = if short(q) { 1 } else { (b - a).div_ceil(B) };
            items.push(Item { k: usize::from(k), a, b, pair, at, blocks });
            at += blocks * B;
        }
        Self { mask, items, none: seg.iter().filter(|q| q.2 == NONE).map(|q| (q.0, q.1)).collect() }
    }
}

/// Sums of one stencil for `n` slices: one walk over the source for all, or one each.
struct Walk {
    progs: Vec<Prog>,
    /// Source row and `dx` of every step, by program and phase.
    from: Vec<Vec<Vec<(usize, isize)>>>,
}

impl Walk {
    /// `end`: sources on slices from here on (relative to output row 0's) are left out.
    fn new(taps: &Taps, n: usize, end: isize, rows: &[(isize, isize)], turned: bool) -> Self {
        const FAR: isize = 1 << 20;
        let place = |d: Off| {
            let (across, along) = if turned { (d.2, d.1) } else { (d.1, d.2) };
            rows.binary_search(&(d.0, across)).expect("a listed row") as isize * FAR + along
        };
        let all = Prog::new(taps, n, true, end, place);
        let one = |i: isize| Prog::new(&taps.iter().map(|&((dz, dy, dx), w)| ((dz + i, dy, dx), w)).collect::<Taps>(), 1, true, end, place);
        let apart: Vec<Prog> = (0..n as isize).map(one).collect();
        // Merged, a tap that one slice lacks costs as much as one it has.
        let progs = if 4 * all.cost() <= 5 * apart.iter().map(Prog::cost).sum::<usize>() { vec![all] } else { apart };
        let split = |&o: &isize| ((o + FAR / 2).div_euclid(FAR) as usize, (o + FAR / 2).rem_euclid(FAR) - FAR / 2);
        let from = progs.iter().map(|p| p.phases.iter().map(|p| p.offs.iter().map(split).collect()).collect()).collect();
        Self { progs, from }
    }

    /// Points the walk at the ring as it stands: `base[i]` is where source row `i` starts.
    fn aim(&mut self, base: &[isize]) {
        for (p, from) in self.progs.iter_mut().zip(&self.from) {
            (p.lo, p.hi) = (isize::MAX, isize::MIN);
            for (ph, from) in p.phases.iter_mut().zip(from) {
                for (o, &(i, dx)) in ph.offs.iter_mut().zip(from) {
                    *o = base[i] + dx;
                    (p.lo, p.hi) = (p.lo.min(*o), p.hi.max(*o));
                }
            }
        }
    }

    /// Adds blocks `from..to` of an item to the rows of `acc`, `stride` apart;
    /// `base`: the output row's `x = 0` in the ring.
    #[allow(clippy::too_many_arguments)]
    fn run<E: Slices>(&self, t: &Item, (from, to): (usize, usize), acc: &mut [E::A], stride: usize, src: &[E::S], base: usize) {
        assert!(std::arch::is_x86_feature_detected!("avx2"));
        let gap = t.pair.map(|p| p.0 - t.a);
        assert!(from <= to && to <= t.blocks && t.at + B * t.blocks <= stride);
        let nb = to - from;
        let base = base + t.a + B * from;
        let reach = gap.map_or(B * nb, |g| g + 8) + 1;
        for (i, p) in self.progs.iter().enumerate().filter(|(_, p)| !p.phases.is_empty()) {
            assert!(base as isize + p.lo >= 0 && (base as isize + p.hi) as usize + reach <= src.len());
            for ph in &p.phases {
                for &r in &ph.rows {
                    assert!((i + r + 1) * stride <= acc.len());
                }
                // SAFETY: AVX2 is present; source and accumulator ranges are
                // asserted above; the rows of a phase are distinct.
                unsafe {
                    let s = src.as_ptr().add(base);
                    let a = acc.as_mut_ptr().add(i * stride + t.at + B * from);
                    let q = |j: usize| a.add(ph.rows[j] * stride);
                    match ph.rows.len() {
                        1 => phase::<E, 1, 4>([q(0)], s, ph, nb, gap),
                        2 => phase::<E, 2, 2>([q(0), q(1)], s, ph, nb, gap),
                        3 => phase::<E, 3, 1>([q(0), q(1), q(2)], s, ph, nb, gap),
                        4 => phase::<E, 4, 1>([q(0), q(1), q(2), q(3)], s, ph, nb, gap),
                        _ => unreachable!("at most RMAX rows"),
                    }
                }
            }
        }
    }
}

/// One phase over `nb` blocks, `V` at a time, or over the two runs of a pair.
///
/// # Safety
/// As the kernels of [`Slices`], for all blocks.
unsafe fn phase<E: Slices, const N: usize, const V: usize>(acc: [*mut E::A; N], src: *const E::S, p: &Phase, nb: usize, gap: Option<usize>) {
    assert_eq!(p.w.len(), N * p.offs.len());
    let w = p.w.as_ptr();
    // SAFETY: every group of blocks lies inside the `nb`.
    unsafe {
        if let Some(gap) = gap {
            return E::ends(acc, src, gap, &p.offs, w);
        }
        let mut v = 0;
        while v < nb {
            let at = acc.map(|a| a.add(B * v));
            let s = src.add(B * v);
            let left = (nb - v).min(V);
            match left {
                1 => E::block::<N, 1>(at, s, &p.offs, w),
                2 => E::block::<N, 2>(at, s, &p.offs, w),
                3 => E::block::<N, 3>(at, s, &p.offs, w),
                4 => E::block::<N, 4>(at, s, &p.offs, w),
                _ => unreachable!("V <= 4"),
            }
            v += left;
        }
    }
}

/// An item's guesses, in place in the row's.
fn emit<E: Slices>(e: &E, t: &Item, acc: &[E::A], to: &mut [f32]) {
    assert!(std::arch::is_x86_feature_detected!("avx2"));
    let mut x = [0f32; B];
    for v in 0..t.blocks {
        let from: &[E::A; B] = acc[t.at + B * v..][..B].try_into().expect("a block");
        let left = t.b - t.a - (B * v).min(t.b - t.a);
        let whole = t.pair.is_none() && left >= B;
        let dst: &mut [f32] = if whole { &mut to[t.a + B * v..][..B] } else { &mut x };
        // SAFETY: AVX2 is present; both hold a block.
        unsafe { e.emit(t.k, from, dst.as_mut_ptr()) };
        if let Some((a2, b2)) = t.pair {
            to[t.a..t.b].copy_from_slice(&x[..t.b - t.a]);
            to[a2..b2].copy_from_slice(&x[8..8 + b2 - a2]);
        } else if !whole {
            to[t.a + B * v..t.b].copy_from_slice(&x[..left]);
        }
    }
}

// ---------------------------------------------------------------------------
// What encoder and decoder share

struct Setup<'a> {
    s: &'a Shape,
    chain: &'a [Fast<f32>],
    /// Taps in normative order: of the earlier slices, and of the current one.
    far: Vec<Taps>,
    own: Vec<Taps>,
    mask_y: Vec<u32>,
    rows: Vec<Row>,
    /// Cells of a row of sums.
    cells: usize,
    /// The ring: cells of a row, of a slice, and slices kept.
    stride: usize,
    slice: usize,
    ring: usize,
}

impl<'a> Setup<'a> {
    /// `None`: a chunk or stencil this coder does not take.
    fn new(s: &'a Shape, stencils: &[Vec<Off>], chain: &'a [Fast<f32>], r: Resid, tz: u32, sample: usize) -> Option<Self> {
        let int = r == Resid::Int;
        if !(int && tz == 0 || r == Resid::Smag) || !std::arch::is_x86_feature_detected!("avx2") || s.nx < 32 || s.ny < L {
            return None;
        }
        if chain.iter().any(|f| f.used && f.intercept.to_bits() == (-0.0f32).to_bits()) {
            return None;
        }
        let flat = |d: Off| d.0 * s.sz() as isize + d.1 * s.nx as isize + d.2;
        let (mut far, mut own) = (Vec::new(), Vec::new());
        for (o, f) in stencils.iter().zip(chain) {
            let mut t: Taps = Vec::new();
            for &d in o.iter().filter(|_| f.used) {
                // `flat` must tell the taps apart, and a pass needs the group below at most.
                if d.1.unsigned_abs() > L || 2 * d.2.unsigned_abs() >= s.nx {
                    return None;
                }
                t.push((d, f.vec.iter().chain(&f.ser).find(|e| e.0 == flat(d))?.1));
            }
            t.sort_by_key(|t| t.0);
            // Column 0 of the first slice is decoded ahead of the rest.
            if f.used && f.reach.dx_neg == 0 && f.reach.dz == 0 {
                return None;
            }
            let split = t.iter().filter(|t| t.0.0 < 0).count();
            own.push(t.split_off(split));
            far.push(t);
        }
        let mask_y: Vec<u32> = (0..s.ny)
            .map(|y| {
                chain.iter().enumerate().fold(0, |m, (k, f)| {
                    let c = &f.reach;
                    m | u32::from(f.used && y >= c.dy_neg && y + c.dy_pos < s.ny && c.dx_neg + c.dx_pos < s.nx) << k
                })
            })
            .collect();
        // Every set of stencils a row can have.
        let mut rows: Vec<Row> = Vec::new();
        for z in 0..s.nz {
            let mz = Self::mask_z(chain, z);
            if z > 0 && mz == Self::mask_z(chain, z - 1) {
                continue;
            }
            for &my in &mask_y {
                if !rows.iter().any(|r| r.mask == mz & my) {
                    rows.push(Row::new(chain, s.nx, mz & my, false));
                }
            }
        }
        let cells = rows.iter().flat_map(|r| r.items.last()).map(|t| t.at + t.blocks * B).max().unwrap_or(B);
        let depth = chain.iter().filter(|f| f.used).map(|f| f.reach.dz).max().unwrap_or(0);
        let (stride, slice) = ring_layout(s.ny, s.nx, sample);
        Some(Self { s, chain, far, own, mask_y, rows, cells, stride, slice, ring: if depth > 0 { depth + RMAX } else { 0 } })
    }

    fn mask_x(&self, x: usize) -> u32 {
        self.chain.iter().enumerate().fold(0, |m, (k, f)| {
            let c = &f.reach;
            m | u32::from(f.used && x >= c.dx_neg && x + c.dx_pos < self.s.nx && c.dy_neg + c.dy_pos < self.s.ny) << k
        })
    }

    /// Whether the far taps lie across the rows: far fewer lines along `y`.
    fn across(&self) -> bool {
        let count = |f: fn(Off) -> isize| {
            let mut v: Vec<_> = self.far.iter().flatten().map(|t| (t.0.0, f(t.0))).collect();
            v.sort_unstable();
            v.dedup();
            v.len()
        };
        count(|d| d.1) > TALL.max(2 * count(|d| d.2))
    }

    fn mask_z(chain: &[Fast<f32>], z: usize) -> u32 {
        chain.iter().enumerate().fold(0, |m, (k, f)| m | u32::from(f.used && z >= f.reach.dz) << k)
    }

    fn intercepts(&self) -> Vec<f32> {
        self.chain.iter().map(|f| if f.used { f.intercept } else { 0.0 }).collect()
    }

    fn row(&self, mz: u32, y: usize) -> &Row {
        let mask = mz & self.mask_y[y];
        self.rows.iter().find(|r| r.mask == mask).expect("a listed set")
    }

    /// Slices from `z0` on, at most `most`, with the same stencils.
    fn pass(&self, z0: usize, most: usize) -> usize {
        let m = Self::mask_z(self.chain, z0);
        (1..most).take_while(|&i| z0 + i < self.s.nz && Self::mask_z(self.chain, z0 + i) == m).count() + 1
    }

    /// Puts a row in the ring.
    fn keep<E: Slices>(&self, e: &E, ring: &mut [E::S], (z, y): (usize, usize), v: &[f32]) {
        if self.ring > 0 {
            e.store(v, &mut ring[(z % self.ring) * self.slice + y * self.stride + LEFT..][..self.s.nx]);
        }
    }

    /// The far sums of `count` rows in the `n` slices from `z0` on: slice `i` of
    /// row `l` at `out[(l · each + i) · cells]`.
    #[allow(clippy::too_many_arguments)]
    fn far_sums<E: Slices>(&self, e: &E, w: &Walks, turned: Option<&Turned<E>>, mz: u32, n: usize, y0: usize, count: usize, ring: &[E::S], out: &mut [E::A], each: usize) {
        for l in 0..count {
            let y = y0 + l;
            let row = self.row(mz, y);
            let acc = &mut out[l * each * self.cells..][..n * self.cells];
            if let Some(t) = turned {
                for i in 0..n {
                    t.cells(self, row, (i, y), &mut acc[i * self.cells..][..self.cells]);
                }
                continue;
            }
            for t in &row.items {
                for i in 0..n {
                    acc[i * self.cells + t.at..][..t.blocks * B].fill(e.start(t.k));
                }
                w.far[t.k][n - 1].run::<E>(t, (0, t.blocks), acc, self.cells, ring, y * self.stride + LEFT);
            }
        }
    }
}

/// The walks of every stencil.
struct Walks {
    /// Source rows `(slice, dy)`, relative to a pass's first slice.
    rows: Vec<(isize, isize)>,
    /// `[stencil][slices - 1]`
    far: Vec<Vec<Walk>>,
    /// `[stencil][slice of the pass]`: what `far` leaves out.
    near: Vec<Vec<Walk>>,
}

impl Walks {
    /// `near`: a pass can read its own slices only as they are decoded.
    /// `turned`: over the ring of transposed slices.
    fn new<E: Slices>(e: &E, stencils: usize, rmax: usize, near: bool, turned: bool) -> Self {
        let taps = |k: usize| e.weights(k);
        let mut rows: Vec<(isize, isize)> = (0..stencils)
            .flat_map(taps)
            .flat_map(|p| (0..rmax as isize).map(move |i| (p.0.0 + i, if turned { p.0.2 } else { p.0.1 })))
            .collect();
        rows.sort_unstable();
        rows.dedup();
        let end = if near { 0 } else { isize::MAX };
        let far = (0..stencils).map(|k| (1..=rmax).map(|n| Walk::new(taps(k), n, end, &rows, turned)).collect()).collect();
        let left = |k: usize, i: isize| {
            let own: Taps = taps(k).iter().filter(|p| p.0.0 >= -i).map(|&((dz, dy, dx), w)| ((dz + i, dy, dx), w)).collect();
            Walk::new(&own, 1, isize::MAX, &rows, turned)
        };
        let near = (0..if near && !turned { stencils } else { 0 }).map(|k| (0..rmax as isize).map(|i| left(k, i)).collect()).collect();
        Self { rows, far, near }
    }

    /// `stride`, `slice`: of the ring the walks run over.
    fn aim(&mut self, ring: usize, stride: usize, slice: usize, z0: usize) {
        let base: Vec<isize> =
            self.rows.iter().map(|&(dz, d)| (z0 as isize + dz).rem_euclid(ring as isize) * slice as isize + d * stride as isize).collect();
        self.far.iter_mut().chain(&mut self.near).flatten().for_each(|w| w.aim(&base));
    }
}

/// Far sums over transposed slices.
struct Turned<E: Slices> {
    e: E,
    walks: Walks,
    ring: Vec<E::S>,
    stride: usize,
    slice: usize,
    /// Lines along `y`, by the stencils usable at their `x`.
    rows: Vec<Row>,
    cells: usize,
    acc: Vec<E::A>,
    /// The pass's sums, slice after slice, in the chunk's own order.
    sums: Vec<E::A>,
}

impl<E: Slices> Turned<E> {
    /// `e`: with its weights paired along `y`.
    fn new(u: &Setup, e: E, rmax: usize, near: bool) -> Self {
        let walks = Walks::new(&e, u.chain.len(), rmax, near, true);
        let (stride, slice) = ring_layout(u.s.nx, u.s.ny, size_of::<E::S>());
        let mut rows: Vec<Row> = Vec::new();
        for z in 0..u.s.nz {
            let mz = Setup::mask_z(u.chain, z);
            for x in 0..u.s.nx {
                let mask = mz & u.mask_x(x);
                if !rows.iter().any(|r| r.mask == mask) {
                    rows.push(Row::new(u.chain, u.s.ny, mask, true));
                }
                if z > 0 && mz == Setup::mask_z(u.chain, z - 1) {
                    break;
                }
            }
        }
        let cells = rows.iter().flat_map(|r| r.items.last()).map(|t| t.at + t.blocks * B).max().unwrap_or(B);
        Self {
            walks,
            ring: pool::zeroed(u.ring * slice),
            stride,
            slice,
            rows,
            cells,
            acc: pool::zeroed(L * rmax * cells),
            sums: pool::zeroed(rmax * u.s.sz()),
            e,
        }
    }

    /// Takes in slice `z`.
    fn keep(&mut self, u: &Setup, z: usize, v: &[f32]) {
        let (nx, ny) = (u.s.nx, u.s.ny);
        let to = &mut self.ring[(z % u.ring) * self.slice..][..self.slice];
        let mut lines = vec![0f32; L * ny];
        for x in (0..nx).step_by(L) {
            let n = L.min(nx - x);
            turn(bytemuck::cast_slice(&v[x..]), nx, bytemuck::cast_slice_mut(&mut lines), ny, ny, n);
            for i in 0..n {
                self.e.store(&lines[i * ny..][..ny], &mut to[(x + i) * self.stride + LEFT..][..ny]);
            }
        }
    }

    /// Far sums of the `n` slices from `z0` on.
    fn pass(&mut self, u: &Setup, z0: usize, n: usize) {
        let (nx, ny) = (u.s.nx, u.s.ny);
        self.walks.aim(u.ring, self.stride, self.slice, z0);
        let mz = Setup::mask_z(u.chain, z0);
        let mut lines = vec![E::A::default(); n * L * ny];
        for x0 in (0..nx).step_by(L) {
            let count = L.min(nx - x0);
            for l in 0..count {
                let mask = mz & u.mask_x(x0 + l);
                let row = self.rows.iter().find(|r| r.mask == mask).expect("a listed set");
                let acc = &mut self.acc[..n * self.cells];
                for t in &row.items {
                    for i in 0..n {
                        acc[i * self.cells + t.at..][..t.blocks * B].fill(self.e.start(t.k));
                    }
                    self.walks.far[t.k][n - 1].run::<E>(t, (0, t.blocks), acc, self.cells, &self.ring, (x0 + l) * self.stride + LEFT);
                    for i in 0..n {
                        let from = &acc[i * self.cells + t.at..][..t.blocks * B];
                        spread::<E>(t, from, &mut lines[(i * L + l) * ny..][..ny]);
                    }
                }
            }
            for i in 0..n {
                let to = &mut self.sums[i * u.s.sz() + x0..];
                turn(bytemuck::cast_slice(&lines[i * L * ny..][..L * ny]), ny, bytemuck::cast_slice_mut(to), nx, count, ny);
            }
        }
    }

    /// Row `y` of slice `i` of the pass, as cells of `row`.
    fn cells(&self, u: &Setup, row: &Row, (i, y): (usize, usize), acc: &mut [E::A]) {
        let from = &self.sums[i * u.s.sz() + y * u.s.nx..][..u.s.nx];
        for t in &row.items {
            for (v, to) in acc[t.at..][..t.blocks * B].chunks_exact_mut(B).enumerate() {
                let mut x = [E::A::default(); B];
                if let Some((a2, b2)) = t.pair {
                    x[..t.b - t.a].copy_from_slice(&from[t.a..t.b]);
                    x[8..8 + b2 - a2].copy_from_slice(&from[a2..b2]);
                    // Two runs of eight lie in the two halves of the vectors.
                    to.copy_from_slice(&E::mix_ends(&x));
                    continue;
                }
                let from = &from[t.a + B * v..t.b.min(t.a + B * v + B)];
                x[..from.len()].copy_from_slice(from);
                to.copy_from_slice(&E::mix(&x));
            }
        }
    }

    fn give(self) {
        pool::give(self.ring);
        pool::give(self.acc);
        pool::give(self.sums);
    }
}

/// An item's sums in the order of its samples.
fn spread<E: Slices>(t: &Item, acc: &[E::A], to: &mut [E::A]) {
    for (v, from) in acc.chunks_exact(B).enumerate() {
        let from: &[E::A; B] = from.try_into().expect("a block");
        if let Some((a2, b2)) = t.pair {
            let x = E::unmix_ends(from);
            to[t.a..t.b].copy_from_slice(&x[..t.b - t.a]);
            to[a2..b2].copy_from_slice(&x[8..8 + b2 - a2]);
        } else {
            let to = &mut to[t.a + B * v..t.b.min(t.a + B * v + B)];
            to.copy_from_slice(&E::unmix(from)[..to.len()]);
        }
    }
}

/// Cells of a row and of a slice of a ring: rows of consecutive slices five
/// cache lines apart, modulo a page.
fn ring_layout(rows: usize, len: usize, sample: usize) -> (usize, usize) {
    let stride = LEFT + len.next_multiple_of(B) + 2 * B;
    (stride, rows * stride + (320 + 4096 - rows * stride * sample % 4096) % 4096 / sample)
}

// ---------------------------------------------------------------------------
// Encoder (16-bit only; the float32 words have their own)

/// Residual words and the scale; `None` when the chunk is not for this variant.
pub(super) fn forward(vals: &[u32], s: &Shape, stencils: &[Vec<Off>], chain: &[Fast<f32>], r: Resid, tz: u32, slices: usize) -> Option<(Vec<u32>, Scale)> {
    let src: &[f32] = bytemuck::cast_slice(vals);
    let scale = Scale::of(src, r == Resid::Int)?;
    let u = Setup::new(s, stencils, chain, r, tz, size_of::<i16>())?;
    let e = I16::new(&u.far, &u.intercepts(), scale, false)?;
    let rmax = slices.clamp(1, RMAX);
    let mut walks = Walks::new(&e, chain.len(), rmax, false, false);
    let mut turned = if u.across() { Some(Turned::new(&u, I16::new(&u.far, &u.intercepts(), scale, true)?, rmax, false)) } else { None };
    let own: Vec<Vec<(isize, f32)>> = u.own.iter().map(|t| t.iter().map(|t| (t.0.1 * s.nx as isize + t.0.2, t.1)).collect()).collect();
    let mut ring = pool::zeroed::<i16>(u.ring * u.slice);
    let mut sums = pool::zeroed::<i32>(L * rmax * u.cells);
    let mut p = vec![0f32; s.nx];
    let mut out = pool::dirty::<u32>(vals.len());
    let mut finite = true;
    let mut z0 = 0;
    while z0 < s.nz {
        let n = u.pass(z0, rmax);
        let mz = Setup::mask_z(chain, z0);
        walks.aim(u.ring, u.stride, u.slice, z0);
        for z in z0..z0 + n {
            if let Some(t) = &mut turned {
                t.keep(&u, z, &src[z * s.sz()..][..s.sz()]);
                continue;
            }
            for y in 0..s.ny {
                u.keep(&e, &mut ring, (z, y), &src[(z * s.ny + y) * s.nx..][..s.nx]);
            }
        }
        if let Some(t) = &mut turned {
            t.pass(&u, z0, n);
        }
        for y0 in (0..s.ny).step_by(L) {
            let count = L.min(s.ny - y0);
            u.far_sums(&e, &walks, turned.as_ref(), mz, n, y0, count, &ring, &mut sums, rmax);
            for i in 0..n {
                for l in 0..count {
                    let (z, y) = (z0 + i, y0 + l);
                    let base = (z * s.ny + y) * s.nx;
                    let row = u.row(mz, y);
                    for t in &row.items {
                        emit(&e, t, &sums[(l * rmax + i) * u.cells..][..u.cells], &mut p);
                        row_sums(&mut p[t.a..t.b], src, base + t.a, &own[t.k]);
                        if let Some((a, b)) = t.pair.filter(|p| p.0 != t.a) {
                            row_sums(&mut p[a..b], src, base + a, &own[t.k]);
                        }
                    }
                    for x in row.none.iter().flat_map(|&(a, b)| a..b) {
                        let i = base + x;
                        p[x] = if z > 0 { src[i - s.sz()] } else if x > 0 { src[i - 1] } else if y > 0 { src[i - s.nx] } else { 0.0 };
                    }
                    finite &= p.iter().fold(true, |ok, p| ok & (p.to_bits() & 0x7F80_0000 != 0x7F80_0000));
                    fold_row(r, tz, &vals[base..][..s.nx], &p, &mut out[base..][..s.nx]);
                }
            }
        }
        z0 += n;
    }
    if let Some(t) = turned {
        t.give();
    }
    pool::give(ring);
    pool::give(sums);
    // The decoder has no way back from a guess that is not finite.
    finite.then_some((out, scale))
}

// ---------------------------------------------------------------------------
// Decoder

/// The current slice's weights of eight rows, by their usable stencils.
struct LanePlan {
    masks: [u32; L],
    first: bool,
    /// `per[t]`: index of step `t`'s weights.
    per: Vec<u32>,
    /// Weights, one vector per tap, for each distinct step.
    w: Vec<Lanes>,
    /// Lanes (all bits set) that take the row sum as it is, and those that take
    /// the west neighbour (first slice, no stencil).
    bare: Vec<Lanes>,
    west: Vec<Lanes>,
}

/// Where the eight staggered rows sit in their buffers.
struct Frame {
    /// The current slice's taps `(dy, dx)` that a lane can need from another,
    /// and where in the history (in floats); the last is `(0, -1)`.
    taps: Vec<(isize, isize)>,
    offs: Vec<isize>,
    lag: usize,
    pad: usize,
    steps: usize,
    width: usize,
}

impl Frame {
    /// `None`: more taps than the loop is built for.
    fn new(own: &[Taps], nx: usize) -> Option<Self> {
        // Taps 8 rows up are above the group for every lane.
        let mut taps: Vec<(isize, isize)> = own.iter().flatten().map(|t| (t.0.1, t.0.2)).filter(|t| t.0 > -(L as isize)).collect();
        // The west neighbour always takes part, with weight 0 where a stencil lacks it.
        taps.push((0, -1));
        taps.sort_unstable();
        taps.dedup();
        if taps.len() > 24 {
            return None;
        }
        // Row `y - k` must be past `x + dx` before this step.
        let lag = taps.iter().filter(|t| t.0 < 0).map(|t| ((t.1 + 1).max(0) as usize).div_ceil(t.0.unsigned_abs())).max();
        // Later than it must be: the newest sample of the row above enters early
        // in the sum, and at the least lag every step waits for all additions.
        let more = std::env::var("NDIC_LAG").ok().and_then(|v| v.parse().ok()).unwrap_or(2);
        let lag = lag.map_or(0, |l| l + more);
        let pad = (taps.iter().map(|t| t.1.unsigned_abs()).max().unwrap_or(0) + L * (lag + 1)).next_multiple_of(L);
        let steps = (nx + (L - 1) * lag).next_multiple_of(L);
        let offs = taps.iter().map(|&(dy, dx)| (dx + dy * lag as isize) * L as isize + dy).collect();
        Some(Self { taps, offs, lag, pad, steps, width: pad + steps + pad })
    }

    /// `first`: the rows are in the first slice.
    fn plan(&self, u: &Setup, masks: [u32; L], first: bool) -> LanePlan {
        let which = masks.map(|m| segments(u.chain, u.s.nx, m, false).iter().flat_map(|&(a, b, k)| std::iter::repeat_n(k, b - a)).collect::<Vec<u8>>());
        // Column 0 of the first slice is given, as if outside.
        let key_at = |l: usize, x: usize| which[l].get(x).copied().filter(|_| !(first && x == 0)).unwrap_or(OUTSIDE);
        let mut keys: Vec<[u8; L]> = Vec::new();
        let per = (0..self.steps)
            .map(|t| {
                let key: [u8; L] = std::array::from_fn(|l| t.checked_sub(l * self.lag).map_or(OUTSIDE, |x| key_at(l, x)));
                keys.iter().rposition(|k| *k == key).unwrap_or_else(|| {
                    keys.push(key);
                    keys.len() - 1
                }) as u32
            })
            .collect();
        // Rows above the group are in the row sums already.
        let weight = |l: usize, k: u8, t: (isize, isize)| {
            if k >= OUTSIDE || -t.0 > l as isize { 0.0 } else { u.own[usize::from(k)].iter().find(|e| e.0 == (0, t.0, t.1)).map_or(0.0, |e| e.1) }
        };
        let all = |on: bool| f32::from_bits(if on { u32::MAX } else { 0 });
        let w = keys.iter().flat_map(|k| self.taps.iter().map(|&t| Lanes(std::array::from_fn(|l| weight(l, k[l], t))))).collect();
        let bare = keys.iter().map(|k| Lanes(k.map(|k| all(k == OUTSIDE || k == NONE && !first)))).collect();
        let west = keys.iter().map(|k| Lanes(k.map(|k| all(k == NONE && first)))).collect();
        LanePlan { masks, first, per, w, bare, west }
    }
}

/// Decodes float32 words into `out`, `slices` at a time; `None` when this
/// decoder does not apply (`out` is then unspecified).
#[allow(clippy::too_many_arguments)]
pub(super) fn inverse_into(res: &[u32], out: &mut [u32], s: &Shape, stencils: &[Vec<Off>], chain: &[Fast<f32>], r: Resid, tz: u32, slices: usize) -> Option<()> {
    let u = Setup::new(s, stencils, chain, r, tz, size_of::<f32>())?;
    let e = || Some(F32 { taps: u.far.clone(), intercept: u.intercepts() });
    decode(&u, e()?, if u.across() { e() } else { None }, res, out, r, tz, slices)
}

/// Decodes the words of [`forward`] into `out`, `slices` at a time.
#[allow(clippy::too_many_arguments)]
pub(super) fn inverse_int_into(res: &[u32], out: &mut [u32], s: &Shape, stencils: &[Vec<Off>], chain: &[Fast<f32>], scale: Scale, r: Resid, tz: u32, slices: usize) -> Option<()> {
    let u = Setup::new(s, stencils, chain, r, tz, size_of::<i16>())?;
    let e = |turned| I16::new(&u.far, &u.intercepts(), scale, turned);
    decode(&u, e(false)?, if u.across() { e(true) } else { None }, res, out, r, tz, slices)
}

/// `across`: the arithmetic for transposed slices, for a stencil that needs them.
#[allow(clippy::too_many_arguments)]
fn decode<E: Slices>(u: &Setup, e: E, across: Option<E>, res: &[u32], out: &mut [u32], r: Resid, tz: u32, slices: usize) -> Option<()> {
    let s = u.s;
    assert!(res.len() == s.len() && out.len() == s.len());
    let int = r == Resid::Int;
    let rmax = if u.ring > 0 { slices.clamp(1, RMAX) } else { 1 };
    let frame = Frame::new(&u.own, s.nx)?;
    let &Frame { lag, pad, width, .. } = &frame;
    let e = &e;
    let mut walks = Walks::new(e, u.chain.len(), rmax, true, false);
    let mut turned = across.map(|e| Turned::new(u, e, rmax, true));
    // above[k][l]: the current slice's taps of lane `l` on rows above the group.
    let above: Vec<[Vec<(isize, f32)>; L]> = u
        .own
        .iter()
        .map(|t| std::array::from_fn(|l| t.iter().filter(|t| -t.0.1 > l as isize).map(|t| (t.0.1 * s.nx as isize + t.0.2, t.1)).collect()))
        .collect();
    let mut ring = pool::zeroed::<E::S>(u.ring * u.slice);
    let mut hist = pool::zeroed::<Lanes>(width);
    // Guesses and residuals of the eight rows, padded with zeros.
    let mut acc = pool::zeroed::<f32>(L * width);
    let mut words = pool::zeroed::<u32>(L * width);
    // Far sums: `rmax` groups of eight rows, `rmax` slices each.
    let group = L * rmax * u.cells;
    let mut part = pool::zeroed::<E::A>(rmax * group);
    let mut plans: Vec<LanePlan> = Vec::new();
    let mut prof = [0u64; 5];
    let mut clk = 0u64;
    tick(&mut clk, &mut 0);

    // Column 0 of the first slice: each sample from the one above.
    for y in 0..s.ny {
        let i = y * s.nx;
        out[i] = r.inverse(res[i], to_pred_bits(if y > 0 { f64::from(f32::from_bits(out[i - s.nx])) } else { 0.0 }), tz);
        if out[i] & 0x7F80_0000 == 0x7F80_0000 {
            return None;
        }
    }
    let groups = s.ny.div_ceil(L);
    let top = |g: usize| (g * L).min(s.ny - L);
    let mut z0 = 0;
    while z0 < s.nz {
        let n = u.pass(z0, rmax);
        let mz = Setup::mask_z(u.chain, z0);
        walks.aim(u.ring, u.stride, u.slice, z0);
        if let Some(t) = &mut turned {
            t.pass(u, z0, n);
            tick(&mut clk, &mut prof[0]);
        }
        // Slice `i` of the pass runs `i` groups behind the first.
        for g in 0..groups + n - 1 {
            if g < groups {
                u.far_sums(e, &walks, turned.as_ref(), mz, n, top(g), L, &ring, &mut part[(g % rmax) * group..][..group], rmax);
                tick(&mut clk, &mut prof[0]);
            }
            for i in 0..n {
                let Some(h) = g.checked_sub(i).filter(|&h| h < groups) else { continue };
                let (z, y0) = (z0 + i, top(h));
                let base = (z * s.ny + y0) * s.nx;
                let src: &[f32] = bytemuck::cast_slice(&*out);
                for l in 0..L {
                    let b = base + l * s.nx;
                    let a = &mut acc[l * width + pad..][..s.nx];
                    let row = u.row(mz, y0 + l);
                    let p = &mut part[(h % rmax) * group + (l * rmax + i) * u.cells..][..u.cells];
                    for t in &row.items {
                        if i > 0 {
                            walks.near[t.k][i].run::<E>(t, (0, t.blocks), p, u.cells, &ring, (y0 + l) * u.stride + LEFT);
                        }
                        emit(e, t, p, a);
                        let up = &above[t.k][l];
                        if !up.is_empty() {
                            row_sums(&mut a[t.a..t.b], src, b + t.a, up);
                            if let Some((x0, x1)) = t.pair.filter(|p| p.0 != t.a) {
                                row_sums(&mut a[x0..x1], src, b + x0, up);
                            }
                        }
                    }
                    if z > 0 {
                        for &(x0, x1) in &row.none {
                            a[x0..x1].copy_from_slice(&src[b - s.sz() + x0..][..x1 - x0]);
                        }
                    } else {
                        // Given; its residual is 0 against itself.
                        a[0] = src[b];
                    }
                    let w = &mut words[l * width + pad..][..s.nx];
                    w.copy_from_slice(&res[b..b + s.nx]);
                    if z == 0 {
                        w[0] = 0;
                    }
                }
                tick(&mut clk, &mut prof[1]);
                let masks: [u32; L] = std::array::from_fn(|l| mz & u.mask_y[y0 + l]);
                let at = plans.iter().rposition(|p| p.masks == masks && p.first == (z == 0)).unwrap_or_else(|| {
                    plans.push(frame.plan(u, masks, z == 0));
                    plans.len() - 1
                });
                let w = Group { frame: &frame, plan: &plans[at], tz: tz as i32 };
                if !w.run(int, &mut acc, &words, &mut hist) {
                    return None;
                }
                tick(&mut clk, &mut prof[2]);
                for l in 0..L {
                    let v = &acc[l * width + pad..][..s.nx];
                    out[base + l * s.nx..][..s.nx].copy_from_slice(bytemuck::cast_slice(v));
                }
                tick(&mut clk, &mut prof[3]);
                for l in 0..L {
                    u.keep(e, &mut ring, (z, y0 + l), &acc[l * width + pad..][..s.nx]);
                }
                tick(&mut clk, &mut prof[4]);
            }
        }
        if let Some(t) = &mut turned {
            for z in z0..z0 + n {
                t.keep(u, z, bytemuck::cast_slice(&out[z * s.sz()..][..s.sz()]));
            }
            tick(&mut clk, &mut prof[4]);
        }
        z0 += n;
    }
    if std::env::var_os("NDIC_PROF").is_some() {
        let v = prof.map(|p| p as f64 / s.len() as f64);
        eprintln!("PROF {}x{}x{} lag {lag} own {} rows {} ticks/voxel: far {:.2} row {:.2} lanes {:.2} store {:.2} ring {:.2}", s.nz, s.ny, s.nx, frame.taps.len(), walks.rows.len(), v[0], v[1], v[2], v[3], v[4]);
    }
    if let Some(t) = turned {
        t.give();
    }
    pool::give(ring);
    pool::give(hist);
    pool::give(acc);
    pool::give(words);
    pool::give(part);
    Some(())
}

/// Adds the time since `last` to `cell`, in time stamp ticks.
#[inline]
fn tick(last: &mut u64, cell: &mut u64) {
    // SAFETY: reads the time stamp counter.
    let now = unsafe { std::arch::x86_64::_rdtsc() };
    *cell += now - *last;
    *last = now;
}

struct Group<'a> {
    frame: &'a Frame,
    plan: &'a LanePlan,
    tz: i32,
}

impl Group<'_> {
    /// Decodes the eight rows in place of their guesses in `acc`. `false`: a
    /// guess or a sample is not finite.
    fn run(&self, int: bool, acc: &mut [f32], words: &[u32], hist: &mut [Lanes]) -> bool {
        assert!(std::arch::is_x86_feature_detected!("avx2"));
        // SAFETY: AVX2 is present.
        unsafe {
            match (int, self.tz) {
                (true, _) => self.taps::<true, false>(acc, words, hist),
                (false, 0) => self.taps::<false, false>(acc, words, hist),
                (false, _) => self.taps::<false, true>(acc, words, hist),
            }
        }
    }

    #[target_feature(enable = "avx2")]
    fn taps<const INT: bool, const TZ: bool>(&self, acc: &mut [f32], words: &[u32], hist: &mut [Lanes]) -> bool {
        macro_rules! by {
            ($($n:literal)*) => {
                match (self.frame.offs.len(), self.plan.first) {
                    $(($n, false) => self.lanes::<INT, TZ, false, $n>(acc, words, hist), ($n, true) => self.lanes::<INT, TZ, true, $n>(acc, words, hist),)*
                    _ => unreachable!("checked by Frame::new"),
                }
            };
        }
        by!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24)
    }

    #[target_feature(enable = "avx2")]
    fn lanes<const INT: bool, const TZ: bool, const FIRST: bool, const N: usize>(&self, acc: &mut [f32], words: &[u32], hist: &mut [Lanes]) -> bool {
        let &Self { frame: &Frame { ref offs, lag, pad, steps, width, .. }, plan, tz } = self;
        let offs: &[isize; N] = offs.as_slice().try_into().expect("N taps");
        assert!(offs[N - 1] == -(L as isize));
        assert!(acc.len() == L * width && words.len() == L * width && hist.len() == width);
        assert!(plan.per.len() == steps && steps % L == 0 && pad >= (L - 1) * lag + L && pad + steps <= width);
        assert!(plan.per.iter().all(|&i| (i as usize + 1) * N <= plan.w.len() && (i as usize) < plan.bare.len() && (i as usize) < plan.west.len()));
        // Loads start inside the history and end before the current step.
        assert!(offs.iter().all(|&o| o <= -(L as isize) && (pad * L) as isize + o >= 0));
        let sign = _mm256_set1_epi32(i32::MIN);
        let one = _mm256_set1_epi32(1);
        let exp = _mm256_set1_epi32(0x7F80_0000);
        let half = _mm256_set1_epi32(if tz == 0 { 0 } else { 1 << (tz - 1) });
        let keep = _mm256_set1_epi32(-1 << tz);
        let shift = _mm_cvtsi32_si128(tz);
        let mut bad = _mm256_setzero_si256();
        // Left of every row: zeros.
        let mut west = _mm256_setzero_ps();
        let h0: *mut f32 = hist.as_mut_ptr().cast();
        for t0 in (0..steps).step_by(L) {
            // SAFETY: row `l` is read and written at `pad + t0 - l · lag ..+ 8`,
            // inside its `width` cells (`pad >= 7 lag + 8`); the history's
            // offsets are asserted above; the tables hold every index of `per`.
            unsafe {
                let row = |l: usize| l * width + pad + t0 - l * lag;
                let (ap, wp) = (acc.as_mut_ptr(), words.as_ptr());
                let a = transpose8(std::array::from_fn(|l| _mm256_loadu_ps(ap.add(row(l)))));
                let r = transpose8(std::array::from_fn(|l| _mm256_loadu_ps(wp.add(row(l)).cast())));
                let mut x = [_mm256_setzero_ps(); L];
                for j in 0..L {
                    let t = t0 + j;
                    let key = *plan.per.get_unchecked(t) as usize;
                    let w = plan.w.as_ptr().add(key * N);
                    let h = h0.add((pad + t) * L);
                    let mut p: __m256 = a[j];
                    for i in 0..N - 1 {
                        p = _mm256_add_ps(p, _mm256_mul_ps(_mm256_loadu_ps(w.add(i).cast()), _mm256_loadu_ps(h.offset(offs[i]))));
                    }
                    p = _mm256_add_ps(p, _mm256_mul_ps(_mm256_loadu_ps(w.add(N - 1).cast()), west));
                    p = _mm256_blendv_ps(p, a[j], _mm256_loadu_ps(plan.bare.as_ptr().add(key).cast()));
                    if FIRST {
                        p = _mm256_blendv_ps(p, west, _mm256_loadu_ps(plan.west.as_ptr().add(key).cast()));
                    }
                    let p = _mm256_castps_si256(p);
                    let q = _mm256_castps_si256(r[j]);
                    // Zigzag: (q >> 1) ^ -(q & 1).
                    let d = _mm256_xor_si256(_mm256_srli_epi32::<1>(q), _mm256_sub_epi32(_mm256_setzero_si256(), _mm256_and_si256(q, one)));
                    let v = if INT {
                        // Round half away from zero, within ±2^24, as the fold.
                        let f = _mm256_castsi256_ps(p);
                        let f = _mm256_max_ps(_mm256_min_ps(f, _mm256_set1_ps(16_777_216.0)), _mm256_set1_ps(-16_777_216.0));
                        let up = _mm256_or_ps(_mm256_set1_ps(0.499_999_97), _mm256_and_ps(f, _mm256_castsi256_ps(sign)));
                        _mm256_castps_si256(_mm256_cvtepi32_ps(_mm256_add_epi32(_mm256_cvttps_epi32(_mm256_add_ps(f, up)), d)))
                    } else {
                        let (g, by, to) = if TZ {
                            (_mm256_and_si256(_mm256_add_epi32(p, half), keep), _mm256_sll_epi32(d, shift), _mm256_sll_epi32(q, shift))
                        } else {
                            (p, d, q)
                        };
                        let s = _mm256_and_si256(g, sign);
                        let same = _mm256_or_si256(s, _mm256_andnot_si256(sign, _mm256_add_epi32(g, by)));
                        let flip = _mm256_or_si256(_mm256_xor_si256(s, sign), _mm256_andnot_si256(sign, to));
                        _mm256_castps_si256(_mm256_blendv_ps(_mm256_castsi256_ps(same), _mm256_castsi256_ps(flip), _mm256_castsi256_ps(q)))
                    };
                    let odd = _mm256_or_si256(_mm256_cmpeq_epi32(_mm256_and_si256(v, exp), exp), _mm256_cmpeq_epi32(_mm256_and_si256(p, exp), exp));
                    bad = _mm256_or_si256(bad, odd);
                    west = _mm256_castsi256_ps(v);
                    x[j] = west;
                    _mm256_storeu_ps(h, west);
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
