//! Predictors: integer-domain (on order-mapped words, wrapping arithmetic)
//! and float-domain (fixed or least-squares fitted linear combinations of
//! causal neighbours), each with an exact sequential inverse.
//!
//! Neighbour names: `W` = x−1, `N` = y−1, `U` = z−1 ("up" a slice), and
//! combinations (`NW`, `UW`, …). Every predictor is causal in raster order
//! `z, y, x`, so the decoder rebuilds the same prediction from samples it has
//! already restored. Where a predictor's neighbours fall outside the chunk it
//! falls back to the first available of a fixed chain of single neighbours.

use crate::Shape;
use crate::bits::{Fold, fmap_w, funmap_w, smag_residual_w, smag_unresidual_w, trim, untrim};

// ####################################################################
// Integer domain
// ####################################################################

/// An integer-domain predictor over order-mapped (or raw) 32-bit words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntPred {
    /// Previous sample in the row (1D delta, as `compressed-image`'s `delta`).
    W,
    /// Sample above in the slice.
    N,
    /// Same position in the previous slice (cross-axis delta along `z`).
    U,
    /// JPEG-LS / LOCO-I median edge detector over `W, N, NW`.
    Med,
    /// MED in the `x–z` plane: over `W, U, UW`.
    MedXz,
    /// `(W + N) / 2`.
    AvgWn,
    /// `(W + N + U) / 3`.
    AvgWnu,
    /// `(W + U) / 2`.
    AvgWu,
    /// 2D Lorenzo `W + N − NW`.
    Lorenzo2,
    /// 3D Lorenzo.
    Lorenzo3,
}

impl IntPred {
    /// Short name for reports.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::W => "W",
            Self::N => "N",
            Self::U => "U",
            Self::Med => "MED",
            Self::MedXz => "MEDxz",
            Self::AvgWn => "avgWN",
            Self::AvgWnu => "avgWNU",
            Self::AvgWu => "avgWU",
            Self::Lorenzo2 => "lorenzo2",
            Self::Lorenzo3 => "lorenzo3",
        }
    }
}

#[inline]
fn med(a: u32, b: u32, c: u32) -> u32 {
    let (lo, hi) = if a < b { (a, b) } else { (b, a) };
    if c >= hi {
        lo
    } else if c <= lo {
        hi
    } else {
        a.wrapping_add(b).wrapping_sub(c)
    }
}

#[inline]
fn avg2(a: u32, b: u32) -> u32 {
    ((u64::from(a) + u64::from(b)) >> 1) as u32
}

#[inline]
fn avg3(a: u32, b: u32, c: u32) -> u32 {
    ((u64::from(a) + u64::from(b) + u64::from(c)) / 3) as u32
}

/// The prediction for sample `(z, y, x)` at flat index `i`, reading only
/// causal samples of `buf`.
#[inline]
fn predict_int(buf: &[u32], s: &Shape, z: usize, y: usize, x: usize, i: usize, p: IntPred) -> u32 {
    let (sy, sz) = (s.sy(), s.sz());
    let (hw, hn, hu) = (x > 0, y > 0, z > 0);
    let in_plane = || {
        if hw {
            buf[i - 1]
        } else if hn {
            buf[i - sy]
        } else if hu {
            buf[i - sz]
        } else {
            0
        }
    };
    let cross = || {
        if hu {
            buf[i - sz]
        } else if hw {
            buf[i - 1]
        } else if hn {
            buf[i - sy]
        } else {
            0
        }
    };
    match p {
        IntPred::W => in_plane(),
        IntPred::N => {
            if hn {
                buf[i - sy]
            } else {
                in_plane()
            }
        }
        IntPred::U => cross(),
        IntPred::Med => {
            if hw && hn {
                med(buf[i - 1], buf[i - sy], buf[i - sy - 1])
            } else {
                in_plane()
            }
        }
        IntPred::MedXz => {
            if hw && hu {
                med(buf[i - 1], buf[i - sz], buf[i - sz - 1])
            } else {
                cross()
            }
        }
        IntPred::AvgWn => {
            if hw && hn {
                avg2(buf[i - 1], buf[i - sy])
            } else {
                in_plane()
            }
        }
        IntPred::AvgWnu => {
            if hw && hn && hu {
                avg3(buf[i - 1], buf[i - sy], buf[i - sz])
            } else {
                cross()
            }
        }
        IntPred::AvgWu => {
            if hw && hu {
                avg2(buf[i - 1], buf[i - sz])
            } else {
                cross()
            }
        }
        IntPred::Lorenzo2 => {
            if hw && hn {
                buf[i - 1]
                    .wrapping_add(buf[i - sy])
                    .wrapping_sub(buf[i - sy - 1])
            } else {
                in_plane()
            }
        }
        IntPred::Lorenzo3 => {
            if hw && hn && hu {
                buf[i - 1]
                    .wrapping_add(buf[i - sy])
                    .wrapping_add(buf[i - sz])
                    .wrapping_sub(buf[i - sy - 1])
                    .wrapping_sub(buf[i - sz - 1])
                    .wrapping_sub(buf[i - sz - sy])
                    .wrapping_add(buf[i - sz - sy - 1])
            } else {
                cross()
            }
        }
    }
}

/// Folded residuals `fold(v − pred)` of integer-domain prediction.
#[must_use]
pub fn int_forward(vals: &[u32], s: &Shape, p: IntPred, fold: Fold) -> Vec<u32> {
    let mut out = vec![0u32; vals.len()];
    let mut i = 0;
    for z in 0..s.nz {
        for y in 0..s.ny {
            for x in 0..s.nx {
                let pred = predict_int(vals, s, z, y, x, i, p);
                out[i] = fold.fold(vals[i].wrapping_sub(pred) as i32);
                i += 1;
            }
        }
    }
    out
}

/// Inverse of [`int_forward`].
#[must_use]
pub fn int_inverse(res: &[u32], s: &Shape, p: IntPred, fold: Fold) -> Vec<u32> {
    let mut out = vec![0u32; res.len()];
    let mut i = 0;
    for z in 0..s.nz {
        for y in 0..s.ny {
            for x in 0..s.nx {
                let pred = predict_int(&out, s, z, y, x, i, p);
                out[i] = pred.wrapping_add(fold.unfold(res[i]) as u32);
                i += 1;
            }
        }
    }
    out
}

// ####################################################################
// Float domain
// ####################################################################

/// How the residual of a float sample against its float prediction is formed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resid {
    /// ULP distance `fmap(x) − fmap(p)`, folded (fpzip-style).
    Ulp(Fold),
    /// `bits(x) XOR bits(p)` (FPC / Gorilla-style).
    Xor,
    /// Zero-crossing-robust sign/magnitude ULP residual, see
    /// [`crate::bits::smag_residual`].
    Smag,
    /// For chunks whose values are all integers (integer data stored as
    /// float): `x − round(p)` as an integer, zigzag-folded. The pipeline
    /// checks each chunk and falls back to [`Resid::Smag`] where it does
    /// not hold; see [`integer_valued`].
    Int,
}

/// Every value is a finite integer of magnitude at most 2^24 (so exactly an
/// `i32` and back) and none is `-0.0`.
#[must_use]
pub fn integer_valued(bits: &[u32]) -> bool {
    bits.iter().all(|&b| {
        let f = f32::from_bits(b);
        b != 0x8000_0000 && f.is_finite() && f == f.trunc() && f.abs() <= 16_777_216.0
    })
}

/// The common trailing zero bits of integer-valued float bits (see
/// [`integer_valued`]): every value is a multiple of `2^k`. 0 when all are 0.
#[must_use]
pub fn int_trailing_zeros(bits: &[u32]) -> u32 {
    let or = bits.iter().fold(0u32, |a, &b| a | (f32::from_bits(b) as i32) as u32);
    if or == 0 { 0 } else { or.trailing_zeros().min(24) }
}

/// Integer-valued float bits times `2^k` (`k < 0`: divided, exactly, by an
/// arithmetic shift of a multiple of `2^-k`).
#[must_use]
pub fn int_shift(b: u32, k: i32) -> u32 {
    let v = f32::from_bits(b) as i32;
    let r = if k >= 0 { v << k } else { v >> -k };
    (r as f32).to_bits()
}

/// A prediction rounded to the integer grid (0 if it is not finite).
#[inline]
pub(crate) fn round_pred(p: u32) -> i32 {
    let f = f32::from_bits(p);
    if f.is_finite() { f.round().clamp(-16_777_216.0, 16_777_216.0) as i32 } else { 0 }
}

impl Resid {
    /// Short name for reports.
    #[must_use]
    pub fn name(self) -> String {
        match self {
            Self::Ulp(f) => format!("ulp-{}", f.name()),
            Self::Xor => "xor".into(),
            Self::Smag => "smag".into(),
            Self::Int => "int".into(),
        }
    }

    /// The residual of float bits `x` (whose low `tz` bits are zero)
    /// against prediction bits `p`, on `32 − tz`-bit trimmed words.
    #[inline]
    fn forward(self, x: u32, p: u32, tz: u32) -> u32 {
        let w = 32 - tz;
        let xt = trim(x, tz);
        let pt = trim(quantize(p, tz), tz);
        match self {
            Self::Ulp(f) => f.fold(fmap_w(xt, w).wrapping_sub(fmap_w(pt, w)) as i32),
            Self::Xor => xt ^ pt,
            Self::Smag => smag_residual_w(xt, pt, w),
            Self::Int => Fold::Zigzag.fold((f32::from_bits(x) as i32).wrapping_sub(round_pred(p))),
        }
    }

    #[inline]
    fn inverse(self, r: u32, p: u32, tz: u32) -> u32 {
        if self == Self::Int {
            return (round_pred(p).wrapping_add(Fold::Zigzag.unfold(r)) as f32).to_bits();
        }
        let w = 32 - tz;
        let pt = trim(quantize(p, tz), tz);
        let xt = match self {
            Self::Ulp(f) => funmap_w(fmap_w(pt, w).wrapping_add(f.unfold(r) as u32), w),
            Self::Xor => r ^ pt,
            Self::Smag => smag_unresidual_w(r, pt, w),
            Self::Int => unreachable!("handled above"),
        };
        untrim(xt, tz)
    }
}

/// Rounds the magnitude of float bits `p` to a multiple of `2^tz` (the grid
/// of trimmed data), so trimmed residuals carry nothing below it.
#[inline]
pub(crate) fn quantize(p: u32, tz: u32) -> u32 {
    if tz == 0 {
        return p;
    }
    let mask = (1u64 << tz) - 1;
    let m = u64::from(p & 0x7FFF_FFFF);
    let mut q = (m + (1u64 << (tz - 1))) & !mask;
    if q > 0x7FFF_FFFF {
        q = m & !mask;
    }
    (p & 0x8000_0000) | q as u32
}

/// A causal neighbourhood for the fitted linear predictor, as `(dz, dy, dx)`
/// offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Neigh {
    /// `U, UU, UUU`: the previous three slices only (pure cross-axis).
    Z3,
    /// `W, N, NW, NE, WW, NN`: in-plane only (the 2D case).
    P6,
    /// [`Neigh::P6`] plus `NWW, NNW, NNE, NEE, WWW, NNN`: a wider in-plane set.
    P12,
    /// Cross-plane stencil for chunks with few planes (colour channels, a
    /// short `z`): the in-plane [`Neigh::P6`] (or [`Neigh::P12`] when `wide`)
    /// plus, from each of up to `planes` previous planes, the co-located
    /// sample and its four neighbours (its 3×3 block when `wide`). Earlier
    /// planes are fully decoded, so their taps may lie ahead of the sample.
    /// Planes with fewer predecessors fall back to fewer planes, then to the
    /// in-plane set; use it with `-slab1` to fit every plane on its own.
    Chan {
        /// Previous planes used.
        planes: u8,
        /// Wider in-plane and cross-plane sets.
        wide: bool,
    },
    /// `U, UU` plus the four in-plane neighbours of `U` and `W, N, NW, NE`.
    S10,
    /// [`Neigh::S10`] plus `UUU`, `WW, NN`, the diagonal neighbours of `U`
    /// and `UW, UN` of `UU` — 19 taps.
    S19,
    /// [`Neigh::S19`] for chunks of at least four slices, [`Neigh::P6`]
    /// otherwise (single 2D slices, e.g. tilt-series chunks).
    Auto,
    /// Ridge stencil, for tomograms reconstructed from few tilts: a slice
    /// through a tilt-axis-perpendicular plane is a sum of one ridge per
    /// tilt, so a wide causal stencil in that plane can cancel them. Every
    /// sample within ±`width` along the in-plane axis for the previous
    /// `depth` slices and the current line, merged with [`Neigh::S19`].
    /// `yz` uses the y–z plane (tilt axis along x) instead of x–z.
    /// Samples it does not reach fall back to a fitted [`Neigh::S19`].
    Ridge {
        /// Slices back.
        depth: u8,
        /// Half-width along the in-plane axis.
        width: u8,
        /// Use the y–z plane.
        yz: bool,
        /// Keep only a cone of half-width `ceil(0.45·|dz|) + 2` (capped at
        /// `width`) in each earlier slice: every ridge through the sample
        /// runs along a beam direction within ±24° of z, so it stays inside.
        /// (Specific to this tilt range: [`Neigh::Geo`] makes no such assumption.)
        cone: bool,
    },
    /// Chosen per chunk by the encoder, so it assumes nothing about the
    /// acquisition: [`Neigh::Auto`], or a box [`Neigh::Ridge`] of this depth
    /// and width in the x–z or the y–z plane, whichever leaves the least
    /// residual energy on a subsample (a ridge must beat `Auto` by 5%).
    /// The choice is one byte of side information.
    Geo {
        /// Slices back.
        depth: u8,
        /// Half-width along the in-plane axis.
        width: u8,
    },
}

impl Neigh {
    /// The concrete neighbourhood for a chunk shape.
    #[must_use]
    pub fn resolve(self, s: &Shape) -> Self {
        match self {
            Self::Auto | Self::Ridge { .. } if s.nz < 4 => Self::P6,
            Self::Auto => Self::S19,
            other => other,
        }
    }

    /// The offsets.
    #[must_use]
    pub fn offsets(self) -> Vec<(isize, isize, isize)> {
        match self {
            Self::Ridge { depth, width, yz, cone } => {
                let mut o = Self::S19.offsets();
                let (d, w) = (isize::from(depth), isize::from(width));
                let half = |dz: isize| if cone { w.min((45 * dz.abs() + 99) / 100 + 2) } else { w };
                let mut push = |dz: isize, a: isize| {
                    let t = if yz { (dz, a, 0) } else { (dz, 0, a) };
                    if !o.contains(&t) {
                        o.push(t);
                    }
                };
                for dz in -d..=-1 {
                    for a in -half(dz)..=half(dz) {
                        push(dz, a);
                    }
                }
                for a in -half(0)..=-1 {
                    push(0, a);
                }
                o
            }
            Self::Chan { planes, wide } => {
                let mut o = if wide { Self::P12.fixed_offsets().to_vec() } else { Self::P6.fixed_offsets().to_vec() };
                for d in 1..=isize::from(planes) {
                    if wide {
                        for dy in -1..=1 {
                            for dx in -1..=1 {
                                o.push((-d, dy, dx));
                            }
                        }
                    } else {
                        for (dy, dx) in [(0, 0), (0, -1), (0, 1), (-1, 0), (1, 0)] {
                            o.push((-d, dy, dx));
                        }
                    }
                }
                o
            }
            fixed => fixed.fixed_offsets().to_vec(),
        }
    }

    fn fixed_offsets(self) -> &'static [(isize, isize, isize)] {
        match self {
            Self::Auto | Self::Ridge { .. } | Self::Geo { .. } | Self::Chan { .. } => {
                unreachable!("resolve against a shape first")
            }
            Self::Z3 => &[(-1, 0, 0), (-2, 0, 0), (-3, 0, 0)],
            Self::P6 => &[(0, 0, -1), (0, -1, 0), (0, -1, -1), (0, -1, 1), (0, 0, -2), (0, -2, 0)],
            Self::P12 => &[
                (0, 0, -1),
                (0, -1, 0),
                (0, -1, -1),
                (0, -1, 1),
                (0, 0, -2),
                (0, -2, 0),
                (0, -1, -2),
                (0, -2, -1),
                (0, -2, 1),
                (0, -1, 2),
                (0, 0, -3),
                (0, -3, 0),
            ],
            Self::S10 => &[
                (-1, 0, 0),
                (-2, 0, 0),
                (-1, 0, -1),
                (-1, 0, 1),
                (-1, -1, 0),
                (-1, 1, 0),
                (0, 0, -1),
                (0, -1, 0),
                (0, -1, -1),
                (0, -1, 1),
            ],
            Self::S19 => &[
                (-1, 0, 0),
                (-2, 0, 0),
                (-3, 0, 0),
                (-1, 0, -1),
                (-1, 0, 1),
                (-1, -1, 0),
                (-1, 1, 0),
                (-1, -1, -1),
                (-1, -1, 1),
                (-1, 1, -1),
                (-1, 1, 1),
                (-2, 0, -1),
                (-2, -1, 0),
                (0, 0, -1),
                (0, -1, 0),
                (0, -1, -1),
                (0, -1, 1),
                (0, 0, -2),
                (0, -2, 0),
            ],
        }
    }

    /// Short name for reports.
    #[must_use]
    pub fn name(self) -> String {
        match self {
            Self::Z3 => "z3".into(),
            Self::P6 => "p6".into(),
            Self::S10 => "s10".into(),
            Self::S19 => "s19".into(),
            Self::P12 => "p12".into(),
            Self::Chan { planes, wide } => format!("chan{}{planes}", if wide { "w" } else { "" }),
            Self::Auto => "auto".into(),
            Self::Ridge { depth, width, yz, cone } => {
                format!("{}{}{depth}w{width}", if cone { "c" } else { "r" }, if yz { "yz" } else { "xz" })
            }
            Self::Geo { depth, width } => format!("geo{depth}w{width}"),
        }
    }

    /// Smaller neighbourhoods fitted for samples this one does not reach,
    /// tried in order.
    fn fallbacks(self, s: &Shape) -> Vec<Self> {
        match self.resolve(s) {
            Self::Ridge { depth, width, yz, cone } if depth > 8 || width > 6 => {
                let mut chain = Vec::new();
                if depth > 16 {
                    chain.push(Self::Ridge { depth: depth / 2, width: width / 2, yz, cone });
                }
                chain.push(Self::Ridge { depth: depth.min(8), width: width.min(6), yz, cone: false });
                chain.push(Self::S19);
                chain
            }
            Self::Ridge { .. } => vec![Self::S19],
            Self::Chan { planes, wide } => {
                let mut chain: Vec<Self> = (1..planes).rev().map(|p| Self::Chan { planes: p, wide }).collect();
                chain.push(if wide { Self::P12 } else { Self::P6 });
                chain
            }
            _ => Vec::new(),
        }
    }
}

/// A float-domain predictor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatPred {
    /// Previous slice.
    U,
    /// Previous sample in the row.
    W,
    /// `(U + W) / 2`.
    AvgUw,
    /// `U + W − UW` (Lorenzo in the `x–z` plane).
    LorenzoXz,
    /// The LOCO-I / JPEG-LS median edge detector on `W, N, NW` in the plane.
    Med,
    /// Least-squares fitted linear predictor (with intercept) over a
    /// neighbourhood, one coefficient set per `slab` slices (0 = per chunk).
    Lsq(Neigh, usize),
}

impl FloatPred {
    /// Short name for reports.
    #[must_use]
    pub fn name(self) -> String {
        match self {
            Self::U => "fU".into(),
            Self::W => "fW".into(),
            Self::AvgUw => "favgUW".into(),
            Self::LorenzoXz => "florenzoXZ".into(),
            Self::Med => "fMED".into(),
            Self::Lsq(n, 0) => format!("lsq-{}", n.name()),
            Self::Lsq(n, slab) => format!("lsq-{}-slab{slab}", n.name()),
        }
    }
}

#[inline]
pub(crate) fn fval(bits: u32) -> f64 {
    let v = f32::from_bits(bits);
    if v.is_finite() { f64::from(v) } else { 0.0 }
}

#[inline]
fn to_pred_bits(p: f64) -> u32 {
    let p = p as f32;
    if p.is_finite() { p.to_bits() } else { 0 }
}

/// Whether any slice of a slab ending at `z1` lies deep enough in the chunk
/// for the stencil (its samples can be interior).
#[inline]
fn reaches(reach: &Reach, z1: usize) -> bool {
    z1 > reach.dz
}

/// Fitted coefficients for one slab: intercept, then one tap per offset.
#[derive(Debug, Clone, PartialEq)]
struct Coeffs {
    intercept: f64,
    taps: Vec<f64>,
}

impl Coeffs {
    /// Placeholder for a slab the stencil cannot reach (never applied).
    fn unused(ntaps: usize) -> Self {
        Self { intercept: 0.0, taps: vec![0.0; ntaps] }
    }

    fn to_bytes(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.intercept.to_le_bytes());
        for &t in &self.taps {
            out.extend_from_slice(&(t as f32).to_le_bytes());
        }
    }

    fn from_bytes(bytes: &[u8], ntaps: usize) -> (Self, usize) {
        let intercept = f64::from_le_bytes(bytes[0..8].try_into().unwrap());
        let taps = (0..ntaps)
            .map(|k| {
                let o = 8 + 4 * k;
                f64::from(f32::from_le_bytes(bytes[o..o + 4].try_into().unwrap()))
            })
            .collect();
        (Self { intercept, taps }, 8 + 4 * ntaps)
    }

    /// Rounds the taps to what [`Coeffs::to_bytes`] stores, so encoder and
    /// decoder predict with identical values.
    fn quantized(mut self) -> Self {
        for t in &mut self.taps {
            *t = f64::from(*t as f32);
        }
        self
    }
}

/// Solves the symmetric positive (semi)definite system `a x = b` by Cholesky
/// with a small ridge; returns zeros when it is singular.
fn solve_spd(a: &mut [f64], b: &[f64], n: usize) -> Vec<f64> {
    let trace: f64 = (0..n).map(|i| a[i * n + i]).sum();
    let ridge = 1e-9 * trace / n as f64 + 1e-300;
    for i in 0..n {
        a[i * n + i] += ridge;
    }
    let mut l = vec![0.0f64; n * n];
    for i in 0..n {
        for j in 0..=i {
            let mut sum = a[i * n + j];
            for k in 0..j {
                sum -= l[i * n + k] * l[j * n + k];
            }
            if i == j {
                if sum <= 0.0 {
                    return vec![0.0; n];
                }
                l[i * n + i] = sum.sqrt();
            } else {
                l[i * n + j] = sum / l[j * n + j];
            }
        }
    }
    let mut y = vec![0.0f64; n];
    for i in 0..n {
        let mut sum = b[i];
        for k in 0..i {
            sum -= l[i * n + k] * y[k];
        }
        y[i] = sum / l[i * n + i];
    }
    let mut x = vec![0.0f64; n];
    for i in (0..n).rev() {
        let mut sum = y[i];
        for k in i + 1..n {
            sum -= l[k * n + i] * x[k];
        }
        x[i] = sum / l[i * n + i];
    }
    x
}

/// Geometry of a neighbourhood: how far it reaches, so interior samples
/// (every tap inside the chunk) can be told apart cheaply.
struct Reach {
    offs: Vec<isize>,
    dz: usize,
    dy_neg: usize,
    dy_pos: usize,
    dx_neg: usize,
    dx_pos: usize,
}

impl Reach {
    fn new(n: Neigh, s: &Shape) -> Self {
        let o = n.resolve(s).offsets();
        let (sy, sz) = (s.sy() as isize, s.sz() as isize);
        Self {
            offs: o.iter().map(|&(dz, dy, dx)| dz * sz + dy * sy + dx).collect(),
            dz: o.iter().map(|o| (-o.0) as usize).max().unwrap_or(0),
            dy_neg: o.iter().map(|o| (-o.1).max(0) as usize).max().unwrap_or(0),
            dy_pos: o.iter().map(|o| o.1.max(0) as usize).max().unwrap_or(0),
            dx_neg: o.iter().map(|o| (-o.2).max(0) as usize).max().unwrap_or(0),
            dx_pos: o.iter().map(|o| o.2.max(0) as usize).max().unwrap_or(0),
        }
    }

    #[inline]
    fn interior(&self, s: &Shape, z: usize, y: usize, x: usize) -> bool {
        z >= self.dz
            && y >= self.dy_neg
            && y + self.dy_pos < s.ny
            && x >= self.dx_neg
            && x + self.dx_pos < s.nx
    }
}

const FIT_BATCH: usize = 64;

/// Adds one batch of equations (column-major `cols`) to the lower triangle
/// of the normal equations.
fn accumulate(cols: &[f64], tgt: &[f64], n: usize, ata: &mut [f64], atb: &mut [f64]) {
    for a in 0..n {
        let ca = &cols[a * FIT_BATCH..(a + 1) * FIT_BATCH];
        atb[a] += dot(ca, tgt);
        for b in 0..=a {
            ata[a * n + b] += dot(ca, &cols[b * FIT_BATCH..(b + 1) * FIT_BATCH]);
        }
    }
}

/// Dot product with independent accumulators so it vectorises.
#[inline]
fn dot(a: &[f64], b: &[f64]) -> f64 {
    let mut acc = [0.0f64; 8];
    for (x, y) in a.chunks_exact(8).zip(b.chunks_exact(8)) {
        for j in 0..8 {
            acc[j] += x[j] * y[j];
        }
    }
    acc.iter().sum()
}

/// Fits one coefficient set over slices `z0..z1` (interior samples only,
/// subsampled to at most ~2M equations) on standardised values.
fn fit(vals: &[u32], s: &Shape, reach: &Reach, z0: usize, z1: usize) -> Coeffs {
    let n = reach.offs.len() + 1;
    // Wide stencils cost n² per equation: cap the equations at ~600 per tap.
    let cap = if n <= 40 { 2_000_000 } else { (600 * n).clamp(300_000, 2_000_000) };
    fit_gated(vals, s, reach, reach, z0, z1, cap).0
}

/// [`fit`] over the samples interior to `gate` (at least as far-reaching as
/// `reach`), with at most about `cap` equations; also returns the mean
/// squared residual on those equations, in standardised units.
#[allow(clippy::too_many_arguments)]
/// The smallest stride ≥ `step` that shares no factor with the row length, so
/// a strided subsample visits every column. (A stride of 2 × 118 on a
/// 118-wide chunk sampled one column only: found by experiment E9.)
fn coprime_step(step: usize, nx: usize) -> usize {
    fn gcd(a: usize, b: usize) -> usize {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    let mut s = step.max(1);
    while s > 1 && nx > 1 && gcd(s, nx) != 1 {
        s += 1;
    }
    s
}

fn fit_gated(vals: &[u32], s: &Shape, reach: &Reach, gate: &Reach, z0: usize, z1: usize, cap: usize) -> (Coeffs, f64) {
    let k = reach.offs.len();
    let n = k + 1;
    let total = (z1 - z0) * s.ny * s.nx;
    let step = coprime_step((total / cap.max(1)).max(1), s.nx);
    let mut yy = 0.0f64;
    let mut eqs = 0usize;
    // Mean / scale for conditioning.
    let mut sum = 0.0f64;
    let mut sum2 = 0.0f64;
    let mut cnt = 0usize;
    for i in (z0 * s.sz()..z1 * s.sz()).step_by(step.max(7)) {
        let v = fval(vals[i]);
        sum += v;
        sum2 += v * v;
        cnt += 1;
    }
    let mean = if cnt > 0 { sum / cnt as f64 } else { 0.0 };
    let var = if cnt > 0 { sum2 / cnt as f64 - mean * mean } else { 0.0 };
    let scale = if var > 0.0 { 1.0 / var.sqrt() } else { 1.0 };
    let mut ata = vec![0.0f64; n * n];
    let mut atb = vec![0.0f64; n];
    // Rows are gathered FIT_BATCH at a time, column-major, so the n² update
    // runs over short contiguous dot products instead of streaming the whole
    // matrix per equation.
    let mut cols = vec![0.0f64; n * FIT_BATCH];
    let mut tgt = vec![0.0f64; FIT_BATCH];
    let mut filled = 0usize;
    let mut idx = 0usize;
    for z in z0..z1 {
        for y in 0..s.ny {
            for x in 0..s.nx {
                idx += 1;
                if idx % step != 0 || !gate.interior(s, z, y, x) {
                    continue;
                }
                let i = (z * s.ny + y) * s.nx + x;
                cols[filled] = 1.0;
                for (t, &o) in reach.offs.iter().enumerate() {
                    cols[(t + 1) * FIT_BATCH + filled] = (fval(vals[(i as isize + o) as usize]) - mean) * scale;
                }
                tgt[filled] = (fval(vals[i]) - mean) * scale;
                yy += tgt[filled] * tgt[filled];
                eqs += 1;
                filled += 1;
                if filled == FIT_BATCH {
                    accumulate(&cols, &tgt, n, &mut ata, &mut atb);
                    filled = 0;
                }
            }
        }
    }
    if filled > 0 {
        for a in 0..n {
            cols[a * FIT_BATCH + filled..(a + 1) * FIT_BATCH].fill(0.0);
        }
        tgt[filled..].fill(0.0);
        accumulate(&cols, &tgt, n, &mut ata, &mut atb);
    }
    for a in 0..n {
        for b in 0..a {
            ata[b * n + a] = ata[a * n + b];
        }
    }
    let sol = solve_spd(&mut ata, &atb, n);
    // Standardised model: (v - m) s = c0 + Σ c_k (v_k - m) s
    //   => v = m + c0 / s + Σ c_k (v_k - m)
    let taps: Vec<f64> = sol[1..].to_vec();
    let tap_sum: f64 = taps.iter().map(|&t| f64::from(t as f32)).sum();
    let intercept = mean + sol[0] / scale - mean * tap_sum;
    let sse = yy - sol.iter().zip(&atb).map(|(c, b)| c * b).sum::<f64>();
    let mse = if eqs > 0 { sse.max(0.0) / eqs as f64 } else { f64::INFINITY };
    (Coeffs { intercept, taps }.quantized(), mse)
}

/// The [`Neigh::Geo`] candidates, in side-information order.
fn geo_candidates(depth: u8, width: u8) -> [Neigh; 3] {
    [
        Neigh::Auto,
        Neigh::Ridge { depth, width, yz: false, cone: false },
        Neigh::Ridge { depth, width, yz: true, cone: false },
    ]
}

/// The encoder's [`Neigh::Geo`] choice for this chunk (an index into
/// [`geo_candidates`]): each candidate fitted on the same subsample of the
/// samples all of them reach.
fn choose_geo(vals: &[u32], s: &Shape, depth: u8, width: u8) -> u8 {
    if s.nz < 4 {
        return 0;
    }
    let cands = geo_candidates(depth, width);
    let reaches: Vec<Reach> = cands.iter().map(|&c| Reach::new(c, s)).collect();
    let gate = Reach {
        offs: Vec::new(),
        dz: reaches.iter().map(|r| r.dz).max().unwrap_or(0),
        dy_neg: reaches.iter().map(|r| r.dy_neg).max().unwrap_or(0),
        dy_pos: reaches.iter().map(|r| r.dy_pos).max().unwrap_or(0),
        dx_neg: reaches.iter().map(|r| r.dx_neg).max().unwrap_or(0),
        dx_pos: reaches.iter().map(|r| r.dx_pos).max().unwrap_or(0),
    };
    let inner = (s.nz.saturating_sub(gate.dz))
        * s.ny.saturating_sub(gate.dy_neg + gate.dy_pos)
        * s.nx.saturating_sub(gate.dx_neg + gate.dx_pos);
    // Too little shared interior to judge (or to be worth a wide stencil).
    if inner < 50 * reaches.iter().map(|r| r.offs.len()).max().unwrap_or(1) {
        return 0;
    }
    let mse: Vec<f64> = reaches.iter().map(|r| fit_gated(vals, s, r, &gate, 0, s.nz, 60 * (r.offs.len() + 1)).1).collect();
    let (best, &best_mse) = mse.iter().enumerate().skip(1).min_by(|a, b| a.1.total_cmp(b.1)).unwrap();
    if best_mse < 0.95 * mse[0] { best as u8 } else { 0 }
}

/// Single-neighbour fallback for samples whose taps leave the chunk.
#[inline]
fn fallback(buf: &[u32], s: &Shape, z: usize, y: usize, x: usize, i: usize) -> f64 {
    if z > 0 {
        fval(buf[i - s.sz()])
    } else if x > 0 {
        fval(buf[i - 1])
    } else if y > 0 {
        fval(buf[i - s.sy()])
    } else {
        0.0
    }
}

#[inline]
fn predict_fixed(buf: &[u32], s: &Shape, z: usize, y: usize, x: usize, i: usize, p: FloatPred) -> f64 {
    let (hw, hu) = (x > 0, z > 0);
    match p {
        FloatPred::U => fallback(buf, s, z, y, x, i),
        FloatPred::W => {
            if hw {
                fval(buf[i - 1])
            } else {
                fallback(buf, s, z, y, x, i)
            }
        }
        FloatPred::AvgUw => {
            if hw && hu {
                0.5 * (fval(buf[i - 1]) + fval(buf[i - s.sz()]))
            } else {
                fallback(buf, s, z, y, x, i)
            }
        }
        FloatPred::Med => {
            if hw && y > 0 {
                let (w, n, nw) = (fval(buf[i - 1]), fval(buf[i - s.sy()]), fval(buf[i - s.sy() - 1]));
                if nw >= w.max(n) {
                    w.min(n)
                } else if nw <= w.min(n) {
                    w.max(n)
                } else {
                    w + n - nw
                }
            } else if hw {
                fval(buf[i - 1])
            } else if y > 0 {
                fval(buf[i - s.sy()])
            } else {
                fallback(buf, s, z, y, x, i)
            }
        }
        FloatPred::LorenzoXz => {
            if hw && hu {
                fval(buf[i - 1]) + fval(buf[i - s.sz()]) - fval(buf[i - s.sz() - 1])
            } else {
                fallback(buf, s, z, y, x, i)
            }
        }
        FloatPred::Lsq(..) => unreachable!("fitted predictors go through predict_lsq"),
    }
}

#[inline]
fn apply(buf: &[u32], reach: &Reach, c: &Coeffs, i: usize) -> f64 {
    let mut acc = c.intercept;
    for (t, &o) in reach.offs.iter().enumerate() {
        acc += c.taps[t] * fval(buf[(i as isize + o) as usize]);
    }
    acc
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn predict_lsq(
    buf: &[u32],
    s: &Shape,
    reach: &Reach,
    c: &Coeffs,
    chain: &[(Reach, Vec<Coeffs>)],
    k: usize,
    z: usize,
    y: usize,
    x: usize,
    i: usize,
) -> f64 {
    if reach.interior(s, z, y, x) {
        apply(buf, reach, c, i)
    } else if let Some((r2, c2)) = chain.iter().find(|(r2, _)| r2.interior(s, z, y, x)) {
        apply(buf, r2, &c2[k], i)
    } else {
        fallback(buf, s, z, y, x, i)
    }
}

fn slabs(s: &Shape, slab: usize) -> Vec<(usize, usize)> {
    let slab = if slab == 0 { s.nz } else { slab };
    (0..s.nz).step_by(slab).map(|z0| (z0, (z0 + slab).min(s.nz))).collect()
}

/// A ready-to-use float predictor: the kind plus, for fitted kinds, the
/// coefficient set of every slab.
pub struct Predictor {
    kind: FloatPred,
    reach: Option<Reach>,
    coeffs: Vec<Coeffs>,
    chain: Vec<(Reach, Vec<Coeffs>)>,
    slab_of_z: Vec<usize>,
}

impl Predictor {
    fn slab_index(kind: FloatPred, s: &Shape) -> Vec<usize> {
        let slab = match kind {
            FloatPred::Lsq(_, slab) => slab,
            _ => 0,
        };
        let mut v = vec![0usize; s.nz];
        for (k, (z0, z1)) in slabs(s, slab).into_iter().enumerate() {
            for e in &mut v[z0..z1] {
                *e = k;
            }
        }
        v
    }

    /// Fits the predictor to `vals` (the encoder side); returns it with the
    /// side information the decoder needs.
    #[must_use]
    pub fn fit(kind: FloatPred, vals: &[u32], s: &Shape) -> (Self, Vec<u8>) {
        let mut side = Vec::new();
        // A slab whose last slice lies less than the stencil's depth into the
        // chunk never uses that stencil: no coefficients are fitted or stored
        // for it (the decoder applies the same rule).
        let fit_all = |reach: &Reach, slab: usize, side: &mut Vec<u8>| -> Vec<Coeffs> {
            slabs(s, slab)
                .into_iter()
                .map(|(z0, z1)| {
                    if reaches(reach, z1) {
                        let c = fit(vals, s, reach, z0, z1);
                        c.to_bytes(side);
                        c
                    } else {
                        Coeffs::unused(reach.offs.len())
                    }
                })
                .collect()
        };
        let (reach, coeffs, chain) = match kind {
            FloatPred::Lsq(neigh, slab) => {
                let neigh = match neigh {
                    Neigh::Geo { depth, width } => {
                        let c = choose_geo(vals, s, depth, width);
                        side.push(c);
                        geo_candidates(depth, width)[usize::from(c)]
                    }
                    n => n,
                };
                let reach = Reach::new(neigh, s);
                let coeffs = fit_all(&reach, slab, &mut side);
                let chain = neigh
                    .fallbacks(s)
                    .into_iter()
                    .map(|n2| {
                        let r2 = Reach::new(n2, s);
                        let c2 = fit_all(&r2, slab, &mut side);
                        (r2, c2)
                    })
                    .collect();
                (Some(reach), coeffs, chain)
            }
            _ => (None, Vec::new(), Vec::new()),
        };
        let slab_of_z = Self::slab_index(kind, s);
        (Self { kind, reach, coeffs, chain, slab_of_z }, side)
    }

    /// Rebuilds the predictor from side information (the decoder side).
    #[must_use]
    pub fn from_side(kind: FloatPred, side: &[u8], s: &Shape) -> Self {
        // A per-chunk neighbourhood choice comes first.
        let mut off = usize::from(matches!(kind, FloatPred::Lsq(Neigh::Geo { .. }, _)));
        let mut read_all = |reach: &Reach, slab: usize| -> Vec<Coeffs> {
            slabs(s, slab)
                .into_iter()
                .map(|(_, z1)| {
                    if reaches(reach, z1) {
                        let (c, used) = Coeffs::from_bytes(&side[off..], reach.offs.len());
                        off += used;
                        c
                    } else {
                        Coeffs::unused(reach.offs.len())
                    }
                })
                .collect()
        };
        let (reach, coeffs, chain) = match kind {
            FloatPred::Lsq(neigh, slab) => {
                let neigh = match neigh {
                    Neigh::Geo { depth, width } => {
                        geo_candidates(depth, width)[usize::from(side[0])]
                    }
                    n => n,
                };
                let reach = Reach::new(neigh, s);
                let coeffs = read_all(&reach, slab);
                let chain = neigh
                    .fallbacks(s)
                    .into_iter()
                    .map(|n2| {
                        let r2 = Reach::new(n2, s);
                        let c2 = read_all(&r2, slab);
                        (r2, c2)
                    })
                    .collect();
                (Some(reach), coeffs, chain)
            }
            _ => (None, Vec::new(), Vec::new()),
        };
        let slab_of_z = Self::slab_index(kind, s);
        Self { kind, reach, coeffs, chain, slab_of_z }
    }

    /// The prediction bits for sample `(z, y, x)` (flat index `i`) from the
    /// causal samples of `buf`.
    #[inline]
    #[must_use]
    pub fn predict(&self, buf: &[u32], s: &Shape, z: usize, y: usize, x: usize, i: usize) -> u32 {
        let p = match (&self.reach, self.kind) {
            (Some(reach), _) => {
                let k = self.slab_of_z[z];
                predict_lsq(buf, s, reach, &self.coeffs[k], &self.chain, k, z, y, x, i)
            }
            (None, kind) => predict_fixed(buf, s, z, y, x, i, kind),
        };
        to_pred_bits(p)
    }
}

/// Residuals of float-domain prediction, plus the side information (fitted
/// coefficients) the decoder needs. `tz` low bits of every sample are known
/// zero (see [`crate::bits::common_trailing_zeros`]) and are not coded.
#[must_use]
pub fn float_forward(vals: &[u32], s: &Shape, p: FloatPred, r: Resid, tz: u32) -> (Vec<u32>, Vec<u8>) {
    let (pred, side) = Predictor::fit(p, vals, s);
    let mut out = vec![0u32; vals.len()];
    let mut i = 0;
    for z in 0..s.nz {
        for y in 0..s.ny {
            for x in 0..s.nx {
                out[i] = r.forward(vals[i], pred.predict(vals, s, z, y, x, i), tz);
                i += 1;
            }
        }
    }
    (out, side)
}

/// Inverse of [`float_forward`].
#[must_use]
pub fn float_inverse(res: &[u32], side: &[u8], s: &Shape, p: FloatPred, r: Resid, tz: u32) -> Vec<u32> {
    let pred = Predictor::from_side(p, side, s);
    let mut out = vec![0u32; res.len()];
    let mut i = 0;
    for z in 0..s.nz {
        for y in 0..s.ny {
            for x in 0..s.nx {
                let pb = pred.predict(&out, s, z, y, x, i);
                out[i] = r.inverse(res[i], pb, tz);
                i += 1;
            }
        }
    }
    out
}

/// Experiment E9: the fitted predictor restructured for speed (lab only).
#[path = "e9.rs"]
pub mod e9;
