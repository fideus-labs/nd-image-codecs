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

    // COD progression order 5: T.800 defines 0..=4 only. Unrefused, the
    // packet order would fall back to LRCP and misplace every packet.
    let cod = (2..stream.len() - 1)
        .find(|&i| stream[i] == 0xFF && stream[i + 1] == 0x52)
        .expect("COD marker");
    let mut m = stream.clone();
    m[cod + 5] = 5; // marker(2) + Lcod(2) + Scod(1)
    assert!(
        Codestream::parse(&m).is_err(),
        "COD progression order 5 must be rejected"
    );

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

/// The other side of the count check: a `SIZ` shrunk from 4 x 4 to 2 x 2 leaves the `PLT`
/// listing the 16 packets of the 1 x 1 precincts the stream was coded with, where the
/// header now gives 4.
#[test]
fn a_plt_listing_more_packets_than_the_precinct_grid_is_refused() {
    let samples = [0i32; 16];
    let plane = CoeffPlane::new(&samples, 4, 4).unwrap();
    let params = EncodeParams {
        xy_levels: 0,
        precincts: vec![[1, 1]],
        ..EncodeParams::default()
    };
    let mut m = encode_image(&[plane], SampleType::U8, &params).expect("encode");
    assert_eq!(
        Codestream::parse(&m).unwrap().packet_index().unwrap().len(),
        16
    );
    let siz_payload = 6usize; // SOC(2) + marker(2) + Lsiz(2)
    for at in [2, 6, 18, 22] {
        m[siz_payload + at..siz_payload + at + 4].copy_from_slice(&2u32.to_be_bytes());
    }
    let cs = Codestream::parse(&m).expect("headers parse");
    assert_eq!((cs.siz.xsiz, cs.siz.ysiz), (2, 2));
    let message = cs.packet_index().unwrap_err().to_string();
    assert!(
        message.contains("PLT lists more packets than expected"),
        "{message}"
    );
}

/// The same attack on a stream with several resolutions, where the one asked for is cheap and
/// a finer one declares the huge grid: five levels over a 32768 x 32768 canvas, maximal
/// precincts below resolution 5 and 2 x 2 precincts at it, 268,435,461 packets in all.
/// Resolution 0 needs one packet, which the short body holds, so only the count of every
/// packet against the declared body refuses it, before the planes are allocated. A prefix whose
/// `Psot` does declare a body that long decodes resolution 0 under every progression,
/// allocating that resolution's 1024 x 1024 alone and visiting only the packets it needs.
#[test]
fn a_short_stream_whose_finer_resolution_declares_a_huge_grid_is_refused() {
    use ndic_core::ProgressionOrder as P;
    // Zeros after the level shift, so every packet is empty and reads the same at any size.
    let samples = [128i32; 64 * 64];
    let plane = CoeffPlane::new(&samples, 64, 64).unwrap();
    for progression in [P::Lrcp, P::Rlcp, P::Rpcl, P::Pcrl, P::Cprl] {
        let mut precincts = vec![[32768, 32768]; 5];
        precincts.push([2, 2]);
        let params = EncodeParams {
            xy_levels: 5,
            precincts,
            progression,
            ..EncodeParams::default()
        };
        let mut m = encode_image(&[plane], SampleType::U8, &params).expect("encode");
        let siz_payload = 6usize; // SOC(2) + marker(2) + Lsiz(2)
        for at in [2, 6, 18, 22] {
            m[siz_payload + at..siz_payload + at + 4].copy_from_slice(&32768u32.to_be_bytes());
        }
        let cs = Codestream::parse(&m).expect("headers parse");
        assert!(m.len() < 4096, "{}", m.len());
        for message in [cs.decode(), cs.decode_to_resolution(0)].map(|r| r.unwrap_err().to_string())
        {
            assert!(
                message.contains("packet body truncated"),
                "{progression:?}: {message}"
            );
        }

        // A prefix of it is held to the same count when it shows the stream ends with the
        // tile-part on hand: through `EOC`, or short of it under `TNsot = 1`. Under `TNsot = 0`
        // more tile-parts may follow, and short of the `EOC` an open-ended (`Psot = 0`)
        // tile-part may run on, so then only resolution 0's packet must be on hand.
        let sot = cs.first_tile_offset;
        let mut unstated = m.clone();
        unstated[sot + 11] = 0; // TNsot
        let mut open = m.clone();
        open[sot + 6..sot + 10].fill(0); // Psot
        for (bytes, refused) in [
            (&m[..], true),
            (&m[..m.len() - 2], true),
            (&open[..], true),
            (&unstated[..unstated.len() - 2], false),
            (&open[..open.len() - 2], false),
        ] {
            let result = Codestream::parse_prefix(bytes)
                .expect("prefix parses")
                .decode_to_resolution(0);
            match result {
                Err(e) if refused => assert!(
                    e.to_string().contains("packet body truncated"),
                    "{progression:?}: {e}"
                ),
                Ok(decoded) if !refused => {
                    assert_eq!((decoded.width, decoded.height), (1024, 1024));
                }
                other => panic!("{progression:?}, {} bytes: {other:?}", bytes.len()),
            }
        }

        // `Psot` raised to declare a 512 MiB tile-part, a byte a packet and more: the prefix
        // of a stream that long. The bytes on hand hold resolution 0's packet.
        m[sot + 6..sot + 10].copy_from_slice(&0x2000_0000u32.to_be_bytes());
        let prefix = Codestream::parse_prefix(&m).expect("prefix parses");
        let decoded = prefix
            .decode_to_resolution(0)
            .expect("resolution 0 decodes");
        assert_eq!((decoded.width, decoded.height), (1024, 1024));
        assert!(
            decoded.comps[0].iter().all(|&v| v == 128),
            "{progression:?}"
        );
        // The full resolution needs every packet, which the bytes on hand do not hold.
        let message = prefix.decode().unwrap_err().to_string();
        assert!(
            message.contains("packet body truncated"),
            "{progression:?}: {message}"
        );
    }
}

/// Every packet is at least one byte, the empty-packet bit, even when its precinct holds no
/// block in any band. On a 65 x 65 plane with one level and 64 x 64 precincts, resolution 1's
/// bottom-right precinct covers one row and one column of it, which halve to no block in any
/// detail band, and every progression visits that packet last. Its byte removed (and `Psot`
/// shortened to match), the stream is truncated: decoding it must fail, not return the image,
/// while resolution 0, which needs none of the missing bytes, still decodes.
#[test]
fn a_missing_packet_of_degenerate_bands_is_truncation() {
    use ndic_core::ProgressionOrder as P;
    let samples: Vec<i32> = (0..65 * 65).map(|i| (i * 3) % 256).collect();
    let plane = CoeffPlane::new(&samples, 65, 65).unwrap();
    for progression in [P::Lrcp, P::Rlcp, P::Rpcl, P::Pcrl, P::Cprl] {
        let params = EncodeParams {
            xy_levels: 1,
            precincts: vec![[64, 64]],
            progression,
            emit_tlm_plt: false,
            ..EncodeParams::default()
        };
        let stream = encode_image(&[plane], SampleType::U8, &params).expect("encode");
        let whole = Codestream::parse(&stream).expect("parse");
        assert_eq!(whole.decode().expect("decode").comps[0], samples);

        // The last packet is the single zero byte just before `EOC`.
        let eoc = stream.len() - 2;
        assert_eq!(stream[eoc - 1..], [0x00, 0xFF, 0xD9], "{progression:?}");
        let mut cut = stream.clone();
        cut.remove(eoc - 1);
        let sot = whole.first_tile_offset;
        let psot = u32::from_be_bytes(cut[sot + 6..sot + 10].try_into().unwrap());
        cut[sot + 6..sot + 10].copy_from_slice(&(psot - 1).to_be_bytes());

        let cs = Codestream::parse(&cut).expect("the shortened stream still parses");
        let Err(e) = cs.decode() else {
            panic!("{progression:?}: the truncated stream decoded");
        };
        let message = e.to_string();
        assert!(
            message.contains("packet header truncated"),
            "{progression:?}: {message}"
        );
        let reduced = cs.decode_to_resolution(0).expect("resolution 0 decodes");
        assert_eq!((reduced.width, reduced.height), (33, 33), "{progression:?}");
    }
}

/// A `PLT` entry of zero bytes is malformed even when the entry count and the sum of the
/// lengths still match the body: every packet of an inline-header stream is at least one byte,
/// the empty-packet bit. On a 32 x 32 plane with no decomposition and 8 x 8 precincts, the
/// first precinct's packet carries the one nonzero sample and the second's is a lone empty
/// byte. Rewriting their lengths from `[n, 1]` to `[0, n + 1]` keeps both totals, so before
/// the check the index accepted it, and a region plan over the first precinct silently left
/// out that precinct's bytes. The index, and the plans built on it, must refuse it.
#[test]
fn a_zero_length_plt_entry_is_refused() {
    use ndic_codestream::RangeIndex;
    use ndic_core::ProgressionOrder as P;
    let mut samples = vec![128i32; 32 * 32];
    samples[0] = 129;
    let plane = CoeffPlane::new(&samples, 32, 32).unwrap();
    for progression in [P::Lrcp, P::Rlcp, P::Rpcl, P::Pcrl, P::Cprl] {
        let params = EncodeParams {
            xy_levels: 0,
            precincts: vec![[8, 8]],
            progression,
            ..EncodeParams::default()
        };
        let stream = encode_image(&[plane], SampleType::U8, &params).expect("encode");
        let spans = Codestream::parse(&stream).unwrap().packet_index().unwrap();
        assert_eq!(spans.len(), 16, "{progression:?}");
        // One component and one resolution: every order visits the precincts row by row.
        assert_eq!(spans[0].precinct, (0, 0), "{progression:?}");
        assert_eq!(spans[1].precinct, (1, 0), "{progression:?}");
        let (first, second) = (spans[0].len, spans[1].len);
        assert!(first > 1 && first < 0x7F, "{progression:?}: {first}");
        assert_eq!(second, 1, "{progression:?}");

        // `PLT` marker, `Lplt`, `Zplt`, then one single-byte varint per packet.
        let plt = stream
            .windows(2)
            .position(|w| w == [0xFF, 0x58])
            .expect("the stream carries a PLT");
        let entries = plt + 5;
        assert_eq!(
            stream[entries..entries + 2],
            [first as u8, 1],
            "{progression:?}"
        );
        let mut forged = stream.clone();
        forged[entries..entries + 2].copy_from_slice(&[0, first as u8 + 1]);

        let cs = Codestream::parse(&forged).expect("the forged stream still parses");
        let message = cs.packet_index().unwrap_err().to_string();
        assert!(
            message.contains("zero-length packet"),
            "{progression:?}: {message}"
        );
        let message = RangeIndex::region(&cs, (0, 0, 8, 8), 0)
            .unwrap_err()
            .to_string();
        assert!(
            message.contains("zero-length packet"),
            "{progression:?}: {message}"
        );
    }
}

/// Rewrites the writer's stream so its packet headers are packed: they move out of the tile
/// body into a `PPM` segment in the main header (`ppt == false`) or into a `PPT` segment in
/// the tile-part header (`ppt == true`), and the `PLT` entries, which count the bytes in the
/// body, drop to zero. `Psot` and `TLM` are patched to match. Every packet of the input must be
/// a lone header byte, so the body is the headers and nothing else.
fn pack_headers(stream: &[u8], ppt: bool) -> Vec<u8> {
    let cs = Codestream::parse(stream).unwrap();
    let spans = cs.packet_index().unwrap();
    assert!(spans.iter().all(|s| s.len == 1), "{spans:?}");
    let [tp] = cs.tile_parts.as_slice() else {
        panic!("one tile-part expected");
    };
    let headers = &stream[tp.body.clone()];
    let (sot, main_end) = (tp.offset, cs.first_tile_offset);
    let sod = tp.body.start - 2;

    // `PPM`: `Zppm`, then `Nppm` (four bytes) ahead of the tile-part's headers. `PPT`: `Zppt`.
    let mut segment = vec![0xFF, if ppt { 0x61 } else { 0x60 }, 0, 0, 0];
    if !ppt {
        segment.extend_from_slice(&(headers.len() as u32).to_be_bytes());
    }
    segment.extend_from_slice(headers);
    let lseg = (segment.len() - 2) as u16;
    segment[2..4].copy_from_slice(&lseg.to_be_bytes());

    let mut out = Vec::new();
    out.extend_from_slice(&stream[..main_end]);
    if !ppt {
        out.extend_from_slice(&segment);
    }
    out.extend_from_slice(&stream[main_end..sod]);
    if ppt {
        out.extend_from_slice(&segment);
    }
    out.extend_from_slice(&stream[sod..tp.body.start]);
    out.extend_from_slice(&stream[tp.body.end..]);

    // The tile-part loses its body and, under `PPT`, gains the segment.
    let psot = (tp.body.start - sot + if ppt { segment.len() } else { 0 }) as u32;
    let sot = sot + if ppt { 0 } else { segment.len() };
    out[sot + 6..sot + 10].copy_from_slice(&psot.to_be_bytes());
    // `PLT`: marker, `Lplt`, `Zplt`, then one single-byte varint per packet.
    let plt = sot
        + 12
        + out[sot + 12..]
            .windows(2)
            .position(|w| w == [0xFF, 0x58])
            .unwrap();
    for entry in &mut out[plt + 5..plt + 5 + spans.len()] {
        assert_eq!(*entry, 1);
        *entry = 0;
    }
    // `TLM`: marker, `Ltlm`, `Ztlm`, `Stlm`, then one entry of `ST` + `SP` bytes.
    let tlm = out[..main_end]
        .windows(2)
        .position(|w| w == [0xFF, 0x55])
        .unwrap();
    let stlm = out[tlm + 5];
    let (st, sp) = (
        usize::from((stlm >> 4) & 3),
        if stlm & 0x40 == 0 { 2 } else { 4 },
    );
    let entry = tlm + 6 + st;
    if sp == 4 {
        out[entry..entry + 4].copy_from_slice(&psot.to_be_bytes());
    } else {
        out[entry..entry + 2].copy_from_slice(&(psot as u16).to_be_bytes());
    }
    out
}

/// Packed packet headers (`PPM`/`PPT`) are a conforming Part 1 / Part 15 syntax this reader
/// does not implement: it reads every packet header inline, and its bounds count a byte at
/// least per packet. So such a stream is refused as unsupported by the index, the plans and
/// the decoder, not reported as malformed for its zero-length `PLT` entries or truncated
/// body. Its headers still parse, so `ndic inspect` can show them.
#[test]
fn packed_packet_headers_are_unsupported() {
    use ndic_codestream::RangeIndex;
    // 128 is the `u8` DC level, so every coefficient is zero and each packet is empty.
    let samples = vec![128i32; 32 * 32];
    let plane = CoeffPlane::new(&samples, 32, 32).unwrap();
    let params = EncodeParams {
        xy_levels: 2,
        ..EncodeParams::default()
    };
    let stream = encode_image(&[plane], SampleType::U8, &params).expect("encode");
    for ppt in [false, true] {
        let packed = pack_headers(&stream, ppt);
        let cs = Codestream::parse(&packed).expect("a packed-header stream parses");
        assert!(cs.tile_parts[0].body.is_empty(), "ppt {ppt}");
        assert_eq!(cs.tile_parts[0].plt, [0, 0, 0], "ppt {ppt}");
        for message in [
            cs.packet_index().unwrap_err().to_string(),
            RangeIndex::region(&cs, (0, 0, 8, 8), 0)
                .unwrap_err()
                .to_string(),
            cs.decode().unwrap_err().to_string(),
            Codestream::parse_prefix(&packed)
                .unwrap()
                .decode_to_resolution(0)
                .unwrap_err()
                .to_string(),
        ] {
            assert_eq!(
                message, "unsupported: packed packet headers (PPM/PPT)",
                "ppt {ppt}"
            );
        }
    }
}

/// Inserts a `POC` segment that reorders `stream`'s packets: resolution 0 under RPCL, then
/// resolution 1 under RPCL, one component and one layer. It goes at the end of the main header
/// (`tile_part == false`) or into the tile-part header (`tile_part == true`, with `Psot` and
/// `TLM` patched to match).
fn insert_poc(stream: &[u8], tile_part: bool) -> Vec<u8> {
    let cs = Codestream::parse(stream).unwrap();
    let [tp] = cs.tile_parts.as_slice() else {
        panic!("one tile-part expected");
    };
    // `POC`: `Lpoc`, then per change `RSpoc CSpoc LYEpoc(2) REpoc CEpoc Ppoc` (Csiz < 257).
    let poc = [
        0xFF, 0x5F, 0x00, 0x10, //
        0, 0, 0, 1, 1, 1, 2, // RPCL over resolution 0
        1, 0, 0, 1, 2, 1, 2, // RPCL over resolution 1
    ];
    let at = if tile_part {
        tp.body.start - 2 // ahead of `SOD`
    } else {
        cs.first_tile_offset
    };
    let mut out = [&stream[..at], &poc[..], &stream[at..]].concat();
    if tile_part {
        let sot = tp.offset;
        let psot = u32::from_be_bytes(out[sot + 6..sot + 10].try_into().unwrap());
        let psot = psot + poc.len() as u32;
        out[sot + 6..sot + 10].copy_from_slice(&psot.to_be_bytes());
        // `TLM`: marker, `Ltlm`, `Ztlm`, `Stlm`, then one entry of `ST` + `SP` bytes.
        let tlm = out[..cs.first_tile_offset]
            .windows(2)
            .position(|w| w == [0xFF, 0x55])
            .unwrap();
        let stlm = out[tlm + 5];
        let st = usize::from((stlm >> 4) & 3);
        let entry = tlm + 6 + st;
        if stlm & 0x40 == 0 {
            out[entry..entry + 2].copy_from_slice(&(psot as u16).to_be_bytes());
        } else {
            out[entry..entry + 4].copy_from_slice(&psot.to_be_bytes());
        }
    }
    out
}

/// A progression order change (`POC`) is a conforming Part 1 syntax that reorders the packets
/// against the order `COD` names. The reader visits packets in `COD`'s order only, so a stream
/// carrying one, in the main header or a tile-part header, is refused as unsupported by the
/// index, the plans and the decoder, rather than mapped to the wrong precincts. On PCRL with
/// several precincts per resolution, the order a `POC` to RPCL gives differs from `COD`'s:
/// decoded under `COD`'s, the marked samples below land elsewhere. Its headers still parse,
/// so `ndic inspect` can show them.
#[test]
fn progression_order_changes_are_unsupported() {
    use ndic_codestream::RangeIndex;
    let mut samples = vec![128i32; 64 * 64];
    for k in 0..4 {
        samples[64 + k * 16 + 1] = 129; // one marked sample in each 16 x 16 precinct of row 0
    }
    let plane = CoeffPlane::new(&samples, 64, 64).unwrap();
    let params = EncodeParams {
        xy_levels: 1,
        precincts: vec![[16, 16]],
        progression: ndic_core::ProgressionOrder::Pcrl,
        ..EncodeParams::default()
    };
    let stream = encode_image(&[plane], SampleType::U8, &params).expect("encode");
    for tile_part in [false, true] {
        let reordered = insert_poc(&stream, tile_part);
        let cs = Codestream::parse(&reordered).expect("a POC stream parses");
        for message in [
            cs.packet_index().unwrap_err().to_string(),
            RangeIndex::region(&cs, (0, 0, 8, 8), 0)
                .unwrap_err()
                .to_string(),
            cs.decode().unwrap_err().to_string(),
            Codestream::parse_prefix(&reordered)
                .unwrap()
                .decode_to_resolution(0)
                .unwrap_err()
                .to_string(),
        ] {
            assert_eq!(
                message, "unsupported: progression order changes (POC)",
                "tile_part {tile_part}"
            );
        }
    }
}
