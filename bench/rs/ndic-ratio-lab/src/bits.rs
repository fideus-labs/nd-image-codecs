//! Bijections on 32-bit words: the IEEE order map and the residual sign folds.

/// `fmap`: the monotone IEEE-754 order map. Negative floats flip every bit,
/// non-negative floats set the sign bit, so unsigned integer order equals
/// numeric order. A bijection over all 2³² patterns (NaN payloads, ±Inf,
/// −0.0 and denormals included).
#[inline]
#[must_use]
pub fn fmap(bits: u32) -> u32 {
    if bits & 0x8000_0000 != 0 {
        !bits
    } else {
        bits | 0x8000_0000
    }
}

/// Inverse of [`fmap`].
#[inline]
#[must_use]
pub fn funmap(v: u32) -> u32 {
    if v & 0x8000_0000 != 0 {
        v & 0x7FFF_FFFF
    } else {
        !v
    }
}

/// `zigzag`: `0, -1, 1, -2, …` → `0, 1, 2, 3, …`.
#[inline]
#[must_use]
pub fn zigzag(r: i32) -> u32 {
    ((r << 1) ^ (r >> 31)) as u32
}

/// Inverse of [`zigzag`].
#[inline]
#[must_use]
pub fn unzigzag(v: u32) -> i32 {
    ((v >> 1) as i32) ^ -((v & 1) as i32)
}

/// `signmag`: `|r| << 1 | sign`. Unlike zigzag it keeps trailing zero bits
/// of the residual zero (zigzag turns them into copies of the sign).
/// `i32::MIN` maps to 1, the one odd code no other residual reaches.
#[inline]
#[must_use]
pub fn signmag(r: i32) -> u32 {
    (r.unsigned_abs() << 1) | u32::from(r < 0)
}

/// Inverse of [`signmag`].
#[inline]
#[must_use]
pub fn unsignmag(v: u32) -> i32 {
    let mag = v >> 1;
    if v & 1 == 0 {
        mag as i32
    } else if mag == 0 {
        i32::MIN
    } else {
        -(mag as i32)
    }
}

/// Rounds an f32 bit pattern to `m` mantissa bits, to nearest, ties to
/// even (lossy; relative error at most 2^-(m+1)). Inf and NaN pass through;
/// a value that would round past the largest finite one is clamped below it.
#[must_use]
pub fn round_mantissa(b: u32, m: u32) -> u32 {
    if m >= 23 || (b >> 23) & 0xff == 0xff {
        return b;
    }
    let d = 23 - m;
    let (sign, mag) = (b & 0x8000_0000, b & 0x7fff_ffff);
    let (half, mask) = (1u32 << (d - 1), (1u32 << d) - 1);
    let low = mag & mask;
    let mut r = mag & !mask;
    if low > half || (low == half && (r >> d) & 1 == 1) {
        r += 1 << d;
    }
    if r >= 0x7f80_0000 {
        r = 0x7f7f_ffff & !mask;
    }
    sign | r
}

/// How a signed residual is folded to an unsigned word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fold {
    /// Two's complement as is.
    None,
    /// See [`zigzag`].
    Zigzag,
    /// See [`signmag`].
    Signmag,
}

impl Fold {
    /// Folds a residual.
    #[inline]
    #[must_use]
    pub fn fold(self, r: i32) -> u32 {
        match self {
            Self::None => r as u32,
            Self::Zigzag => zigzag(r),
            Self::Signmag => signmag(r),
        }
    }

    /// Unfolds a residual.
    #[inline]
    #[must_use]
    pub fn unfold(self, v: u32) -> i32 {
        match self {
            Self::None => v as i32,
            Self::Zigzag => unzigzag(v),
            Self::Signmag => unsignmag(v),
        }
    }

    /// Short name for reports.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "twos",
            Self::Zigzag => "zigzag",
            Self::Signmag => "signmag",
        }
    }
}

/// The largest common count of trailing zero bits over the non-zero
/// magnitudes of `bits`, capped at 23 (the mantissa) — e.g. 13 for float16
/// data stored as float32. ±0 is compatible with any count.
#[must_use]
pub fn common_trailing_zeros(bits: &[u32]) -> u32 {
    let mut tz = 23u32;
    for &b in bits {
        let m = b & 0x7FFF_FFFF;
        if m != 0 {
            tz = tz.min(m.trailing_zeros());
            if tz == 0 {
                break;
            }
        }
    }
    tz
}

/// Drops `tz` known-zero low bits: the sign moves to bit `31 − tz`.
#[inline]
#[must_use]
pub fn trim(b: u32, tz: u32) -> u32 {
    ((b & 0x8000_0000) >> tz) | ((b & 0x7FFF_FFFF) >> tz)
}

/// Inverse of [`trim`].
#[inline]
#[must_use]
pub fn untrim(t: u32, tz: u32) -> u32 {
    let w = 32 - tz;
    let sign = (t >> (w - 1)) & 1;
    (sign << 31) | ((t & ((1u32 << (w - 1)) - 1)) << tz)
}

#[inline]
fn wmask(w: u32) -> u32 {
    if w >= 32 { u32::MAX } else { (1u32 << w) - 1 }
}

/// [`fmap`] on `w`-bit words (sign at bit `w − 1`).
#[inline]
#[must_use]
pub fn fmap_w(v: u32, w: u32) -> u32 {
    let sign = 1u32 << (w - 1);
    if v & sign != 0 { !v & wmask(w) } else { v | sign }
}

/// Inverse of [`fmap_w`].
#[inline]
#[must_use]
pub fn funmap_w(v: u32, w: u32) -> u32 {
    let sign = 1u32 << (w - 1);
    if v & sign != 0 { v & !sign } else { !v & wmask(w) }
}

/// [`smag_residual`] on `w`-bit words: magnitude field `w − 1` bits, the
/// sign-mismatch flag always at bit 31.
#[inline]
#[must_use]
pub fn smag_residual_w(x: u32, p: u32, w: u32) -> u32 {
    let mb = w - 1;
    let mmask = (1u32 << mb) - 1;
    let (mx, mp) = (x & mmask, p & mmask);
    if (x ^ p) & (1u32 << mb) == 0 {
        let d = mx.wrapping_sub(mp) & mmask;
        let s = if d >= 1u32 << (mb - 1) {
            (i64::from(d) - (1i64 << mb)) as i32
        } else {
            d as i32
        };
        zigzag(s)
    } else {
        0x8000_0000 | mx
    }
}

/// Inverse of [`smag_residual_w`].
#[inline]
#[must_use]
pub fn smag_unresidual_w(r: u32, p: u32, w: u32) -> u32 {
    let mb = w - 1;
    let mmask = (1u32 << mb) - 1;
    let sp = p & (1u32 << mb);
    if r & 0x8000_0000 == 0 {
        let mx = ((p & mmask) as i32).wrapping_add(unzigzag(r)) as u32 & mmask;
        sp | mx
    } else {
        (sp ^ (1u32 << mb)) | (r & mmask)
    }
}

/// `smag`: a residual of float `x` against a float prediction `p` that is
/// robust to zero crossings.
///
/// Same sign: the magnitude difference in ULPs, reduced modulo 2³¹ and
/// zigzag-folded into 31 bits (top bit 0). Opposite sign: top bit 1 and the
/// raw magnitude of `x`. An ordinary ULP residual (`fmap(x) − fmap(p)`)
/// explodes whenever noise flips the sign of a near-zero sample, because the
/// order map puts every tiny exponent between `−ε` and `+ε`; here such a
/// sample costs its own magnitude and one flag bit.
#[inline]
#[must_use]
pub fn smag_residual(x: u32, p: u32) -> u32 {
    let (mx, mp) = (x & 0x7FFF_FFFF, p & 0x7FFF_FFFF);
    if (x ^ p) & 0x8000_0000 == 0 {
        let d = mx.wrapping_sub(mp) & 0x7FFF_FFFF;
        // Signed value in [-2^30, 2^30).
        let s = if d >= 0x4000_0000 {
            (i64::from(d) - 0x8000_0000) as i32
        } else {
            d as i32
        };
        // zigzag of a 31-bit signed value fits 31 bits.
        zigzag(s)
    } else {
        0x8000_0000 | mx
    }
}

/// Inverse of [`smag_residual`] given the same prediction `p`.
#[inline]
#[must_use]
pub fn smag_unresidual(r: u32, p: u32) -> u32 {
    let mp = p & 0x7FFF_FFFF;
    if r & 0x8000_0000 == 0 {
        let s = unzigzag(r);
        let mx = (mp as i32).wrapping_add(s) as u32 & 0x7FFF_FFFF;
        (p & 0x8000_0000) | mx
    } else {
        ((p & 0x8000_0000) ^ 0x8000_0000) | (r & 0x7FFF_FFFF)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_round_trip_edges() {
        for r in [0, 1, -1, 2, -2, i32::MAX, i32::MIN, i32::MIN + 1, 12345, -98765] {
            assert_eq!(unzigzag(zigzag(r)), r);
            assert_eq!(unsignmag(signmag(r)), r);
        }
        for v in [0u32, 1, 2, 3, u32::MAX, 0x8000_0000, 0x7FFF_FFFF] {
            assert_eq!(funmap(fmap(v)), v);
            assert_eq!(zigzag(unzigzag(v)), v);
            assert_eq!(signmag(unsignmag(v)), v);
        }
    }

    #[test]
    fn fmap_is_monotone() {
        let xs = [-f32::INFINITY, -2.0, -1e-30, -0.0, 0.0, 1e-38, 1.0, f32::INFINITY];
        let m: Vec<u32> = xs.iter().map(|x| fmap(x.to_bits())).collect();
        assert!(m.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn width_variants_round_trip() {
        for tz in [0u32, 1, 13, 23] {
            let w = 32 - tz;
            let vals: Vec<u32> = [0u32, 0x8000_0000, 0x3F80_0000, 0xBF80_0000, 0x7F80_0000, 0xFF80_0000, 0x7FFF_E000, 0xC120_0000]
                .iter()
                .map(|&v| v & !((1u32 << tz) - 1))
                .collect();
            for &x in &vals {
                assert_eq!(untrim(trim(x, tz), tz), x);
                let t = trim(x, tz);
                assert_eq!(funmap_w(fmap_w(t, w), w), t);
                if tz == 0 {
                    assert_eq!(fmap_w(t, w), fmap(t));
                }
                for &p in &vals {
                    let tp = trim(p, tz);
                    assert_eq!(smag_unresidual_w(smag_residual_w(t, tp, w), tp, w), t);
                    if tz == 0 {
                        assert_eq!(smag_residual_w(t, tp, w), smag_residual(x, p));
                    }
                }
            }
        }
    }

    #[test]
    fn smag_round_trips() {
        let vals = [
            0u32,
            0x8000_0000,
            0x7F80_0000,
            0xFF80_0000,
            0x7FC0_0001,
            1,
            0x8000_0001,
            0x3F80_0000,
            0xBF80_0000,
            u32::MAX,
            0x7FFF_FFFF,
        ];
        for &x in &vals {
            for &p in &vals {
                assert_eq!(smag_unresidual(smag_residual(x, p), p), x, "x={x:#x} p={p:#x}");
            }
        }
    }
}
