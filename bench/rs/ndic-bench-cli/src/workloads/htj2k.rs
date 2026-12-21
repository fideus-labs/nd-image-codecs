//! `inventory`-registered HTJ2K workloads.
//!
//! Core HTJ2K lanes: the 5/3 DWT (scalar vs SIMD, selected by
//! [`BenchConfig::simd`]) and the full HTJ2K plane codec (encode + decode
//! with ratio tracking). The plane codec always runs its shipped
//! (SIMD-lane) DWT — the `dwt53` entry is the lane comparison.

use std::time::Instant;

use ndic_bench_core::{BenchConfig, BenchEntry, BenchOutput};
use ndic_core::{CoeffPlane, EncodeParams, SampleType};

/// Deterministic 16-bit synthetic microscopy-like plane.
#[allow(clippy::cast_possible_wrap)] // small index/state math
fn synthetic_plane(w: usize, h: usize) -> Vec<i32> {
    let mut state = 0x5DEE_CE66u64;
    (0..w * h)
        .map(|i| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            let x = (i % w) as i64;
            let y = (i / w) as i64;
            let smooth = ((x * x) / 23 + (y * y) / 31 + x * y / 41) % 4096;
            let noise = (state >> 44) as i64 % 256;
            i32::try_from((smooth + noise).clamp(0, 65_535)).unwrap_or(0)
        })
        .collect()
}

/// Deterministic segmentation-style label map: irregular piecewise-constant
/// cells about 40 samples across, each a hashed ID below `ids`. Flat interiors
/// and sharp edges are the opposite of a camera image. Integer-only, so the
/// fixture is identical on every platform.
#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // small index/hash math
fn label_plane(w: usize, h: usize, ids: u64) -> Vec<i32> {
    // A triangle wave in -13..=13 bends the cell edges.
    let wobble = |t: i64| {
        let p = t % 52;
        p.min(52 - p) - 13
    };
    (0..w * h)
        .map(|i| {
            let x = (i % w) as i64;
            let y = (i / w) as i64;
            let cx = (x + wobble(y)).div_euclid(40);
            let cy = (y + wobble(x + 17)).div_euclid(40);
            let hash =
                (cx.wrapping_mul(0x9E37_79B9) ^ cy.wrapping_mul(0x85EB_CA6B)).cast_unsigned();
            ((hash.wrapping_mul(0xFF51_AFD7_ED55_8CCD) >> 17) % ids) as i32
        })
        .collect()
}

/// Time `iters` runs of `f`, in nanoseconds each.
fn time_samples(iters: usize, mut f: impl FnMut()) -> Vec<u64> {
    (0..iters)
        .map(|_| {
            let t = Instant::now();
            f();
            u64::try_from(t.elapsed().as_nanos()).unwrap_or(u64::MAX)
        })
        .collect()
}

fn dwt53_fwd(config: &BenchConfig) -> BenchOutput {
    let (w, h) = (2048usize, 2048usize);
    let plane = synthetic_plane(w, h);
    let mut buf = plane.clone();
    let raw_ns = time_samples(12, || {
        buf.copy_from_slice(&plane);
        if config.simd {
            ndic_htj2k::dwt::simd::forward_53(&mut buf, w, h, 5).expect("dwt");
        } else {
            ndic_htj2k::dwt::forward_53(&mut buf, w, h, 5).expect("dwt");
        }
    });
    raw_ns.into()
}

/// The irreversible 9/7 analysis lane.
///
/// Registered so the 9/7 kernel has a measurement of its own. Until Phase 03
/// there was none: `plane_encode_1024` / `plane_decode_1024` return an empty
/// [`BenchOutput`] under `config.irreversible` because 9/7 encode is not
/// wired up, and the only other `transform` entry is the **integer 5/3**
/// lane — so the `simd-97-ht` config's single record measured 5/3 despite its
/// name. This entry calls [`ndic_htj2k::dwt::forward_97`] directly, which is
/// the only honest way to attribute a number to the 9/7 code while the codec
/// path that would reach it does not exist yet.
///
/// Unconditional, like `dwt53_fwd`: the kernel's cost does not depend on
/// `config`, and gating it on `config.irreversible` would leave every other
/// lane with no 9/7 record to compare against.
fn dwt97_fwd(_config: &BenchConfig) -> BenchOutput {
    dwt97_plane(2048, 2048, false)
}

// A single odd-width row isolates the sample split and its trailing even sample.
fn dwt97_row(_config: &BenchConfig) -> BenchOutput {
    dwt97_plane(4097, 1, false)
}

fn dwt97_plane(w: usize, h: usize, inverse: bool) -> BenchOutput {
    #[allow(clippy::cast_precision_loss)] // 16-bit samples are exact in f32
    let mut plane: Vec<f32> = synthetic_plane(w, h).iter().map(|&s| s as f32).collect();
    let transform = if inverse {
        ndic_htj2k::dwt::forward_97(&mut plane, w, h, 5).expect("dwt97");
        ndic_htj2k::dwt::inverse_97
    } else {
        ndic_htj2k::dwt::forward_97
    };
    let mut buf = plane.clone();
    let raw_ns = time_samples(12, || {
        buf.copy_from_slice(&plane);
        transform(&mut buf, w, h, 5).expect("dwt97");
    });
    raw_ns.into()
}

/// Times `iters` encodes of one plane with the default parameters.
fn encode_lane(
    config: &BenchConfig,
    samples: &[i32],
    size: (usize, usize),
    dtype: SampleType,
) -> BenchOutput {
    encode_lane_with(config, samples, size, dtype, &EncodeParams::default())
}

/// Times `iters` encodes of one plane. Byte counts are compression-direction.
fn encode_lane_with(
    config: &BenchConfig,
    samples: &[i32],
    (w, h): (usize, usize),
    dtype: SampleType,
    params: &EncodeParams,
) -> BenchOutput {
    if config.irreversible {
        return BenchOutput::default(); // 9/7 encode is not implemented yet
    }
    let plane = CoeffPlane::new(samples, w, h).expect("plane");
    let mut out = Vec::new();
    let raw_ns = time_samples(10, || {
        out = ndic_codestream::encode_image(&[plane], dtype, params).expect("encode");
    });
    BenchOutput {
        raw_ns,
        bytes_in: Some((w * h * dtype.size_bytes()) as u64),
        bytes_out: Some(out.len() as u64),
    }
}

/// Times `iters` decodes of one plane's codestream, encoded with the default parameters.
fn decode_lane(
    config: &BenchConfig,
    samples: &[i32],
    size: (usize, usize),
    dtype: SampleType,
) -> BenchOutput {
    decode_lane_with(config, samples, size, dtype, &EncodeParams::default())
}

/// Times `iters` decodes of one plane's codestream, encoded with `params`.
fn decode_lane_with(
    config: &BenchConfig,
    samples: &[i32],
    (w, h): (usize, usize),
    dtype: SampleType,
    params: &EncodeParams,
) -> BenchOutput {
    if config.irreversible {
        return BenchOutput::default();
    }
    let plane = CoeffPlane::new(samples, w, h).expect("plane");
    let stream = ndic_codestream::encode_image(&[plane], dtype, params).expect("encode");
    let raw_ns = time_samples(10, || {
        let cs = ndic_codestream::Codestream::parse(&stream).expect("parse");
        let dec = cs.decode().expect("decode");
        assert_eq!(dec.comps[0].len(), w * h);
    });
    // Byte fields are compression-direction on every record (uncompressed
    // in, compressed out — the Python lanes' convention), whatever the
    // timed direction: `ratio()` is then always the compression ratio, so
    // the ratio gate reads a *smaller* ratio as an improvement on decode
    // records too instead of flagging it as a regression.
    BenchOutput {
        raw_ns,
        bytes_in: Some((w * h * dtype.size_bytes()) as u64),
        bytes_out: Some(stream.len() as u64),
    }
}

// Odd dimensions leave partial quads at both edges.
fn ht_encode_odd(config: &BenchConfig) -> BenchOutput {
    encode_lane(
        config,
        &synthetic_plane(255, 255),
        (255, 255),
        SampleType::U16,
    )
}

fn ht_encode(config: &BenchConfig) -> BenchOutput {
    encode_lane(
        config,
        &synthetic_plane(1024, 1024),
        (1024, 1024),
        SampleType::U16,
    )
}

// Odd dimensions leave partial quads at both edges.
fn ht_decode_odd(config: &BenchConfig) -> BenchOutput {
    decode_lane(
        config,
        &synthetic_plane(255, 255),
        (255, 255),
        SampleType::U16,
    )
}

fn ht_decode(config: &BenchConfig) -> BenchOutput {
    decode_lane(
        config,
        &synthetic_plane(1024, 1024),
        (1024, 1024),
        SampleType::U16,
    )
}

// The camera-style plane again, partitioned into 256 x 256 precincts at every resolution:
// what a store written for region reads pays over `plane_encode_1024` and
// `plane_decode_1024`, which code the same samples with maximal precincts. Sixteen
// precincts at full resolution, four at the next, then one each: 24 packets against 6.
// The code-blocks are the same ones, since a 256 x 256 precinct holds whole 64 x 64 blocks,
// so what these two measure is the packet bookkeeping.

fn precinct_params() -> EncodeParams {
    EncodeParams {
        precincts: vec![[256, 256]],
        ..EncodeParams::default()
    }
}

fn ht_encode_precincts(config: &BenchConfig) -> BenchOutput {
    encode_lane_with(
        config,
        &synthetic_plane(1024, 1024),
        (1024, 1024),
        SampleType::U16,
        &precinct_params(),
    )
}

fn ht_decode_precincts(config: &BenchConfig) -> BenchOutput {
    decode_lane_with(
        config,
        &synthetic_plane(1024, 1024),
        (1024, 1024),
        SampleType::U16,
        &precinct_params(),
    )
}

// The same plane in 4 x 4 precincts, far below twice the code-block: each band's share of a
// precinct is one 2 x 2 code-block, and the plane is about 87,000 packets. What this measures
// is the coding and assembly cost per packet, which the guidance on small precincts quotes.
fn ht_encode_small_precincts(config: &BenchConfig) -> BenchOutput {
    encode_lane_with(
        config,
        &synthetic_plane(1024, 1024),
        (1024, 1024),
        SampleType::U16,
        &EncodeParams {
            precincts: vec![[4, 4]],
            ..EncodeParams::default()
        },
    )
}

// The small-precinct plane under PCRL, decoded at resolution 3 of 5 (256 x 256), as a
// thumbnail of a store written for region reads is. The visit order interleaves the finer
// resolutions' packets with the ones the thumbnail needs, so the decoder parses most of the
// 87,000 packet headers, generating the order as it goes, and allocates the 256 x 256 region
// it decodes. What this measures is the per-packet cost of a reduced decode.
fn ht_thumbnail_small_precincts_pcrl(config: &BenchConfig) -> BenchOutput {
    if config.irreversible {
        return BenchOutput::default();
    }
    let (w, h) = (1024, 1024);
    let samples = synthetic_plane(w, h);
    let plane = CoeffPlane::new(&samples, w, h).expect("plane");
    let params = EncodeParams {
        precincts: vec![[4, 4]],
        progression: ndic_core::ProgressionOrder::Pcrl,
        ..EncodeParams::default()
    };
    let stream = ndic_codestream::encode_image(&[plane], SampleType::U16, &params).expect("encode");
    let raw_ns = time_samples(10, || {
        let cs = ndic_codestream::Codestream::parse(&stream).expect("parse");
        let dec = cs.decode_to_resolution(3).expect("decode");
        assert_eq!((dec.width, dec.height), (256, 256));
    });
    // Compression-direction byte fields, as `decode_lane_with` reports them.
    BenchOutput {
        raw_ns,
        bytes_in: Some((w * h * SampleType::U16.size_bytes()) as u64),
        bytes_out: Some(stream.len() as u64),
    }
}

// Planes unlike the camera-style fixture. A label map and a binary mask are
// piecewise constant, where the wavelet spreads every edge across the detail
// bands. A 16-wide plane leaves most of each code-block row empty.

fn ht_encode_labels(config: &BenchConfig) -> BenchOutput {
    encode_lane(
        config,
        &label_plane(1024, 1024, 1 << 16),
        (1024, 1024),
        SampleType::U16,
    )
}

fn ht_decode_labels(config: &BenchConfig) -> BenchOutput {
    decode_lane(
        config,
        &label_plane(1024, 1024, 1 << 16),
        (1024, 1024),
        SampleType::U16,
    )
}

fn mask_plane() -> Vec<i32> {
    label_plane(1024, 1024, 2)
        .iter()
        .map(|&v| v * 255)
        .collect()
}

fn ht_encode_mask(config: &BenchConfig) -> BenchOutput {
    encode_lane(config, &mask_plane(), (1024, 1024), SampleType::U8)
}

fn ht_decode_mask(config: &BenchConfig) -> BenchOutput {
    decode_lane(config, &mask_plane(), (1024, 1024), SampleType::U8)
}

// Keep one label in sixteen to leave long runs of empty quads between edges.
fn sparse_mask() -> Vec<i32> {
    label_plane(1024, 1024, 16)
        .into_iter()
        .map(|v| if v == 0 { 255 } else { 0 })
        .collect()
}

fn ht_encode_sparse_mask(config: &BenchConfig) -> BenchOutput {
    encode_lane(config, &sparse_mask(), (1024, 1024), SampleType::U8)
}

fn ht_decode_sparse_mask(config: &BenchConfig) -> BenchOutput {
    decode_lane(config, &sparse_mask(), (1024, 1024), SampleType::U8)
}

fn ht_encode_narrow(config: &BenchConfig) -> BenchOutput {
    encode_lane(
        config,
        &synthetic_plane(16, 32_768),
        (16, 32_768),
        SampleType::U16,
    )
}

fn ht_decode_narrow(config: &BenchConfig) -> BenchOutput {
    decode_lane(
        config,
        &synthetic_plane(16, 32_768),
        (16, 32_768),
        SampleType::U16,
    )
}

inventory::submit! { BenchEntry::new("transform", "dwt53_fwd_2048", dwt53_fwd) }
inventory::submit! { BenchEntry::new("transform", "dwt97_fwd_4097x1", dwt97_row) }
inventory::submit! { BenchEntry::new("transform", "dwt97_inv_2048", |_| dwt97_plane(2048, 2048, true)) }
inventory::submit! { BenchEntry::new("transform", "dwt97_fwd_257x255", |_| dwt97_plane(257, 255, false)) }
inventory::submit! { BenchEntry::new("transform", "dwt97_inv_257x255", |_| dwt97_plane(257, 255, true)) }
inventory::submit! { BenchEntry::new("transform", "dwt97_fwd_2048", dwt97_fwd) }
inventory::submit! { BenchEntry::new("htj2k", "odd_encode_255", ht_encode_odd) }
inventory::submit! { BenchEntry::new("htj2k", "plane_encode_1024", ht_encode) }
inventory::submit! { BenchEntry::new("htj2k", "odd_decode_255", ht_decode_odd) }
inventory::submit! { BenchEntry::new("htj2k", "plane_decode_1024", ht_decode) }
inventory::submit! { BenchEntry::new("htj2k", "precinct_encode_1024", ht_encode_precincts) }
inventory::submit! { BenchEntry::new("htj2k", "precinct_decode_1024", ht_decode_precincts) }
inventory::submit! {
    BenchEntry::new("htj2k", "small_precinct_encode_1024", ht_encode_small_precincts)
}
inventory::submit! {
    BenchEntry::new(
        "htj2k",
        "small_precinct_pcrl_thumbnail_1024",
        ht_thumbnail_small_precincts_pcrl,
    )
}
inventory::submit! { BenchEntry::new("htj2k", "labels_encode_1024", ht_encode_labels) }
inventory::submit! { BenchEntry::new("htj2k", "labels_decode_1024", ht_decode_labels) }
inventory::submit! { BenchEntry::new("htj2k", "mask_encode_1024", ht_encode_mask) }
inventory::submit! { BenchEntry::new("htj2k", "mask_decode_1024", ht_decode_mask) }
inventory::submit! { BenchEntry::new("htj2k", "narrow_encode_16x32768", ht_encode_narrow) }
inventory::submit! { BenchEntry::new("htj2k", "narrow_decode_16x32768", ht_decode_narrow) }
inventory::submit! { BenchEntry::new("htj2k", "sparse_mask_encode_1024", ht_encode_sparse_mask) }
inventory::submit! { BenchEntry::new("htj2k", "sparse_mask_decode_1024", ht_decode_sparse_mask) }
