//! Experiment E9 of the 2026-12-22 codec plan: can the deep stencils run at
//! the speed budget?
//!
//! The same fitted linear predictor as [`super::Predictor`] (same stencils,
//! same edge chain, same residual folds), restructured three ways:
//!
//! - **Row FIR.** Taps in earlier slices and earlier rows are summed for a
//!   whole row at once, vectorised across `x`; only taps on the current row
//!   (west of the sample) stay serial in the decoder. Per sample the sum runs
//!   in one fixed order (intercept, row taps by offset, then current-row taps
//!   from the farthest west to `W`), so encoder and decoder agree bit for bit
//!   and the decoder's dependency on the previous sample is one multiply-add.
//! - **Lag fit.** The encoder's normal equations built from a table of
//!   autocorrelations, one dot product per tap-to-tap offset and sampled row,
//!   instead of one product per tap pair per sample. Encoder only: the decoder
//!   applies the stored taps, so the approximation cannot break exactness.
//! - **Traversal order.** The chunk transposed so the deep stencil's plane is
//!   the 2D plane walked row by row: its deep taps become the rows just above
//!   the sample, a sliding window of a few KiB instead of rows of many slices.

#![allow(unsafe_code)] // lab only: the explicit AVX2 FIR

use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::{Add, AddAssign, Mul};
use std::time::Instant;

use super::{Coeffs, FloatPred, Neigh, Predictor, Reach, Resid, choose_geo, dot, fallback, fit, fit_gated, fval, geo_candidates, solve_spd, to_pred_bits};
use crate::Shape;

#[path = "e9_gram.rs"]
pub mod gram;
#[path = "e9_blocked.rs"]
mod blocked;
#[path = "e9_multi.rs"]
mod multi;
#[path = "e9_wave.rs"]
mod wave;

/// A causal offset `(dz, dy, dx)` in the traversal's own axes.
pub type Off = (isize, isize, isize);

/// Arithmetic of the fast predictor's sums.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arith {
    /// float32 without FMA (the plan's spec arithmetic).
    F32,
    /// float64 (the lab's arithmetic).
    F64,
}

/// How the encoder fits the taps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitHow {
    /// The lab's normal equations, one row per sampled sample: `None` = the
    /// lab's cap (600 equations per unknown, 0.3–2 M), `Some(k)` = `k` per
    /// unknown.
    Direct(Option<usize>),
    /// Normal equations from autocorrelations over contiguous blocks.
    Lag,
    /// The fast sampled fit (`e9_gram.rs`): about `k` equations per unknown of
    /// the box, in runs of `run` consecutive samples.
    Gram {
        /// Equations per unknown.
        k: usize,
        /// Consecutive samples per sampled position.
        run: usize,
        /// How runs of equations are weighted.
        weight: gram::Weight,
        /// One Gram matrix (the box's) for the whole chain; else one per
        /// stencil, with at least 4096 equations.
        shared: bool,
        /// Make the choice with this fit too, and reuse the chosen box's
        /// matrix (demonstration; the choice is another agent's part).
        choice: bool,
    },
}

/// Traversal order: the chunk is transposed to it before prediction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// The stored order: slices, rows, samples.
    Zyx,
    /// `y` outermost: each `x–z` plane is walked as one 2D image (rows = `z`).
    Yzx,
    /// `x` outermost: each `y–z` plane is walked as one 2D image (rows = `z`).
    Xzy,
    /// `x` and `y` swapped inside each slice: a test order, which turns data
    /// with its tilt axis along `y` into data with its tilt axis along `x`.
    Zxy,
}

/// Which stencil.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sten {
    /// The lab's 19-neighbour stencil.
    S19,
    /// The six in-plane neighbours.
    P6,
    /// `auto<D>w<W>`: [`Sten::Geo`] for chunks of at least four slices, else
    /// [`Sten::P6`].
    Auto(u8, u8),
    /// Per-chunk choice of S19, a box in `x–z` or a box in `y–z` (the lab's `geo`).
    Geo(u8, u8),
    /// The lab's ridge box in `x–z` (`yz = false`) or `y–z`.
    Ridge(u8, u8, bool),
    /// S19 plus a box in the traversal's own 2D plane: `depth` rows above,
    /// ±`width`, and the current row to the west.
    Plane(u8, u8),
    /// A sparse stencil: the taps that matter most of a [`sparse_pool`],
    /// picked and refitted per chunk (see [`sparse_fit`]).
    Sparse(SparseSpec),
}

/// Parameters of [`Sten::Sparse`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SparseSpec {
    /// Taps kept in the primary stencil.
    pub keep: u16,
    /// Pool: planes back.
    pub depth: u8,
    /// Pool: half-width along the in-plane axis.
    pub width: u8,
    /// Equations per unknown of the refit on the kept taps.
    pub refit: u16,
    /// Also a sparse stencil within 3 slices and ±2 for the chunk's edges
    /// (`sn`), before `S19`.
    pub near: bool,
}

/// One E9 variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Variant {
    /// `None`: the lab's own predictor (scalar, f64), as a baseline.
    pub fast: Option<(Arith, FitHow)>,
    /// The stencil.
    pub sten: Sten,
    /// Traversal order.
    pub order: Order,
    /// Reuse the choice and taps fitted on an earlier chunk of the same
    /// array when there is one (fit once per array).
    pub reuse: bool,
    /// Sparse stencils: reuse only the orientation and the tap mask of an
    /// earlier chunk of the same array, and refit the taps on every chunk.
    pub reuse_mask: bool,
    /// `:fir<R>`: the encoder's blocked row sums, `R` output rows at a time
    /// (see `e9_blocked.rs`); 0 = the plain row FIR.
    pub fir: usize,
    /// `:w`: the wavefront decoder (`e9_wave.rs`), eight rows at a time.
    pub wave: bool,
    /// `:v<R>`: the decoder that takes `R` slices at a time (`e9_multi.rs`), then `w`.
    pub multi: usize,
    /// `:i<R>`: earlier slices as 16-bit integers (`e9_multi.rs`), `R` at a time.
    /// Changes the words. Chunks it does not take fall back to float32.
    pub int: usize,
    /// The fast choice ([`choose_fast`]) instead of fitting all three stencils.
    pub quick: bool,
    /// `Some`: the restructured encoder pass, see [`forward_passes`].
    pub passes: Option<Passes>,
}

/// Knobs of the restructured encoder pass (`p[b<rows>][o][n][c]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Passes {
    /// Rows of `y` per band, walked through all slices before the next band
    /// (0: plain storage order).
    pub band: usize,
    /// `o`: write into one output buffer kept across repeats (a codec with a
    /// scratch buffer per thread) instead of a fresh allocation.
    pub reuse_out: bool,
    /// Not `n`: widen short row segments to whole vectors.
    pub widen: bool,
    /// `c`: always sum over a cleaned copy (ablation).
    pub copy: bool,
}

impl Passes {
    /// Default `y` band.
    const BAND: usize = 0;

    fn parse(spec: &str) -> Option<Self> {
        let mut r = spec.strip_prefix('p')?;
        let mut p = Self { band: Self::BAND, reuse_out: false, widen: true, copy: false };
        while let Some(c) = r.chars().next() {
            r = &r[1..];
            match c {
                'o' => p.reuse_out = true,
                'n' => p.widen = false,
                'c' => p.copy = true,
                'b' => {
                    let e = r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len());
                    p.band = r[..e].parse().ok()?;
                    r = &r[e..];
                }
                _ => return None,
            }
        }
        Some(p)
    }
}

impl Variant {
    /// Parses `base:<sten>`, or `<f32|f64><d[K]|l>:<sten>[:<order>]` (`dK`: a
    /// direct fit with K equations per unknown; `f32g<K>[x<R>][w<N>][s][c]`: the
    /// fast sampled fit, see [`FitHow::Gram`]; then `q`: the fast choice, `r`:
    /// reuse per array) with
    /// `<sten>` one of `s19`, `geo<D>w<W>`, `rxz<D>w<W>`, `ryz<D>w<W>`,
    /// `pbox<D>w<W>` and `<order>` one of `zyx`, `yzx`, `xzy`, `zxy`.
    ///
    /// # Errors
    /// On an unknown name.
    pub fn parse(spec: &str) -> anyhow::Result<Self> {
        let mut parts = spec.split(':');
        let imp0 = parts.next().unwrap_or("");
        let (imp0, reuse_mask) = match imp0.strip_suffix('m') {
            Some(i) => (i, true),
            None => (imp0, false),
        };
        let (imp, reuse) = match imp0.strip_suffix('r') {
            Some(i) if imp0 != "base" => (i, true),
            _ => (imp0, false),
        };
        let (imp, quick) = match imp.strip_suffix('q') {
            Some(i) => (i, true),
            None => (imp, false),
        };
        let sten = parts.next().ok_or_else(|| anyhow::anyhow!("{spec}: no stencil"))?;
        let (mut order, mut fir, mut passes, mut wave, mut multi, mut int) = (Order::Zyx, 0, None, false, 0, 0);
        for p in parts {
            match p {
                "zyx" => order = Order::Zyx,
                "yzx" => order = Order::Yzx,
                "xzy" => order = Order::Xzy,
                "zxy" => order = Order::Zxy,
                "w" => wave = true,
                "i1" | "i2" | "i3" | "i4" => (int, wave, multi) = (usize::from(p.as_bytes()[1] - b'0'), true, 3),
                "v1" | "v2" | "v3" | "v4" => (wave, multi) = (true, usize::from(p.as_bytes()[1] - b'0')),
                "fir1" | "fir2" | "fir3" | "fir4" => fir = usize::from(p.as_bytes()[3] - b'0'),
                o => match Passes::parse(o) {
                    Some(p) => passes = Some(p),
                    None => anyhow::bail!("{spec}: unknown order or suffix {o}"),
                },
            }
        }
        let fast = match imp {
            "base" => None,
            i if i.starts_with("f32g") => {
                // f32g<K>[x<R>][w<N>][s][c]
                let r = &i[4..];
                let (r, choice) = r.strip_suffix('c').map_or((r, false), |r| (r, true));
                let (r, shared) = r.strip_suffix('s').map_or((r, false), |r| (r, true));
                let (r, weight) = match r.split_once('w') {
                    Some((r, n)) => (r, gram::Weight::Miss(n.parse()?)),
                    None => (r, gram::Weight::Equal),
                };
                let (k, run) = r.split_once('x').unwrap_or((r, "16"));
                let (k, run) = (k.parse()?, run.parse::<usize>()?);
                anyhow::ensure!(matches!(run, 1 | 2 | 4 | 8 | 16 | 32 | 64 | 128 | 256), "{spec}: run must be a power of two up to 256");
                Some((Arith::F32, FitHow::Gram { k, run, weight, shared: shared || choice, choice }))
            }
            "f32l" => Some((Arith::F32, FitHow::Lag)),
            "f64l" => Some((Arith::F64, FitHow::Lag)),
            i => {
                let (a, rest) = if let Some(r) = i.strip_prefix("f32d") {
                    (Arith::F32, r)
                } else if let Some(r) = i.strip_prefix("f64d") {
                    (Arith::F64, r)
                } else {
                    anyhow::bail!("{spec}: unknown implementation {i}")
                };
                let k = if rest.is_empty() { None } else { Some(rest.parse::<usize>()?) };
                Some((a, FitHow::Direct(k)))
            }
        };
        let dw = |r: &str| -> anyhow::Result<(u8, u8)> {
            let (d, w) = r.split_once('w').ok_or_else(|| anyhow::anyhow!("{spec}: <D>w<W>"))?;
            Ok((d.parse()?, w.parse()?))
        };
        let sten = if sten == "s19" {
            Sten::S19
        } else if sten == "p6" {
            Sten::P6
        } else if let Some(r) = sten.strip_prefix("auto") {
            let (d, w) = dw(r)?;
            Sten::Auto(d, w)
        } else if let Some(r) = sten.strip_prefix("geo") {
            let (d, w) = dw(r)?;
            Sten::Geo(d, w)
        } else if let Some(r) = sten.strip_prefix("rxz") {
            let (d, w) = dw(r)?;
            Sten::Ridge(d, w, false)
        } else if let Some(r) = sten.strip_prefix("ryz") {
            let (d, w) = dw(r)?;
            Sten::Ridge(d, w, true)
        } else if let Some(r) = sten.strip_prefix("pbox") {
            let (d, w) = dw(r)?;
            Sten::Plane(d, w)
        } else if let Some((r, near)) = sten.strip_prefix("sp").map(|r| (r, false)).or_else(|| sten.strip_prefix("sn").map(|r| (r, true))) {
            let (keep, r) = r.split_once('d').ok_or_else(|| anyhow::anyhow!("{spec}: sp<K>d<D>w<W>[f<R>]"))?;
            let (r, refit) = r.split_once('f').unwrap_or((r, "100"));
            let (depth, width) = dw(r)?;
            Sten::Sparse(SparseSpec { keep: keep.parse()?, depth, width, refit: refit.parse()?, near })
        } else {
            anyhow::bail!("{spec}: unknown stencil {sten}")
        };
        if matches!(sten, Sten::Sparse(_)) && (reuse || !matches!(fast, Some((_, FitHow::Direct(Some(_)) | FitHow::Gram { .. })))) {
            anyhow::bail!("{spec}: a sparse stencil needs dK or gK (selection equations per unknown) and takes m, not r");
        }
        if fast.is_none() && (order != Order::Zyx || matches!(sten, Sten::Plane(..) | Sten::Sparse(_))) {
            anyhow::bail!("{spec}: the baseline runs the lab's own stencils in stored order");
        }
        if fir > 0 && !matches!(fast, Some((Arith::F32, _))) {
            anyhow::bail!("{spec}: blocked row sums are float32 only");
        }
        Ok(Self { fast, sten, order, reuse, reuse_mask, wave, multi, int, fir, quick, passes })
    }
}

/// A fitted chain (geo choice, coefficient sets), opaque.
#[derive(Debug, Clone)]
pub struct Fitted(usize, Vec<Coeffs>, Vec<Vec<Off>>, Option<multi::Scale>);

/// Timings (ms) and output of one variant on one chunk.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    /// Transposing to the traversal order and back.
    pub transpose_ms: f64,
    /// The per-chunk stencil choice (geo only).
    pub choose_ms: f64,
    /// Building the lag set (a constant of the configuration; a codec would
    /// compute it once per array).
    pub lagset_ms: f64,
    /// Fitting every stencil of the chain.
    pub fit_ms: f64,
    /// Of `fit_ms`: picking the taps of a sparse stencil.
    pub select_ms: f64,
    /// Prediction and residual fold.
    pub enc_ms: f64,
    /// Inverse: prediction from decoded samples and unfold.
    pub dec_ms: f64,
    /// Residual words, in traversal order.
    pub words: Vec<u32>,
    /// Side information bytes (choice byte, coefficient sets).
    pub side_bytes: usize,
    /// Taps of the chosen primary stencil.
    pub taps: usize,
    /// The geo choice: 0 = S19, 1 = `x–z` box, 2 = `y–z` box.
    pub choice: Option<u8>,
    /// Decoded bits equal the input.
    pub lossless: bool,
    /// Distinct lags in the autocorrelation table (lag fit).
    pub lags: usize,
    /// Largest ridge the lag fit needed (relative to the mean diagonal).
    pub ridge: f64,
    /// Of `enc_ms` / `dec_ms`: time in the row FIR.
    pub enc_fir_ms: f64,
    /// See `enc_fir_ms`.
    pub dec_fir_ms: f64,
    /// The wavefront decoder ran.
    pub waved: bool,
    /// Of `fit_ms` (Gram fit): gather, Gram matrix, solve.
    pub fit_split: [f64; 3],
    /// The fitted chain, for reuse on another chunk.
    pub fitted: Option<Fitted>,
    /// Taps came from another chunk.
    pub reused: bool,
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

// ---------------------------------------------------------------------------
// Stencils and chains

fn s19() -> Vec<Off> {
    Neigh::S19.offsets()
}

fn ridge(depth: u8, width: u8, yz: bool) -> Vec<Off> {
    Neigh::Ridge { depth, width, yz, cone: false }.offsets()
}

fn plane_box(depth: u8, width: u8) -> Vec<Off> {
    let mut o = s19();
    let (d, w) = (isize::from(depth), isize::from(width));
    let mut push = |t: Off| {
        if !o.contains(&t) {
            o.push(t);
        }
    };
    for dy in -d..=-1 {
        for a in -w..=w {
            push((0, dy, a));
        }
    }
    for a in -w..=-1 {
        push((0, 0, a));
    }
    o
}

/// The lab's chain for a box stencil (see `Neigh::fallbacks`): half the box
/// when it is deeper than 16, a small box, then S19.
fn box_chain(depth: u8, width: u8, make: impl Fn(u8, u8) -> Vec<Off>) -> Vec<Vec<Off>> {
    let mut c = vec![make(depth, width)];
    if depth > 8 || width > 6 {
        if depth > 16 {
            c.push(make(depth / 2, width / 2));
        }
        c.push(make(depth.min(8), width.min(6)));
    }
    c.push(s19());
    c
}

/// The chain (primary first) of a lab neighbourhood on this shape.
fn neigh_chain(n: Neigh, s: &Shape) -> Vec<Vec<Off>> {
    let mut c = vec![n.resolve(s).offsets()];
    c.extend(n.fallbacks(s).into_iter().map(|f| f.resolve(s).offsets()));
    c
}

fn reach_of(o: &[Off], s: &Shape) -> Reach {
    let (sy, sz) = (s.sy() as isize, s.sz() as isize);
    Reach {
        offs: o.iter().map(|&(dz, dy, dx)| dz * sz + dy * sy + dx).collect(),
        dz: o.iter().map(|o| (-o.0).max(0) as usize).max().unwrap_or(0),
        dy_neg: o.iter().map(|o| (-o.1).max(0) as usize).max().unwrap_or(0),
        dy_pos: o.iter().map(|o| o.1.max(0) as usize).max().unwrap_or(0),
        dx_neg: o.iter().map(|o| (-o.2).max(0) as usize).max().unwrap_or(0),
        dx_pos: o.iter().map(|o| o.2.max(0) as usize).max().unwrap_or(0),
    }
}

// ---------------------------------------------------------------------------
// Traversal order

/// The chunk in traversal order, and its shape there.
#[must_use]
pub fn transpose(v: &[u32], s: &Shape, o: Order) -> (Vec<u32>, Shape) {
    match o {
        Order::Zyx => (v.to_vec(), *s),
        Order::Yzx => {
            let t = Shape::new(s.ny, s.nz, s.nx);
            let mut out = vec![0u32; v.len()];
            for z in 0..s.nz {
                for y in 0..s.ny {
                    let (src, dst) = ((z * s.ny + y) * s.nx, (y * s.nz + z) * s.nx);
                    out[dst..dst + s.nx].copy_from_slice(&v[src..src + s.nx]);
                }
            }
            (out, t)
        }
        Order::Xzy => {
            let t = Shape::new(s.nx, s.nz, s.ny);
            let mut out = vec![0u32; v.len()];
            for z in 0..s.nz {
                for y in 0..s.ny {
                    let src = (z * s.ny + y) * s.nx;
                    for x in 0..s.nx {
                        out[(x * s.nz + z) * s.ny + y] = v[src + x];
                    }
                }
            }
            (out, t)
        }
        Order::Zxy => {
            let t = Shape::new(s.nz, s.nx, s.ny);
            let mut out = vec![0u32; v.len()];
            for z in 0..s.nz {
                for y in 0..s.ny {
                    let src = (z * s.ny + y) * s.nx;
                    for x in 0..s.nx {
                        out[(z * s.nx + x) * s.ny + y] = v[src + x];
                    }
                }
            }
            (out, t)
        }
    }
}

/// Inverse of [`transpose`]; `s` is the stored shape.
#[must_use]
pub fn untranspose(t: &[u32], s: &Shape, o: Order) -> Vec<u32> {
    match o {
        Order::Zyx => t.to_vec(),
        Order::Yzx => {
            let mut out = vec![0u32; t.len()];
            for z in 0..s.nz {
                for y in 0..s.ny {
                    let (dst, src) = ((z * s.ny + y) * s.nx, (y * s.nz + z) * s.nx);
                    out[dst..dst + s.nx].copy_from_slice(&t[src..src + s.nx]);
                }
            }
            out
        }
        Order::Xzy => {
            let mut out = vec![0u32; t.len()];
            for z in 0..s.nz {
                for y in 0..s.ny {
                    let dst = (z * s.ny + y) * s.nx;
                    for x in 0..s.nx {
                        out[dst + x] = t[(x * s.nz + z) * s.ny + y];
                    }
                }
            }
            out
        }
        // Swapping the two axes again restores the stored order.
        Order::Zxy => transpose(t, &Shape::new(s.nz, s.nx, s.ny), Order::Zxy).0,
    }
}

// ---------------------------------------------------------------------------
// Fast predictor

/// The accumulator type of the fast predictor.
pub trait Fl: Copy + Default + Add<Output = Self> + Mul<Output = Self> + AddAssign + 'static {
    /// Adds `Σ w · src[base + j + o]` to `acc[j]`, tap by tap in order.
    fn fir(acc: &mut [Self], src: &[f32], base: usize, taps: &[(isize, Self)]) {
        fir(acc, src, base, taps);
    }
    /// [`Fl::fir`] without slow tails, where there is one (`:fir<R>` decoder).
    fn fir_whole(acc: &mut [Self], src: &[f32], base: usize, taps: &[(isize, Self)]) {
        Self::fir(acc, src, base, taps);
    }
    /// From a (finite) sample.
    fn of32(v: f32) -> Self;
    /// From a stored coefficient.
    fn of64(v: f64) -> Self;
    /// Prediction bits (0 when not finite), as the lab's `to_pred_bits`.
    fn pred_bits(self) -> u32;
}

impl Fl for f32 {
    #[cfg(target_arch = "x86_64")]
    fn fir_whole(acc: &mut [Self], src: &[f32], base: usize, taps: &[(isize, Self)]) {
        blocked::row_sums(acc, src, base, taps);
    }
    fn fir(acc: &mut [Self], src: &[f32], base: usize, taps: &[(isize, Self)]) {
        #[cfg(target_arch = "x86_64")]
        if SIMD.load(std::sync::atomic::Ordering::Relaxed) && std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 is present; every load stays inside the slices (the
            // same ranges `fir` indexes).
            unsafe { fir_avx2(acc, src, base, taps) };
            return;
        }
        fir(acc, src, base, taps);
    }
    #[inline(always)]
    fn of32(v: f32) -> Self {
        v
    }
    #[inline(always)]
    fn of64(v: f64) -> Self {
        v as f32
    }
    #[inline(always)]
    fn pred_bits(self) -> u32 {
        if self.is_finite() { self.to_bits() } else { 0 }
    }
}

impl Fl for f64 {
    #[inline(always)]
    fn of32(v: f32) -> Self {
        f64::from(v)
    }
    #[inline(always)]
    fn of64(v: f64) -> Self {
        v
    }
    #[inline(always)]
    fn pred_bits(self) -> u32 {
        to_pred_bits(self)
    }
}

/// A fitted stencil, split for the row FIR.
struct Fast<T> {
    reach: Reach,
    used: bool,
    intercept: T,
    /// Earlier slices and earlier rows: flat offset, weight (by offset).
    vec: Vec<(isize, T)>,
    /// The current row, farthest west first (`W` last).
    ser: Vec<(isize, T)>,
}

fn fast_of<T: Fl>(o: &[Off], c: &Coeffs, s: &Shape, used: bool) -> Fast<T> {
    let reach = reach_of(o, s);
    let mut vec = Vec::new();
    let mut ser = Vec::new();
    for (t, &(dz, dy, dx)) in o.iter().enumerate() {
        let w = T::of64(c.taps[t]);
        let flat = reach.offs[t];
        if dz == 0 && dy == 0 {
            ser.push((dx, flat, w));
        } else {
            vec.push((flat, w));
        }
    }
    vec.sort_by_key(|e| e.0);
    ser.sort_by_key(|e| e.0);
    Fast { used, intercept: T::of64(c.intercept), vec, ser: ser.into_iter().map(|(_, f, w)| (f, w)).collect(), reach }
}

/// Adds `Σ w · src[base + j + o]` to `acc[j]`, tap by tap in order, 32 samples
/// at a time held in registers.
#[inline(never)]
fn fir<T: Fl>(acc: &mut [T], src: &[f32], base: usize, taps: &[(isize, T)]) {
    const B: usize = 32;
    let n = acc.len();
    let mut j0 = 0;
    while j0 + B <= n {
        let mut a = [T::default(); B];
        a.copy_from_slice(&acc[j0..j0 + B]);
        for &(o, w) in taps {
            let st = (base as isize + o) as usize + j0;
            let s: &[f32; B] = src[st..st + B].try_into().unwrap();
            for j in 0..B {
                a[j] += w * T::of32(s[j]);
            }
        }
        acc[j0..j0 + B].copy_from_slice(&a);
        j0 += B;
    }
    if j0 < n {
        let m = n - j0;
        for &(o, w) in taps {
            let st = (base as isize + o) as usize + j0;
            for (a, &v) in acc[j0..].iter_mut().zip(&src[st..st + m]) {
                *a += w * T::of32(v);
            }
        }
    }
}

/// Use the explicit AVX2 FIR for float32 (else the portable one).
pub static SIMD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// [`fir`] for float32 with AVX2: 64 samples in eight registers, one
/// multiply then one add per tap (no FMA), so the bytes match [`fir`].
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn fir_avx2(acc: &mut [f32], src: &[f32], base: usize, taps: &[(isize, f32)]) {
    use std::arch::x86_64::{__m256, _mm256_add_ps, _mm256_loadu_ps, _mm256_mul_ps, _mm256_set1_ps, _mm256_storeu_ps};
    let n = acc.len();
    for &(o, _) in taps {
        let st = base as isize + o;
        assert!(st >= 0 && st as usize + n <= src.len());
    }
    let sp = src.as_ptr();
    let ap = acc.as_mut_ptr();
    let mut j0 = 0usize;
    // SAFETY (all blocks): j0 + width <= n, and every tap's window
    // [base + o, base + o + n) lies inside `src` (asserted above).
    unsafe {
        while j0 + 64 <= n {
            let mut a: [__m256; 8] = [_mm256_loadu_ps(ap.add(j0)); 8];
            for (k, r) in a.iter_mut().enumerate() {
                *r = _mm256_loadu_ps(ap.add(j0 + 8 * k));
            }
            for &(o, w) in taps {
                let wv = _mm256_set1_ps(w);
                let p = sp.offset(base as isize + o).add(j0);
                for (k, r) in a.iter_mut().enumerate() {
                    *r = _mm256_add_ps(*r, _mm256_mul_ps(wv, _mm256_loadu_ps(p.add(8 * k))));
                }
            }
            for (k, r) in a.iter().enumerate() {
                _mm256_storeu_ps(ap.add(j0 + 8 * k), *r);
            }
            j0 += 64;
        }
        while j0 + 8 <= n {
            let mut r = _mm256_loadu_ps(ap.add(j0));
            for &(o, w) in taps {
                let p = sp.offset(base as isize + o).add(j0);
                r = _mm256_add_ps(r, _mm256_mul_ps(_mm256_set1_ps(w), _mm256_loadu_ps(p)));
            }
            _mm256_storeu_ps(ap.add(j0), r);
            j0 += 8;
        }
    }
    if j0 < n {
        let m = n - j0;
        for &(o, w) in taps {
            let st = (base as isize + o) as usize + j0;
            for (a, &v) in acc[j0..].iter_mut().zip(&src[st..st + m]) {
                *a += w * v;
            }
        }
    }
}

const NONE: u8 = u8::MAX;

/// For each `x` of row `(z, y)`: the first stencil of the chain whose taps all
/// lie inside the chunk there (the lab's chain rule), or [`NONE`].
fn which_row<T>(chain: &[Fast<T>], s: &Shape, z: usize, y: usize, which: &mut [u8]) {
    which.fill(NONE);
    for (k, f) in chain.iter().enumerate().rev() {
        let r = &f.reach;
        if !f.used || z < r.dz || y < r.dy_neg || y + r.dy_pos >= s.ny || r.dx_neg + r.dx_pos >= s.nx {
            continue;
        }
        which[r.dx_neg..s.nx - r.dx_pos].fill(k as u8);
    }
}

/// Runs of equal stencil choice in a row: `(x0, x1, k)`.
fn runs(which: &[u8], out: &mut Vec<(usize, usize, u8)>) {
    out.clear();
    let mut x0 = 0;
    for x in 1..=which.len() {
        if x == which.len() || which[x] != which[x0] {
            out.push((x0, x, which[x0]));
            x0 = x;
        }
    }
}

#[inline]
fn clean(b: u32) -> f32 {
    let v = f32::from_bits(b);
    if v.is_finite() { v } else { 0.0 }
}

fn forward_fast<T: Fl>(vals: &[u32], s: &Shape, chain: &[Fast<T>], r: Resid, tz: u32) -> (Vec<u32>, f64) {
    let mut fir_ns = 0u128;
    let src: Vec<f32> = vals.iter().map(|&b| clean(b)).collect();
    let mut out = vec![0u32; vals.len()];
    let mut acc: Vec<Vec<T>> = chain.iter().map(|_| vec![T::default(); s.nx]).collect();
    let mut which = vec![NONE; s.nx];
    let mut rs = Vec::new();
    for z in 0..s.nz {
        for y in 0..s.ny {
            let base = (z * s.ny + y) * s.nx;
            which_row(chain, s, z, y, &mut which);
            runs(&which, &mut rs);
            for &(x0, x1, k) in &rs {
                if k == NONE {
                    for x in x0..x1 {
                        let i = base + x;
                        out[i] = r.forward(vals[i], to_pred_bits(fallback(vals, s, z, y, x, i)), tz);
                    }
                    continue;
                }
                let f = &chain[usize::from(k)];
                let a = &mut acc[usize::from(k)][x0..x1];
                a.fill(f.intercept);
                let t = Instant::now();
                T::fir(a, &src, base + x0, &f.vec);
                T::fir(a, &src, base + x0, &f.ser);
                fir_ns += t.elapsed().as_nanos();
                for (j, &p) in a.iter().enumerate() {
                    let i = base + x0 + j;
                    out[i] = r.forward(vals[i], p.pred_bits(), tz);
                }
            }
        }
    }
    (out, fir_ns as f64 / 1e6)
}

/// The rows' segment layout for one set of usable stencils.
struct Layout {
    /// Row sums to run, in this order: stencil, `x0..x1`. A later one may
    /// overwrite samples of an earlier one.
    calls: Vec<(usize, usize, usize)>,
    /// Samples no stencil reaches.
    none: Vec<(usize, usize)>,
}

impl Layout {
    /// `mask`: bit `k` set when stencil `k` is usable on this row as far as
    /// `z` and `y` go. Later stencils of the chain run first. With `widen`,
    /// every segment is covered by whole 8-sample vectors inside the
    /// stencil's own reach: where `k` reaches, the owner is `k` or an earlier
    /// stencil, which overwrites the extra samples afterwards. Each sample
    /// still gets its owner's sum in the owner's tap order.
    fn new<T>(chain: &[Fast<T>], nx: usize, mask: u32, widen: bool) -> Self {
        const V: usize = 8;
        let mut which = vec![NONE; nx];
        for (k, f) in chain.iter().enumerate().rev() {
            if mask >> k & 1 == 1 {
                which[f.reach.dx_neg..nx - f.reach.dx_pos].fill(k as u8);
            }
        }
        let mut rs = Vec::new();
        runs(&which, &mut rs);
        let none = rs.iter().filter(|r| r.2 == NONE).map(|r| (r.0, r.1)).collect();
        let mut calls = Vec::new();
        for (k, f) in chain.iter().enumerate().rev() {
            let (lo, hi) = (f.reach.dx_neg, nx.saturating_sub(f.reach.dx_pos));
            for &(x0, x1, _) in rs.iter().filter(|r| usize::from(r.2) == k) {
                if !widen || hi - lo < V {
                    calls.push((k, x0, x1));
                    continue;
                }
                let up = x0 + (x1 - x0).next_multiple_of(V);
                if up <= hi {
                    calls.push((k, x0, up));
                } else if x1 - x0 < V {
                    calls.push((k, x1 - V, x1));
                } else {
                    // Whole vectors, then one overlapping the end.
                    calls.push((k, x0, up - V));
                    calls.push((k, x1 - V, x1));
                }
            }
        }
        Self { calls, none }
    }
}

/// Folds one row: `out[j] = r.forward(x[j], p[j].pred_bits(), tz)`, without
/// branches so it vectorises. Returns whether every `x` is finite.
#[inline(never)]
fn fold_row<T: Fl>(r: Resid, tz: u32, x: &[u32], p: &[T], out: &mut [u32]) -> bool {
    const EXP: u32 = 0x7F80_0000;
    let mut bad = 0u32;
    match r {
        Resid::Smag => {
            // `p` is finite, so rounding its magnitude to the 2^tz grid
            // cannot carry into the sign: add half, mask.
            let (half, keep) = if tz == 0 { (0, u32::MAX) } else { (1u32 << (tz - 1), !((1u32 << tz) - 1)) };
            for ((o, &x), &p) in out.iter_mut().zip(x).zip(p) {
                let q = p.pred_bits().wrapping_add(half) & keep;
                // Same sign: twice the difference modulo 2^31 (the shift
                // drops the sign bit), then zigzag.
                let d = (x.wrapping_sub(q) << 1) as i32 >> tz;
                let same = (d ^ (d >> 31)) as u32;
                let flip = 0x8000_0000 | ((x & 0x7FFF_FFFF) >> tz);
                *o = if ((x ^ q) as i32) < 0 { flip } else { same };
                bad |= u32::from(x & EXP == EXP);
            }
        }
        Resid::Int if tz == 0 => {
            for ((o, &x), &p) in out.iter_mut().zip(x).zip(p) {
                // `pred_bits` is finite; clamped to ±2^24 the casts are exact.
                let f = f32::from_bits(p.pred_bits()).clamp(-16_777_216.0, 16_777_216.0);
                // Round half away from zero, as `f32::round`.
                let g = (f + 0.499_999_97_f32.copysign(f)).trunc();
                // SAFETY: `g` is finite and within ±2^24 (clamped above).
                let (xi, gi) = (f32::from_bits(x) as i32, unsafe { g.to_int_unchecked::<i32>() });
                let d = xi.wrapping_sub(gi);
                *o = ((d << 1) ^ (d >> 31)) as u32;
                bad |= u32::from(x & EXP == EXP);
            }
        }
        _ => {
            for ((o, &x), &p) in out.iter_mut().zip(x).zip(p) {
                *o = r.forward(x, p.pred_bits(), tz);
                bad |= u32::from(x & EXP == EXP);
            }
        }
    }
    bad == 0
}

/// The encoder pass of [`forward_fast`], same words, restructured:
/// - the taps read the input itself; only a chunk with a non-finite sample is
///   redone on a cleaned copy;
/// - segment layouts are built once per set of usable stencils, not per row;
/// - one row-sum call per segment (earlier rows, then the current row), short
///   segments widened to whole vectors;
/// - the fold runs over whole rows, branch-free.
///
/// `FOLD = false` runs the row sums alone (to time them without a clock call
/// per segment).
fn forward_passes<T: Fl, const FOLD: bool>(vals: &[u32], s: &Shape, chain: &[Fast<T>], r: Resid, tz: u32, p: Passes, out: &mut [u32]) {
    if p.copy || !forward_rows::<T, FOLD>(vals, bytemuck::cast_slice(vals), s, chain, r, tz, p, out) {
        let src: Vec<f32> = vals.iter().map(|&b| clean(b)).collect();
        forward_rows::<T, FOLD>(vals, &src, s, chain, r, tz, p, out);
    }
}

/// Returns `false`, with `out` incomplete, as soon as `vals` proves to hold a
/// non-finite sample while `src` is `vals` itself.
#[allow(clippy::too_many_arguments)]
fn forward_rows<T: Fl, const FOLD: bool>(
    vals: &[u32],
    src: &[f32],
    s: &Shape,
    chain: &[Fast<T>],
    r: Resid,
    tz: u32,
    p: Passes,
    out: &mut [u32],
) -> bool {
    let cleaned = !std::ptr::eq(vals.as_ptr().cast::<f32>(), src.as_ptr());
    let taps: Vec<Vec<(isize, T)>> = chain.iter().map(|f| f.vec.iter().chain(&f.ser).copied().collect()).collect();
    let mut layouts: Vec<(u32, Layout)> = Vec::new();
    let mut cur = usize::MAX;
    let mut acc = vec![T::default(); s.nx];
    let band = if p.band == 0 { s.ny } else { p.band };
    for y0 in (0..s.ny).step_by(band) {
        for z in 0..s.nz {
            for y in y0..(y0 + band).min(s.ny) {
                let base = (z * s.ny + y) * s.nx;
                let mut mask = 0u32;
                for (k, f) in chain.iter().enumerate() {
                    let c = &f.reach;
                    let ok = f.used && z >= c.dz && y >= c.dy_neg && y + c.dy_pos < s.ny && c.dx_neg + c.dx_pos < s.nx;
                    mask |= u32::from(ok) << k;
                }
                if layouts.get(cur).is_none_or(|l| l.0 != mask) {
                    cur = layouts.iter().position(|l| l.0 == mask).unwrap_or(layouts.len());
                    if cur == layouts.len() {
                        layouts.push((mask, Layout::new(chain, s.nx, mask, p.widen)));
                    }
                }
                let l = &layouts[cur].1;
                for &(k, x0, x1) in &l.calls {
                    let a = &mut acc[x0..x1];
                    a.fill(chain[k].intercept);
                    T::fir(a, src, base + x0, &taps[k]);
                }
                if !FOLD {
                    std::hint::black_box(&mut acc);
                    continue;
                }
                for &(x0, x1) in &l.none {
                    // `fallback`: the sample one slice, else one sample, else
                    // one row back.
                    for x in x0..x1 {
                        let i = base + x;
                        acc[x] = T::of32(if z > 0 {
                            src[i - s.sz()]
                        } else if x > 0 {
                            src[i - 1]
                        } else if y > 0 {
                            src[i - s.sy()]
                        } else {
                            0.0
                        });
                    }
                }
                let row = base..base + s.nx;
                if !fold_row(r, tz, &vals[row.clone()], &acc, &mut out[row]) && !cleaned {
                    return false;
                }
            }
        }
    }
    true
}

/// Decodes one row with every row above and behind it done, reading `out`
/// itself. `false`: a sample is not finite.
#[allow(clippy::too_many_arguments)]
fn inverse_row(res: &[u32], out: &mut [u32], s: &Shape, chain: &[Fast<f32>], rs: &[(usize, usize, u8)], acc: &mut [f32], (z, y): (usize, usize), r: Resid, tz: u32) -> bool {
    let base = (z * s.ny + y) * s.nx;
    let mut ok = true;
    for &(x0, x1, k) in rs.iter().filter(|q| q.2 != NONE) {
        let f = &chain[usize::from(k)];
        acc[x0..x1].fill(f.intercept);
        f32::fir_whole(&mut acc[x0..x1], bytemuck::cast_slice(out), base + x0, &f.vec);
    }
    for &(x0, x1, k) in rs {
        for x in x0..x1 {
            let i = base + x;
            let p = if k == NONE {
                to_pred_bits(fallback(out, s, z, y, x, i))
            } else {
                chain[usize::from(k)].ser.iter().fold(acc[x], |p, &(o, w)| p + w * f32::from_bits(out[(i as isize + o) as usize])).pred_bits()
            };
            out[i] = r.inverse(res[i], p, tz);
            ok &= out[i] & 0x7F80_0000 != 0x7F80_0000;
        }
    }
    ok
}

fn inverse_fast<T: Fl>(res: &[u32], s: &Shape, chain: &[Fast<T>], r: Resid, tz: u32, whole: bool) -> (Vec<u32>, f64) {
    let mut fir_ns = 0u128;
    let mut out = crate::pool::dirty::<u32>(res.len());
    let mut src = crate::pool::dirty::<f32>(res.len());
    let mut acc: Vec<Vec<T>> = chain.iter().map(|_| vec![T::default(); s.nx]).collect();
    let mut which = vec![NONE; s.nx];
    let mut rs = Vec::new();
    for z in 0..s.nz {
        for y in 0..s.ny {
            let base = (z * s.ny + y) * s.nx;
            which_row(chain, s, z, y, &mut which);
            runs(&which, &mut rs);
            // Everything above and behind this row is decoded: sum those taps
            // for the whole row first.
            for &(x0, x1, k) in &rs {
                if k != NONE {
                    let f = &chain[usize::from(k)];
                    let a = &mut acc[usize::from(k)][x0..x1];
                    a.fill(f.intercept);
                    let t = Instant::now();
                    if whole {
                        T::fir_whole(a, &src, base + x0, &f.vec);
                    } else {
                        T::fir(a, &src, base + x0, &f.vec);
                    }
                    fir_ns += t.elapsed().as_nanos();
                }
            }
            // Then the serial pass along the row.
            for &(x0, x1, k) in &rs {
                if k == NONE {
                    for x in x0..x1 {
                        let i = base + x;
                        let b = r.inverse(res[i], to_pred_bits(fallback(&out, s, z, y, x, i)), tz);
                        out[i] = b;
                        src[i] = clean(b);
                    }
                    continue;
                }
                let f = &chain[usize::from(k)];
                let a = &acc[usize::from(k)][x0..x1];
                for x in x0..x1 {
                    let i = base + x;
                    let mut p = a[x - x0];
                    for &(o, w) in &f.ser {
                        p += w * T::of32(src[(i as isize + o) as usize]);
                    }
                    let b = r.inverse(res[i], p.pred_bits(), tz);
                    out[i] = b;
                    src[i] = clean(b);
                }
            }
        }
    }
    crate::pool::give(src);
    (out, fir_ns as f64 / 1e6)
}

// ---------------------------------------------------------------------------
// Lag fit

fn canon(d: Off) -> Off {
    if d < (0, 0, 0) { (-d.0, -d.1, -d.2) } else { d }
}

/// The lags a set of stencils needs: every tap-to-tap difference and every
/// tap, in canonical sign (a constant of the configuration).
fn lag_set(stencils: &[&[Off]]) -> Vec<Off> {
    let mut set = HashSet::new();
    set.insert((0, 0, 0));
    for o in stencils {
        for (a, &p) in o.iter().enumerate() {
            set.insert(canon(p));
            for &q in &o[..a] {
                set.insert(canon((q.0 - p.0, q.1 - p.1, q.2 - p.2)));
            }
        }
    }
    let mut v: Vec<Off> = set.into_iter().collect();
    v.sort_unstable();
    v
}

/// Autocorrelations of the standardised chunk at a set of lags, each the mean
/// over every pair `q, q + d` inside one of a few contiguous blocks (all `z`,
/// a band of `y`, all `x`). Pairs, not a row subsample: a subsample pairs each
/// lag with different rows, and the normal equations of strongly correlated
/// data are then indefinite.
struct Lags {
    mean: f64,
    half: Off,
    c: Vec<f64>,
}

#[inline]
fn dot32(a: &[f32], b: &[f32]) -> f64 {
    let mut acc = [0f32; 16];
    let mut ca = a.chunks_exact(16);
    let mut cb = b.chunks_exact(16);
    for (x, y) in (&mut ca).zip(&mut cb) {
        for j in 0..16 {
            acc[j] += x[j] * y[j];
        }
    }
    let mut s: f64 = acc.iter().map(|&v| f64::from(v)).sum();
    for (x, y) in ca.remainder().iter().zip(cb.remainder()) {
        s += f64::from(*x) * f64::from(*y);
    }
    s
}

impl Lags {
    fn idx(&self, d: Off) -> usize {
        let (ny2, nx2) = ((2 * self.half.1 + 1) as usize, (2 * self.half.2 + 1) as usize);
        (((d.0 + self.half.0) as usize * ny2) + (d.1 + self.half.1) as usize) * nx2 + (d.2 + self.half.2) as usize
    }

    fn build(vals: &[u32], s: &Shape, lags: &[Off], target: usize) -> Option<Self> {
        let (mut sum, mut sum2, mut cnt) = (0.0f64, 0.0f64, 0usize);
        for i in (0..vals.len()).step_by(97) {
            let v = fval(vals[i]);
            sum += v;
            sum2 += v * v;
            cnt += 1;
        }
        let mean = if cnt > 0 { sum / cnt as f64 } else { 0.0 };
        let var = if cnt > 0 { sum2 / cnt as f64 - mean * mean } else { 0.0 };
        let scale = if var > 0.0 { 1.0 / var.sqrt() } else { 1.0 };
        let xs: Vec<f32> = vals.iter().map(|&b| ((fval(b) - mean) * scale) as f32).collect();
        let half = (
            lags.iter().map(|d| d.0.abs()).max().unwrap_or(0),
            lags.iter().map(|d| d.1.abs()).max().unwrap_or(0),
            lags.iter().map(|d| d.2.abs()).max().unwrap_or(0),
        );
        if half.0 as usize >= s.nz || half.2 as usize >= s.nx {
            return None;
        }
        // Bands of y: tall enough for the y lags, as many as the target needs.
        let by = (4 * half.1 as usize + 8).min(s.ny);
        let per_band = s.nz * by * s.nx;
        let bands = target.div_ceil(per_band).clamp(1, (s.ny / by).max(1));
        let _ = scale;
        let mut me = Self { mean, half, c: vec![0.0f64; (2 * half.0 + 1) as usize * (2 * half.1 + 1) as usize * (2 * half.2 + 1) as usize] };
        for &(dz, dy, dx) in lags {
            let (dzu, dyu, dxu) = (dz as usize, dy.unsigned_abs(), dx.unsigned_abs());
            if dyu >= by {
                continue;
            }
            let (mut acc, mut pairs) = (0.0f64, 0usize);
            for b in 0..bands {
                let y0 = if bands == 1 { (s.ny - by) / 2 } else { b * (s.ny - by) / (bands - 1) };
                let (ya, yb) = (y0 + if dy < 0 { dyu } else { 0 }, y0 + by - if dy > 0 { dyu } else { 0 });
                let (xa, xb) = (if dx < 0 { dxu } else { 0 }, s.nx - if dx > 0 { dxu } else { 0 });
                for z in 0..s.nz - dzu {
                    for y in ya..yb {
                        let q = (z * s.ny + y) * s.nx;
                        let o = ((z + dzu) * s.ny + (y as isize + dy) as usize) * s.nx;
                        acc += dot32(&xs[q + xa..q + xb], &xs[(o as isize + dx) as usize + xa..(o as isize + dx) as usize + xb]);
                        pairs += xb - xa;
                    }
                }
            }
            let v = if pairs > 0 { acc / pairs as f64 } else { 0.0 };
            let (i, j) = (me.idx((dz, dy, dx)), me.idx((-dz, -dy, -dx)));
            me.c[i] = v;
            me.c[j] = v;
        }
        Some(me)
    }

    /// Least-squares taps for stencil `o` on centred data (no intercept
    /// column), the predicted mean squared residual in standardised units, and
    /// the ridge (relative to the mean diagonal) that made the system definite.
    fn fit(&self, o: &[Off]) -> (Coeffs, f64, f64) {
        let n = o.len();
        let mut ata0 = vec![0.0f64; n * n];
        let mut atb = vec![0.0f64; n];
        for a in 0..n {
            atb[a] = self.c[self.idx(o[a])];
            for b in 0..=a {
                let v = self.c[self.idx((o[b].0 - o[a].0, o[b].1 - o[a].1, o[b].2 - o[a].2))];
                ata0[a * n + b] = v;
                ata0[b * n + a] = v;
            }
        }
        let c0 = self.c[self.idx((0, 0, 0))];
        let mut ridge = 0.0;
        let mut sol = vec![0.0; n];
        for r in [0.0, 1e-6, 1e-5, 1e-4, 1e-3, 1e-2] {
            let mut ata = ata0.clone();
            for i in 0..n {
                ata[i * n + i] += r * c0;
            }
            sol = solve_spd(&mut ata, &atb, n);
            ridge = r;
            if sol.iter().any(|&v| v != 0.0) {
                break;
            }
        }
        let tap_sum: f64 = sol.iter().map(|&t| f64::from(t as f32)).sum();
        let intercept = self.mean - self.mean * tap_sum;
        let mse = c0 - sol.iter().zip(&atb).map(|(c, b)| c * b).sum::<f64>();
        (Coeffs { intercept, taps: sol }.quantized(), mse, ridge)
    }
}

// ---------------------------------------------------------------------------
// Fast choice

/// A cheap test of the two box orientations against the 19 neighbours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoxTest {
    /// Box depth (slices back).
    pub d: u8,
    /// Box half-width.
    pub w: u8,
    /// Runs of consecutive samples along `x`, spread over the chunk.
    pub runs: usize,
    /// Samples per run.
    pub len: usize,
}

impl BoxTest {
    /// Parses `<D>w<W>n<runs>x<len>`.
    ///
    /// # Errors
    /// On anything else.
    pub fn parse(t: &str) -> anyhow::Result<Self> {
        let f = || -> Option<Self> {
            let (d, r) = t.split_once('w')?;
            let (w, r) = r.split_once('n')?;
            let (runs, len) = r.split_once('x')?;
            Some(Self { d: d.parse().ok()?, w: w.parse().ok()?, runs: runs.parse().ok()?, len: len.parse().ok()? })
        };
        f().ok_or_else(|| anyhow::anyhow!("{t}: <D>w<W>n<runs>x<len>"))
    }
}

/// Ridge of the fast choice's fits, relative to each tap's own energy.
const RIDGE: f64 = 1e-6;

/// Columns per panel of the fast choice's sample matrix.
const PW: usize = 16;

/// Adds the products of every column of panel `a` with every column of panel
/// `b` to `gram[ra.., rb..]`: 4 × 16 products at a time held in registers,
/// summed in float32 over 128 rows and then in float64.
fn panel_products(a: &[[f32; PW]], b: &[[f32; PW]], gram: &mut [f64], width: usize, ra: usize, rb: usize) {
    const H: usize = 4;
    for (a, b) in a.chunks(128).zip(b.chunks(128)) {
        for i0 in (0..PW).step_by(H) {
            let mut acc = [[0.0f32; PW]; H];
            for (x, y) in a.iter().zip(b) {
                let x: &[f32; H] = x[i0..i0 + H].try_into().unwrap();
                for i in 0..H {
                    for j in 0..PW {
                        acc[i][j] += x[i] * y[j];
                    }
                }
            }
            for (i, r) in acc.iter().enumerate() {
                for (g, &v) in gram[(ra + i0 + i) * width + rb..][..PW].iter_mut().zip(r) {
                    *g += f64::from(v);
                }
            }
        }
    }
}

/// Mean squared miss of a `t.d × ±t.w` box in the x–z and in the y–z plane,
/// each with the 19 neighbours and each relative to the 19 neighbours alone.
/// All three are fitted on the same samples and corrected for their number of
/// taps, so a box of useless taps scores 1.
/// `None`: the chunk is too small, or the 19 neighbours leave no miss.
fn box_scores(vals: &[u32], s: &Shape, t: BoxTest) -> Option<[f64; 2]> {
    let base = s19();
    let ex = |yz: bool| -> Vec<Off> { ridge(t.d, t.w, yz).split_off(base.len()) };
    let (xz, yz) = (ex(false), ex(true));
    let all: Vec<Off> = base.iter().chain(&xz).chain(&yz).copied().collect();
    let r = reach_of(&all, s);
    let (n0, na, m) = (base.len(), base.len() + xz.len(), all.len());
    if s.nz <= r.dz || s.ny <= r.dy_neg + r.dy_pos || s.nx <= r.dx_neg + r.dx_pos {
        return None;
    }
    // Shorter runs, but as many samples, in chunks barely wider than the box.
    let len = t.len.min(s.nx - r.dx_neg - r.dx_pos);
    let runs = (t.len * t.runs).div_ceil(len);
    let n = len * runs;
    if n <= m + 1 {
        return None;
    }
    let spots = [s.nz - r.dz, s.ny - r.dy_neg - r.dy_pos, s.nx - r.dx_neg - r.dx_pos - len + 1];
    // Columns: the sample itself, the 19 neighbours, the x–z box, the y–z box,
    // each group padded to whole panels of `PW` columns.
    let pad = |c: usize| c.div_ceil(PW) * PW;
    let (c_xz, c_yz) = (pad(1 + n0), pad(1 + n0) + pad(na - n0));
    let col_of = |t: usize| if t < n0 { 1 + t } else if t < na { c_xz + t - n0 } else { c_yz + t - na };
    let width = c_yz + pad(m - na);
    let offs: Vec<(usize, isize)> = std::iter::once((0, 0)).chain((0..m).map(|t| (col_of(t), r.offs[t]))).collect();
    // Additive recurrence with the 3D generalised golden ratio: spreads any
    // number of runs evenly over the chunk without a grid's aliasing.
    const G: [f64; 3] = [0.819_172_513_396_164_4, 0.671_043_606_703_789_2, 0.549_700_477_901_970_2];
    let starts: Vec<usize> = (0..runs)
        .map(|k| {
            let at = |a: usize| (((k as f64 + 0.5) * G[a]).fract() * spots[a] as f64) as usize;
            ((r.dz + at(0)) * s.ny + r.dy_neg + at(1)) * s.nx + r.dx_neg + at(2)
        })
        .collect();
    let (mut sum, mut sum2) = (0.0f64, 0.0f64);
    for &i in &starts {
        for &b in &vals[i..i + len] {
            let v = f64::from(clean(b));
            sum += v;
            sum2 += v * v;
        }
    }
    let mean = sum / n as f64;
    let var = sum2 / n as f64 - mean * mean;
    if var <= 0.0 || !var.is_finite() {
        return None;
    }
    let (mean, scale) = (mean as f32, (1.0 / var.sqrt()) as f32);
    // Panels: `n` rows (samples) of `PW` columns each.
    let mut panels = vec![[0.0f32; PW]; width / PW * n];
    for &(c, o) in &offs {
        let panel = &mut panels[c / PW * n..][..n];
        for (rows, &i) in panel.chunks_exact_mut(len).zip(&starts) {
            let q = (i as isize + o) as usize;
            for (row, &b) in rows.iter_mut().zip(&vals[q..q + len]) {
                row[c % PW] = (clean(b) - mean) * scale;
            }
        }
    }
    let mut sums = vec![0.0f64; width];
    for (p, panel) in panels.chunks_exact(n).enumerate() {
        for row in panel {
            for (acc, &v) in sums[p * PW..][..PW].iter_mut().zip(row) {
                *acc += f64::from(v);
            }
        }
    }
    // Products of the two boxes' own taps with each other are never needed.
    let (p_xz, p_yz) = (c_xz / PW, c_yz / PW);
    let mut gram = vec![0.0f64; width * width];
    for pa in 0..width / PW {
        for pb in (0..=pa).filter(|&pb| pa < p_yz || !(p_xz..p_yz).contains(&pb)) {
            panel_products(&panels[pa * n..][..n], &panels[pb * n..][..n], &mut gram, width, pa * PW, pb * PW);
        }
    }
    // Centring each column fits the intercept.
    let at = |a: usize, b: usize| gram[a * width + b] - sums[a] * sums[b] / n as f64;
    let yy = at(0, 0);
    let mut g = vec![0.0f64; m * m];
    let mut b = vec![0.0f64; m];
    for a in 0..m {
        b[a] = at(col_of(a), 0);
        for c in (0..=a).filter(|&c| a < na || !(n0..na).contains(&c)) {
            g[a * m + c] = at(col_of(a), col_of(c));
        }
        // The float32 sums carry errors near 1e-8 of the diagonal, and band-
        // limited data has eigenvalues below that. The ridge can only raise a
        // miss, so it cannot invent a win.
        g[a * m + a] *= 1.0 + RIDGE;
    }
    let mut score = [0.0; 2];
    for (q, sc) in score.iter_mut().enumerate() {
        let id: Vec<usize> = (0..n0).chain(if q == 0 { n0..na } else { na..m }).collect();
        // Cholesky with the target as last row: its squared entries are what
        // each tap in turn takes off the miss.
        let k = id.len();
        let mut l = vec![0.0f64; k * k];
        let mut z = vec![0.0f64; k];
        for i in 0..k {
            for j in 0..=i {
                let v = g[id[i] * m + id[j]] - dot_any(&l[i * k..i * k + j], &l[j * k..j * k + j]);
                if i > j {
                    // A zero pivot marks a tap the earlier ones already explain.
                    l[i * k + j] = if l[j * k + j] > 0.0 { v / l[j * k + j] } else { 0.0 };
                } else {
                    l[i * k + i] = if v > 0.1 * RIDGE * g[id[i] * m + id[i]] { v.sqrt() } else { 0.0 };
                }
            }
            let p = l[i * k + i];
            if p > 0.0 {
                z[i] = (b[id[i]] - dot_any(&l[i * k..i * k + i], &z[..i])) / p;
            }
        }
        let gain = |r: &[f64]| r.iter().map(|v| v * v).sum::<f64>();
        let rss0 = yy - gain(&z[..n0]);
        if rss0 <= 1e-9 * yy {
            return None;
        }
        let rss = (rss0 - gain(&z[n0..])).max(0.0);
        *sc = (rss / (n - k - 1) as f64) / (rss0 / (n - n0 - 1) as f64);
    }
    Some(score)
}

/// First test of [`choose_fast`]: a small box, about 1 ms whatever the chunk size.
const QUICK: BoxTest = BoxTest { d: 4, w: 3, runs: 256, len: 8 };
/// The quick test decides alone when its better box takes at least 10% off the
/// 19 neighbours' miss (the deep box contains it, so it clears the 5% bar too) ...
const QUICK_BOX: f64 = 0.90;
/// ... and leaves at most this fraction of the other box's miss.
const QUICK_SIDE: f64 = 0.85;

/// The geo choice from a few thousand samples: the small box when its answer is
/// clear, otherwise the `d × ±w` box itself, under the lab's 5% rule.
/// Also returns whether the second test ran.
fn choose_fast(vals: &[u32], s: &Shape, d: u8, w: u8) -> (u8, bool) {
    // As the lab: too little shared interior to judge or to be worth a box.
    let (du, wu) = (usize::from(d), usize::from(w));
    let inner = s.nz.saturating_sub(du) * s.ny.saturating_sub(2 * wu) * s.nx.saturating_sub(2 * wu);
    if s.nz < 4 || inner < 50 * (du * (2 * wu + 1) + wu) {
        return (0, false);
    }
    let side = |q: [f64; 2]| if q[1] < q[0] { 2 } else { 1 };
    let quick = BoxTest { d: QUICK.d.min(d), w: QUICK.w.min(w), ..QUICK };
    let Some(q) = box_scores(vals, s, quick) else { return (0, false) };
    let (lo, hi) = (q[0].min(q[1]), q[0].max(q[1]));
    if lo < QUICK_BOX && lo < QUICK_SIDE * hi {
        return (side(q), false);
    }
    match box_scores(vals, s, BoxTest { d, w, ..QUICK }) {
        Some(q) if q[0].min(q[1]) < 0.95 => (side(q), true),
        _ => (0, true),
    }
}

/// Dot product of slices of any (equal) length.
#[inline]
fn dot_any(a: &[f64], b: &[f64]) -> f64 {
    let cut = a.len() / 8 * 8;
    dot(&a[..cut], &b[..cut]) + a[cut..].iter().zip(&b[cut..]).map(|(x, y)| x * y).sum::<f64>()
}

/// One row of the choice study: the mean squared misses of the lab's choice
/// (relative to the 19 neighbours) at each `ks`, and each fast test's scores
/// with its time in ms; last, [`choose_fast`]'s pick, whether it ran the deep
/// test, and its time.
#[allow(clippy::type_complexity)]
#[must_use]
pub fn choice_probe(vals0: &[u32], s0: &Shape, order: Order, (d, w): (u8, u8), ks: &[usize], tests: &[BoxTest]) -> (Vec<Vec<f64>>, Vec<(Option<[f64; 2]>, f64)>, (u8, bool, f64)) {
    let (vals, s) = transpose(vals0, s0, order);
    let chains: Vec<Vec<Vec<Off>>> = geo_candidates(d, w).iter().map(|&n| neigh_chain(n, &s)).collect();
    let refs = ks
        .iter()
        .map(|&k| geo_mse_k(&vals, &s, &chains, k).map_or(Vec::new(), |m| vec![m[1] / m[0], m[2] / m[0]]))
        .collect();
    let fast = tests
        .iter()
        .map(|&t| {
            let c = Instant::now();
            let r = box_scores(&vals, &s, t);
            (r, ms(c))
        })
        .collect();
    let c = Instant::now();
    let (pick, deep) = choose_fast(&vals, &s, d, w);
    (refs, fast, (pick, deep, ms(c)))
}

// ---------------------------------------------------------------------------
// Runners

/// The lab's geo choice (each candidate fitted on the samples all of them
/// reach; a box must beat S19 by 5%) with `k` equations per unknown.
fn choose_geo_k(vals: &[u32], s: &Shape, chains: &[Vec<Vec<Off>>], k: usize) -> u8 {
    let Some(mse) = geo_mse_k(vals, s, chains, k) else { return 0 };
    let (best, &bm) = mse.iter().enumerate().skip(1).min_by(|a, b| a.1.total_cmp(b.1)).unwrap();
    if bm < 0.95 * mse[0] { best as u8 } else { 0 }
}

/// The mean squared misses [`choose_geo_k`] compares.
fn geo_mse_k(vals: &[u32], s: &Shape, chains: &[Vec<Vec<Off>>], k: usize) -> Option<Vec<f64>> {
    let reaches: Vec<Reach> = chains.iter().map(|c| reach_of(&c[0], s)).collect();
    let gate = Reach {
        offs: Vec::new(),
        dz: reaches.iter().map(|r| r.dz).max().unwrap_or(0),
        dy_neg: reaches.iter().map(|r| r.dy_neg).max().unwrap_or(0),
        dy_pos: reaches.iter().map(|r| r.dy_pos).max().unwrap_or(0),
        dx_neg: reaches.iter().map(|r| r.dx_neg).max().unwrap_or(0),
        dx_pos: reaches.iter().map(|r| r.dx_pos).max().unwrap_or(0),
    };
    if s.nz < 4 || s.nz <= gate.dz {
        return None;
    }
    Some(reaches.iter().map(|r| fit_gated(vals, s, r, &gate, 0, s.nz, k * (r.offs.len() + 1)).1).collect())
}

/// [`choose_geo_k`] with the fast fit. S19 is a subset of either box, so the
/// two boxes' matrices serve all three candidates; the chosen one is returned
/// for the fit (its samples are interior to both boxes).
fn choose_geo_gram(vals: &[u32], s: &Shape, chains: &[Vec<Vec<Off>>], k: usize, run: usize, weight: gram::Weight) -> (u8, Option<gram::Normal>) {
    let reaches: Vec<Reach> = chains.iter().map(|c| reach_of(&c[0], s)).collect();
    let far = |f: fn(&Reach) -> usize| reaches.iter().map(f).max().unwrap_or(0);
    let gate = Reach { offs: Vec::new(), dz: far(|r| r.dz), dy_neg: far(|r| r.dy_neg), dy_pos: far(|r| r.dy_pos), dx_neg: far(|r| r.dx_neg), dx_pos: far(|r| r.dx_pos) };
    if s.nz < 4 || s.nz <= gate.dz || s.ny <= gate.dy_neg + gate.dy_pos || s.nx <= gate.dx_neg + gate.dx_pos {
        return (0, None);
    }
    let mut t = gram::Split::default();
    // Each box is scored against S19 on its own equations: their weights differ.
    let mut fits: Vec<(f64, gram::Normal)> = (1..chains.len())
        .map(|c| {
            let all = &chains[c][0];
            let m = gram::Normal::build(vals, s, &reaches[c], &gate, k * (all.len() + 1), run, weight, &mut t);
            let sub = gram::subset(all, &chains[0][0]).expect("every box holds S19");
            let full: Vec<usize> = (0..all.len()).collect();
            (m.solve(&full, &mut t).1 / m.solve(&sub, &mut t).1, m)
        })
        .collect();
    let best = (0..fits.len()).min_by(|&a, &b| fits[a].0.total_cmp(&fits[b].0)).unwrap_or(0);
    let (gain, m) = fits.swap_remove(best);
    if gain < 0.95 { (best as u8 + 1, Some(m)) } else { (0, None) }
}

fn side_of(chain: &[Vec<Off>], used: &[bool]) -> usize {
    chain.iter().zip(used).filter(|(_, u)| **u).map(|(o, _)| 8 + 4 * o.len()).sum()
}

/// Runs one variant on one chunk (`vals` already integer-shifted or trimmed as
/// the pipeline does; `r`, `tz` its residual fold). Fast variants time their
/// encoder and decoder `repeat` times and keep the fastest.
#[must_use]
pub fn run(v: Variant, vals: &[u32], s: &Shape, r: Resid, tz: u32, repeat: usize, prior: Option<&Fitted>) -> Outcome {
    let prior = if v.reuse || v.reuse_mask { prior } else { None };
    let v = match v.sten {
        Sten::Auto(..) if s.nz < 4 => Variant { sten: Sten::P6, ..v },
        Sten::Auto(d, w) => Variant { sten: Sten::Geo(d, w), ..v },
        _ => v,
    };
    match v.fast {
        None => run_base(v.sten, vals, s, r, tz),
        Some((Arith::F32, how)) => run_fast::<f32>(v, how, vals, s, r, tz, repeat, prior),
        Some((Arith::F64, how)) => run_fast::<f64>(v, how, vals, s, r, tz, repeat, prior),
    }
}

/// Encodes one chunk once, as a codec would: choice, fit, prediction, fold.
/// Nothing is decoded, so `lossless` stays false.
#[must_use]
pub fn encode(v: Variant, vals: &[u32], s: &Shape, r: Resid, tz: u32) -> Outcome {
    assert!(in_place(v), "stored-order encoders only");
    run(v, vals, s, r, tz, 0, None)
}

/// Decodes the words of [`encode`] with its fitted chain.
#[must_use]
pub fn decode(v: Variant, f: &Fitted, words: &[u32], s: &Shape, r: Resid, tz: u32) -> Vec<u32> {
    let fast: Vec<Fast<f32>> = f.2.iter().zip(&f.1).map(|(c, k)| fast_of(c, k, s, s.nz > reach_of(c, s).dz)).collect();
    if f.3.is_some() {
        let mut out = crate::pool::dirty::<u32>(words.len());
        decode_into(v, f, words, &mut out, s, r, tz);
        return out;
    }
    if v.multi > 0 {
        let mut out = crate::pool::dirty::<u32>(words.len());
        if multi::inverse_into(words, &mut out, s, &f.2, &fast, r, tz, v.multi).is_some() {
            return out;
        }
        crate::pool::give(out);
    }
    let waved = if v.wave { wave::inverse(words, s, &f.2, &fast, r, tz) } else { None };
    waved.unwrap_or_else(|| inverse_fast(words, s, &fast, r, tz, v.fir > 0)).0
}

/// As [`decode`], into a buffer of the caller, whatever it holds.
pub fn decode_into(v: Variant, f: &Fitted, words: &[u32], out: &mut [u32], s: &Shape, r: Resid, tz: u32) {
    let fast: Vec<Fast<f32>> = f.2.iter().zip(&f.1).map(|(c, k)| fast_of(c, k, s, s.nz > reach_of(c, s).dz)).collect();
    if let Some(q) = f.3 {
        multi::inverse_int_into(words, out, s, &f.2, &fast, q, r, tz, v.int.max(1)).expect("the encoder checked that the decoder applies");
        return;
    }
    if v.multi > 0 && multi::inverse_into(words, out, s, &f.2, &fast, r, tz, v.multi).is_some() {
        return;
    }
    if !v.wave || wave::inverse_into(words, out, s, &f.2, &fast, r, tz).is_none() {
        let d = inverse_fast(words, s, &fast, r, tz, v.fir > 0).0;
        out.copy_from_slice(&d);
        crate::pool::give(d);
    }
}

fn run_base(sten: Sten, vals: &[u32], s: &Shape, r: Resid, tz: u32) -> Outcome {
    let mut o = Outcome::default();
    let t = Instant::now();
    let neigh = match sten {
        Sten::S19 => Neigh::S19,
        Sten::P6 => Neigh::P6,
        Sten::Ridge(d, w, yz) => Neigh::Ridge { depth: d, width: w, yz, cone: false },
        Sten::Geo(d, w) => {
            let c = choose_geo(vals, s, d, w);
            o.choice = Some(c);
            geo_candidates(d, w)[usize::from(c)]
        }
        Sten::Plane(..) | Sten::Sparse(_) | Sten::Auto(..) => unreachable!("rejected by Variant::parse, or resolved by run"),
    };
    o.choose_ms = ms(t);
    let kind = FloatPred::Lsq(neigh, 0);
    let t = Instant::now();
    let (pred, side) = Predictor::fit(kind, vals, s);
    o.fit_ms = ms(t);
    o.side_bytes = side.len() + usize::from(o.choice.is_some());
    o.taps = neigh.resolve(s).offsets().len();
    let t = Instant::now();
    let mut words = vec![0u32; vals.len()];
    let mut i = 0;
    for z in 0..s.nz {
        for y in 0..s.ny {
            for x in 0..s.nx {
                words[i] = r.forward(vals[i], pred.predict(vals, s, z, y, x, i), tz);
                i += 1;
            }
        }
    }
    o.enc_ms = ms(t);
    let t = Instant::now();
    let pred = Predictor::from_side(kind, &side, s);
    let mut out = vec![0u32; vals.len()];
    let mut i = 0;
    for z in 0..s.nz {
        for y in 0..s.ny {
            for x in 0..s.nx {
                let pb = pred.predict(&out, s, z, y, x, i);
                out[i] = r.inverse(words[i], pb, tz);
                i += 1;
            }
        }
    }
    o.dec_ms = ms(t);
    o.lossless = out == vals;
    o.words = words;
    o
}

#[allow(clippy::too_many_arguments)]
fn run_fast<T: Fl>(v: Variant, how: FitHow, vals0: &[u32], s0: &Shape, r: Resid, tz: u32, repeat: usize, prior: Option<&Fitted>) -> Outcome {
    let mut o = Outcome::default();
    let t = Instant::now();
    // The restructured pass reads stored-order chunks in place.
    let (vals, s) = if in_place(v) {
        (Cow::Borrowed(vals0), *s0)
    } else {
        let (t, s) = transpose(vals0, s0, v.order);
        (Cow::Owned(t), s)
    };
    let vals: &[u32] = &vals;
    o.transpose_ms = ms(t);
    let s = &s;
    // Candidates (geo) or the one chain.
    let chains: Vec<Vec<Vec<Off>>> = match v.sten {
        Sten::S19 => vec![neigh_chain(Neigh::S19, s)],
        Sten::P6 => vec![neigh_chain(Neigh::P6, s)],
        Sten::Auto(..) => unreachable!("resolved by run"),
        Sten::Ridge(d, w, yz) => vec![box_chain(d, w, |d, w| ridge(d, w, yz))],
        Sten::Plane(d, w) => vec![box_chain(d, w, plane_box)],
        Sten::Geo(d, w) => geo_candidates(d, w).iter().map(|&n| neigh_chain(n, s)).collect(),
        Sten::Sparse(_) => Vec::new(),
    };
    if let (Sten::Sparse(sp), FitHow::Direct(Some(k)) | FitHow::Gram { k, .. }) = (v.sten, how) {
        let gk = if let FitHow::Gram { run, weight, .. } = how { Some((run, weight)) } else { None };
        let prior = prior.map(|p| (p.0, p.2.as_slice()));
        o.reused = prior.is_some();
        let (pick, chain, coeffs) = sparse_fit(&vals, s, sp, k, gk, prior, &mut o);
        let used: Vec<bool> = chain.iter().map(|c| s.nz > reach_of(c, s).dz).collect();
        o.choice = Some(pick as u8 + 1);
        o.taps = chain[0].len();
        // Taps, the orientation byte, and one bit per pool tap for each mask.
        let pool = sparse_pool(sp.depth, sp.width, pick == 1);
        let bits = |f: fn(Off) -> bool| pool.iter().filter(|t| f(**t)).count().div_ceil(8);
        o.side_bytes = side_of(&chain, &used) + 1 + pool.len().div_ceil(8) + bits(in_small) + if sp.near { bits(in_near) } else { 0 };
        return code_fast::<T>(o, (pick, &chain, &coeffs, &used), &vals, vals0, (s, s0), v, (r, tz), repeat);
    }
    let prior = prior.filter(|p| chains.get(p.0).is_some_and(|c| c.len() == p.1.len()));
    let mut lags = None;
    let mut normal = None;
    if how == FitHow::Lag && prior.is_none() {
        let t = Instant::now();
        let all: Vec<&[Off]> = chains.iter().flat_map(|c| c.iter().map(Vec::as_slice)).collect();
        let set = lag_set(&all);
        o.lagset_ms = ms(t);
        let biggest = all.iter().map(|x| x.len()).max().unwrap_or(1) + 1;
        let t = Instant::now();
        o.lags = set.len();
        lags = Lags::build(vals, s, &set, (200 * biggest).max(262_144));
        // Building the table serves the choice and every fit; book it to the fit.
        o.fit_ms += ms(t);
    }
    let pick = if let Some(p) = prior {
        o.choice = matches!(v.sten, Sten::Geo(..)).then_some(p.0 as u8);
        p.0
    } else if let Sten::Geo(d, w) = v.sten {
        let t = Instant::now();
        let c = match (&lags, how) {
            _ if v.quick => choose_fast(&vals, s, d, w).0,
            (Some(l), FitHow::Lag) => {
                let mse: Vec<f64> = chains.iter().map(|c| l.fit(&c[0]).1).collect();
                let (best, &bm) = mse.iter().enumerate().skip(1).min_by(|a, b| a.1.total_cmp(b.1)).unwrap();
                if bm < 0.95 * mse[0] { best as u8 } else { 0 }
            }
            (_, FitHow::Direct(Some(k))) => choose_geo_k(&vals, s, &chains, k),
            (_, FitHow::Gram { k, run, weight, choice: true, .. }) => {
                let (c, n) = choose_geo_gram(&vals, s, &chains, k, run, weight);
                normal = n;
                c
            }
            // The baseline's choice, so only the fit differs.
            (_, FitHow::Gram { .. }) => choose_geo_k(&vals, s, &chains, 20),
            _ => choose_geo(&vals, s, d, w),
        };
        o.choose_ms = ms(t);
        o.choice = Some(c);
        usize::from(c)
    } else {
        0
    };
    let chain = &chains[pick];
    o.taps = chain[0].len();
    let t = Instant::now();
    let used: Vec<bool> = chain.iter().map(|c| s.nz > reach_of(c, s).dz).collect();
    o.reused = prior.is_some();
    let mut split = gram::Split::default();
    let coeffs: Vec<Coeffs> = chain
        .iter()
        .zip(&used)
        .enumerate()
        .map(|(j, (c, &u))| {
            if !u {
                return Coeffs::unused(c.len());
            }
            if let Some(p) = prior {
                return p.1[j].clone();
            }
            match (&lags, how) {
                (Some(l), _) => {
                    let (k, _, r) = l.fit(c);
                    o.ridge = o.ridge.max(r);
                    k
                }
                (None, FitHow::Direct(Some(k))) => {
                    let reach = reach_of(c, s);
                    fit_gated(vals, s, &reach, &reach, 0, s.nz, k * (c.len() + 1)).0
                }
                (None, FitHow::Gram { k, run, weight, shared, .. }) => {
                    // The first stencil that fits, which holds all later ones.
                    let big = used.iter().position(|&u| u).unwrap_or(0);
                    if shared && let Some(sub) = gram::subset(&chain[big], c) {
                        let m = normal.get_or_insert_with(|| {
                            let reach = reach_of(&chain[big], s);
                            gram::Normal::build(&vals, s, &reach, &reach, (k * (chain[big].len() + 1)).max(4096), run, weight, &mut split)
                        });
                        m.solve(&sub, &mut split).0
                    } else {
                        let reach = reach_of(c, s);
                        let all: Vec<usize> = (0..c.len()).collect();
                        gram::Normal::build(&vals, s, &reach, &reach, (k * (c.len() + 1)).max(4096), run, weight, &mut split).solve(&all, &mut split).0
                    }
                }
                _ => fit(&vals, s, &reach_of(c, s), 0, s.nz),
            }
        })
        .collect();
    o.fit_ms += ms(t);
    o.fit_split = [split.gather, split.gram, split.solve];
    o.side_bytes = side_of(chain, &used) + usize::from(o.choice.is_some());
    code_fast::<T>(o, (pick, chain, &coeffs, &used), &vals, vals0, (s, s0), v, (r, tz), repeat)
}

/// Whether the encoder reads the stored chunk itself, without a copy.
fn in_place(v: Variant) -> bool {
    (v.passes.is_some() || v.fir > 0) && v.order == Order::Zyx
}

/// Encodes and decodes one chunk with a fitted chain, timing both.
#[allow(clippy::too_many_arguments)]
fn code_fast<T: Fl>(
    mut o: Outcome,
    (pick, chain, coeffs, used): (usize, &[Vec<Off>], &[Coeffs], &[bool]),
    vals: &[u32],
    vals0: &[u32],
    (s, s0): (&Shape, &Shape),
    v: Variant,
    (r, tz): (Resid, u32),
    repeat: usize,
) -> Outcome {
    let in_place = in_place(v);
    let fast: Vec<Fast<T>> = chain.iter().zip(coeffs).zip(used).map(|((c, k), &u)| fast_of(c, k, s, u)).collect();
    if v.int > 0 && repeat == 0 {
        let f32s: Vec<Fast<f32>> = chain.iter().zip(coeffs).zip(used).map(|((c, k), &u)| fast_of(c, k, s, u)).collect();
        let t = Instant::now();
        if let Some((w, scale)) = multi::forward(vals, s, chain, &f32s, r, tz, v.int.min(2)) {
            o.enc_ms = ms(t);
            o.side_bytes += 8;
            o.words = w;
            o.fitted = Some(Fitted(pick, coeffs.to_vec(), chain.to_vec(), Some(scale)));
            return o;
        }
    }
    let mut words = Vec::new();
    o.enc_ms = f64::INFINITY;
    if let Some(p) = v.passes {
        o.enc_fir_ms = f64::INFINITY;
        for _ in 0..repeat.max(1) {
            // A reused buffer keeps its pages; a fresh one is part of the time.
            let mut w = if p.reuse_out { std::mem::take(&mut words) } else { Vec::new() };
            if p.reuse_out && w.is_empty() {
                w = vec![1u32; vals.len()];
            }
            let t = Instant::now();
            if w.is_empty() {
                w = vec![0u32; vals.len()];
            }
            forward_passes::<T, true>(vals, s, &fast, r, tz, p, &mut w);
            o.enc_ms = o.enc_ms.min(ms(t));
            words = w;
            // The row sums alone, right after, so both see the same machine.
            let t = Instant::now();
            forward_passes::<T, false>(vals, s, &fast, r, tz, p, &mut []);
            o.enc_fir_ms = o.enc_fir_ms.min(ms(t));
        }
    }
    for _ in 0..if v.passes.is_some() { 0 } else { repeat.max(1) } {
        let t = Instant::now();
        let (w, f) = if v.fir > 0 {
            let lines_y = pick == 2 || matches!(v.sten, Sten::Ridge(_, _, true)) || matches!(v.sten, Sten::Sparse(_)) && pick == 1;
            blocked::forward(&vals, s, chain, coeffs, used, lines_y, v.fir, r, tz)
        } else {
            forward_fast(&vals, s, &fast, r, tz)
        };
        let e = ms(t);
        if e < o.enc_ms {
            (o.enc_ms, o.enc_fir_ms) = (e, f);
        }
        words = w;
    }
    o.fitted = Some(Fitted(pick, coeffs.to_vec(), chain.to_vec(), None));
    if repeat == 0 {
        o.words = words;
        return o;
    }
    let mut out = Vec::new();
    o.dec_ms = f64::INFINITY;
    for _ in 0..repeat.max(1) {
        let t = Instant::now();
        let waved = if v.wave {
            let f32s: Vec<Fast<f32>> = chain.iter().zip(coeffs).zip(used).map(|((c, k), &u)| fast_of(c, k, s, u)).collect();
            wave::inverse(&words, s, chain, &f32s, r, tz)
        } else {
            None
        };
        o.waved = waved.is_some();
        let (d, f) = waved.unwrap_or_else(|| inverse_fast(&words, s, &fast, r, tz, v.fir > 0));
        let e = ms(t);
        if e < o.dec_ms {
            (o.dec_ms, o.dec_fir_ms) = (e, f);
        }
        out = d;
    }
    let t = Instant::now();
    let back = if in_place { out } else { untranspose(&out, s0, v.order) };
    o.transpose_ms += ms(t);
    o.lossless = back == vals0;
    o.words = words;
    o
}

// ---------------------------------------------------------------------------
// Sparse stencils

/// The candidate taps of a sparse stencil: the box of `ridge(depth, width)`,
/// plus the rows beside it (±1, ±2 across the box's plane, ±2 along it) in the
/// three nearest slices, plus the two earlier rows of this slice (±2).
fn sparse_pool(depth: u8, width: u8, yz: bool) -> Vec<Off> {
    let mut o = ridge(depth, width, yz);
    let mut seen: HashSet<Off> = o.iter().copied().collect();
    let mut push = |t: Off| {
        if seen.insert(t) {
            o.push(t);
        }
    };
    for dz in -3..=-1 {
        for c in [-2, -1, 1, 2] {
            for a in -2..=2 {
                push(if yz { (dz, a, c) } else { (dz, c, a) });
            }
        }
    }
    for dy in -2..=-1 {
        for dx in -2..=2 {
            push((0, dy, dx));
        }
    }
    o
}

/// The pool taps the smaller edge stencil may use (as the lab's 8 × ±6 box).
fn in_small(t: Off) -> bool {
    t.0 >= -8 && t.1.abs() <= 6 && t.2.abs() <= 6
}

/// The pool taps of the third stencil (`sn`): within 3 slices and ±2.
fn in_near(t: Off) -> bool {
    t.0 >= -3 && t.1.abs() <= 2 && t.2.abs() <= 2
}

/// Equations are gathered in runs of this many neighbouring samples (one
/// contiguous load per tap and run).
const RUN: usize = 8;
/// Equations per batch of the f32 Gram kernel (a multiple of [`RUN`]).
const GB: usize = 256;

/// Normal equations of standardised samples: full symmetric `(n + 1)²` matrix
/// over intercept, taps and target (last), summed over about `want` equations.
struct Gram {
    m: usize,
    a: Vec<f64>,
    mean: f64,
    scale: f64,
}

fn moments(vals: &[u32]) -> (f64, f64) {
    let (mut sum, mut sum2, mut cnt) = (0.0f64, 0.0f64, 0usize);
    for &b in vals.iter().step_by(61) {
        let v = fval(b);
        sum += v;
        sum2 += v * v;
        cnt += 1;
    }
    let mean = sum / cnt.max(1) as f64;
    let var = sum2 / cnt.max(1) as f64 - mean * mean;
    (mean, if var > 0.0 { 1.0 / var.sqrt() } else { 1.0 })
}

/// Dot products of three columns with four others: `out[p][q] = Σ x[p] · y[q]`.
#[inline]
fn tile(x: [&[f32; GB]; 3], y: [&[f32; GB]; 4]) -> [[f32; 4]; 3] {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 is present.
        return unsafe { tile_avx2(x, y) };
    }
    x.map(|x| y.map(|y| x.iter().zip(y).map(|(a, b)| a * b).sum()))
}

/// [`tile`] with its twelve sums in registers.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn tile_avx2(x: [&[f32; GB]; 3], y: [&[f32; GB]; 4]) -> [[f32; 4]; 3] {
    use std::arch::x86_64::{_mm256_add_ps, _mm256_loadu_ps, _mm256_mul_ps, _mm256_setzero_ps, _mm256_storeu_ps};
    let mut acc = [[_mm256_setzero_ps(); 4]; 3];
    for i in (0..GB).step_by(8) {
        // SAFETY: GB is a multiple of 8, so i + 8 <= GB for every column.
        let xv = x.map(|x| unsafe { _mm256_loadu_ps(x.as_ptr().add(i)) });
        for q in 0..4 {
            // SAFETY: as above.
            let yv = unsafe { _mm256_loadu_ps(y[q].as_ptr().add(i)) };
            for p in 0..3 {
                acc[p][q] = _mm256_add_ps(acc[p][q], _mm256_mul_ps(xv[p], yv));
            }
        }
    }
    acc.map(|r| {
        r.map(|v| {
            let mut t = [0f32; 8];
            // SAFETY: `t` holds eight lanes.
            unsafe { _mm256_storeu_ps(t.as_mut_ptr(), v) };
            t.iter().sum()
        })
    })
}

impl Gram {
    fn build(vals: &[u32], s: &Shape, offs: &[Off], want: usize, (mean, scale): (f64, f64)) -> Self {
        let g = reach_of(offs, s);
        let m = offs.len() + 2;
        let mut a = vec![0.0f64; m * m];
        let span = g.dx_neg + g.dx_pos + RUN;
        if s.nz <= g.dz || s.ny <= g.dy_neg + g.dy_pos || s.nx <= span {
            return Self { m, a, mean, scale };
        }
        let (nz, ny, nx) = (s.nz - g.dz, s.ny - g.dy_neg - g.dy_pos, s.nx - span);
        let rows = nz * ny;
        let total = want.div_ceil(RUN);
        // Padded with zero columns to whole tiles.
        let mut cols = vec![[0f32; GB]; m + 3];
        cols[0] = [1.0; GB];
        let (fm, fs) = (mean as f32, scale as f32);
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 32) as usize
        };
        let mut filled = 0;
        for i in 0..total {
            // One run in each of `total` equal strata of the interior rows.
            let row = ((i * rows + ((rnd() * rows) >> 32)) / total).min(rows - 1);
            let x = g.dx_neg + ((rnd() * nx) >> 32);
            let at = ((row / ny + g.dz) * s.ny + row % ny + g.dy_neg) * s.nx + x;
            let mut load = |c: usize, st: usize| {
                let src: &[u32; RUN] = vals[st..st + RUN].try_into().unwrap();
                let dst: &mut [f32; RUN] = (&mut cols[c][filled..filled + RUN]).try_into().unwrap();
                for j in 0..RUN {
                    dst[j] = (clean(src[j]) - fm) * fs;
                }
            };
            for (t, &o) in g.offs.iter().enumerate() {
                load(t + 1, (at as isize + o) as usize);
            }
            load(m - 1, at);
            filled += RUN;
            if filled == GB || i + 1 == total {
                if filled < GB {
                    for c in &mut cols {
                        c[filled..].fill(0.0);
                    }
                }
                for p in (0..m).step_by(3) {
                    let x = [&cols[p], &cols[p + 1], &cols[p + 2]];
                    for q in (0..(p + 3).min(m)).step_by(4) {
                        let d = tile(x, [&cols[q], &cols[q + 1], &cols[q + 2], &cols[q + 3]]);
                        for (i, r) in d.iter().enumerate() {
                            for (l, &v) in r.iter().enumerate() {
                                if q + l <= p + i && p + i < m {
                                    a[(p + i) * m + q + l] += f64::from(v);
                                }
                            }
                        }
                    }
                }
                filled = 0;
            }
        }
        for p in 0..m {
            for q in 0..p {
                a[q * m + p] = a[p * m + q];
            }
        }
        Self { m, a, mean, scale }
    }

    /// Mean squared residual (standardised) and coefficients on every tap.
    fn solve(&self) -> (Coeffs, f64) {
        let (m, n) = (self.m, self.m - 1);
        let mut ata = vec![0.0; n * n];
        let mut atb = vec![0.0; n];
        for p in 0..n {
            ata[p * n..(p + 1) * n].copy_from_slice(&self.a[p * m..p * m + n]);
            atb[p] = self.a[p * m + n];
        }
        let sol = solve_spd(&mut ata, &atb, n);
        let taps = sol[1..].to_vec();
        let tap_sum: f64 = taps.iter().map(|&t| f64::from(t as f32)).sum();
        let intercept = self.mean + sol[0] / self.scale - self.mean * tap_sum;
        let sse = self.a[m * m - 1] - sol.iter().zip(&atb).map(|(c, b)| c * b).sum::<f64>();
        (Coeffs { intercept, taps }.quantized(), sse.max(0.0) / self.a[0].max(1.0))
    }

    /// Backward elimination: starting from the taps `from` (indices into the
    /// offsets), drops the tap whose removal raises the squared residual least
    /// until `keep` are left. Works on the inverse of the normal equations:
    /// the rise is `w² / inv[j][j]`, and a removal is a rank-one downdate.
    fn eliminate(&self, from: &[usize], keep: usize) -> Vec<usize> {
        let m = self.m;
        let mut id: Vec<usize> = std::iter::once(0).chain(from.iter().map(|&t| t + 1)).collect();
        let n0 = id.len();
        if n0 <= keep + 1 {
            return from.to_vec();
        }
        // Lower triangle of the inverse, by symmetric Gauss-Jordan pivots.
        let mut v = vec![0.0f64; n0 * n0];
        for i in 0..n0 {
            for j in 0..=i {
                v[i * n0 + j] = self.a[id[i] * m + id[j]];
            }
        }
        let trace: f64 = (0..n0).map(|i| v[i * n0 + i]).sum();
        for i in 0..n0 {
            v[i * n0 + i] += 1e-7 * trace / n0 as f64 + 1e-300;
        }
        let mut col = vec![0.0f64; n0];
        for k in 0..n0 {
            let d = 1.0 / v[k * n0 + k];
            for j in 0..n0 {
                col[j] = if j <= k { v[k * n0 + j] } else { v[j * n0 + k] };
            }
            for i in 0..n0 {
                let f = col[i] * d;
                for (x, c) in v[i * n0..=i * n0 + i].iter_mut().zip(&col) {
                    *x -= f * c;
                }
            }
            for j in 0..n0 {
                let x = col[j] * d;
                if j < k { v[k * n0 + j] = x } else { v[j * n0 + k] = x }
            }
            v[k * n0 + k] = -d;
        }
        // The pivots leave minus the inverse.
        for x in &mut v {
            *x = -*x;
        }
        let mut w = vec![0.0f64; n0];
        for i in 0..n0 {
            let b = self.a[id[i] * m + m - 1];
            for j in 0..i {
                w[j] += v[i * n0 + j] * b;
                w[i] += v[i * n0 + j] * self.a[id[j] * m + m - 1];
            }
            w[i] += v[i * n0 + i] * b;
        }
        let mut n = n0;
        while n > keep + 1 {
            let j = (1..n).min_by(|&a, &b| (w[a] * w[a] / v[a * n0 + a]).total_cmp(&(w[b] * w[b] / v[b * n0 + b]))).unwrap();
            // Swap tap j with the last, then drop the last.
            let l = n - 1;
            for (i, c) in col[..n].iter_mut().enumerate() {
                *c = if i <= j { v[j * n0 + i] } else { v[i * n0 + j] };
            }
            col.swap(j, l);
            for i in 0..l {
                let x = v[l * n0 + i];
                if i < j { v[j * n0 + i] = x } else if i > j { v[i * n0 + j] = x }
            }
            v[j * n0 + j] = v[l * n0 + l];
            id.swap(j, l);
            w.swap(j, l);
            let d = 1.0 / col[l];
            let wl = w[l] * d;
            for i in 0..l {
                let f = col[i] * d;
                w[i] -= col[i] * wl;
                for (x, c) in v[i * n0..=i * n0 + i].iter_mut().zip(&col) {
                    *x -= f * c;
                }
            }
            n = l;
        }
        let mut out: Vec<usize> = id[1..n].iter().map(|&i| i - 1).collect();
        out.sort_unstable();
        out
    }
}

/// Orientation, chain and coefficients of a sparse stencil.
///
/// 1. Orientation: the 4 × ±4 box in `x–z` and in `y–z`, the smaller residual.
/// 2. Normal equations of the pool (`k` per unknown), backward elimination to
///    `keep` taps, and from the same equations to two thirds as many taps
///    within 8 slices and ±6 for the chunk's edges (`sn`: as many taps, and
///    a third mask of 40 taps within 3 slices and ±2).
/// 3. Refit of each mask on `refit` fresh equations per unknown; `S19` last.
fn sparse_fit(vals: &[u32], s: &Shape, sp: SparseSpec, k: usize, gk: Option<(usize, gram::Weight)>, prior: Option<(usize, &[Vec<Off>])>, o: &mut Outcome) -> (usize, Vec<Vec<Off>>, Vec<Coeffs>) {
    let mom = moments(vals);
    let (pick, chain) = if let Some((pick, chain)) = prior {
        (pick, chain.to_vec())
    } else {
        let t = Instant::now();
        let mse = [false, true].map(|yz| {
            let b = ridge(4, 4, yz);
            Gram::build(vals, s, &b, 60 * (b.len() + 1), mom).solve().1
        });
        let pick = usize::from(mse[1] < mse[0]);
        o.choose_ms = ms(t);
        let t = Instant::now();
        let pool = sparse_pool(sp.depth, sp.width, pick == 1);
        let g = match gk {
            Some((run, w)) => {
                let reach = reach_of(&pool, s);
                let (m, a) = gram::Normal::build(vals, s, &reach, &reach, k * (pool.len() + 1), run, w, &mut gram::Split::default()).full();
                Gram { m, a, mean: mom.0, scale: mom.1 }
            }
            None => Gram::build(vals, s, &pool, k * (pool.len() + 1), mom),
        };
        let all: Vec<usize> = (0..pool.len()).collect();
        let within = |f: fn(Off) -> bool| -> Vec<usize> { all.iter().copied().filter(|&t| f(pool[t])).collect() };
        let keep = usize::from(sp.keep);
        let gram_ms = ms(t);
        let mut masks = vec![g.eliminate(&all, keep), g.eliminate(&within(in_small), if sp.near { keep } else { keep * 2 / 3 })];
        if sp.near {
            masks.push(g.eliminate(&within(in_near), 40));
        }
        let mut chain: Vec<Vec<Off>> = masks.iter().map(|m| m.iter().map(|&t| pool[t]).collect()).collect();
        chain.push(s19());
        o.select_ms = ms(t);
        if std::env::var_os("E9_TIMES").is_some() { eprintln!("gram {gram_ms:.1} eliminate {:.1}", o.select_ms - gram_ms); }
        (pick, chain)
    };
    let t = Instant::now();
    let coeffs = chain
        .iter()
        .map(|c| {
            if s.nz <= reach_of(c, s).dz {
                return Coeffs::unused(c.len());
            }
            let want = (usize::from(sp.refit) * (c.len() + 1)).max(4000);
            if let Some((run, w)) = gk {
                let (reach, all) = (reach_of(c, s), (0..c.len()).collect::<Vec<_>>());
                let mut t = gram::Split::default();
                return gram::Normal::build(vals, s, &reach, &reach, want, run, w, &mut t).solve(&all, &mut t).0;
            }
            Gram::build(vals, s, c, want, mom).solve().0
        })
        .collect();
    o.fit_ms = o.select_ms + ms(t);
    (pick, chain, coeffs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rng(state: &mut u64) -> u32 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state >> 16) as u32
    }

    fn check<T: Fl>(vals: &[u32], s: &Shape, chain: &[Vec<Off>], r: Resid, tz: u32, gain: f64) {
        let mut st = 0x9E37_79B9_7F4A_7C15u64;
        let fast: Vec<Fast<T>> = chain
            .iter()
            .map(|c| {
                let taps = c.iter().map(|_| gain * (f64::from(rng(&mut st) % 1000) / 1000.0 - 0.4)).collect();
                fast_of(c, &Coeffs { intercept: 0.25, taps }, s, s.nz > reach_of(c, s).dz)
            })
            .collect();
        let want = forward_fast(vals, s, &fast, r, tz).0;
        for spec in ["p", "pn", "pc", "pb1", "pb3", "pb16n"] {
            let mut got = vec![7u32; vals.len()];
            forward_passes::<T, true>(vals, s, &fast, r, tz, Passes::parse(spec).unwrap(), &mut got);
            assert!(got == want, "{spec} {r:?} tz={tz} shape {}x{}x{}", s.nz, s.ny, s.nx);
        }
        assert!(inverse_fast(&want, s, &fast, r, tz, true).0 == vals);
        // The wavefront decoder on the same float32 taps, where it applies.
        if std::any::TypeId::of::<T>() == std::any::TypeId::of::<f32>() {
            let same: Vec<Fast<f32>> = fast.iter().zip(chain).map(|(f, c)| {
                let mut g = fast_of::<f32>(c, &Coeffs { intercept: 0.25, taps: vec![0.0; c.len()] }, s, f.used);
                for (to, from) in g.vec.iter_mut().zip(&f.vec).chain(g.ser.iter_mut().zip(&f.ser)) {
                    to.1 = *(&from.1 as &dyn std::any::Any).downcast_ref::<f32>().unwrap();
                }
                g
            }).collect();
            for slices in 1..=4 {
                let mut out = vec![5u32; want.len()];
                if multi::inverse_into(&want, &mut out, s, chain, &same, r, tz, slices).is_some() {
                    MULTI.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    assert!(out == vals, "multi {slices} {r:?} tz={tz} shape {}x{}x{}", s.nz, s.ny, s.nx);
                }
            }
            if let Some(d) = wave::inverse(&want, s, chain, &same, r, tz) {
                WAVED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                assert!(d.0 == vals, "wave {r:?} tz={tz} shape {}x{}x{}", s.nz, s.ny, s.nx);
            }
        }
    }

    /// The restructured pass writes the words of `forward_fast` on every
    /// shape, fold, trim and on non-finite samples and overflowing guesses.
    #[test]
    fn passes_match_forward_fast() {
        let mut st = 88_172_645_463_325_252u64;
        for (nz, ny, nx) in [(1, 1, 1), (2, 3, 2), (5, 6, 7), (6, 5, 13), (17, 9, 18), (18, 20, 37), (16, 18, 64)] {
            let s = Shape::new(nz, ny, nx);
            let n = nz * ny * nx;
            for yz in [false, true] {
                for chain in [box_chain(14, 8, |d, w| ridge(d, w, yz)), box_chain(4, 2, |d, w| ridge(d, w, yz)), vec![s19()]] {
                    for tz in [0u32, 1, 13, 23] {
                        for kind in 0..3 {
                            let vals: Vec<u32> = (0..n)
                                .map(|_| {
                                    let b = match kind {
                                        // Any pattern: NaN, infinities, overflow.
                                        0 => rng(&mut st),
                                        // Sign flips around zero.
                                        1 => (f64::from(rng(&mut st) % 2001) as f32 / 500.0 - 2.0).to_bits(),
                                        // Finite, with one late NaN.
                                        _ => (1.0 + f64::from(rng(&mut st) % 1000) as f32).to_bits(),
                                    };
                                    b & !((1u32 << tz) - 1)
                                })
                                .enumerate()
                                .map(|(i, b)| if kind == 2 && i == n * 3 / 4 { 0x7FC0_0000 & !((1u32 << tz) - 1) } else { b })
                                .collect();
                            for gain in [0.1, 1e30] {
                                check::<f32>(&vals, &s, &chain, Resid::Smag, tz, gain);
                                check::<f64>(&vals, &s, &chain, Resid::Smag, tz, gain);
                            }
                        }
                    }
                    let ints: Vec<u32> = (0..n).map(|_| ((rng(&mut st) % 4001) as f32 - 2000.0).to_bits()).collect();
                    for gain in [0.1, 0.5, 1e30, 1e38] {
                        check::<f32>(&ints, &s, &chain, Resid::Int, 0, gain);
                        check::<f64>(&ints, &s, &chain, Resid::Int, 0, gain);
                    }
                }
            }
        }
        let n = WAVED.load(std::sync::atomic::Ordering::Relaxed);
        println!("wave decoder ran {n} times");
        let n = MULTI.load(std::sync::atomic::Ordering::Relaxed);
        println!("multi-slice decoder ran {n} times");
        assert!(n > 0);
        assert!(n > 100);
    }

    static WAVED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static MULTI: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// Rounding at and next to every half, and beyond the clamp.
    /// Sparse stencils: taps in the rows beside the box and two rows up.
    #[test]
    fn multi_slice_decoder_on_sparse_stencils() {
        let mut st = 0xD1B5_4A32_D192_ED03u64;
        for (nz, ny, nx) in [(24, 23, 57), (19, 8, 40), (3, 16, 33), (1, 16, 33), (7, 31, 96)] {
            let s = Shape::new(nz, ny, nx);
            for yz in [false, true] {
                let mut chain: Vec<Vec<Off>> = [(3, 16), (3, 8)]
                    .iter()
                    .map(|&(one_in, depth)| {
                        sparse_pool(16, 8, yz).into_iter().filter(|&d| d.0 >= -depth && (d == (0, 0, -1) && one_in % 2 == 1 || rng(&mut st) % one_in == 0)).collect()
                    })
                    .collect();
                chain.push(s19());
                let vals: Vec<u32> = (0..s.len()).map(|_| ((rng(&mut st) % 4096) as f32 / 512.0).to_bits()).collect();
                let tz = crate::bits::common_trailing_zeros(&vals);
                for (r, tz) in [(Resid::Smag, 0), (Resid::Smag, tz)] {
                    let before = MULTI.load(std::sync::atomic::Ordering::Relaxed);
                    check::<f32>(&vals, &s, &chain, r, tz, 0.01);
                    assert!(MULTI.load(std::sync::atomic::Ordering::Relaxed) > before, "did not run: {nz}x{ny}x{nx} yz {yz} {r:?} {tz}");
                }
            }
        }
    }

    /// The 16-bit variant: exact for every number of slices on either side.
    #[test]
    fn int16_round_trips() {
        let mut st = 0xA076_1D64_78BD_642Fu64;
        let mut ran = 0;
        for (nz, ny, nx) in [(24, 23, 57), (19, 8, 40), (3, 16, 33), (1, 25, 70), (17, 31, 96), (21, 12, 41)] {
            let s = Shape::new(nz, ny, nx);
            for kind in 0..5 {
                for sten in 0..6 {
                    let mut chain: Vec<Vec<Off>> = match sten {
                        0 | 1 => box_chain(14, 8, |d, w| ridge(d, w, sten == 1)),
                        2 => vec![s19()],
                        3 => vec![Neigh::P6.offsets()],
                        // With the west neighbour, then without.
                        _ => vec![sparse_pool(16, 8, false).into_iter().filter(|&d| if d == (0, 0, -1) { sten == 4 } else { rng(&mut st) % 4 == 0 }).collect(), s19()],
                    };
                    chain.dedup();
                    let vals: Vec<u32> = (0..s.len())
                        .map(|i| {
                            let v = (rng(&mut st) % 4096) as f32;
                            match kind {
                                0 => v / 512.0 - 3.0,
                                1 => v - 2000.0,
                                2 => v * 1e-20,
                                3 if i % 1009 == 7 => v * 1e9,
                                3 => v / 3.0,
                                _ => v * 40.0 - 70_000.0,
                            }
                            .to_bits()
                        })
                        .collect();
                    let r = if kind == 1 || kind == 4 { Resid::Int } else { Resid::Smag };
                    let tz = if r == Resid::Int { 0 } else { crate::bits::common_trailing_zeros(&vals) };
                    let fast: Vec<Fast<f32>> = chain
                        .iter()
                        .map(|c| {
                            let taps = c.iter().map(|_| 0.02 * (f64::from(rng(&mut st) % 1000) / 1000.0 - 0.4)).collect();
                            fast_of(c, &Coeffs { intercept: 0.25, taps }, &s, s.nz > reach_of(c, &s).dz)
                        })
                        .collect();
                    let Some((want, scale)) = multi::forward(&vals, &s, &chain, &fast, r, tz, 1) else { panic!("encoder did not run: {nz}x{ny}x{nx} kind {kind} stencil {sten}") };
                    assert!(multi::forward(&vals, &s, &chain, &fast, r, tz, 2).unwrap().0 == want, "encoder {nz}x{ny}x{nx} kind {kind}");
                    for slices in 1..=4 {
                        let mut out = vec![9u32; vals.len()];
                        multi::inverse_int_into(&want, &mut out, &s, &chain, &fast, scale, r, tz, slices).unwrap();
                        assert!(out == vals, "decoder {slices}: {nz}x{ny}x{nx} kind {kind} stencil {sten}");
                    }
                    ran += 1;
                }
            }
        }
        assert!(ran == 180, "ran on {ran}");
    }

    #[test]
    fn int_fold_rounds_like_the_scalar_fold() {
        let mut p = vec![0.0f32, -0.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e30, -1e30, 16_777_216.0, -16_777_217.0, 8_388_607.5, 8_388_609.0, 0.499_999_97];
        for i in -5000..5000 {
            let h = i as f32 / 2.0;
            p.extend([h, f32::from_bits(h.to_bits() + 1), f32::from_bits(h.to_bits().saturating_sub(1))]);
        }
        let x = vec![(-3.0f32).to_bits(); p.len()];
        let mut out = vec![0u32; p.len()];
        fold_row(Resid::Int, 0, &x, &p, &mut out);
        for (i, &v) in p.iter().enumerate() {
            assert_eq!(out[i], Resid::Int.forward(x[i], v.pred_bits(), 0), "{v}");
        }
    }
}
