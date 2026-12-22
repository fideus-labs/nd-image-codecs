//! Every pipeline must restore every float bit pattern exactly.

use ndic_ratio_lab::Shape;
use ndic_ratio_lab::pipeline::Pipeline;

/// A smooth, noisy volume salted with every IEEE edge case.
fn volume(s: &Shape) -> Vec<u32> {
    let mut state = 0x9E37_79B9u32;
    let mut rnd = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };
    let specials = [
        f32::NAN.to_bits(),
        0x7FC0_1234, // NaN with payload
        0xFFC0_0001, // negative NaN
        f32::INFINITY.to_bits(),
        f32::NEG_INFINITY.to_bits(),
        (-0.0f32).to_bits(),
        0,
        1,          // smallest denormal
        0x8000_0001,
        0x007F_FFFF, // largest denormal
        f32::MAX.to_bits(),
        f32::MIN.to_bits(),
    ];
    let mut v = Vec::with_capacity(s.len());
    for z in 0..s.nz {
        for y in 0..s.ny {
            for x in 0..s.nx {
                let i = v.len();
                let smooth = ((z as f32) * 0.3).sin() + ((y as f32) * 0.2).cos() * ((x as f32) * 0.1).sin();
                let noise = (rnd() as f32 / u32::MAX as f32 - 0.5) * 0.4;
                let mut b = (1e-5 * (smooth + noise)).to_bits();
                if i % 97 == 13 {
                    b = specials[(i / 97) % specials.len()];
                }
                if i % 211 == 5 {
                    b = rnd();
                }
                v.push(b);
            }
        }
    }
    v
}

const SPECS: &[&str] = &[
    "raw|bytes|zstd-3",
    "raw|shuffle|lz4",
    "fmap|bitshuffle|zstd-3",
    "int:fmap:W:signmag|bitshuffle|zstd-3",
    "int:fmap:W:zigzag|bytedelta|zstd-3",
    "int:raw:U:twos|shuffle|zstd-3",
    "int:fmap:MED:signmag|hilbert|bitshuffle|zstd-3",
    "int:fmap:MEDxz:signmag|bitshuffle|zstd-3",
    "int:fmap:avgWN:signmag|bitshuffle|zstd-3",
    "int:fmap:avgWNU:signmag|bitshuffle|zstd-3",
    "int:fmap:avgWU:zigzag|bitshuffle|zstd-3",
    "int:fmap:lorenzo2:signmag|bitshuffle|zstd-3",
    "int:fmap:lorenzo3:signmag|hilbert|bitshuffle|lz4",
    "int:fmap:N:signmag|bitshuffle|store",
    "flt:fU:ulp-signmag|bitshuffle|zstd-3",
    "flt:fW:xor|bitshuffle|zstd-3",
    "flt:favgUW:smag|bitshuffle|zstd-3",
    "flt:florenzoXZ:smag|hilbert|bitshuffle|zstd-3",
    "flt:lsq-z3:smag|bitshuffle|zstd-3",
    "flt:lsq-p6:smag|bitshuffle|zstd-3",
    "flt:lsq-s10:smag|bitshuffle|zstd-3",
    "flt:lsq-s19:ulp-zigzag|bitshuffle|zstd-3",
    "flt:lsq-s10-slab4:smag|bitshuffle|zstd-3",
    "flt:lsq-s10:smag|rc",
    "flt:fU:xor|rc",
    "int:fmap:MED:signmag|rc",
    "flt:lsq-s19:smag|hilbert|rc",
    "flt:lsq-s10:smag|rcp",
    "flt:lsq-p6:smag|rcp",
    "flt:fU:smag|rcp",
    "flt:lsq-s19-slab4:smag|rcp",
    "flt:lsq-auto:smag|rcp",
    "flt:lsq-rxz4w2:smag|rcp",
    "flt:lsq-rxz10w7:smag|rcp",
    "flt:lsq-cxz20w9:smag|rcp",
    "flt:lsq-geo12w5:smag|rcp",
    "flt:lsq-auto:int|rcp",
    "flt:fMED:int|rcp",
    "flt:fMED:smag|bitshuffle|zstd-3",
    "flt:lsq-p12:int|rcp",
    "flt:lsq-chan2-slab1:int|rcp",
    "flt:lsq-chanw2-slab1:smag|rcp",
    "flt:lsq-chan1:smag|bitshuffle|zstd-3",
    "trim+flt:lsq-auto:int|rcp",
    "flt:fU:int|bitshuffle|zstd-3",
    "trim+flt:lsq-geo6w3:int|rc",
    "trim+flt:lsq-geo6w3:smag|bitshuffle|zstd-3",
    "flt:lsq-cyz17w8:smag|rc",
    "flt:lsq-ryz3w1:smag|rc",
    "trim+flt:lsq-rxz3w2:smag|bitshuffle|zstd-3",
    "trim+flt:lsq-auto:smag|bitshuffle|zstd-3",
    "trim+flt:lsq-s10:smag|rcp",
    "trim+flt:lsq-s10:smag|bitshuffle|zstd-3",
    "trim+flt:fU:xor|bitshuffle|zstd-3",
    "trim+flt:fU:ulp-zigzag|bitshuffle|zstd-3",
    "trim+int:raw:U:signmag|bitshuffle|zstd-3",
    "trim+int:fmap:MED:signmag|rc",
    "trim+raw|shuffle|zstd-3",
    "trim+fmap|bitshuffle|zstd-3",
    // pcodec: on the floats as they are (its float modes), after a transpose
    // that puts z innermost, with its fitted 1D predictor, and as the backend
    // of the lab's own transforms (u32 words).
    "raw|pco-8",
    "raw|zinner|pco-8",
    "raw|pco-8-conv6",
    "raw|zinner|pco-0-nodelta",
    "trim+raw|zinner|pco-8",
    "trim+int:raw:U:signmag|pco-8",
    "trim+flt:lsq-auto:smag|pco-8",
];

/// The same volume rounded to float16 precision (13 trailing zero bits).
#[test]
fn trimmed_pipelines_restore_half_precision_data() {
    let s = Shape::new(5, 40, 70);
    let v: Vec<u32> = volume(&s)
        .into_iter()
        .map(|b| {
            let f = f32::from_bits(b);
            if f.is_finite() && f != 0.0 { b & !0x1FFF } else { b & !0x1FFF | (b & 0xFF80_0000) }
        })
        .collect();
    for spec in SPECS.iter().filter(|s| s.starts_with("trim+")) {
        let p = Pipeline::parse(spec).unwrap();
        let enc = p.encode(&v, &s);
        assert!(p.decode(&enc, &s) == v, "{spec} is not lossless on trimmed data");
        // Float residuals carry noise below the data's grid unless trimmed, so
        // trimming must pay there (integer residuals of trimmed data already
        // keep the low planes zero under signmag).
        if spec.contains("flt:") {
            let plain = Pipeline::parse(spec.trim_start_matches("trim+")).unwrap().encode(&v, &s);
            assert!(enc.len() < plain.len(), "{spec}: {} !< {}", enc.len(), plain.len());
        }
    }
}

#[test]
fn every_pipeline_restores_every_bit() {
    for s in [Shape::new(9, 33, 70), Shape::new(1, 65, 130), Shape::new(1, 1, 5)] {
        let v = volume(&s);
        for spec in SPECS {
            let p = Pipeline::parse(spec).unwrap();
            let enc = p.encode(&v, &s);
            let dec = p.decode(&enc, &s);
            assert!(dec == v, "{spec} on {s:?} is not lossless");
        }
    }
}

#[test]
fn mantissa_rounding_is_bounded_and_idempotent() {
    use ndic_ratio_lab::bits::round_mantissa;
    let mut x = 0x2545_f491_4f6c_dd1d_u64;
    for m in [0u32, 1, 8, 10, 12, 16, 22, 23] {
        for _ in 0..200_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let b = x as u32;
            let r = round_mantissa(b, m);
            if (b >> 23) & 0xff == 0xff {
                assert_eq!(r, b);
                continue;
            }
            assert_eq!(round_mantissa(r, m), r, "idempotent");
            assert_eq!(r & ((1u32 << (23 - m.min(23))) - 1) * u32::from(m < 23), 0, "low bits cleared");
            let (a, c) = (f64::from(f32::from_bits(b)), f64::from(f32::from_bits(r)));
            assert!(c.is_finite());
            let exp = (b >> 23) & 0xff;
            if exp > 0 && exp < 0xfe {
                assert!((a - c).abs() <= a.abs() * 2f64.powi(-(m as i32) - 1) * (1.0 + 1e-12), "{b:#x} m={m}: {a} -> {c}");
            }
        }
    }
}

/// Deep enough for the ridge stencils and every link of their fallback chain
/// to be used.
#[test]
fn ridge_pipelines_restore_every_bit_when_their_stencils_fit() {
    let s = Shape::new(48, 5, 64);
    let v = volume(&s);
    for spec in SPECS.iter().filter(|s| s.contains("lsq-r") || s.contains("lsq-c") || s.contains("lsq-g")) {
        let p = Pipeline::parse(spec).unwrap();
        let enc = p.encode(&v, &s);
        assert!(p.decode(&enc, &s) == v, "{spec} on {s:?} is not lossless");
    }
}

/// A backprojection-like volume: per plane, a sum of profiles along lines
/// tilted ±20° from z, in the x–z plane (`yz` false) or the y–z plane.
fn ridges(s: &Shape, yz: bool) -> Vec<u32> {
    let mut state = 0x2545_F491u32;
    let mut rnd = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        f64::from(state) / f64::from(u32::MAX) - 0.5
    };
    let angles = [-20.0f64, -12.0, -4.0, 4.0, 12.0, 20.0];
    let (na, nb) = if yz { (s.ny, s.nx) } else { (s.nx, s.ny) };
    let len = na + s.nz + 2;
    // One profile per (angle, plane): band-limited, like a filtered projection.
    let profiles: Vec<Vec<f64>> = (0..angles.len() * nb)
        .map(|_| {
            let (mut acc, mut vel) = (0.0, 0.0);
            (0..len)
                .map(|_| {
                    vel = 0.9 * vel + rnd();
                    acc = 0.95 * acc + 0.3 * vel;
                    acc
                })
                .collect()
        })
        .collect();
    let mut out = Vec::with_capacity(s.nz * s.ny * s.nx);
    for z in 0..s.nz {
        for y in 0..s.ny {
            for x in 0..s.nx {
                let (a, b) = if yz { (y, x) } else { (x, y) };
                let mut v = 0.0;
                for (k, t) in angles.iter().enumerate() {
                    let u = a as f64 * t.to_radians().cos() - z as f64 * t.to_radians().sin() + s.nz as f64 * 0.4;
                    let (i, f) = (u.floor() as usize, u - u.floor());
                    let p = &profiles[k * nb + b];
                    v += p[i] * (1.0 - f) + p[i + 1] * f;
                }
                out.push(((v + 1e-4 * rnd()) as f32).to_bits());
            }
        }
    }
    out
}

/// The per-chunk choice finds the ridge plane either way round: it codes
/// exactly as the fixed stencil in the right plane (plus its one choice
/// byte), better than the wrong plane and than the 19-neighbour fit.
#[test]
fn geo_finds_the_ridge_plane_in_either_orientation() {
    for (s, yz) in [(Shape::new(40, 24, 48), false), (Shape::new(40, 48, 24), true)] {
        let v = ridges(&s, yz);
        let size = |spec: &str| {
            let p = Pipeline::parse(spec).unwrap();
            let enc = p.encode(&v, &s);
            assert!(p.decode(&enc, &s) == v, "{spec} on {s:?} is not lossless");
            enc.len()
        };
        let geo = size("flt:lsq-geo8w4:smag|rcp");
        let (right, wrong) = if yz {
            (size("flt:lsq-ryz8w4:smag|rcp"), size("flt:lsq-rxz8w4:smag|rcp"))
        } else {
            (size("flt:lsq-rxz8w4:smag|rcp"), size("flt:lsq-ryz8w4:smag|rcp"))
        };
        assert_eq!(geo, right + 1, "yz={yz}: geo did not pick the ridge plane");
        assert!(geo < wrong && geo < size("flt:lsq-auto:smag|rcp"), "yz={yz}");
    }
}

/// Integer data stored as float (as IMOD's integer output is, once
/// converted): `int` residuals must take the integer path, restore every
/// bit, and beat `smag` clearly.
#[test]
fn int_residuals_restore_integer_valued_floats() {
    let s = Shape::new(12, 30, 40);
    let mut state = 0x1234_5677u32;
    let mut acc = 0i32;
    let v: Vec<u32> = (0..s.len())
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            acc = (acc * 7) / 8 + (state % 9) as i32 - 4;
            let k = if i % 97 == 0 { -300 } else { acc + ((i / 1200) as i32 % 5) };
            (k as f32).to_bits()
        })
        .collect();
    assert!(ndic_ratio_lab::predict::integer_valued(&v));
    for spec in SPECS.iter().filter(|s| s.contains(":int|")) {
        let p = Pipeline::parse(spec).unwrap();
        let enc = p.encode(&v, &s);
        assert!(p.decode(&enc, &s) == v, "{spec} is not lossless on integer data");
        let smag = Pipeline::parse(&spec.replace(":int|", ":smag|")).unwrap().encode(&v, &s);
        assert!(enc.len() * 10 < smag.len() * 9, "{spec}: int {} vs smag {}", enc.len(), smag.len());
    }
    // -0.0 is not an integer the int path can restore: the chunk falls back.
    let mut w = v.clone();
    w[5] = 0x8000_0000;
    assert!(!ndic_ratio_lab::predict::integer_valued(&w));
    let p = Pipeline::parse("flt:lsq-auto:int|rcp").unwrap();
    assert!(p.decode(&p.encode(&w, &s), &s) == w);
}

/// Three strongly correlated planes (an RGB-like chunk): the cross-plane
/// stencil restores every bit and beats the in-plane fit clearly.
#[test]
fn chan_uses_correlated_planes() {
    let s = Shape::new(3, 64, 96);
    let mut state = 0x9E37_79B9u32;
    let mut rnd = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };
    let plane = s.ny * s.nx;
    let mut base = vec![0i32; plane];
    for y in 0..s.ny {
        for x in 0..s.nx {
            let i = y * s.nx + x;
            let left = if x > 0 { base[i - 1] } else { 128 };
            let up = if y > 0 { base[i - s.nx] } else { 128 };
            base[i] = ((left + up) / 2 + (rnd() % 41) as i32 - 20).clamp(0, 255);
        }
    }
    let v: Vec<u32> = (0..s.len())
        .map(|i| {
            let k = i / plane;
            let g = base[i % plane];
            let val = (g * (4 + k as i32) / 5 + 10 * k as i32 + (rnd() % 3) as i32 - 1).clamp(0, 255);
            (val as f32).to_bits()
        })
        .collect();
    let size = |spec: &str| {
        let p = Pipeline::parse(spec).unwrap();
        let enc = p.encode(&v, &s);
        assert!(p.decode(&enc, &s) == v, "{spec} is not lossless");
        enc.len()
    };
    let chan = size("flt:lsq-chan2-slab1:int|rcp");
    let flat = size("flt:lsq-p6-slab1:int|rcp");
    assert!(chan * 10 < flat * 8, "chan {chan} vs p6 {flat}");
}

/// 8-bit data shifted into 16 bits (every value a multiple of 256): `trim`
/// in integer mode divides the grid out, restores every bit and pays.
#[test]
fn trim_finds_the_integer_grid() {
    let s = Shape::new(3, 40, 50);
    let mut state = 0x2545_F491u32;
    let v: Vec<u32> = (0..s.len())
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let k = ((i % 50) as u32 + (i / 50 % 40) as u32 + state % 7) % 256;
            ((k * 256) as f32).to_bits()
        })
        .collect();
    for spec in ["trim+flt:lsq-chan2-slab1:int|rcp", "trim+flt:fMED:int|bitshuffle|zstd-3", "trim+flt:lsq-auto:int|rc"] {
        let p = Pipeline::parse(spec).unwrap();
        let enc = p.encode(&v, &s);
        assert!(p.decode(&enc, &s) == v, "{spec} is not lossless");
        let plain = Pipeline::parse(spec.trim_start_matches("trim+")).unwrap().encode(&v, &s);
        if spec.contains("lsq-") {
            // A fitted prediction is off the grid, so untrimmed residuals carry
            // the grid's low bits as noise.
            assert!(enc.len() * 10 < plain.len() * 8, "{spec}: {} vs {}", enc.len(), plain.len());
        } else {
            // MED of grid values stays on the grid: trimming costs nothing.
            assert!(enc.len() <= plain.len() + 16, "{spec}: {} vs {}", enc.len(), plain.len());
        }
    }
    // Negative multiples shift exactly too.
    let w: Vec<u32> = v.iter().map(|&b| (-f32::from_bits(b)).to_bits()).map(|b| if b == 0x8000_0000 { 0 } else { b }).collect();
    let p = Pipeline::parse("trim+flt:lsq-auto:int|rcp").unwrap();
    assert!(p.decode(&p.encode(&w, &s), &s) == w);
}
