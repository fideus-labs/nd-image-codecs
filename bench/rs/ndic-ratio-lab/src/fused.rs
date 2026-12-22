//! Float prediction fused with a prediction-aware range coder for `smag`
//! residuals (backend `rcp`).
//!
//! A `smag` residual counts ULPs of the prediction's binade, so its expected
//! bit length is about `log2(σ / ulp(p))`: it depends on the local error
//! level `σ` *and* on the magnitude of the prediction `p`, which a coder that
//! only sees residuals cannot know. Here the decoder rebuilds `p` before it
//! decodes each residual (prediction and decoding interleave), so the
//! contexts can use it:
//!
//! - `σ̂`: the mean real-valued error `|x − p|` of the causal neighbours
//!   `W, N, NW, NE, U`, regularised by a running mean;
//! - `qa`: expected residual bit length `log2(σ̂ / ulp)` in half bits;
//! - `qb`: `log2(|p| / σ̂)` in half bits — how likely noise is to flip the
//!   sign of the sample (the `smag` flag);
//! - `qe`: the binary exponent of `σ̂`, which is what the magnitude of a
//!   sign-flipped sample (coded raw) is distributed around.

use crate::Shape;
use crate::bits::{smag_residual_w, smag_unresidual_w, trim, untrim};
use crate::predict::{FloatPred, Predictor, fval, quantize, round_pred};
use crate::rangecoder::{Decoder, Encoder, PROB_INIT};

const QA: usize = 64;
const QB: usize = 16;
const QE: usize = 64;
const MANT0: u32 = 4;
const MANT1: u32 = 9;

struct Model {
    flag: Vec<u16>,
    k0: Vec<u16>,
    k1: Vec<u16>,
    mant0: Vec<u16>,
    mant1: Vec<u16>,
}

impl Model {
    fn new() -> Self {
        Self {
            flag: vec![PROB_INIT; QB * 8],
            k0: vec![PROB_INIT; QA * 4 * 32],
            k1: vec![PROB_INIT; QE * 32],
            mant0: vec![PROB_INIT; 32 * (1 << MANT0)],
            mant1: vec![PROB_INIT; (QE / 2) * 32 * (1 << MANT1)],
        }
    }
}

/// Monotone piecewise-linear `log2` from the float bits (exact at powers of
/// two, deterministic on every platform).
#[inline]
fn log2f(v: f32) -> f32 {
    let b = v.to_bits() & 0x7FFF_FFFF;
    ((b >> 23) as f32 - 127.0) + (b & 0x7F_FFFF) as f32 * (1.0 / 8_388_608.0)
}

#[derive(Clone, Copy)]
struct Ctx {
    flag: usize,
    k0: usize,
    qe: usize,
}

struct State {
    err: Vec<f32>,
    running: f32,
}

impl State {
    fn new(n: usize) -> Self {
        Self {
            err: vec![0.0; n],
            running: 0.0,
        }
    }

    #[inline]
    fn sigma(&self, s: &Shape, z: usize, y: usize, x: usize, i: usize) -> f32 {
        let mut sum = self.running;
        let mut n = 1.0f32;
        if x > 0 {
            sum += self.err[i - 1];
            n += 1.0;
        }
        if y > 0 {
            sum += self.err[i - s.sy()];
            n += 1.0;
            if x > 0 {
                sum += self.err[i - s.sy() - 1];
                n += 1.0;
            }
            if x + 1 < s.nx {
                sum += self.err[i - s.sy() + 1];
                n += 1.0;
            }
        }
        if z > 0 {
            sum += 2.0 * self.err[i - s.sz()];
            n += 2.0;
        }
        sum / n
    }

    #[inline]
    fn update(&mut self, i: usize, x: u32, p: u32) {
        let e = (fval(x) - fval(p)).abs() as f32;
        let e = if e.is_finite() { e } else { 0.0 };
        self.err[i] = e;
        self.running += (e - self.running) * (1.0 / 64.0);
    }
}

#[inline]
fn context(p: u32, sigma: f32, tz: u32) -> Ctx {
    let pe = ((p >> 23) & 0xFF).max(1) as f32;
    let ls = log2f(sigma);
    let ek = ls - (pe - 150.0 + tz as f32);
    let qa = ((ek * 2.0).floor() as i32 + 8).clamp(0, QA as i32 - 1) as usize;
    let lp = log2f(f32::from_bits(p & 0x7FFF_FFFF));
    let qb = (((lp - ls) * 2.0).floor() as i32 + 8).clamp(0, QB as i32 - 1) as usize;
    let se = ((sigma.to_bits() >> 23) & 0xFF) as i32;
    let qe = (se - 64).clamp(0, QE as i32 - 1) as usize;
    Ctx {
        flag: qb * 8 + (qa >> 3),
        k0: qa * 4 + (qb >> 2),
        qe,
    }
}

#[inline]
fn code(enc: &mut Encoder, m: &mut Model, c: Ctx, r: u32) {
    let flag = r >> 31;
    enc.bit(&mut m.flag[c.flag], flag);
    let low = r & 0x7FFF_FFFF;
    let k = 32 - low.leading_zeros();
    let (nmax, mant) = if flag == 0 {
        enc.tree(&mut m.k0[c.k0 * 32..c.k0 * 32 + 32], k, 5);
        let base = k as usize * (1 << MANT0);
        (MANT0, &mut m.mant0[base..base + (1 << MANT0)])
    } else {
        enc.tree(&mut m.k1[c.qe * 32..c.qe * 32 + 32], k, 5);
        let base = ((c.qe / 2) * 32 + k as usize) * (1 << MANT1);
        (MANT1, &mut m.mant1[base..base + (1 << MANT1)])
    };
    if k >= 2 {
        let below = k - 1;
        let nm = below.min(nmax);
        enc.tree(mant, (low >> (below - nm)) & ((1 << nm) - 1), nm);
        enc.direct(low, below - nm);
    }
}

#[inline]
fn decode_one(dec: &mut Decoder, m: &mut Model, c: Ctx) -> u32 {
    let flag = dec.bit(&mut m.flag[c.flag]);
    let (k, nmax, mant) = if flag == 0 {
        let k = dec.tree(&mut m.k0[c.k0 * 32..c.k0 * 32 + 32], 5);
        let base = k as usize * (1 << MANT0);
        (k, MANT0, &mut m.mant0[base..base + (1 << MANT0)])
    } else {
        let k = dec.tree(&mut m.k1[c.qe * 32..c.qe * 32 + 32], 5);
        let base = ((c.qe / 2) * 32 + k as usize) * (1 << MANT1);
        (k, MANT1, &mut m.mant1[base..base + (1 << MANT1)])
    };
    let low = match k {
        0 => 0,
        1 => 1,
        _ => {
            let below = k - 1;
            let nm = below.min(nmax);
            let top = dec.tree(mant, nm);
            let rest = dec.direct(below - nm);
            (1 << below) | (top << (below - nm)) | rest
        }
    };
    (flag << 31) | low
}

/// Float bits of 2^23, whose unit in the last place is exactly 1: the
/// contexts of an integer residual are those of a prediction in that binade.
const UNIT_BINADE: u32 = 0x4B00_0000;

/// An integer residual as the coder's sign/magnitude word.
#[inline]
fn int_word(x: u32, p: u32) -> u32 {
    let r = (f32::from_bits(x) as i32).wrapping_sub(round_pred(p));
    if r < 0 { (1 << 31) | r.unsigned_abs() } else { r as u32 }
}

#[inline]
fn int_value(r: u32, p: u32) -> u32 {
    let m = (r & 0x7FFF_FFFF) as i32;
    let d = if r >> 31 == 1 { -m } else { m };
    (round_pred(p).wrapping_add(d) as f32).to_bits()
}

/// Encodes float bits; returns `(side, payload)`. With `int`, every value is
/// an integer (see [`crate::predict::integer_valued`]) and the residual is
/// `x − round(p)`.
#[must_use]
pub fn encode(bits: &[u32], s: &Shape, kind: FloatPred, tz: u32, int: bool) -> (Vec<u8>, Vec<u8>) {
    let (pred, side) = Predictor::fit(kind, bits, s);
    let w = 32 - tz;
    let mut m = Model::new();
    let mut st = State::new(bits.len());
    let mut enc = Encoder::new();
    let mut i = 0;
    for z in 0..s.nz {
        for y in 0..s.ny {
            for x in 0..s.nx {
                let p = pred.predict(bits, s, z, y, x, i);
                if int {
                    let c = context(UNIT_BINADE, st.sigma(s, z, y, x, i), 0);
                    code(&mut enc, &mut m, c, int_word(bits[i], p));
                } else {
                    let c = context(p, st.sigma(s, z, y, x, i), tz);
                    let pt = trim(quantize(p, tz), tz);
                    code(&mut enc, &mut m, c, smag_residual_w(trim(bits[i], tz), pt, w));
                }
                st.update(i, bits[i], p);
                i += 1;
            }
        }
    }
    (side, enc.finish())
}

/// Inverse of [`encode`].
#[must_use]
pub fn decode(side: &[u8], payload: &[u8], s: &Shape, kind: FloatPred, tz: u32, int: bool) -> Vec<u32> {
    let pred = Predictor::from_side(kind, side, s);
    let w = 32 - tz;
    let mut m = Model::new();
    let mut st = State::new(s.len());
    let mut dec = Decoder::new(payload);
    let mut out = vec![0u32; s.len()];
    let mut i = 0;
    for z in 0..s.nz {
        for y in 0..s.ny {
            for x in 0..s.nx {
                let p = pred.predict(&out, s, z, y, x, i);
                if int {
                    let c = context(UNIT_BINADE, st.sigma(s, z, y, x, i), 0);
                    out[i] = int_value(decode_one(&mut dec, &mut m, c), p);
                } else {
                    let c = context(p, st.sigma(s, z, y, x, i), tz);
                    let pt = trim(quantize(p, tz), tz);
                    let r = decode_one(&mut dec, &mut m, c);
                    out[i] = untrim(smag_unresidual_w(r, pt, w), tz);
                }
                st.update(i, out[i], p);
                i += 1;
            }
        }
    }
    out
}
