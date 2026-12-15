//! Committed micro-fixture tests: the tiny codestreams under
//! `fixtures/codestreams/` must stay byte-stable and decode to their
//! closed-form pixels.
//!
//! The `ojph-origin-*` streams were written by `OpenJPH` and hold images that
//! do not start at the origin of the reference grid. They are what this
//! suite decodes at a canvas origin where the `OpenJPH` tools are not built,
//! which includes CI; `openjph_interop.rs` runs the wider matrix where they
//! are.

use std::path::PathBuf;

use ndic_codestream::geometry::Canvas;
use ndic_codestream::range::RangeIndex;
use ndic_codestream::{Codestream, encode_image, jph};
use ndic_core::{CoeffPlane, EncodeParams, Error, SampleType};
use ndic_htj2k::dwt;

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

/// One `OpenJPH`-made stream at a canvas origin. The `.md` sibling of each file has the
/// command that wrote it.
struct OriginFixture {
    name: &'static str,
    /// Image size.
    size: (usize, usize),
    /// `(XOsiz, YOsiz)`.
    origin: (usize, usize),
    levels: u8,
    /// Packets per resolution, lowest first: its precincts, none for an empty resolution.
    packets: &'static [usize],
}

const ORIGIN_FIXTURES: [OriginFixture; 4] = [
    // Odd in both axes: every level but the last starts on a high-pass sample.
    OriginFixture {
        name: "ojph-origin-odd-37x21.j2c",
        size: (37, 21),
        origin: (5, 3),
        levels: 3,
        packets: &[1, 1, 1, 1],
    },
    // Even, with 8x4 blocks and 8x8 then 16x16 precincts: partial first cells, and a first
    // precinct that is not precinct 0 at the two upper resolutions.
    OriginFixture {
        name: "ojph-origin-even-precincts-44x26.j2c",
        size: (44, 26),
        origin: (38, 26),
        levels: 3,
        packets: &[2, 2, 4, 12],
    },
    // Across 2^15 in both axes under PCRL: four maximal precincts at the top resolution.
    OriginFixture {
        name: "ojph-origin-straddle-pcrl-40x24.j2c",
        size: (40, 24),
        origin: (32760, 32765),
        levels: 2,
        packets: &[1, 1, 4],
    },
    // One odd column: the two lower resolutions hold no sample.
    OriginFixture {
        name: "ojph-origin-empty-resolution-1x21.j2c",
        size: (1, 21),
        origin: (5, 0),
        levels: 2,
        packets: &[0, 0, 1],
    },
];

/// The image of the `ojph-origin-*` fixtures: sample (x, y) = (7x + 13y + (xy mod 31)) mod 256,
/// counted from the image's first sample.
fn textured(width: usize, height: usize) -> Vec<i32> {
    (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            i32::try_from((7 * x + 13 * y + (x * y) % 31) % 256).expect("< 256")
        })
        .collect()
}

/// What resolution `res` of `image` is, by the scalar transform at an origin and with no
/// codestream involved: the level-shifted image is analysed over all `levels`, and the top
/// left of the result, which is the resolution's own coefficients, is synthesized back over
/// the `res` levels it holds.
fn pyramid(image: &[i32], canvas: Canvas, levels: u8, res: u8) -> (usize, usize, Vec<i32>) {
    let (width, height) = (canvas.width(), canvas.height());
    let region = canvas.resolution(levels, res);
    let (rw, rh) = (region.width(), region.height());
    if region.is_empty() {
        return (rw, rh, Vec::new());
    }
    let mut coeffs: Vec<i32> = image.iter().map(|&v| v - 128).collect();
    dwt::forward_53_at(&mut coeffs, (canvas.x0, canvas.y0), width, height, levels).unwrap();
    let mut top: Vec<i32> = (0..rh)
        .flat_map(|y| coeffs[y * width..y * width + rw].to_vec())
        .collect();
    dwt::inverse_53_at(&mut top, (region.x0, region.y0), rw, rh, res).unwrap();
    for v in &mut top {
        *v = (*v + 128).clamp(0, 255);
    }
    (rw, rh, top)
}

#[test]
fn openjph_streams_at_a_canvas_origin_decode_to_their_image() {
    for f in &ORIGIN_FIXTURES {
        let bytes = std::fs::read(fixture(f.name)).expect("fixture present");
        let cs = Codestream::parse(&bytes).expect("parse");
        let (width, height) = f.size;
        let canvas = Canvas {
            x0: f.origin.0,
            y0: f.origin.1,
            x1: f.origin.0 + width,
            y1: f.origin.1 + height,
        };
        assert_eq!(cs.canvas(), canvas, "{}", f.name);
        // OpenJPH's default tile grid: one tile from (0, 0).
        assert_eq!((cs.siz.xtosiz, cs.siz.ytosiz), (0, 0), "{}", f.name);
        assert_eq!(cs.siz.tile_grid(), (1, 1), "{}", f.name);
        assert_eq!(cs.cod.decomps, f.levels, "{}", f.name);
        let packets: Vec<usize> = (0..=f.levels)
            .map(|r| {
                let grid = cs.precinct_grid(r);
                grid.nx * grid.ny
            })
            .collect();
        assert_eq!(packets, f.packets, "{}", f.name);

        // Full resolution: the closed form.
        let image = textured(width, height);
        let dec = cs.decode().expect("decode");
        assert_eq!((dec.width, dec.height), f.size, "{}", f.name);
        assert_eq!(dec.comps[0], image, "{}", f.name);

        // Every reduced resolution: the reference pyramid, an image of no sample included.
        for res in 0..=f.levels {
            let dec = cs.decode_to_resolution(res).expect("partial decode");
            let (rw, rh, want) = pyramid(&image, canvas, f.levels, res);
            assert_eq!((dec.width, dec.height), (rw, rh), "{} r{res}", f.name);
            assert_eq!(dec.comps[0], want, "{} r{res}", f.name);
        }
    }
}

#[test]
fn reduced_sizes_at_a_canvas_origin_are_those_openjph_writes() {
    // `ojph_expand -skip_res` on the committed files, recorded in their `.md` siblings: the
    // sizes are not those of halving the width and the height.
    let sizes = |name: &str| -> Vec<(usize, usize)> {
        let bytes = std::fs::read(fixture(name)).expect("fixture present");
        let cs = Codestream::parse(&bytes).expect("parse");
        (0..=cs.cod.decomps)
            .map(|r| {
                let dec = cs.decode_to_resolution(r).expect("partial decode");
                assert_eq!(dec.comps[0].len(), dec.width * dec.height);
                (dec.width, dec.height)
            })
            .collect()
    };
    assert_eq!(
        sizes("ojph-origin-odd-37x21.j2c"),
        [(5, 2), (9, 5), (18, 10), (37, 21)]
    );
    assert_eq!(
        sizes("ojph-origin-even-precincts-44x26.j2c"),
        [(6, 3), (11, 6), (22, 13), (44, 26)]
    );
    assert_eq!(
        sizes("ojph-origin-empty-resolution-1x21.j2c"),
        [(0, 6), (0, 11), (1, 21)]
    );
}

#[test]
fn the_tile_grid_origin_of_a_single_tile_changes_nothing() {
    // With one tile the tile grid is four fields of `SIZ` and nothing else: OpenJPH writes
    // exactly these bytes for `-tile_offset`, which `openjph_interop.rs` checks where the
    // tools are built. So every tile-grid origin `SIZ` allows for this image at (5, 3), with
    // the smallest tile that is still one, must give the image of the committed file.
    let bytes = std::fs::read(fixture("ojph-origin-odd-37x21.j2c")).expect("fixture present");
    let committed = Codestream::parse(&bytes).expect("parse");
    let want: Vec<_> = (0..=3)
        .map(|r| committed.decode_to_resolution(r).expect("decode").comps)
        .collect();
    let put = |stream: &mut [u8], at: usize, value: u32| {
        stream[at..at + 4].copy_from_slice(&value.to_be_bytes());
    };
    let mut checked = 0;
    for ytosiz in 0..=3u32 {
        for xtosiz in 0..=5u32 {
            // XTsiz, YTsiz, XTOsiz and YTOsiz are the 32-bit fields from byte 24 on.
            let mut moved = bytes.clone();
            put(&mut moved, 24, 42 - xtosiz);
            put(&mut moved, 28, 24 - ytosiz);
            put(&mut moved, 32, xtosiz);
            put(&mut moved, 36, ytosiz);
            let cs = Codestream::parse(&moved).expect("parse");
            assert_eq!((cs.siz.xtosiz, cs.siz.ytosiz), (xtosiz, ytosiz));
            assert_eq!(cs.siz.tile_grid(), (1, 1));
            assert_eq!(cs.canvas(), committed.canvas());
            for (r, want) in (0..=3).zip(&want) {
                let dec = cs.decode_to_resolution(r).expect("decode");
                assert_eq!(&dec.comps, want, "tile grid ({xtosiz}, {ytosiz}) r{r}");
            }
            // One sample narrower is two tiles, which the reader does not decode.
            put(&mut moved, 24, 41 - xtosiz);
            let cs = Codestream::parse(&moved).expect("parse");
            assert_eq!(cs.siz.tile_grid(), (2, 1));
            assert!(
                matches!(cs.decode(), Err(Error::Unsupported { message }) if message.contains("tile"))
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 24);
    // Past the image origin in either axis is not a valid `SIZ`.
    for (xtosiz, ytosiz) in [(6, 3), (5, 4)] {
        let mut moved = bytes.clone();
        put(&mut moved, 32, xtosiz);
        put(&mut moved, 36, ytosiz);
        assert!(matches!(
            Codestream::parse(&moved),
            Err(Error::Codestream { .. })
        ));
    }
}

/// `stream`, which has one tile-part and no `PLT`, with its packet bodies split into tile-parts
/// of the packets `tile_parts` lists by length, each tile-part that has packets indexed by a
/// `PLT` segment.
fn with_plt(stream: &[u8], tile_parts: &[&[u16]]) -> Vec<u8> {
    let sot = stream.windows(2).position(|w| w == [0xFF, 0x90]).unwrap();
    let psot = u32::from_be_bytes(stream[sot + 6..sot + 10].try_into().unwrap()) as usize;
    // `OpenJPH` writes `SOD` right after the 12 bytes of `SOT`.
    assert_eq!(stream[sot + 12..sot + 14], [0xFF, 0x93]);
    let mut rest = &stream[sot + 14..sot + psot];
    let mut out = stream[..sot].to_vec();
    let count = u8::try_from(tile_parts.len()).unwrap();
    for (i, lengths) in (0u8..).zip(tile_parts) {
        // `Iplt` is 7 bits a byte, most significant first, the high bit set on all but the
        // last. The lengths here take one or two.
        let entries: Vec<u8> = lengths
            .iter()
            .flat_map(|&len| {
                assert!(len < 1 << 14, "two bytes at most");
                let lo = u8::try_from(len & 0x7F).unwrap();
                match u8::try_from(len >> 7).unwrap() {
                    0 => vec![lo],
                    hi => vec![0x80 | hi, lo],
                }
            })
            .collect();
        let plt = if lengths.is_empty() {
            Vec::new()
        } else {
            let lplt = u16::try_from(3 + entries.len()).unwrap();
            [&[0xFF, 0x58][..], &lplt.to_be_bytes(), &[0], &entries].concat()
        };
        let size: usize = lengths.iter().map(|&len| usize::from(len)).sum();
        let psot = u32::try_from(12 + plt.len() + 2 + size).unwrap();
        out.extend([0xFF, 0x90, 0, 10, 0, 0]);
        out.extend(psot.to_be_bytes());
        out.extend([i, count]);
        out.extend(plt);
        out.extend([0xFF, 0x93]);
        out.extend(&rest[..size]);
        rest = &rest[size..];
    }
    assert!(rest.is_empty(), "every packet goes in a tile-part");
    out.extend(&stream[sot + psot..]);
    out
}

#[test]
fn empty_resolutions_have_no_packet_and_no_extent_in_plans() {
    // The 1x21 image at x = 5, whose resolutions 0 and 1 hold no sample. Its one packet, 32
    // bytes, is resolution 2's. With `PLT` added it can be planned, in one tile-part and in
    // one tile-part per resolution, as `ojph_compress -tileparts R` writes it: two of them
    // empty, with no packet and so no `PLT` entry.
    let bytes = std::fs::read(fixture("ojph-origin-empty-resolution-1x21.j2c")).expect("fixture");
    for stream in [
        with_plt(&bytes, &[&[32]]),
        with_plt(&bytes, &[&[], &[], &[32]]),
    ] {
        let cs = Codestream::parse(&stream).expect("parse");
        let spans = cs.packet_index().expect("packet index");
        let packets: Vec<_> = spans.iter().map(|s| (s.res, s.len)).collect();
        assert_eq!(packets, [(2, 32)]);
        let region = |rect, level| RangeIndex::region(&cs, rect, level).unwrap().decoded_size;
        for level in 0..=2u8 {
            // The whole image plans the size the resolution decodes to, no column included.
            let dec = cs.decode_to_resolution(level).unwrap();
            let want = [dec.height as u64, dec.width as u64];
            assert_eq!(region((0, 0, 1, 21), level), want, "L{level}");
        }
        // Four rows: one, then two, then four of them, and still no column.
        assert_eq!(region((0, 0, 1, 4), 0), [1, 0]);
        assert_eq!(region((0, 0, 1, 4), 1), [2, 0]);
        assert_eq!(region((0, 0, 1, 4), 2), [4, 1]);
        // Every resolution's index prefix decodes it, the empty ones included: theirs is the
        // headers through the first `SOD`, which decode to the empty image.
        let index = RangeIndex::from_codestream(&cs).unwrap();
        let prefix = &index.plane_entry(0).unwrap().prefix;
        let headers = u32::try_from(cs.tile_parts[0].body.start).unwrap();
        assert_eq!(prefix[..2], [headers, headers]);
        assert_eq!(prefix[2], u32::try_from(stream.len() - 2).unwrap());
        for level in 0..=2u8 {
            let bytes = &stream[..prefix[usize::from(level)] as usize];
            let dec = Codestream::parse_prefix(bytes)
                .and_then(|cs| cs.decode_to_resolution(level))
                .unwrap_or_else(|e| panic!("L{level}: {e}"));
            let want = cs.decode_to_resolution(level).unwrap();
            assert_eq!(
                (dec.width, dec.height),
                (want.width, want.height),
                "L{level}"
            );
            assert_eq!(dec.comps, want.comps, "L{level}");
        }
        // A thumbnail never plans an empty resolution, and its prefix decodes to its size.
        for max_px in [1, 11, 21] {
            let plan = index.thumbnail(max_px).unwrap();
            assert_eq!(plan.max_res, 2);
            let prefix = &stream[..usize::try_from(plan.total_bytes).unwrap()];
            let dec = Codestream::parse_prefix(prefix)
                .unwrap()
                .decode_to_resolution(2)
                .unwrap();
            assert_eq!(plan.decoded_size, [21, 1]);
            assert_eq!(dec.comps[0], textured(1, 21));
        }
    }
    // A tile-part that holds packets still needs its entries.
    let unindexed = Codestream::parse(&bytes).unwrap().packet_index();
    assert!(
        matches!(&unindexed, Err(Error::Unsupported { message }) if message.contains("PLT")),
        "{unindexed:?}"
    );
}

#[test]
fn index_prefixes_decode_each_resolution_at_an_odd_origin() {
    // The 37x21 image at (5, 3), whose every level but the last starts on a high-pass
    // sample, has one packet per resolution. Their lengths are the tile-part bodies of the
    // same encode with `ojph_compress -tileparts R`, whose bodies make this file's.
    let bytes = std::fs::read(fixture("ojph-origin-odd-37x21.j2c")).expect("fixture");
    let lengths = [19, 62, 164, 506];
    let mut packets = Vec::new();
    let mut at = bytes.windows(2).position(|w| w == [0xFF, 0x93]).unwrap() + 2;
    for len in lengths.map(usize::from) {
        packets.push(&bytes[at..at + len]);
        at += len;
    }
    assert_eq!(bytes[at..], [0xFF, 0xD9], "the packets fill the body");
    let image = textured(37, 21);
    for stream in [
        with_plt(&bytes, &[&lengths]),
        with_plt(
            &bytes,
            &[&lengths[..1], &lengths[1..2], &lengths[2..3], &lengths[3..]],
        ),
    ] {
        let cs = Codestream::parse(&stream).expect("parse");
        let index = RangeIndex::from_codestream(&cs).expect("index");
        let prefix = &index.plane_entry(0).unwrap().prefix;
        for level in 0..=3u8 {
            // Each prefix ends with the resolution's packet and decodes it to the pyramid.
            let end = prefix[usize::from(level)] as usize;
            assert!(
                stream[..end].ends_with(packets[usize::from(level)]),
                "L{level}"
            );
            let dec = Codestream::parse_prefix(&stream[..end])
                .and_then(|cs| cs.decode_to_resolution(level))
                .unwrap_or_else(|e| panic!("L{level}: {e}"));
            let (rw, rh, want) = pyramid(&image, cs.canvas(), 3, level);
            assert_eq!((dec.width, dec.height), (rw, rh), "L{level}");
            assert_eq!(dec.comps[0], want, "L{level}");
        }
    }
}

#[test]
fn corrupt_geometry_at_a_canvas_origin_never_panics() {
    // `malformed.rs` corrupts a stream at the origin. The same over streams whose geometry
    // is not anchored there: partial first cells, odd starts, empty resolutions. Any result
    // but a panic is accepted. A corrupt `QCD` exponent of 31 lets a block carry magnitudes
    // up to 2^31, which the inverse transform's lifting then wraps, so that is covered too.
    // These streams have one component; `malformed.rs` takes such magnitudes through the
    // colour transform.
    for f in &ORIGIN_FIXTURES {
        let bytes = std::fs::read(fixture(f.name)).expect("fixture present");
        let try_decode = |stream: &[u8]| {
            if let Ok(cs) = Codestream::parse(stream) {
                // A corrupt `SIZ` can declare an image of any size. Decoding one allocates
                // its planes, so keep to those the test can afford.
                let canvas = cs.canvas();
                if canvas.width().saturating_mul(canvas.height()) > 1 << 20 {
                    return;
                }
                let _ = cs.packet_index();
                for res in 0..=cs.cod.decomps.min(6) {
                    let _ = cs.decode_to_resolution(res);
                }
            }
        };
        for pos in 0..bytes.len() {
            for value in [0x00u8, 0xFF, 0x01, 0x80] {
                if bytes[pos] != value {
                    let mut corrupt = bytes.clone();
                    corrupt[pos] = value;
                    try_decode(&corrupt);
                }
            }
        }
        for cut in 0..bytes.len() {
            try_decode(&bytes[..cut]);
        }
    }
}
