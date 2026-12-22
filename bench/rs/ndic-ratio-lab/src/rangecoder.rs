//! An LZMA-style binary range coder (11-bit adaptive probabilities, shift 5)
//! and a context model for folded residual words.
//!
//! The residual model codes each word in raster order as
//! 1. its top bit (the `smag` sign-mismatch flag, or the sign of a huge
//!    residual), in a context of the neighbours' magnitude classes;
//! 2. the bit length `k` of the low 31 bits, through a 5-level bit tree, in
//!    the same context (split by the flag);
//! 3. the first few bits below the leading one through an adaptive bit tree
//!    per `(flag, k)`, and the rest as raw (bypass) bits — at that depth the
//!    residual of noisy data is uniform.
//!
//! The neighbour classes are those of the already coded `W`, `N` (averaged)
//! and `U` (or nothing) samples, which is what makes the model adapt to the
//! local noise level and to the magnitude-dependent size of a ULP.

use crate::Shape;

const PROB_BITS: u32 = 11;
/// The initial probability of a zero (½).
pub const PROB_INIT: u16 = 1 << (PROB_BITS - 1);
const MOVE_BITS: u32 = 5;
const TOP: u32 = 1 << 24;

/// The range encoder.
pub struct Encoder {
    low: u64,
    range: u32,
    cache: u8,
    cache_size: u64,
    out: Vec<u8>,
}

impl Default for Encoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Encoder {
    /// A fresh encoder.
    #[must_use]
    pub fn new() -> Self {
        Self {
            low: 0,
            range: u32::MAX,
            cache: 0,
            cache_size: 1,
            out: Vec::new(),
        }
    }

    fn shift_low(&mut self) {
        if (self.low as u32) < 0xFF00_0000 || (self.low >> 32) != 0 {
            let carry = (self.low >> 32) as u8;
            let mut temp = self.cache;
            loop {
                self.out.push(temp.wrapping_add(carry));
                temp = 0xFF;
                self.cache_size -= 1;
                if self.cache_size == 0 {
                    break;
                }
            }
            self.cache = ((self.low >> 24) & 0xFF) as u8;
        }
        self.cache_size += 1;
        self.low = (self.low & 0x00FF_FFFF) << 8;
    }

    /// Codes `bit` with the adaptive probability `p` (of a zero).
    #[inline]
    pub fn bit(&mut self, p: &mut u16, bit: u32) {
        let bound = (self.range >> PROB_BITS) * u32::from(*p);
        if bit == 0 {
            self.range = bound;
            *p += ((1u16 << PROB_BITS) - *p) >> MOVE_BITS;
        } else {
            self.low += u64::from(bound);
            self.range -= bound;
            *p -= *p >> MOVE_BITS;
        }
        while self.range < TOP {
            self.range <<= 8;
            self.shift_low();
        }
    }

    /// Codes the low `n` bits of `v` with probability ½ each, most
    /// significant first.
    #[inline]
    pub fn direct(&mut self, v: u32, n: u32) {
        for i in (0..n).rev() {
            self.range >>= 1;
            if (v >> i) & 1 == 1 {
                self.low += u64::from(self.range);
            }
            while self.range < TOP {
                self.range <<= 8;
                self.shift_low();
            }
        }
    }

    /// Codes the low `n` bits of `sym` through the bit tree `probs`
    /// (`1 << n` entries).
    #[inline]
    pub fn tree(&mut self, probs: &mut [u16], sym: u32, n: u32) {
        let mut m = 1usize;
        for i in (0..n).rev() {
            let b = (sym >> i) & 1;
            self.bit(&mut probs[m], b);
            m = (m << 1) | b as usize;
        }
    }

    /// Flushes and returns the coded bytes.
    #[must_use]
    pub fn finish(mut self) -> Vec<u8> {
        for _ in 0..5 {
            self.shift_low();
        }
        self.out
    }
}

/// The range decoder.
pub struct Decoder<'a> {
    code: u32,
    range: u32,
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Decoder<'a> {
    /// Starts decoding `buf`.
    #[must_use]
    pub fn new(buf: &'a [u8]) -> Self {
        let mut d = Self {
            code: 0,
            range: u32::MAX,
            buf,
            pos: 0,
        };
        for _ in 0..5 {
            d.code = (d.code << 8) | u32::from(d.next());
        }
        d
    }

    #[inline]
    fn next(&mut self) -> u8 {
        let b = self.buf.get(self.pos).copied().unwrap_or(0);
        self.pos += 1;
        b
    }

    #[inline]
    fn normalize(&mut self) {
        while self.range < TOP {
            self.range <<= 8;
            self.code = (self.code << 8) | u32::from(self.next());
        }
    }

    /// Decodes a bit coded with [`Encoder::bit`].
    #[inline]
    pub fn bit(&mut self, p: &mut u16) -> u32 {
        let bound = (self.range >> PROB_BITS) * u32::from(*p);
        let b = if self.code < bound {
            self.range = bound;
            *p += ((1u16 << PROB_BITS) - *p) >> MOVE_BITS;
            0
        } else {
            self.code -= bound;
            self.range -= bound;
            *p -= *p >> MOVE_BITS;
            1
        };
        self.normalize();
        b
    }

    /// Decodes `n` bits coded with [`Encoder::direct`].
    #[inline]
    pub fn direct(&mut self, n: u32) -> u32 {
        let mut v = 0;
        for _ in 0..n {
            self.range >>= 1;
            let b = if self.code >= self.range {
                self.code -= self.range;
                1
            } else {
                0
            };
            v = (v << 1) | b;
            self.normalize();
        }
        v
    }

    /// Decodes a symbol coded with [`Encoder::tree`].
    #[inline]
    pub fn tree(&mut self, probs: &mut [u16], n: u32) -> u32 {
        let mut m = 1usize;
        for _ in 0..n {
            let b = self.bit(&mut probs[m]);
            m = (m << 1) | b as usize;
        }
        (m - (1 << n)) as u32
    }
}

// ####################################################################
// Residual context model
// ####################################################################

/// Classes: 0..=31 bit length of a word's low 31 bits, 32 = flag set,
/// 33 = neighbour absent.
const NCLS: usize = 34;
const NCTX: usize = NCLS * NCLS;
/// Adaptively modelled bits below the leading one, without / with the flag.
const MODEL_BITS: [u32; 2] = [4, 9];

struct Model {
    flag: Vec<u16>,
    k: Vec<u16>,
    mant: Vec<u16>,
}

impl Model {
    fn new() -> Self {
        Self {
            flag: vec![PROB_INIT; NCTX],
            k: vec![PROB_INIT; 2 * NCTX * 32],
            mant: vec![PROB_INIT; 2 * 32 * (1 << MODEL_BITS[1])],
        }
    }
}

#[inline]
fn class(v: u32) -> u8 {
    if v & 0x8000_0000 != 0 {
        32
    } else {
        (32 - v.leading_zeros()) as u8
    }
}

#[inline]
fn context(cls: &[u8], s: &Shape, z: usize, y: usize, x: usize, i: usize) -> usize {
    let u = if z > 0 { cls[i - s.sz()] as usize } else { NCLS - 1 };
    let wn = match (x > 0, y > 0) {
        (true, true) => (cls[i - 1] as usize + cls[i - s.sy()] as usize).div_ceil(2),
        (true, false) => cls[i - 1] as usize,
        (false, true) => cls[i - s.sy()] as usize,
        (false, false) => NCLS - 1,
    };
    u * NCLS + wn
}

/// Codes a folded residual stream with the context model.
#[must_use]
pub fn encode_residuals(res: &[u32], s: &Shape) -> Vec<u8> {
    let mut m = Model::new();
    let mut enc = Encoder::new();
    let mut cls = vec![0u8; res.len()];
    let mut i = 0;
    for z in 0..s.nz {
        for y in 0..s.ny {
            for x in 0..s.nx {
                let ctx = context(&cls, s, z, y, x, i);
                let v = res[i];
                let flag = (v >> 31) as usize;
                enc.bit(&mut m.flag[ctx], flag as u32);
                let low = v & 0x7FFF_FFFF;
                let k = 32 - low.leading_zeros();
                let kb = (flag * NCTX + ctx) * 32;
                enc.tree(&mut m.k[kb..kb + 32], k, 5);
                if k >= 2 {
                    let below = k - 1;
                    let nm = below.min(MODEL_BITS[flag]);
                    let top = (low >> (below - nm)) & ((1 << nm) - 1);
                    let mb = (flag * 32 + k as usize) * (1 << MODEL_BITS[1]);
                    enc.tree(&mut m.mant[mb..mb + (1 << nm)], top, nm);
                    enc.direct(low, below - nm);
                }
                cls[i] = class(v);
                i += 1;
            }
        }
    }
    enc.finish()
}

/// Inverse of [`encode_residuals`].
#[must_use]
pub fn decode_residuals(buf: &[u8], s: &Shape) -> Vec<u32> {
    let mut m = Model::new();
    let mut dec = Decoder::new(buf);
    let mut out = vec![0u32; s.len()];
    let mut cls = vec![0u8; s.len()];
    let mut i = 0;
    for z in 0..s.nz {
        for y in 0..s.ny {
            for x in 0..s.nx {
                let ctx = context(&cls, s, z, y, x, i);
                let flag = dec.bit(&mut m.flag[ctx]) as usize;
                let kb = (flag * NCTX + ctx) * 32;
                let k = dec.tree(&mut m.k[kb..kb + 32], 5);
                let low = if k == 0 {
                    0
                } else if k == 1 {
                    1
                } else {
                    let below = k - 1;
                    let nm = below.min(MODEL_BITS[flag]);
                    let mb = (flag * 32 + k as usize) * (1 << MODEL_BITS[1]);
                    let top = dec.tree(&mut m.mant[mb..mb + (1 << nm)], nm);
                    let rest = dec.direct(below - nm);
                    (1 << below) | (top << (below - nm)) | rest
                };
                let v = ((flag as u32) << 31) | low;
                out[i] = v;
                cls[i] = class(v);
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn residual_coder_round_trips() {
        let s = Shape::new(3, 17, 29);
        let mut state = 12345u32;
        let v: Vec<u32> = (0..s.len())
            .map(|i| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                match i % 5 {
                    0 => state,
                    1 => state >> 20,
                    2 => 0,
                    3 => 1,
                    _ => state >> 3,
                }
            })
            .collect();
        let enc = encode_residuals(&v, &s);
        assert_eq!(decode_residuals(&enc, &s), v);
    }
}
