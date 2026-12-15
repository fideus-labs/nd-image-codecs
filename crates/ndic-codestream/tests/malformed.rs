#![allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // test math

//! Malformed-codestream regression tests: every single-byte corruption of a
//! valid stream must produce a clean error (or a wrong image) — never a
//! panic. This covers the marker-validation classes flaged in review:
//! zero tile sizes, out-of-range COD exponents, hostile QCD/Lblock values,
//! truncated SOT segments, and oversized SIZ dimensions.

use ndic_codestream::{Codestream, encode_image};
use ndic_core::{CoeffPlane, EncodeParams, SampleType};

fn small_stream() -> Vec<u8> {
    let samples: Vec<i32> = (0..32 * 20).map(|i| (i * 7) % 256).collect();
    let plane = CoeffPlane::new(&samples, 32, 20).unwrap();
    let params = EncodeParams {
        xy_levels: 2,
        ..EncodeParams::default()
    };
    encode_image(&[plane], SampleType::U8, &params).expect("encode")
}

fn try_decode(bytes: &[u8]) {
    if let Ok(cs) = Codestream::parse(bytes) {
        let _ = cs.packet_index();
        let _ = cs.decode();
    }
}

#[test]
fn single_byte_mutations_never_panic() {
    let stream = small_stream();
    for pos in 0..stream.len() {
        for val in [0x00u8, 0xFF, 0x01, 0x80] {
            if stream[pos] == val {
                continue;
            }
            let mut m = stream.clone();
            m[pos] = val;
            try_decode(&m);
        }
    }
}

#[test]
fn truncations_never_panic() {
    let stream = small_stream();
    for cut in 0..stream.len() {
        try_decode(&stream[..cut]);
    }
}

#[test]
fn hostile_header_values_are_rejected() {
    let stream = small_stream();

    // XTsiz = 0 (SIZ tile width at offset 2 + 2 + 2 + 16 = 24 into SIZ seg).
    let mut m = stream.clone();
    let siz_payload = 6usize; // SOC(2) + marker(2) + Lsiz(2)
    for b in &mut m[siz_payload + 18..siz_payload + 22] {
        *b = 0;
    }
    assert!(Codestream::parse(&m).is_err(), "XTsiz = 0 must be rejected");

    // Huge canvas: Xsiz = Ysiz = 0xFFFFFFFF must not drive an allocation.
    let mut m = stream.clone();
    for b in &mut m[siz_payload + 2..siz_payload + 10] {
        *b = 0xFF;
    }
    if let Ok(cs) = Codestream::parse(&m) {
        assert!(cs.decode().is_err(), "oversized SIZ must not decode");
    }
}

/// A header of a few bytes can declare a 32768 x 32768 tile of 1x1
/// precincts, a billion packets, under one `PLT` of a few entries. The index
/// must refuse it from the counts, before enumerating the packet order, and
/// decode from the body length, before allocating.
#[test]
fn a_short_plt_under_a_huge_precinct_grid_is_refused_without_enumerating() {
    let samples = [0i32; 16];
    let plane = CoeffPlane::new(&samples, 4, 4).unwrap();
    for progression in [
        ndic_core::ProgressionOrder::Rpcl,
        ndic_core::ProgressionOrder::Cprl,
    ] {
        let params = EncodeParams {
            xy_levels: 0,
            precincts: vec![[1, 1]],
            progression,
            ..EncodeParams::default()
        };
        let mut m = encode_image(&[plane], SampleType::U8, &params).expect("encode");
        // Xsiz, Ysiz and XTsiz, YTsiz: SIZ payload offsets 2, 6, 18, 22.
        let siz_payload = 6usize; // SOC(2) + marker(2) + Lsiz(2)
        for at in [2, 6, 18, 22] {
            m[siz_payload + at..siz_payload + at + 4].copy_from_slice(&32768u32.to_be_bytes());
        }
        let cs = Codestream::parse(&m).expect("headers parse");
        assert_eq!((cs.siz.xsiz, cs.siz.ysiz), (32768, 32768));
        let message = cs.packet_index().unwrap_err().to_string();
        assert!(
            message.contains("PLT covers fewer packets than expected"),
            "{message}"
        );
        // Decode needs no PLT; it refuses from the body length instead, before
        // allocating the 4 GiB plane or the packet order, at any resolution.
        for message in [cs.decode(), cs.decode_to_resolution(0)].map(|r| r.unwrap_err().to_string())
        {
            assert!(message.contains("packet body truncated"), "{message}");
        }
    }
}
