#![allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // test math

//! End-to-end codestream tests: encode -> parse -> decode identity, the
//! TLM/PLT packet index, and partial (by-resolution) decode.

use std::collections::BTreeSet;

use ndic_codestream::{Codestream, encode_image};
use ndic_core::{CodeBlockStyle, CoeffPlane, EncodeParams, Error, ProgressionOrder, SampleType};
use proptest::prelude::*;

const PROGRESSIONS: [ProgressionOrder; 5] = [
    ProgressionOrder::Lrcp,
    ProgressionOrder::Rlcp,
    ProgressionOrder::Rpcl,
    ProgressionOrder::Pcrl,
    ProgressionOrder::Cprl,
];

fn params(levels: u8) -> EncodeParams {
    EncodeParams {
        xy_levels: levels,
        ..EncodeParams::default()
    }
}

fn synthetic(width: usize, height: usize, seed: u64, dtype: SampleType) -> Vec<i32> {
    let (lo, hi) = match dtype {
        SampleType::U8 => (0i64, 255),
        SampleType::I8 => (-128, 127),
        SampleType::U16 => (0, 65535),
        SampleType::I16 => (-32768, 32767),
        _ => (0, 4095),
    };
    let mut state = seed | 1;
    (0..width * height)
        .map(|i| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            // Mix smooth gradients with noise so blocks vary in energy.
            let x = (i % width) as i64;
            let y = (i / width) as i64;
            let smooth = (x * 3 + y * 7) % (hi - lo + 1);
            let noise = (state >> 40) as i64 % 32;
            (lo + (smooth + noise).clamp(0, hi - lo)) as i32
        })
        .collect()
}

fn roundtrip(width: usize, height: usize, levels: u8, dtype: SampleType, seed: u64) {
    let samples = synthetic(width, height, seed, dtype);
    let plane = CoeffPlane::new(&samples, width, height).unwrap();
    let stream = encode_image(&[plane], dtype, &params(levels)).expect("encode");

    let cs = Codestream::parse(&stream).expect("parse");
    assert_eq!(cs.siz.xsiz as usize, width);
    assert_eq!(cs.cod.decomps, levels);
    assert!(cs.cap.is_some(), "CAP must always be emitted");
    assert!(!cs.tlm.is_empty(), "TLM must always be emitted");

    let dec = cs.decode().expect("decode");
    assert_eq!((dec.width, dec.height), (width, height));
    assert_eq!(
        dec.comps[0], samples,
        "lossless round-trip {width}x{height} L{levels} {dtype:?}"
    );
}

#[test]
fn roundtrips_dtypes_and_geometries() {
    for dtype in [
        SampleType::U8,
        SampleType::I8,
        SampleType::U16,
        SampleType::I16,
    ] {
        roundtrip(64, 64, 2, dtype, 7);
    }
    roundtrip(1, 1, 0, SampleType::U8, 1);
    roundtrip(1, 1, 5, SampleType::U16, 1);
    roundtrip(7, 3, 1, SampleType::U8, 2);
    roundtrip(65, 33, 3, SampleType::U16, 3);
    roundtrip(256, 100, 5, SampleType::U8, 4);
    roundtrip(129, 1, 5, SampleType::I16, 5);
    roundtrip(1, 200, 5, SampleType::U8, 6);
}

#[test]
fn packet_index_matches_walked_offsets() {
    let samples = synthetic(150, 90, 11, SampleType::U16);
    let plane = CoeffPlane::new(&samples, 150, 90).unwrap();
    let stream = encode_image(&[plane], SampleType::U16, &params(3)).expect("encode");
    let cs = Codestream::parse(&stream).expect("parse");

    let spans = cs.packet_index().expect("index");
    assert_eq!(spans.len(), 4, "one packet per resolution");
    // Spans tile the tile-part body exactly.
    let tp = &cs.tile_parts[0];
    assert_eq!(spans[0].offset, tp.body.start);
    let mut expect = tp.body.start;
    for s in &spans {
        assert_eq!(s.offset, expect);
        expect += s.len;
    }
    assert_eq!(expect, tp.body.end);
    // Resolutions ascend under RPCL.
    let rs: Vec<u8> = spans.iter().map(|s| s.res).collect();
    assert_eq!(rs, vec![0, 1, 2, 3]);
}

#[test]
fn partial_decode_matches_wavelet_pyramid() {
    let width = 120;
    let height = 68;
    let levels = 3u8;
    let samples = synthetic(width, height, 21, SampleType::U8);
    let plane = CoeffPlane::new(&samples, width, height).unwrap();
    let stream = encode_image(&[plane], SampleType::U8, &params(levels)).expect("encode");
    let cs = Codestream::parse(&stream).expect("parse");

    // Reference pyramid: forward DWT, then inverse only the kept levels.
    for max_res in 0..=levels {
        let dec = cs.decode_to_resolution(max_res).expect("partial decode");
        let (ew, eh) = ndic_htj2k::dwt::level_dims(width, height, levels - max_res);
        assert_eq!((dec.width, dec.height), (ew, eh), "res {max_res}");

        let mut reference: Vec<i32> = samples.iter().map(|&v| v - 128).collect();
        ndic_htj2k::dwt::forward_53(&mut reference, width, height, levels).unwrap();
        let mut region = vec![0i32; ew * eh];
        for y in 0..eh {
            region[y * ew..(y + 1) * ew].copy_from_slice(&reference[y * width..y * width + ew]);
        }
        ndic_htj2k::dwt::inverse_53(&mut region, ew, eh, max_res).unwrap();
        let shifted: Vec<i32> = region.iter().map(|&v| (v + 128).clamp(0, 255)).collect();
        assert_eq!(dec.comps[0], shifted, "res {max_res}");
    }
}

#[test]
fn multi_component_roundtrip() {
    let width = 40;
    let height = 30;
    let mut planes_data = Vec::new();
    for c in 0..3u64 {
        planes_data.push(synthetic(width, height, 100 + c, SampleType::U8));
    }
    let planes: Vec<CoeffPlane> = planes_data
        .iter()
        .map(|d| CoeffPlane::new(d, width, height).unwrap())
        .collect();
    let stream = encode_image(&planes, SampleType::U8, &params(2)).expect("encode");
    let cs = Codestream::parse(&stream).expect("parse");
    let dec = cs.decode().expect("decode");
    for (c, want) in planes_data.iter().enumerate() {
        assert_eq!(&dec.comps[c], want, "component {c}");
    }
}

#[test]
fn planes_wider_than_a_precinct_roundtrip() {
    // A resolution past 2^15 samples splits into several maximal precincts, one packet each.
    // At 140000 wide three resolutions split, into five, three and two precincts.
    for (width, height) in [(140_000usize, 2usize), (2, 140_000), (40_000, 3)] {
        let planes_data: Vec<Vec<i32>> = (0..2u64)
            .map(|c| synthetic(width, height, 7 + c, SampleType::U8))
            .collect();
        let planes: Vec<CoeffPlane> = planes_data
            .iter()
            .map(|d| CoeffPlane::new(d, width, height).unwrap())
            .collect();
        for progression in PROGRESSIONS {
            let params = EncodeParams {
                progression,
                ..EncodeParams::default()
            };
            let stream = encode_image(&planes, SampleType::U8, &params).expect("encode");
            let dec = Codestream::parse(&stream)
                .expect("parse")
                .decode()
                .expect("decode");
            for (c, want) in planes_data.iter().enumerate() {
                assert_eq!(
                    &dec.comps[c], want,
                    "{width}x{height} {progression:?} component {c}"
                );
            }
        }
    }
}

/// The parameters of a precinct test: `levels`, `precincts` and `progression`, with the
/// default code-block (64 x 64, not vertically causal).
fn precinct_params(
    levels: u8,
    precincts: &[[u32; 2]],
    progression: ProgressionOrder,
) -> EncodeParams {
    EncodeParams {
        xy_levels: levels,
        precincts: precincts.to_vec(),
        progression,
        ..EncodeParams::default()
    }
}

/// Encodes `ncomps` planes with `params`, whose `precincts` must be explicit, then checks what
/// `COD` declares, that the packet index holds one packet per precinct per component, and that
/// the stream decodes to its input.
fn precinct_roundtrip(
    width: usize,
    height: usize,
    params: &EncodeParams,
    ncomps: usize,
    seed: u64,
) {
    let (levels, precincts) = (params.xy_levels, params.precincts.as_slice());
    let what = format!(
        "{width}x{height} L{levels} {precincts:?} {:?} block {:?} causal {} x{ncomps}",
        params.progression, params.code_block, params.cbstyle.vertically_causal
    );
    let planes_data: Vec<Vec<i32>> = (0..ncomps as u64)
        .map(|c| synthetic(width, height, seed.wrapping_add(c), SampleType::U16))
        .collect();
    let planes: Vec<CoeffPlane> = planes_data
        .iter()
        .map(|d| CoeffPlane::new(d, width, height).unwrap())
        .collect();
    let stream = encode_image(&planes, SampleType::U16, params)
        .unwrap_or_else(|e| panic!("encode {what}: {e}"));
    let cs = Codestream::parse(&stream).unwrap_or_else(|e| panic!("parse {what}: {e}"));

    // `COD`: the code-block and its style, as given, so a stream coded with the defaults would
    // not pass for one coded with the block under test.
    let (cbw, cbh) = params.code_block;
    assert_eq!(
        cs.cod.cb_size(),
        (usize::from(cbw), usize::from(cbh)),
        "{what}: COD code-block"
    );
    assert_eq!(
        cs.cod.stripe_causal(),
        params.cbstyle.vertically_causal,
        "{what}: COD vertically causal"
    );
    // `Scod` bit 0, and one exponent pair per resolution. Entry `i` is resolution `i`, and the
    // last entry repeats for the resolutions the list does not reach.
    assert_eq!(cs.cod.scod & 1, 1, "{what}: Scod bit 0");
    let sizes: Vec<[u32; 2]> = (0..=usize::from(levels))
        .map(|r| precincts[r.min(precincts.len() - 1)])
        .collect();
    let exponents: Vec<(u8, u8)> = sizes
        .iter()
        .map(|&[w, h]| (w.trailing_zeros() as u8, h.trailing_zeros() as u8))
        .collect();
    assert_eq!(cs.cod.precincts, exponents, "{what}: COD exponents");

    // The index: every precinct of every resolution, once per component.
    let mut expected = BTreeSet::new();
    for (r, &[pw, ph]) in sizes.iter().enumerate() {
        let scale = 1usize << (usize::from(levels) - r);
        let (rw, rh) = (width.div_ceil(scale), height.div_ceil(scale));
        for py in 0..rh.div_ceil(ph as usize) {
            for px in 0..rw.div_ceil(pw as usize) {
                for c in 0..ncomps {
                    expected.insert((c, r as u8, px, py));
                }
            }
        }
    }
    let spans = cs
        .packet_index()
        .unwrap_or_else(|e| panic!("index {what}: {e}"));
    assert_eq!(spans.len(), expected.len(), "{what}: packet count");
    let indexed: BTreeSet<_> = spans
        .iter()
        .map(|s| (s.comp, s.res, s.precinct.0, s.precinct.1))
        .collect();
    assert_eq!(indexed, expected, "{what}: packets");
    // The spans tile the tile-part body.
    let body = &cs.tile_parts[0].body;
    let mut at = body.start;
    for span in &spans {
        assert_eq!(span.offset, at, "{what}: packet offsets");
        at += span.len;
    }
    assert_eq!(at, body.end, "{what}: packets cover the body");

    let dec = cs.decode().unwrap_or_else(|e| panic!("decode {what}: {e}"));
    assert_eq!((dec.width, dec.height), (width, height), "{what}");
    for (c, want) in planes_data.iter().enumerate() {
        assert_eq!(&dec.comps[c], want, "{what}: component {c}");
    }
}

/// `(width, height, levels, precincts, packets per component)`.
type PrecinctCase = (usize, usize, u8, &'static [[u32; 2]], usize);

#[test]
fn explicit_precincts_roundtrip_under_every_progression() {
    let cases: &[PrecinctCase] = &[
        // One entry, repeated for every resolution, on a plane that is no multiple of it.
        // Resolutions 13x9, 25x18, 50x35, 100x70 give grids 1x1, 1x1, 2x2, 4x3.
        (100, 70, 3, &[[32, 32]], 18),
        // A full per-resolution list: 32, 64 and 128 square, each a 2x2 grid.
        (128, 128, 2, &[[16, 16], [32, 32], [64, 64]], 12),
        // A short list: the second entry covers resolutions 1 to 3.
        (65, 33, 3, &[[4, 4], [8, 8]], 6 + 6 + 15 + 45),
        // Non-square, wide then tall. Grids 2x1 (24x20), 1x3 (48x40), 2x5 (96x80).
        (96, 80, 2, &[[16, 64], [64, 16]], 15),
        // Smaller than the 64x64 code-block, which shrinks to 8 and then to 4.
        (40, 40, 1, &[[8, 8]], 9 + 25),
        // Larger than the code-block. Grids 1x1 (75x50), 2x1 (150x100), 3x2 (300x200).
        (300, 200, 2, &[[128, 128]], 9),
        // Size 1 at resolution 0, and the smallest size above it: single-sample blocks.
        (6, 5, 1, &[[1, 1], [2, 2]], 9 + 9),
        // No decomposition: resolution 0 is the plane.
        (50, 30, 0, &[[16, 16]], 8),
        (3, 2, 0, &[[1, 1]], 6),
        // Degenerate planes, where a subband is empty.
        (1, 40, 2, &[[2, 2]], 5 + 10 + 20),
        (33, 1, 3, &[[4, 2]], 2 + 3 + 5 + 9),
        // Explicit sizes no smaller than the plane: one precinct per resolution.
        (64, 48, 2, &[[256, 256]], 3),
        (64, 48, 2, &[[32768, 32768]], 3),
    ];
    for &(width, height, levels, precincts, packets) in cases {
        for progression in PROGRESSIONS {
            for ncomps in [1, 2] {
                let params = precinct_params(levels, precincts, progression);
                precinct_roundtrip(width, height, &params, ncomps, 31);
            }
        }
        // The hand-counted packet total, against the count the helper derives.
        let planes_data = synthetic(width, height, 31, SampleType::U16);
        let plane = CoeffPlane::new(&planes_data, width, height).unwrap();
        let params = precinct_params(levels, precincts, ProgressionOrder::Rpcl);
        let stream = encode_image(&[plane], SampleType::U16, &params).unwrap();
        let cs = Codestream::parse(&stream).unwrap();
        assert_eq!(
            cs.packet_index().unwrap().len(),
            packets,
            "{width}x{height} L{levels} {precincts:?}"
        );
    }
}

/// `(width, height, levels, precincts, code-block)`.
type BlockCase = (usize, usize, u8, &'static [[u32; 2]], (u16, u16));

#[test]
fn explicit_precincts_roundtrip_with_other_code_blocks() {
    // Each resolution's block is the nominal one capped, per axis, at the precinct in band
    // coordinates: the precinct itself at resolution 0 and half of it above. A non-square block
    // is capped on one axis and not the other even by a square precinct, and a small block may
    // not be capped at all; with the 64 x 64 default only the precinct's shape decides.
    let cases: &[BlockCase] = &[
        // Capped in height only: 4x16 at resolution 0, then 4x8.
        (100, 70, 3, &[[16, 16]], (4, 1024)),
        // Capped in width only: 16x4 at resolution 0, then 32x4.
        (96, 80, 2, &[[16, 64], [64, 16]], (1024, 4)),
        // Capped in height only, to 64 at resolution 0 and to 32 above; the width stays 32.
        (300, 200, 2, &[[128, 64]], (32, 128)),
        // Width capped to 4 at resolution 0 and to 2 above, the height of 8 never.
        (65, 33, 3, &[[4, 64]], (16, 8)),
        // Never capped: several 4x4 blocks in every precinct.
        (100, 70, 3, &[[32, 32]], (4, 4)),
        // Single-sample blocks at both resolutions, whatever the nominal size.
        (6, 5, 1, &[[1, 1], [2, 2]], (8, 16)),
    ];
    for &(width, height, levels, precincts, code_block) in cases {
        for progression in PROGRESSIONS {
            for vertically_causal in [false, true] {
                for ncomps in [1, 2] {
                    let params = EncodeParams {
                        code_block,
                        cbstyle: CodeBlockStyle {
                            vertically_causal,
                            ..CodeBlockStyle::default()
                        },
                        ..precinct_params(levels, precincts, progression)
                    };
                    precinct_roundtrip(width, height, &params, ncomps, 31);
                }
            }
        }
    }
}

#[test]
fn explicit_maximal_precincts_change_only_cod() {
    // 32768 x 32768 at every resolution is the partition `Scod` bit 0 clear means, so the
    // packets are the same bytes and only `COD` grows, by one byte per resolution.
    let samples = synthetic(90, 60, 5, SampleType::U16);
    let plane = || CoeffPlane::new(&samples, 90, 60).unwrap();
    let default = encode_image(&[plane()], SampleType::U16, &params(3)).unwrap();
    let explicit = encode_image(
        &[plane()],
        SampleType::U16,
        &EncodeParams {
            precincts: vec![[32768, 32768]],
            ..params(3)
        },
    )
    .unwrap();
    assert_eq!(explicit.len(), default.len() + 4);
    let (a, b) = (
        Codestream::parse(&default).unwrap(),
        Codestream::parse(&explicit).unwrap(),
    );
    assert_eq!(a.cod.scod & 1, 0);
    assert_eq!(a.cod.precincts, [] as [(u8, u8); 0]);
    assert_eq!(b.cod.precincts, [(15, 15); 4]);
    assert_eq!(
        default[a.tile_parts[0].body.clone()],
        explicit[b.tile_parts[0].body.clone()]
    );
}

#[test]
fn invalid_precincts_are_refused() {
    let samples = synthetic(32, 32, 9, SampleType::U8);
    let refusal = |levels: u8, precincts: &[[u32; 2]]| {
        let plane = CoeffPlane::new(&samples, 32, 32).unwrap();
        let params = EncodeParams {
            precincts: precincts.to_vec(),
            ..params(levels)
        };
        match encode_image(&[plane], SampleType::U8, &params) {
            Err(Error::InvalidArgument { message }) => message,
            other => {
                panic!("{precincts:?} with {levels} levels: expected a refusal, got {other:?}")
            }
        }
    };
    // Each message names the entry and its value.
    assert!(refusal(2, &[[0, 16]]).starts_with("precincts[0] = [0, 16]"));
    assert!(refusal(2, &[[16, 16], [16, 24]]).starts_with("precincts[1] = [16, 24]"));
    // A side past 32768 is refused, a power of two or not.
    assert!(refusal(2, &[[65536, 16]]).starts_with("precincts[0] = [65536, 16]"));
    assert!(refusal(2, &[[u32::MAX, 16]]).starts_with("precincts[0] = [4294967295, 16]"));
    // A side of 1 above resolution 0, given directly and through the repeat rule.
    let direct = refusal(2, &[[8, 8], [1, 8]]);
    assert!(
        direct.starts_with("precincts[1] = [1, 8] applies to resolution 1:"),
        "{direct}"
    );
    let repeated = refusal(2, &[[1, 1]]);
    assert!(
        repeated.starts_with("precincts[0] = [1, 1] applies to resolution 1 (the last entry"),
        "{repeated}"
    );
    // More entries than resolutions.
    assert!(refusal(1, &[[8, 8]; 3]).starts_with("precincts has 3 entries"));
    assert!(refusal(0, &[[8, 8], [8, 8]]).starts_with("precincts has 2 entries"));
}

#[test]
fn thirty_two_levels_are_written_and_thirty_three_refused() {
    let samples = synthetic(40, 24, 11, SampleType::U8);
    let encode = |levels: u8, precincts: &[[u32; 2]]| {
        let plane = CoeffPlane::new(&samples, 40, 24).unwrap();
        let params = EncodeParams {
            precincts: precincts.to_vec(),
            ..params(levels)
        };
        encode_image(&[plane], SampleType::U8, &params)
    };
    // `COD` declares at most 32 levels: a stream with 32 parses and decodes, and with explicit
    // precincts carries one exponent pair per resolution.
    for precincts in [&[][..], &[[1, 1], [2, 2]], &[[4, 4]; 33]] {
        let stream = encode(32, precincts).expect("32 levels");
        let cs = Codestream::parse(&stream).expect("parse");
        assert_eq!(cs.cod.decomps, 32);
        assert_eq!(
            cs.cod.precincts.len(),
            if precincts.is_empty() { 0 } else { 33 }
        );
        assert_eq!(
            cs.decode().expect("decode").comps[0],
            samples,
            "{precincts:?}"
        );
    }
    // 33 is refused before anything is written, with or without precincts, however long the
    // list: a reader would refuse the `COD`.
    for precincts in [&[][..], &[[256, 256]], &[[256, 256]; 34]] {
        match encode(33, precincts) {
            Err(Error::InvalidArgument { message }) => {
                assert_eq!(message, "xy_levels must be an integer in 0..=32, got 33");
            }
            other => panic!("{precincts:?}: expected a refusal, got {other:?}"),
        }
    }
}

#[test]
fn precincts_plt_cannot_index_are_refused_before_coding() {
    // 64 components of 512 x 512 with 1 x 1 precincts and no decomposition: one packet per
    // sample, 16,777,216 in all, past the 256 x 64,999 one-byte entries `PLT` can hold. The
    // components share one plane, so the test allocates 1 MiB, and the refusal comes from the
    // geometry, so no block is coded.
    let samples = vec![0i32; 512 * 512];
    let comps = vec![CoeffPlane::new(&samples, 512, 512).unwrap(); 64];
    let params = EncodeParams {
        precincts: vec![[1, 1]],
        ..params(0)
    };
    match encode_image(&comps, SampleType::U8, &params) {
        Err(Error::InvalidArgument { message }) => assert_eq!(
            message,
            "the precincts give 16777216 packets, more than the 16639744 the PLT segments of \
             one tile-part can index; use larger precincts, or set EncodeParams::emit_tlm_plt \
             to false"
        ),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// `stream` with its main-header `QCD` segment replaced by one whose `Sqcd` byte is `sqcd`
/// and whose `SPqcd` bytes are `step_sizes`.
fn with_qcd(stream: &[u8], sqcd: u8, step_sizes: &[u8]) -> Vec<u8> {
    let mut pos = 2; // past SOC
    loop {
        let marker = u16::from_be_bytes([stream[pos], stream[pos + 1]]);
        assert_ne!(marker, 0xFF90, "no QCD before the first SOT");
        let end = pos + 2 + usize::from(u16::from_be_bytes([stream[pos + 2], stream[pos + 3]]));
        if marker == 0xFF5C {
            let lqcd = u16::try_from(3 + step_sizes.len()).unwrap();
            let mut out = stream[..pos].to_vec();
            out.extend_from_slice(&[0xFF, 0x5C]);
            out.extend_from_slice(&lqcd.to_be_bytes());
            out.push(sqcd);
            out.extend_from_slice(step_sizes);
            out.extend_from_slice(&stream[end..]);
            return out;
        }
        pos = end;
    }
}

/// One level of 5/3 ranges every subband alike (`B + 2` bits), so the writer's per-subband
/// `QCD` has a scalar-derived (style 1) equivalent: T.800 eq. E-5 gives `eps_0` to the LL band
/// and to the subbands of level `N_L` alike. Swapped in, it must decode to the same samples at
/// every resolution, and index the same packets.
#[test]
fn a_scalar_derived_qcd_decodes_like_its_per_subband_equivalent() {
    for dtype in [SampleType::U8, SampleType::I16, SampleType::U16] {
        let samples = synthetic(48, 40, 11, dtype);
        let plane = CoeffPlane::new(&samples, 48, 40).unwrap();
        let stream = encode_image(&[plane], dtype, &params(1)).expect("encode");
        let original = Codestream::parse(&stream).expect("parse");
        let quant = &original.quant;
        assert_eq!((quant.style, quant.values.len()), (0, 4));
        let eps = quant.values[0];
        assert!(quant.values.iter().all(|&e| e == eps), "{:?}", quant.values);

        let derived = with_qcd(
            &stream,
            (quant.guard_bits << 5) | 1,
            &(eps << 11).to_be_bytes(),
        );
        // Four one-byte exponents become one two-byte word.
        let shift = stream.len() - derived.len();
        assert_eq!(shift, 2);
        let cs = Codestream::parse(&derived).expect("parse the derived stream");
        assert_eq!((cs.quant.style, cs.quant.values.len()), (1, 1));
        assert_eq!(cs.decode().expect("decode").comps[0], samples, "{dtype:?}");
        assert_eq!(
            cs.decode_to_resolution(0).unwrap().comps,
            original.decode_to_resolution(0).unwrap().comps
        );
        let moved: Vec<_> = original
            .packet_index()
            .unwrap()
            .into_iter()
            .map(|p| ndic_codestream::PacketSpan {
                offset: p.offset - shift,
                ..p
            })
            .collect();
        assert_eq!(cs.packet_index().unwrap(), moved);
    }
}

/// A derived exponent falls by one per finer level, so it must reach the finest of `COD`'s
/// levels without going below zero: `eps_0 + 1 >= N_L`. Two levels need `eps_0 >= 1`.
#[test]
fn a_scalar_derived_qcd_too_small_for_the_levels_is_refused() {
    let samples = synthetic(32, 32, 5, SampleType::U8);
    let plane = CoeffPlane::new(&samples, 32, 32).unwrap();
    let stream = encode_image(&[plane], SampleType::U8, &params(2)).expect("encode");
    let refused = with_qcd(&stream, 0x21, &[0x00, 0x00]);
    match Codestream::parse(&refused) {
        Err(Error::Codestream { message, .. }) => {
            assert!(
                message.contains("too small for the decomposition levels"),
                "{message}"
            );
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    // eps_0 = 1 reaches the finest level at eps_b = 0: well formed, if it ranges too few bits.
    let lowest = with_qcd(&stream, 0x21, &[1 << 3, 0x00]);
    let cs = Codestream::parse(&lowest).expect("eps_0 = 1 parses under two levels");
    let _ = cs.decode();
}

/// The 5/3 path reads exponents only; scalar-expounded step sizes stay out of its scope, under
/// their own message rather than the 9/7 one.
#[test]
fn a_scalar_expounded_qcd_of_a_5_3_stream_is_unsupported() {
    let samples = synthetic(32, 32, 5, SampleType::U8);
    let plane = CoeffPlane::new(&samples, 32, 32).unwrap();
    let stream = encode_image(&[plane], SampleType::U8, &params(1)).expect("encode");
    let quant = Codestream::parse(&stream).unwrap().quant;
    let spqcd: Vec<u8> = quant
        .values
        .iter()
        .flat_map(|&e| (e << 11).to_be_bytes())
        .collect();
    let expounded = with_qcd(&stream, (quant.guard_bits << 5) | 2, &spqcd);
    let cs = Codestream::parse(&expounded).expect("parse");
    match cs.decode() {
        Err(Error::Unsupported { message }) => {
            assert!(message.contains("QCD style 2"), "{message}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn truncated_streams_error_not_panic() {
    let samples = synthetic(32, 32, 5, SampleType::U8);
    let plane = CoeffPlane::new(&samples, 32, 32).unwrap();
    let stream = encode_image(&[plane], SampleType::U8, &params(2)).expect("encode");
    for cut in [1usize, 3, 10, 40, 60, stream.len() / 2, stream.len() - 3] {
        let sub = &stream[..cut];
        // Either parse fails cleanly or decode fails cleanly; no panic.
        if let Ok(cs) = Codestream::parse(sub) {
            let _ = cs.decode();
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn roundtrips_random(
        width in 1usize..=130,
        height in 1usize..=90,
        levels in 0u8..=5,
        seed in any::<u64>(),
    ) {
        roundtrip(width, height, levels, SampleType::U16, seed);
    }

    #[test]
    fn roundtrips_random_precincts(
        width in 1usize..=130,
        height in 1usize..=90,
        levels in 0u8..=4,
        // One exponent pair per resolution, cut to a random length below.
        exponents in prop::collection::vec((0u8..=6, 0u8..=6), 5),
        entries in 1usize..=5,
        progression in 0usize..5,
        ncomps in 1usize..=2,
        // Square and non-square, capped by small precincts on both axes, one or none.
        code_block in prop::sample::select(vec![
            (64u16, 64u16), (4, 4), (4, 1024), (1024, 4), (32, 128), (8, 16),
        ]),
        vertically_causal in any::<bool>(),
        seed in any::<u64>(),
    ) {
        let resolutions = usize::from(levels) + 1;
        let entries = entries.min(resolutions);
        let precincts: Vec<[u32; 2]> = exponents[..entries]
            .iter()
            .enumerate()
            .map(|(i, &(x, y))| {
                // A side of 1 is valid only for an entry that reaches resolution 0 alone.
                let min = u8::from(i > 0 || (entries == 1 && resolutions > 1));
                [1u32 << x.max(min), 1u32 << y.max(min)]
            })
            .collect();
        let params = EncodeParams {
            code_block,
            cbstyle: CodeBlockStyle {
                vertically_causal,
                ..CodeBlockStyle::default()
            },
            ..precinct_params(levels, &precincts, PROGRESSIONS[progression])
        };
        precinct_roundtrip(width, height, &params, ncomps, seed);
    }
}
