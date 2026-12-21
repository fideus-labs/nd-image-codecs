//! Byte-range plans against real codestreams: a fetched prefix must decode
//! to exactly what a full decode downsamples to, and standard thumbnail
//! plans must stay within the 1–3 range budget.

use ndic_codestream::range::RangeIndex;
use ndic_codestream::reader::Codestream;
use ndic_codestream::writer::{encode_image, encode_image_with_depth};
use ndic_core::{CoeffPlane, EncodeParams, SampleType};

fn gradient(width: usize, height: usize) -> Vec<i32> {
    (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            i32::try_from((7 * x + 13 * y) % 256).expect("< 256")
        })
        .collect()
}

fn encode(width: usize, height: usize, levels: u8) -> Vec<u8> {
    encode_with_precincts(width, height, levels, &[])
}

fn encode_with_precincts(
    width: usize,
    height: usize,
    levels: u8,
    precincts: &[[u32; 2]],
) -> Vec<u8> {
    let samples = gradient(width, height);
    let plane = CoeffPlane::new(&samples, width, height).unwrap();
    let params = EncodeParams {
        xy_levels: levels,
        precincts: precincts.to_vec(),
        ..EncodeParams::default()
    };
    encode_image(&[plane], SampleType::U8, &params).unwrap()
}

/// Every resolution's planned prefix decodes bit-identically to the full
/// stream decoded at that resolution — the thumbnail-vs-full consistency
/// gate.
#[test]
fn prefix_decode_equals_downsampled_full_decode() {
    let bytes = encode(190, 121, 4);
    let cs = Codestream::parse(&bytes).unwrap();
    let index = RangeIndex::from_codestream(&cs).unwrap();

    for r in 0..=4u8 {
        let max_px = 190usize >> (4 - r as usize);
        let plan = index.thumbnail(max_px.max(1)).unwrap();
        assert!(plan.max_res <= r);

        // A bare-codestream thumbnail is a single contiguous prefix.
        assert_eq!(plan.ranges.len(), 1, "plan: {plan:?}");
        assert_eq!(plan.ranges[0].start, 0);
        let prefix = &bytes[..usize::try_from(plan.total_bytes).unwrap()];

        let full = cs.decode_to_resolution(plan.max_res).unwrap();
        let partial = Codestream::parse_prefix(prefix)
            .unwrap()
            .decode_to_resolution(plan.max_res)
            .unwrap();
        assert_eq!(partial.width, full.width);
        assert_eq!(partial.height, full.height);
        assert_eq!(partial.comps, full.comps);
        assert_eq!(
            (plan.decoded_size[1], plan.decoded_size[0]),
            (full.width as u64, full.height as u64),
        );
    }
}

/// The same gate with explicit precincts: under RPCL a resolution's packets, however many
/// precincts they are split into, still end before the next resolution begins, so the planned
/// prefix of each resolution decodes to what the full stream decodes to at that resolution.
#[test]
fn prefix_decode_with_precincts_equals_downsampled_full_decode() {
    for precincts in [&[[32, 32]][..], &[[8, 16], [16, 8], [64, 64]]] {
        let bytes = encode_with_precincts(190, 121, 4, precincts);
        let cs = Codestream::parse(&bytes).unwrap();
        assert_eq!(cs.cod.scod & 1, 1);
        assert!(cs.packet_index().unwrap().len() > 5, "several precincts");
        let index = RangeIndex::from_codestream(&cs).unwrap();

        let mut previous = 0;
        for r in 0..=4u8 {
            // Resolution `r` is `ceil(190 / 2^(4 - r))` wide, and a thumbnail of exactly that
            // width selects it.
            let max_px = 190usize.div_ceil(1 << (4 - r));
            let plan = index.thumbnail(max_px).unwrap();
            assert_eq!(plan.max_res, r, "{precincts:?}");
            assert_eq!(plan.ranges.len(), 1, "plan: {plan:?}");
            assert_eq!(plan.ranges[0].start, 0);
            assert!(plan.total_bytes > previous, "prefixes grow with resolution");
            previous = plan.total_bytes;
            let prefix = &bytes[..usize::try_from(plan.total_bytes).unwrap()];

            let full = cs.decode_to_resolution(r).unwrap();
            let partial = Codestream::parse_prefix(prefix)
                .unwrap()
                .decode_to_resolution(r)
                .unwrap();
            assert_eq!(
                (partial.width, partial.height),
                (full.width, full.height),
                "{precincts:?} R{r}"
            );
            assert_eq!(partial.comps, full.comps, "{precincts:?} R{r}");
        }
        // The last prefix ends with the last packet: everything but the two-byte `EOC`.
        assert_eq!(previous + 2, bytes.len() as u64);
    }
}

/// Every progression, three components, explicit precincts: the bytes through the last packet
/// of resolutions `0..=r` decode resolution `r` as the full stream does. Under PCRL and CPRL
/// those packets interleave with finer ones, so the prefix carries some of them, and the
/// decoder must stop after the last packet it needs without reading past the prefix.
#[test]
fn prefixes_decode_under_every_progression() {
    use ndic_core::ProgressionOrder as P;
    let (width, height) = (61, 37);
    let samples: Vec<Vec<i32>> = (0..3)
        .map(|c| {
            gradient(width, height)
                .into_iter()
                .map(|v| (v + 61 * c) % 256)
                .collect()
        })
        .collect();
    let planes: Vec<CoeffPlane<'_>> = samples
        .iter()
        .map(|s| CoeffPlane::new(s, width, height).unwrap())
        .collect();
    for progression in [P::Lrcp, P::Rlcp, P::Rpcl, P::Pcrl, P::Cprl] {
        let params = EncodeParams {
            xy_levels: 3,
            precincts: vec![[4, 4], [4, 8], [8, 4], [16, 16]],
            progression,
            ..EncodeParams::default()
        };
        let bytes = encode_image(&planes, SampleType::U8, &params).unwrap();
        let cs = Codestream::parse(&bytes).unwrap();
        let spans = cs.packet_index().unwrap();
        for r in 0..=3u8 {
            let end = spans
                .iter()
                .filter(|s| s.res <= r)
                .map(|s| s.offset + s.len)
                .max()
                .unwrap();
            let full = cs.decode_to_resolution(r).unwrap();
            let partial = Codestream::parse_prefix(&bytes[..end])
                .unwrap()
                .decode_to_resolution(r)
                .unwrap();
            assert_eq!(
                (partial.width, partial.height),
                (full.width, full.height),
                "{progression:?} R{r}"
            );
            assert_eq!(partial.comps, full.comps, "{progression:?} R{r}");
            // One byte short of the last packet it needs, the prefix is refused, not misread.
            if r < 3 {
                assert!(
                    Codestream::parse_prefix(&bytes[..end - 1])
                        .unwrap()
                        .decode_to_resolution(r)
                        .is_err(),
                    "{progression:?} R{r}"
                );
            }
        }
    }
}

/// `stream`, a single-tile-part stream with no `TLM`, with its packet body re-wrapped as two
/// tile-parts that split at body offset `cut`. Both `SOT`s state `tnsot` tile-parts.
fn split_tile_parts(stream: &[u8], cut: usize, tnsot: u8) -> Vec<u8> {
    let cs = Codestream::parse(stream).unwrap();
    assert!(cs.tlm.is_empty() && cs.tile_parts.len() == 1);
    let body = &stream[cs.tile_parts[0].body.clone()];
    let mut out = stream[..cs.first_tile_offset].to_vec();
    for (tpsot, part) in [&body[..cut], &body[cut..]].into_iter().enumerate() {
        let psot = u32::try_from(12 + 2 + part.len()).unwrap(); // SOT segment, SOD, body
        out.extend_from_slice(&[0xFF, 0x90, 0x00, 0x0A, 0x00, 0x00]); // SOT, Lsot, Isot 0
        out.extend_from_slice(&psot.to_be_bytes());
        out.extend_from_slice(&[u8::try_from(tpsot).unwrap(), tnsot, 0xFF, 0x93]); // .., SOD
        out.extend_from_slice(part);
    }
    out.extend_from_slice(&[0xFF, 0xD9]); // EOC
    out
}

/// A stream split into tile-parts by resolution, the layout third-party encoders write, with
/// precincts small enough that the whole stream has more packets than the first tile-part has
/// bytes. A prefix that ends with the first tile-part decodes the resolutions it holds, whether
/// `TNsot` says more tile-parts follow or does not say: the tile-parts after it are not on hand,
/// so their packets are not held against the bytes it declares.
#[test]
fn a_prefix_of_the_first_tile_parts_decodes_the_resolutions_they_hold() {
    let (width, height, levels, last) = (256, 256, 5, 1u8);
    let samples = gradient(width, height);
    let plane = CoeffPlane::new(&samples, width, height).unwrap();
    let params = EncodeParams {
        xy_levels: levels,
        precincts: vec![[4, 4]],
        ..EncodeParams::default()
    };
    let indexed = encode_image(&[plane], SampleType::U8, &params).unwrap();
    let cs = Codestream::parse(&indexed).unwrap();
    let spans = cs.packet_index().unwrap();
    // Under RPCL resolutions 0..=last end where the first packet of the next one begins.
    let cut = spans.iter().find(|s| s.res > last).unwrap().offset - cs.tile_parts[0].body.start;
    assert!(spans.len() > cut, "{} packets, {cut} bytes", spans.len());

    let plain = encode_image(
        &[plane],
        SampleType::U8,
        &EncodeParams {
            emit_tlm_plt: false,
            ..params
        },
    )
    .unwrap();
    let reference = Codestream::parse(&plain).unwrap();
    for tnsot in [0, 2] {
        let split = split_tile_parts(&plain, cut, tnsot);
        let cs = Codestream::parse(&split).unwrap();
        assert_eq!(cs.tile_parts.len(), 2);
        for r in 0..=levels {
            assert_eq!(
                cs.decode_to_resolution(r).unwrap().comps,
                reference.decode_to_resolution(r).unwrap().comps,
                "TNsot {tnsot}, R{r}"
            );
        }
        let first_end = cs.tile_parts[1].offset;
        let prefix = Codestream::parse_prefix(&split[..first_end]).unwrap();
        assert_eq!(prefix.tile_parts.len(), 1);
        assert_eq!(
            prefix.decode_to_resolution(last).unwrap().comps,
            reference.decode_to_resolution(last).unwrap().comps,
            "TNsot {tnsot}"
        );
        // The next resolution's packets are in the tile-part the prefix does not hold.
        assert!(
            prefix.decode_to_resolution(last + 1).is_err(),
            "TNsot {tnsot}"
        );
    }
}

/// The prefix really is a prefix: fetching the planned bytes of the lowest
/// resolution is far smaller than the stream.
#[test]
fn thumbnail_prefix_is_small() {
    let bytes = encode(512, 512, 5);
    let cs = Codestream::parse(&bytes).unwrap();
    let index = RangeIndex::from_codestream(&cs).unwrap();
    let plan = index.thumbnail(16).unwrap();
    assert_eq!(plan.max_res, 0);
    assert!(
        plan.total_bytes * 4 < bytes.len() as u64,
        "R0 prefix {} of {} bytes",
        plan.total_bytes,
        bytes.len()
    );
}

/// A header-only prefix (no packet bodies at all) still yields the full
/// packet index and identical plans — the remote-bootstrap path.
#[test]
fn plans_from_header_only_prefix_match_full_stream_plans() {
    let bytes = encode(190, 121, 4);
    let cs = Codestream::parse(&bytes).unwrap();
    let full_plan = RangeIndex::from_codestream(&cs)
        .unwrap()
        .thumbnail(48)
        .unwrap();

    let header_len = cs.tile_parts[0].body.start;
    let header = Codestream::parse_prefix(&bytes[..header_len]).unwrap();
    assert_eq!(header.total_len(), bytes.len());
    let prefix_plan = RangeIndex::from_codestream(&header)
        .unwrap()
        .thumbnail(48)
        .unwrap();
    assert_eq!(prefix_plan, full_plan);
}

/// Region plans with the default maximal precincts degrade to the
/// resolution prefix (whole-plane precincts always intersect), still ≤ 3
/// ranges.
#[test]
fn region_plan_with_maximal_precincts_is_the_resolution_prefix() {
    let bytes = encode(256, 256, 3);
    let cs = Codestream::parse(&bytes).unwrap();
    let plan = RangeIndex::region(&cs, (64, 64, 32, 32), 1).unwrap();
    assert!(plan.ranges.len() <= 3, "plan: {plan:?}");
    assert_eq!(plan.target, "region");
    // Everything the plan fetches decodes: it covers header + R0..R1.
    let index = RangeIndex::from_codestream(&cs).unwrap();
    let thumb = index.thumbnail(64).unwrap(); // R1 for a 256px plane, 3 levels
    assert_eq!(thumb.max_res, 1);
    assert_eq!(plan.total_bytes, thumb.total_bytes);
}

/// The precincts `(px, py)` a region plan should select at each resolution, coarsest first.
type SelectedPrecincts = &'static [&'static [(usize, usize)]];

/// `(rect, level, the precincts expected at each resolution up to level)`.
type RegionCase = ((u32, u32, u32, u32), u8, SelectedPrecincts);

/// With explicit precincts a region plan fetches the headers and exactly the packets whose
/// precinct intersects the rectangle, which is less than the resolution prefix.
#[test]
fn region_plan_with_explicit_precincts_selects_intersecting_packets() {
    // 64 x 64 at every resolution: grids 1x1 (32), 1x1 (64), 2x2 (128) and 4x4 (256).
    let bytes = encode_with_precincts(256, 256, 3, &[[64, 64]]);
    let cs = Codestream::parse(&bytes).unwrap();
    let spans = cs.packet_index().unwrap();
    assert_eq!(spans.len(), 1 + 1 + 4 + 16);
    let header_len = cs.tile_parts[0].body.start;

    let cases: [RegionCase; 3] = [
        // One precinct at the finest level, and the one above it at each coarser level.
        (
            (64, 64, 32, 32),
            3,
            &[&[(0, 0)], &[(0, 0)], &[(0, 0)], &[(1, 1)]],
        ),
        // A rectangle across precinct boundaries: columns 1 to 3 and rows 0 to 1 at full
        // resolution, both columns and the first row at resolution 2.
        (
            (100, 30, 100, 60),
            3,
            &[
                &[(0, 0)],
                &[(0, 0)],
                &[(0, 0), (1, 0)],
                &[(1, 0), (2, 0), (3, 0), (1, 1), (2, 1), (3, 1)],
            ],
        ),
        // A coarser level stops at that resolution: full-resolution x 200 is x 100 at
        // resolution 2, in its second column.
        ((200, 10, 8, 8), 2, &[&[(0, 0)], &[(0, 0)], &[(1, 0)]]),
    ];
    for (rect, level, precincts) in cases {
        let plan = RangeIndex::region(&cs, rect, level).unwrap();
        assert_eq!(plan.target, "region");
        assert_eq!(plan.max_res, level);

        // Byte by byte: the headers, and each packet exactly when its precinct is listed.
        let mut expected = vec![false; bytes.len()];
        expected[..header_len].fill(true);
        let mut selected = 0;
        for span in &spans {
            let listed = precincts
                .get(usize::from(span.res))
                .is_some_and(|list| list.contains(&span.precinct));
            if listed {
                expected[span.offset..span.offset + span.len].fill(true);
                selected += 1;
            }
        }
        assert_eq!(
            selected,
            precincts.iter().map(|list| list.len()).sum::<usize>(),
            "{rect:?}: every listed precinct is a packet"
        );
        let mut planned = vec![false; bytes.len()];
        for range in &plan.ranges {
            planned[usize::try_from(range.start).unwrap()..=usize::try_from(range.end).unwrap()]
                .fill(true);
        }
        assert!(planned == expected, "{rect:?} at level {level}: {plan:?}");
        assert_eq!(
            plan.total_bytes,
            expected.iter().filter(|&&b| b).count() as u64
        );

        // Less than the prefix a reader would fetch for the same level without precincts.
        let prefix_end = spans
            .iter()
            .filter(|s| s.res <= level)
            .map(|s| s.offset + s.len)
            .max()
            .unwrap();
        assert!(
            plan.total_bytes < prefix_end as u64,
            "{rect:?}: {} planned of a {prefix_end}-byte prefix",
            plan.total_bytes
        );
    }

    // The small rectangle takes 4 of the 22 packets, a fraction of the stream.
    let small = RangeIndex::region(&cs, (64, 64, 32, 32), 3).unwrap();
    assert!(
        small.total_bytes * 3 < bytes.len() as u64,
        "{} of {} bytes",
        small.total_bytes,
        bytes.len()
    );
    // The whole plane takes every packet: all but the two-byte `EOC`, in one range.
    let whole = RangeIndex::region(&cs, (0, 0, 256, 256), 3).unwrap();
    assert_eq!(whole.ranges.len(), 1);
    assert_eq!(whole.total_bytes + 2, bytes.len() as u64);
}

/// Depth-flexible encoding round-trips signed coefficient-plane data whose
/// dynamic range fits a narrow declaration (the post-`nd_lift` shape).
#[test]
fn narrow_declared_depth_round_trips_signed_planes() {
    let width = 96;
    let height = 64;
    let samples: Vec<i32> = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            let (x, y) = (
                i32::try_from(x).expect("< 96"),
                i32::try_from(y).expect("< 64"),
            );
            ((11 * x - 5 * y) % 1500) - 700
        })
        .collect();
    let plane = CoeffPlane::new(&samples, width, height).unwrap();
    // Values span [-1015, 345]: 11 signed bits.
    let bytes = encode_image_with_depth(&[plane], 11, true, &EncodeParams::default()).unwrap();
    let decoded = Codestream::parse(&bytes).unwrap().decode().unwrap();
    assert_eq!(decoded.comps[0], samples);

    // Out-of-range samples for the declared depth are refused.
    let plane = CoeffPlane::new(&samples, width, height).unwrap();
    assert!(encode_image_with_depth(&[plane], 10, true, &EncodeParams::default()).is_err());
}
