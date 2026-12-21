//! Committed micro-fixture tests: the tiny codestreams under
//! `fixtures/codestreams/` decode to their closed-form pixels, and those this
//! project wrote stay byte-stable. The `ojph-*` ones `OpenJPH` wrote.

use std::path::PathBuf;

use ndic_codestream::{Codestream, RangeIndex, encode_image, jph};
use ndic_core::{CoeffPlane, EncodeParams, SampleType};

fn fixture(name: &str) -> PathBuf {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop();
    p.pop();
    p.join("fixtures/codestreams").join(name)
}

/// The fixture image: 8x8, sample (x, y) = (7x + 13y) mod 256.
fn gradient() -> Vec<i32> {
    (0..64)
        .map(|i| (7 * (i % 8) + 13 * (i / 8)) % 256)
        .collect()
}

#[test]
fn tiny_j2c_decodes_and_is_byte_stable() {
    let bytes = std::fs::read(fixture("tiny-gradient-8x8.j2c")).expect("fixture present");
    let cs = Codestream::parse(&bytes).expect("parse");
    assert_eq!((cs.siz.xsiz, cs.siz.ysiz), (8, 8));
    assert_eq!(cs.cod.decomps, 1);
    assert!(cs.cod.is_ht());
    assert_ne!(cs.tlm, [] as [u32; 0]);
    let spans = cs.packet_index().expect("TLM/PLT index");
    assert_eq!(spans.len(), 2);

    let dec = cs.decode().expect("decode");
    assert_eq!(dec.comps[0], gradient());

    // Byte stability: re-encoding the same image reproduces the file.
    let samples = gradient();
    let plane = CoeffPlane::new(&samples, 8, 8).unwrap();
    let params = EncodeParams {
        xy_levels: 1,
        ..EncodeParams::default()
    };
    let reencoded = encode_image(&[plane], SampleType::U8, &params).expect("encode");
    assert_eq!(reencoded, bytes, "fixture must stay byte-stable");
}

#[test]
fn tiny_jph_decodes_and_is_byte_stable() {
    let bytes = std::fs::read(fixture("tiny-gradient-8x8.jph")).expect("fixture present");
    let parsed = jph::parse(&bytes).expect("box walk");
    let h = parsed.header.expect("ihdr");
    assert_eq!((h.width, h.height, h.num_comps, h.bpc), (8, 8, 1, 7));

    let cs_bytes = jph::unwrap_codestream(&bytes).expect("unwrap");
    let dec = Codestream::parse(cs_bytes)
        .expect("parse")
        .decode()
        .expect("decode");
    assert_eq!(dec.comps[0], gradient());

    // Byte stability through the box writer.
    let samples = gradient();
    let plane = CoeffPlane::new(&samples, 8, 8).unwrap();
    let params = EncodeParams {
        xy_levels: 1,
        ..EncodeParams::default()
    };
    let stream = encode_image(&[plane], SampleType::U8, &params).expect("encode");
    let rewrapped = jph::wrap(&stream, 8, 8, &[(8, false)]);
    assert_eq!(rewrapped, bytes, "fixture must stay byte-stable");
}

/// The `OpenJPH` fixture image: 29x19, three components, sample `(c, x, y)` =
/// `(x² + 7y + xy + 61c) mod 256`.
fn ojph_image() -> Vec<Vec<i32>> {
    (0..3)
        .map(|c| {
            (0..29 * 19)
                .map(|i| {
                    let (x, y) = (i % 29, i / 29);
                    (x * x + 7 * y + x * y + 61 * c) % 256
                })
                .collect()
        })
        .collect()
}

/// Streams another encoder wrote with explicit precincts in the two position-major orders, the
/// orders in which components interleave with positions. The `OpenJPH` interop tests cover the
/// same ground where the `OpenJPH` tools are built; these run everywhere.
#[test]
fn ojph_pcrl_and_cprl_precinct_streams_decode() {
    let image = ojph_image();
    let planes: Vec<CoeffPlane> = image
        .iter()
        .map(|c| CoeffPlane::new(c, 29, 19).unwrap())
        .collect();
    for (name, progression, levels, exponents) in [
        (
            "ojph-3c-29x19-pcrl-precincts.j2c",
            3,
            2,
            &[(1, 1), (2, 2), (3, 3)][..],
        ),
        (
            "ojph-3c-29x19-cprl-precincts.j2c",
            4,
            3,
            &[(2, 2), (2, 3), (3, 2), (3, 2)][..],
        ),
    ] {
        let bytes = std::fs::read(fixture(name)).expect("fixture present");
        let cs = Codestream::parse(&bytes).expect("parse");
        assert_eq!((cs.siz.xsiz, cs.siz.ysiz, cs.siz.comps.len()), (29, 19, 3));
        assert_eq!(
            (cs.cod.progression, cs.cod.decomps, cs.cod.scod & 1),
            (progression, levels, 1),
            "{name}"
        );
        assert_eq!(cs.cod.precincts, exponents, "{name}");
        assert!(cs.tlm.is_empty(), "{name}: OpenJPH wrote no TLM");

        let dec = cs.decode().unwrap_or_else(|e| panic!("decode {name}: {e}"));
        assert_eq!(dec.comps, image, "{name}");

        // A reduced resolution skips the finer resolutions' packets, which these orders
        // interleave with the ones it keeps. Our own stream of the image, maximal precincts in
        // RPCL, gives the same subband samples.
        let ours = encode_image(
            &planes,
            SampleType::U8,
            &EncodeParams {
                xy_levels: levels,
                ..EncodeParams::default()
            },
        )
        .unwrap();
        let ours = Codestream::parse(&ours).unwrap();
        for r in 0..levels {
            let theirs = cs.decode_to_resolution(r).unwrap();
            let expected = ours.decode_to_resolution(r).unwrap();
            assert_eq!(
                (theirs.width, theirs.height, &theirs.comps),
                (expected.width, expected.height, &expected.comps),
                "{name} resolution {r}"
            );
        }
    }
}

/// An unsigned component deeper than 31 bits is refused before decoding: its samples, raised by
/// half their range, would not fit the decoded `i32`. One bit less still decodes, the level
/// shift moved by the depth's half range. Only the first component's `Ssiz` is patched.
#[test]
fn ojph_streams_with_unsigned_components_past_31_bits_are_refused() {
    let image = ojph_image();
    for name in [
        "ojph-3c-29x19-pcrl-precincts.j2c",
        "ojph-3c-29x19-cprl-precincts.j2c",
    ] {
        let mut bytes = std::fs::read(fixture(name)).expect("fixture present");
        // `Ssiz` of component 0 follows `SOC` and the 40 fixed bytes of `SIZ`.
        assert_eq!(bytes[42], 0x07, "{name}: unsigned 8-bit");
        for (ssiz, depth) in [(31, 32), (32, 33)] {
            bytes[42] = ssiz;
            let cs = Codestream::parse(&bytes).expect("parse");
            assert_eq!(
                (cs.siz.comps[0].depth, cs.siz.comps[0].signed),
                (depth, false)
            );
            for decoded in [cs.decode(), cs.decode_to_resolution(0)] {
                let message = decoded.unwrap_err().to_string();
                assert!(
                    message.contains("unsigned components deeper than 31 bits"),
                    "{name}, depth {depth}: {message}"
                );
            }
        }

        bytes[42] = 30;
        let dec = Codestream::parse(&bytes).unwrap().decode().unwrap();
        let raised: Vec<i32> = image[0].iter().map(|&s| s - 128 + (1 << 30)).collect();
        assert_eq!(dec.comps[0], raised, "{name}");
        assert_eq!(dec.comps[1..], image[1..], "{name}");
    }
}

/// Only decoding is limited to unsigned depths of 31 bits: the packet index and the range plans
/// built on it read `TLM`/`PLT` and the precinct geometry, never a sample. With the tiny
/// fixture's `Ssiz` raised to 32 bits, and to the 38 `SIZ` allows, the spans and a plan are
/// those of the 8-bit stream, while decoding is refused.
#[test]
fn unsigned_components_past_31_bits_keep_their_packet_index() {
    let mut bytes = std::fs::read(fixture("tiny-gradient-8x8.j2c")).expect("fixture present");
    let cs = Codestream::parse(&bytes).expect("parse");
    let spans = cs.packet_index().expect("index");
    let plan = RangeIndex::from_codestream(&cs)
        .and_then(|index| index.thumbnail(4))
        .expect("plan");
    // `Ssiz` of the one component follows `SOC` and the 40 fixed bytes of `SIZ`.
    assert_eq!(bytes[42], 0x07, "unsigned 8-bit");
    for (ssiz, depth) in [(31, 32), (37, 38)] {
        bytes[42] = ssiz;
        let cs = Codestream::parse(&bytes).expect("parse");
        assert_eq!(cs.siz.comps[0].depth, depth);
        assert_eq!(cs.packet_index().expect("index"), spans, "depth {depth}");
        let deep_plan = RangeIndex::from_codestream(&cs)
            .and_then(|index| index.thumbnail(4))
            .expect("plan");
        assert_eq!(deep_plan.ranges, plan.ranges, "depth {depth}");
        for decoded in [cs.decode(), cs.decode_to_resolution(0)] {
            let message = decoded.unwrap_err().to_string();
            assert!(
                message.contains("unsigned components deeper than 31 bits"),
                "depth {depth}: {message}"
            );
        }
    }
}
