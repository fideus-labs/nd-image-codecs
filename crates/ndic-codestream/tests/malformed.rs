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

/// The offset of the first `marker` segment in `stream`.
fn segment(stream: &[u8], marker: u8) -> usize {
    stream.windows(2).position(|w| w == [0xFF, marker]).unwrap()
}

#[test]
fn hostile_magnitudes_through_the_colour_transform_never_panic() {
    // Three components at 0 levels, so the decoded blocks go straight to the inverse RCT and
    // the DC level shift. The writer does not use the RCT, so `COD` is patched to signal it,
    // and `QCD` to 3 guard bits and an exponent of 29: 31 magnitude bits, which no valid 8-bit
    // stream declares. A large byte in the packet bodies then decodes to magnitudes near 2^31.
    let samples: Vec<i32> = (0..9 * 7 * 3).map(|i| (i * 5) % 256).collect();
    let planes: Vec<_> = samples
        .chunks(9 * 7)
        .map(|c| CoeffPlane::new(c, 9, 7).unwrap())
        .collect();
    let params = EncodeParams {
        xy_levels: 0,
        ..EncodeParams::default()
    };
    let mut stream = encode_image(&planes, SampleType::U8, &params).expect("encode");
    // `Scod`, the progression order and the layer count come before the MCT byte.
    let cod = segment(&stream, 0x52);
    assert_eq!(stream[cod + 8], 0, "no RCT");
    stream[cod + 8] = 1;
    // One subband, so `Sqcd` and one exponent byte.
    let qcd = segment(&stream, 0x5C);
    assert_eq!(stream[qcd + 2..qcd + 4], [0, 4]);
    stream[qcd + 4..qcd + 6].copy_from_slice(&[0x60, 29 << 3]);
    for pos in segment(&stream, 0x93) + 2..stream.len() - 2 {
        for val in [0x7F, 0xFF] {
            let mut m = stream.clone();
            m[pos] = val;
            try_decode(&m);
        }
    }
}

#[test]
fn depths_past_31_bits_never_panic() {
    // `SIZ` allows up to 38 bits per sample, which no `i32` holds, and the DC level shift of
    // an unsigned component is half its range. Ssiz follows SOC, the SIZ marker, Lsiz, Rsiz,
    // the eight 32-bit fields and Csiz.
    let stream = small_stream();
    for depth in 32u8..=38 {
        let mut m = stream.clone();
        m[2 + 2 + 2 + 2 + 32 + 2] = depth - 1;
        let cs = Codestream::parse(&m).expect("a valid depth");
        assert_eq!(cs.siz.comps[0].depth, depth);
        let _ = cs.decode();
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
