//! Streams of our own writer moved on the reference grid by rewriting `SIZ`,
//! with no `OpenJPH` involved.
//!
//! The writer encodes images at the origin only, so an image elsewhere comes
//! from a header rewrite. Moving an image by a multiple of `2^(N + 15)` in
//! each axis (`N` decomposition levels, maximal precincts of `2^15`) moves
//! every resolution, band, code-block and precinct by a whole number of its
//! cells: the packets do not change, so the moved stream must decode, index
//! and plan exactly as the original. That is the only way to reach the
//! `TLM`/`PLT` paths at a non-zero origin, since `OpenJPH` writes no `PLT`.
//!
//! With one tile the tile-grid origin and the tile size are four header
//! fields and nothing else, so each moved stream is checked under every
//! shape of tile grid that keeps it a single tile. Several tiles stay
//! unsupported.

use ndic_codestream::geometry::Canvas;
use ndic_codestream::range::RangeIndex;
use ndic_codestream::reader::Codestream;
use ndic_codestream::writer::encode_image;
use ndic_core::{CoeffPlane, EncodeParams, Error, ProgressionOrder, SampleType};

/// Byte offsets of the 32-bit `SIZ` fields: `SOC`, the `SIZ` marker, `Lsiz`
/// and `Rsiz` take the first 8 bytes of a codestream.
const XSIZ: usize = 8;
const YSIZ: usize = 12;
const XOSIZ: usize = 16;
const YOSIZ: usize = 20;
const XTSIZ: usize = 24;
const YTSIZ: usize = 28;
const XTOSIZ: usize = 32;
const YTOSIZ: usize = 36;

fn field(stream: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(stream[at..at + 4].try_into().unwrap())
}

fn put(stream: &mut [u8], at: usize, value: u32) {
    stream[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

/// `stream`, which holds an image at the origin, with its image moved to
/// `origin` and its tile grid set to `tile_origin` and `tile_size`.
fn moved(
    stream: &[u8],
    origin: (u32, u32),
    tile_origin: (u32, u32),
    tile_size: (u32, u32),
) -> Vec<u8> {
    let (width, height) = (field(stream, XSIZ), field(stream, YSIZ));
    // The writer's own `SIZ`: an image at the origin in one tile of its size.
    assert_eq!((field(stream, XOSIZ), field(stream, YOSIZ)), (0, 0));
    assert_eq!(
        (field(stream, XTSIZ), field(stream, YTSIZ)),
        (width, height)
    );
    let mut out = stream.to_vec();
    put(&mut out, XSIZ, origin.0 + width);
    put(&mut out, YSIZ, origin.1 + height);
    put(&mut out, XOSIZ, origin.0);
    put(&mut out, YOSIZ, origin.1);
    put(&mut out, XTSIZ, tile_size.0);
    put(&mut out, YTSIZ, tile_size.1);
    put(&mut out, XTOSIZ, tile_origin.0);
    put(&mut out, YTOSIZ, tile_origin.1);
    out
}

/// Every tile grid of one tile for a `width x height` image at `(ox, oy)`:
/// `(tile-grid origin, tile size)`.
fn single_tile_grids(
    (width, height): (u32, u32),
    (ox, oy): (u32, u32),
) -> Vec<((u32, u32), (u32, u32))> {
    let (xsiz, ysiz) = (ox + width, oy + height);
    vec![
        // The default of `ojph_compress`: the tile grid at (0, 0).
        ((0, 0), (xsiz, ysiz)),
        // The tile grid at the image origin, as a stream cut out of a larger image has it.
        ((ox, oy), (width, height)),
        // Strictly between the two in both axes, with the smallest tile that is still one.
        ((1, oy - 1), (xsiz - 1, ysiz - (oy - 1))),
        // At the image origin in one axis and at 0 in the other.
        ((ox, 0), (width, ysiz)),
        ((0, oy), (xsiz, height)),
        // The largest tile `SIZ` can declare: the tile's far edge does not fit in 32 bits.
        ((1, oy - 1), (u32::MAX, u32::MAX)),
    ]
}

fn gradient(width: usize, height: usize) -> Vec<i32> {
    (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            i32::try_from((7 * x + 13 * y + (x * y) % 31) % 256).expect("< 256")
        })
        .collect()
}

fn encode(width: usize, height: usize, levels: u8, progression: ProgressionOrder) -> Vec<u8> {
    let samples = gradient(width, height);
    let plane = CoeffPlane::new(&samples, width, height).unwrap();
    let params = EncodeParams {
        xy_levels: levels,
        progression,
        ..EncodeParams::default()
    };
    encode_image(&[plane], SampleType::U8, &params).unwrap()
}

/// Everything the reader and the planner say about `stream`, to compare a moved stream with
/// its original: decodes at every resolution, the packet index, thumbnail plans with the
/// decode of their prefix, and region plans.
fn observe(stream: &[u8], levels: u8) -> String {
    use std::fmt::Write as _;

    let cs = Codestream::parse(stream).expect("parse");
    let mut seen = String::new();
    for res in 0..=levels {
        let dec = cs.decode_to_resolution(res).expect("decode");
        writeln!(seen, "r{res} {}x{} {:?}", dec.width, dec.height, dec.comps).unwrap();
    }
    writeln!(seen, "{:?}", cs.packet_index().expect("packet index")).unwrap();
    let index = RangeIndex::from_codestream(&cs).expect("range index");
    writeln!(seen, "{:?}", index.dims()).unwrap();
    for max_px in [1usize, 16, 48, 100, 1 << 20] {
        let plan = index.thumbnail(max_px).expect("thumbnail plan");
        // A bare-codestream thumbnail is one prefix, and that prefix decodes.
        assert_eq!((plan.ranges.len(), plan.ranges[0].start), (1, 0));
        let prefix = &stream[..usize::try_from(plan.total_bytes).unwrap()];
        let dec = Codestream::parse_prefix(prefix)
            .expect("parse prefix")
            .decode_to_resolution(plan.max_res)
            .expect("decode prefix");
        assert_eq!(
            plan.decoded_size,
            [dec.height as u64, dec.width as u64],
            "plan {plan:?}"
        );
        writeln!(seen, "{plan:?} {:?}", dec.comps).unwrap();
    }
    writeln!(seen, "{:?}", index.plane(0).expect("plane plan")).unwrap();
    let (width, height) = (index.dims()[1], index.dims()[0]);
    for rect in [
        (0, 0, 1, 1),
        (0, 0, width, height),
        (width - 1, height - 1, 1, 1),
        (width / 3, height / 2, 9, 1),
        (width / 2, 0, width, height),
    ] {
        for level in 0..=levels {
            let plan = RangeIndex::region(&cs, rect, level).expect("region plan");
            writeln!(seen, "{rect:?} L{level} {plan:?}").unwrap();
        }
    }
    seen
}

/// Checks one image at every tile grid of one tile, moved by `cells` whole precincts.
fn check_moved(stream: &[u8], levels: u8, cells: (u32, u32)) {
    let size = (field(stream, XSIZ), field(stream, YSIZ));
    // 2^(N + 15) samples of the reference grid are one maximal precinct of the lowest
    // resolution, and a whole number of every other cell.
    let cell = 1u32 << (u32::from(levels) + 15);
    let origin = (cells.0 * cell, cells.1 * cell);
    let want = observe(stream, levels);
    for (tile_origin, tile_size) in single_tile_grids(size, origin) {
        let moved = moved(stream, origin, tile_origin, tile_size);
        let cs = Codestream::parse(&moved).expect("parse moved");
        assert_eq!(cs.siz.tile_grid(), (1, 1), "{tile_origin:?} {tile_size:?}");
        assert_eq!(
            cs.canvas(),
            Canvas {
                x0: origin.0 as usize,
                y0: origin.1 as usize,
                x1: (origin.0 + size.0) as usize,
                y1: (origin.1 + size.1) as usize,
            }
        );
        let index = RangeIndex::from_codestream(&cs).expect("range index");
        assert_eq!(index.origin(), origin);
        assert_eq!(
            observe(&moved, levels),
            want,
            "origin {origin:?}, tile grid {tile_origin:?}, tile {tile_size:?}"
        );
    }
}

#[test]
fn a_moved_stream_decodes_and_plans_as_the_original() {
    for progression in [
        ProgressionOrder::Lrcp,
        ProgressionOrder::Rlcp,
        ProgressionOrder::Rpcl,
        ProgressionOrder::Pcrl,
        ProgressionOrder::Cprl,
    ] {
        let stream = encode(190, 121, 4, progression);
        check_moved(&stream, 4, (1, 2));
        check_moved(&stream, 4, (3, 1));
    }
}

#[test]
fn a_moved_stream_with_several_precincts_keeps_its_packet_order() {
    // 140000 samples are five maximal precincts at the top resolution, three and two below.
    // The position-major orders interleave them across resolutions by where they start on
    // the reference grid, which moves with the image.
    for progression in [
        ProgressionOrder::Rpcl,
        ProgressionOrder::Pcrl,
        ProgressionOrder::Cprl,
    ] {
        let stream = encode(140_000, 2, 3, progression);
        let cs = Codestream::parse(&stream).unwrap();
        assert_eq!(cs.precinct_grid(3).nx, 5);
        assert_eq!(cs.packet_index().unwrap().len(), 5 + 3 + 2 + 1);
        check_moved(&stream, 3, (2, 1));
    }
    let tall = encode(2, 70_000, 2, ProgressionOrder::Pcrl);
    check_moved(&tall, 2, (1, 3));
}

#[test]
fn a_stream_at_the_origin_is_untouched_by_its_tile_size() {
    // A single tile larger than the image, at the origin, decodes today; it must still.
    let stream = encode(64, 40, 3, ProgressionOrder::Rpcl);
    let want = observe(&stream, 3);
    for tile_size in [(64, 40), (65, 41), (1 << 20, 1 << 20), (u32::MAX, u32::MAX)] {
        let moved = moved(&stream, (0, 0), (0, 0), tile_size);
        assert_eq!(observe(&moved, 3), want, "tile {tile_size:?}");
    }
}

fn unsupported_for_tiles<T: std::fmt::Debug>(result: Result<T, Error>, what: &str) {
    match result {
        Err(Error::Unsupported { message }) => {
            assert!(message.contains("tile"), "{what}: {message}");
        }
        other => panic!("{what}: expected Unsupported, got {other:?}"),
    }
}

#[test]
fn several_tiles_stay_unsupported() {
    let stream = encode(190, 121, 4, ProgressionOrder::Rpcl);
    let cell = 1u32 << (4 + 15);
    let origin = (cell, 2 * cell);
    let (xsiz, ysiz) = (origin.0 + 190, origin.1 + 121);
    let mut cases = Vec::new();
    for tile_origin in [(0, 0), (1, origin.1 - 1)] {
        // The smallest single tile, then one sample narrower and one sample shorter.
        let smallest = (xsiz - tile_origin.0, ysiz - tile_origin.1);
        cases.push((tile_origin, (smallest.0 - 1, smallest.1), (2, 1)));
        cases.push((tile_origin, (smallest.0, smallest.1 - 1), (1, 2)));
        cases.push((tile_origin, (smallest.0 - 1, smallest.1 - 1), (2, 2)));
    }
    // Small tiles from the image origin, so that the first tile holds image samples as T.800
    // requires: 190x121 is 3x2 tiles of 64.
    cases.push((origin, (64, 64), (3, 2)));
    for (tile_origin, tile_size, tiles) in cases {
        let moved = moved(&stream, origin, tile_origin, tile_size);
        // The stream parses; it is the decode and the index that say what is missing.
        let cs = Codestream::parse(&moved).expect("parse");
        assert_eq!(cs.siz.tile_grid(), tiles);
        let what = format!("tile grid {tile_origin:?}, tile {tile_size:?}");
        unsupported_for_tiles(cs.decode(), &what);
        unsupported_for_tiles(cs.decode_to_resolution(0), &what);
        unsupported_for_tiles(cs.packet_index(), &what);
        unsupported_for_tiles(RangeIndex::from_codestream(&cs), &what);
        unsupported_for_tiles(RangeIndex::region(&cs, (0, 0, 8, 8), 0), &what);
    }
}

#[test]
fn a_tile_grid_past_the_image_origin_is_malformed() {
    // `SIZ` requires XTOsiz <= XOsiz and YTOsiz <= YOsiz. Such a stream is not an
    // unsupported feature: it is refused when parsed.
    let stream = encode(190, 121, 4, ProgressionOrder::Rpcl);
    let cell = 1u32 << (4 + 15);
    let origin = (cell, 2 * cell);
    for tile_origin in [
        (origin.0 + 1, origin.1),
        (origin.0, origin.1 + 1),
        (origin.0 + 1, 0),
        (0, origin.1 + 1),
    ] {
        let moved = moved(&stream, origin, tile_origin, (u32::MAX, u32::MAX));
        match Codestream::parse(&moved) {
            Err(Error::Codestream { message, .. }) => {
                assert!(message.contains("tile origin"), "{message}");
            }
            other => panic!("{tile_origin:?}: expected a codestream error, got {other:?}"),
        }
    }
    // The same at the origin, where any non-zero tile-grid origin is past it.
    let moved = moved(&stream, (0, 0), (1, 0), (190, 121));
    assert!(matches!(
        Codestream::parse(&moved),
        Err(Error::Codestream { .. })
    ));
}

#[test]
fn an_extent_that_implies_too_many_packets_is_refused_before_ordering_them() {
    // One tile reaching to 2^32 - 1 with maximal precincts implies 2^17 x 2^17 precincts at the
    // top resolution: an order of them does not fit in memory. The writer's `PLT` lists four
    // packets, and the count alone refuses the stream.
    let stream = encode(64, 40, 3, ProgressionOrder::Rpcl);
    let mut huge = moved(&stream, (1, 1), (0, 0), (u32::MAX, u32::MAX));
    put(&mut huge, XSIZ, u32::MAX);
    put(&mut huge, YSIZ, u32::MAX);
    let cs = Codestream::parse(&huge).expect("parse");
    assert_eq!(cs.siz.tile_grid(), (1, 1));
    assert!(cs.precinct_grid(3).nx >= 1 << 17);
    for result in [
        cs.packet_index().map(|_| ()),
        RangeIndex::from_codestream(&cs).map(|_| ()),
    ] {
        match result {
            Err(Error::Codestream { message, .. }) => {
                assert!(message.contains("fewer packets"), "{message}");
            }
            other => panic!("expected a codestream error, got {other:?}"),
        }
    }
}

#[test]
fn region_sizes_at_an_odd_origin_start_at_the_first_sample() {
    // The image of `ojph-origin-odd-37x21.j2c`, 37x21 at (5, 3) with 3 levels. Its four
    // resolutions hold one maximal precinct each, as at the origin, so the writer's `PLT`
    // still indexes the moved stream. Only the plan is checked: these packets are not this
    // geometry's.
    let stream = encode(37, 21, 3, ProgressionOrder::Rpcl);
    let moved = moved(&stream, (5, 3), (0, 0), (42, 24));
    let cs = Codestream::parse(&moved).unwrap();
    assert_eq!(cs.packet_index().unwrap().len(), 4);
    let size = |rect, level| RangeIndex::region(&cs, rect, level).unwrap().decoded_size;
    // The whole image at each level is that resolution, 18x10 and not 19x11 one level down,
    // and so is a rectangle that reaches past it.
    for level in 0..=3 {
        let region = cs.canvas().resolution(3, level);
        let want = [region.height() as u64, region.width() as u64];
        assert_eq!(size((0, 0, 37, 21), level), want, "L{level}");
        assert_eq!(size((0, 0, 1000, 1000), level), want, "L{level}");
    }
    // At the far edge the rectangle is clipped to the image: columns 30 to 36, at 35 to 41
    // on the grid, are 17 to 20 one level down, of a resolution that ends at 21.
    assert_eq!(size((30, 0, 20, 5), 3), [5, 7]);
    assert_eq!(size((30, 0, 20, 5), 2), [2, 4]);
    for rect in [(37, 0, 1, 1), (0, 21, 1, 1)] {
        assert!(
            matches!(
                RangeIndex::region(&cs, rect, 3),
                Err(Error::InvalidArgument { .. })
            ),
            "{rect:?}"
        );
    }
    // The first sample, at (5, 3), maps to (2, 1) one level down, before that resolution's
    // first sample (3, 2): the rectangle starts at the resolution, one sample by one.
    assert_eq!(size((0, 0, 1, 1), 2), [1, 1]);
    assert_eq!(size((0, 0, 2, 2), 2), [1, 1]);
    assert_eq!(size((0, 0, 4, 4), 2), [2, 2]);
}

#[test]
fn moving_by_less_than_a_cell_is_another_image() {
    // The control for everything above: one sample off the cell boundary the geometry is
    // no longer that of the original, so the same packets do not decode to the same image.
    // If they did, the tests above would not be looking at the origin at all.
    let stream = encode(190, 121, 4, ProgressionOrder::Rpcl);
    let original = Codestream::parse(&stream).unwrap().decode().unwrap();
    let cell = 1u32 << (4 + 15);
    for origin in [(cell + 1, 2 * cell), (cell, 2 * cell + 1), (1, 0), (0, 1)] {
        let moved = moved(&stream, origin, (0, 0), (u32::MAX, u32::MAX));
        let cs = Codestream::parse(&moved).expect("parse");
        // Wrong packets for this geometry: an error or another image, never a panic.
        if let Ok(dec) = cs.decode() {
            assert_eq!((dec.width, dec.height), (190, 121));
            assert_ne!(dec.comps, original.comps, "origin {origin:?}");
        }
    }
}
