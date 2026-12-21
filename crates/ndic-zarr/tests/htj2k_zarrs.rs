//! `htj2k` as a registered `zarrs` codec: plugin-registry construction, the
//! full nd-lift-ht series (`transpose → nd_lift → htj2k`) round-tripping
//! every supported dtype, sub-chunk reads through the plane-selective
//! partial decoder, fill-value handling, byte-range plans over stored
//! chunks, and acceptance of every builder-emitted configuration.
#![cfg(feature = "zarrs")]

use std::num::NonZeroU64;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use zarrs::array::codec::api::{
    ArrayBytes, ArrayToArrayCodecTraits, ArrayToBytesCodecTraits, Codec, CodecOptions,
};
use zarrs::array::{Array, ArrayBuilder, DataType, Element, ElementOwned, FillValue, data_type};
use zarrs::metadata::v3::MetadataV3;
use zarrs::storage::byte_range::ByteRangeIterator;
use zarrs::storage::storage_adapter::usage_log::UsageLogStorageAdapter;
use zarrs::storage::store::MemoryStore;
use zarrs::storage::{
    MaybeBytesIterator, ReadableStorageTraits, StorageError, StoreKey, WritableStorageTraits,
};

use ndic_codestream::range::RangeIndex;
use ndic_codestream::reader::Codestream;
// Using the crate's codec types links its `inventory` submissions (both
// `htj2k` and `nd_lift`) into the test binary.
use ndic_zarr::htj2k_codec::Htj2kCodec;

fn codec_from_json(metadata: Value) -> Result<Codec, zarrs::plugin::PluginCreateError> {
    let metadata: MetadataV3 = serde_json::from_value(metadata).expect("codec metadata");
    Codec::from_metadata(&metadata)
}

fn named_data_type(dtype_name: &str) -> (DataType, usize) {
    match dtype_name {
        "uint8" => (data_type::uint8(), 1),
        "int8" => (data_type::int8(), 1),
        "uint16" => (data_type::uint16(), 2),
        "int16" => (data_type::int16(), 2),
        "uint32" => (data_type::uint32(), 4),
        "int32" => (data_type::int32(), 4),
        "uint64" => (data_type::uint64(), 8),
        "int64" => (data_type::int64(), 8),
        other => panic!("unexpected dtype {other}"),
    }
}

/// The nd-lift-ht flagship pipeline over a `(z, c, y, x)` array: transpose to
/// `(c, z, y, x)`, lift along z, `htj2k` planes. `kind: "none"` drops the
/// lift (bare `transpose → htj2k`).
fn build_array<S: ?Sized>(store: Arc<S>, dtype_name: &str, kind: &str) -> Array<S> {
    build_array_with_chunk_z(store, dtype_name, kind, 4)
}

/// [`build_array`] with chunks of `chunk_z` planes along z.
fn build_array_with_chunk_z<S: ?Sized>(
    store: Arc<S>,
    dtype_name: &str,
    kind: &str,
    chunk_z: u64,
) -> Array<S> {
    let (data_type, size) = named_data_type(dtype_name);
    let mut codecs =
        vec![json!({ "name": "transpose", "configuration": { "order": [1, 0, 2, 3] } })];
    if kind != "none" {
        let levels = if kind == "delta" { 0 } else { 2 };
        codecs.push(json!({ "name": "nd_lift", "configuration": {
            "version": "0.1",
            "transforms": [
                { "axis": "z", "dimension": 1, "kind": kind, "levels": levels, "group": 0 }
            ]
        } }));
    }
    codecs.push(json!({ "name": "htj2k", "configuration": {
        "xy_levels": 2, "reversible": true, "progression": "RPCL", "index": true
    } }));

    let mut array_to_array: Vec<Arc<dyn ArrayToArrayCodecTraits>> = Vec::new();
    let mut array_to_bytes: Option<Arc<dyn ArrayToBytesCodecTraits>> = None;
    for metadata in codecs {
        match codec_from_json(metadata).expect("registered codec") {
            Codec::ArrayToArray(codec) => array_to_array.push(codec),
            Codec::ArrayToBytes(codec) => array_to_bytes = Some(codec),
            Codec::BytesToBytes(_) => unreachable!(),
        }
    }
    ArrayBuilder::new(
        vec![8, 2, 8, 8],
        vec![chunk_z, 1, 8, 8],
        data_type,
        FillValue::new(vec![0u8; size]),
    )
    .array_to_array_codecs(array_to_array)
    .array_to_bytes_codec(array_to_bytes.expect("htj2k codec"))
    .dimension_names(["z", "c", "y", "x"].into())
    .build(store, "/lift_ht")
    .expect("array builds")
}

fn roundtrip_dtype<T>(dtype_name: &str, kind: &str, values: impl Fn(usize) -> T)
where
    T: Element + ElementOwned + PartialEq + std::fmt::Debug + Clone,
{
    let array = build_array(Arc::new(MemoryStore::new()), dtype_name, kind);
    let data: Vec<T> = (0..8 * 2 * 8 * 8).map(values).collect();
    let subset = array.subset_all();
    array.store_array_subset(&subset, &data).expect("store");
    let back: Vec<T> = array.retrieve_array_subset(&subset).expect("retrieve");
    assert_eq!(back, data, "{dtype_name} × {kind} must round-trip exactly");
}

/// Smooth-in-z data (z-major layout) staying inside both the `nd_lift`
/// overflow budget and the HT datapath's declared-depth ceiling.
fn zwave(i: usize) -> i64 {
    let z = (i / (2 * 8 * 8)) % 8;
    let xy = i % 64;
    i64::try_from(z).unwrap() * 13 + i64::try_from(xy).unwrap() % 7
}

#[test]
fn roundtrips_every_supported_dtype_through_the_series() {
    for kind in ["none", "delta", "haar", "lift53"] {
        roundtrip_dtype::<u8>("uint8", kind, |i| u8::try_from(zwave(i) * 2).unwrap());
        roundtrip_dtype::<i8>("int8", kind, |i| i8::try_from(zwave(i) - 50).unwrap());
        roundtrip_dtype::<u16>("uint16", kind, |i| u16::try_from(zwave(i) * 400).unwrap());
        roundtrip_dtype::<i16>("int16", kind, |i| {
            i16::try_from(zwave(i) * 200 - 15_000).unwrap()
        });
        // 32-bit dtypes ride the depth-flexible path: the *declared* depth
        // follows each plane's actual range, which must stay inside the
        // datapath (≤ ~27 bits after decorrelation growth).
        roundtrip_dtype::<u32>("uint32", kind, |i| {
            u32::try_from(zwave(i) * 500_000).unwrap()
        });
        roundtrip_dtype::<i32>("int32", kind, |i| {
            i32::try_from(zwave(i) * 500_000 - 25_000_000).unwrap()
        });
    }
}

#[test]
fn dtypes_without_an_integer_path_are_refused() {
    // 64-bit dtypes have no HT datapath; the error must be clean, not a
    // panic or a wrap.
    let array = build_array(Arc::new(MemoryStore::new()), "uint64", "lift53");
    let data: Vec<u64> = (0..8 * 2 * 8 * 8)
        .map(|i| u64::try_from(zwave(i)).unwrap())
        .collect();
    assert!(
        array
            .store_array_subset(&array.subset_all(), &data)
            .is_err(),
        "uint64 must refuse to encode"
    );
}

#[test]
fn full_range_int32_is_refused_cleanly() {
    let array = build_array(Arc::new(MemoryStore::new()), "int32", "none");
    let data: Vec<i32> = (0..8 * 2 * 8 * 8).map(|_| i32::MAX).collect();
    assert!(
        array
            .store_array_subset(&array.subset_all(), &data)
            .is_err(),
        "int32 values beyond the HT datapath must refuse to encode"
    );
}

/// Sub-chunk reads exercise the plane-selective partial decoder — both
/// under the lift (whole-chunk request from `NdLiftPartialDecoder`) and
/// bare (a genuine partial read of a few planes).
#[test]
fn sub_chunk_reads_work_through_the_series() {
    for kind in ["none", "delta", "haar", "lift53"] {
        let array = build_array(Arc::new(MemoryStore::new()), "uint16", kind);
        let data: Vec<u16> = (0..8 * 2 * 8 * 8)
            .map(|i| u16::try_from(zwave(i) * 400).unwrap())
            .collect();
        array
            .store_array_subset(&array.subset_all(), &data)
            .expect("store");

        for ranges in [
            vec![3..4, 1..2, 5..6, 6..7],
            vec![2..3, 0..1, 4..5, 0..8],
            vec![2..6, 0..2, 1..3, 1..3],
        ] {
            let got: Vec<u16> = array.retrieve_array_subset(&ranges).expect("retrieve");
            let mut expected = Vec::with_capacity(got.len());
            for z in ranges[0].clone() {
                for c in ranges[1].clone() {
                    for y in ranges[2].clone() {
                        for x in ranges[3].clone() {
                            let i = ((z * 2 + c) * 8 + y) * 8 + x;
                            expected.push(data[usize::try_from(i).unwrap()]);
                        }
                    }
                }
            }
            assert_eq!(got, expected, "{kind}: sub-chunk read of {ranges:?}");
        }
    }
}

/// A store holding the `int32` array of [`build_array`] with no lift. Its chunk 0, z 0..4 of
/// channel 0 at [`CHUNK_0`], holds −1 in its first plane and −40000 in its last: `uint16` holds
/// neither, and the first plane alone spans only `[-1, 0]`.
fn store_with_a_refused_chunk() -> Arc<MemoryStore> {
    let store = Arc::new(MemoryStore::new());
    let written = build_array(store.clone(), "int32", "none");
    let mut data = vec![0_i32; 8 * 2 * 8 * 8];
    data[0] = -1;
    data[((3 * 2) * 8 + 7) * 8 + 7] = -40_000;
    written
        .store_array_subset(&written.subset_all(), &data)
        .expect("store");
    store
}

const CHUNK_0: &str = "lift_ht/c/0/0/0/0";

/// The window of chunk 0's first plane that holds the −1.
fn first_plane_window() -> [Range<u64>; 4] {
    [0..1, 0..1, 0..2, 0..2]
}

/// The refusal of reading `ranges` of `store` as `uint16`.
fn uint16_refusal<S: ReadableStorageTraits + ?Sized + 'static>(
    store: Arc<S>,
    ranges: &[Range<u64>; 4],
) -> String {
    build_array(store, "uint16", "none")
        .retrieve_array_subset::<Vec<u16>>(ranges)
        .expect_err("uint16 cannot hold the chunk")
        .to_string()
}

/// The number of byte ranges of each store call in a usage `log`, checking that every call is a
/// ranged read of chunk 0 and none reads the whole object.
fn ranges_per_call(log: &Mutex<Vec<u8>>) -> Vec<usize> {
    let log = String::from_utf8(log.lock().unwrap().clone()).unwrap();
    let prefix = format!("get_partial_many({CHUNK_0}, [");
    log.lines()
        .map(|call| {
            assert!(call.starts_with(&prefix) && !call.contains("[..]"), "{log}");
            call.matches("..").count()
        })
        .collect()
}

/// A sub-chunk read refused for its data type names a type that holds the whole chunk, as a
/// whole-chunk read does: the window alone would name one that the rest of the chunk leaves. It
/// fetches the chunk's other planes in one request to do so, each through its own byte range.
#[test]
fn a_refused_sub_chunk_read_names_a_data_type_for_the_whole_chunk() {
    let store = store_with_a_refused_chunk();
    let whole = uint16_refusal(store.clone(), &[0..4, 0..1, 0..8, 0..8]);
    assert!(
        whole.contains("samples span [-40000, 0], which int32 holds but uint16 does not"),
        "{whole}"
    );

    let log = Arc::new(Mutex::new(Vec::<u8>::new()));
    let logged = UsageLogStorageAdapter::new(store, log.clone(), String::new);
    assert_eq!(
        uint16_refusal(Arc::new(logged), &first_plane_window()),
        whole
    );
    // The header (its fixed part, then the index), the window's plane, then the chunk's three
    // other planes, in one request: the window's plane is decoded whole already.
    assert_eq!(ranges_per_call(&log), [1, 1, 1, 3]);
}

/// A refused sub-chunk read of a one-plane chunk reads nothing more. The plane it refused is
/// decoded whole, so the type it names holds the samples outside the window too.
#[test]
fn a_refused_sub_chunk_read_of_a_one_plane_chunk_reads_no_further() {
    let store = Arc::new(MemoryStore::new());
    let written = build_array_with_chunk_z(store.clone(), "int32", "none", 1);
    let mut data = vec![0_i32; 8 * 2 * 8 * 8];
    data[0] = -1;
    // z 0, channel 0, as the −1: the same plane, outside the window.
    data[7 * 8 + 7] = -40_000;
    written
        .store_array_subset(&written.subset_all(), &data)
        .expect("store");

    let log = Arc::new(Mutex::new(Vec::<u8>::new()));
    let logged = UsageLogStorageAdapter::new(store, log.clone(), String::new);
    let refusal = build_array_with_chunk_z(Arc::new(logged), "uint16", "none", 1)
        .retrieve_array_subset::<Vec<u16>>(&first_plane_window())
        .expect_err("uint16 cannot hold the chunk")
        .to_string();
    assert!(
        refusal.contains("samples span [-40000, 0], which int32 holds but uint16 does not"),
        "{refusal}"
    );
    // The header (its fixed part, then the index) and the window's plane, and nothing else.
    assert_eq!(ranges_per_call(&log), [1, 1, 1]);
}

/// A refused sub-chunk read whose chunk has a plane that does not decode reports that plane's
/// decode error, as a whole-chunk read does: the chunk is malformed, and no data type fixes it.
#[test]
fn a_refused_sub_chunk_read_reports_a_plane_that_does_not_decode() {
    let store = store_with_a_refused_chunk();
    let key = StoreKey::new(CHUNK_0).unwrap();
    let mut chunk = store.get(&key).unwrap().expect("chunk 0").to_vec();
    // The index still locates plane 1, so the window's plane is read and refused before it.
    let (header, planes) = ndic_zarr::htj2k::plane_ranges(&chunk).unwrap();
    let (offset, len) = planes[1];
    chunk[offset..offset + len].fill(0);
    let corrupt = ndic_zarr::htj2k::decode_plane(&header, &chunk[offset..offset + len])
        .unwrap_err()
        .to_string();
    store.set(&key, chunk.into()).unwrap();

    let refusal = uint16_refusal(store, &first_plane_window());
    assert!(refusal.contains(&corrupt), "{refusal}");
    assert!(!refusal.contains("data_type"), "{refusal}");
}

/// A store whose keys are gone after `reads` partial reads, as if a writer deleted the chunk
/// while it was being read.
struct VanishingStore {
    inner: Arc<MemoryStore>,
    reads: AtomicUsize,
}

impl ReadableStorageTraits for VanishingStore {
    fn get_partial_many<'a>(
        &'a self,
        key: &StoreKey,
        byte_ranges: ByteRangeIterator<'a>,
    ) -> Result<MaybeBytesIterator<'a>, StorageError> {
        let left = self
            .reads
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1));
        if left.is_err() {
            return Ok(None);
        }
        self.inner.get_partial_many(key, byte_ranges)
    }

    fn size_key(&self, key: &StoreKey) -> Result<Option<u64>, StorageError> {
        self.inner.size_key(key)
    }

    fn supports_get_partial(&self) -> bool {
        true
    }
}

/// A chunk deleted after the window's plane was refused, before the chunk's planes are fetched,
/// gives an error that says so rather than a span over no planes.
#[test]
fn a_refused_sub_chunk_read_of_a_chunk_deleted_meanwhile_says_so() {
    // The header (two reads) and the window's plane are read; the chunk is gone after them.
    let store = VanishingStore {
        inner: store_with_a_refused_chunk(),
        reads: AtomicUsize::new(3),
    };
    let refusal = uint16_refusal(Arc::new(store), &first_plane_window());
    assert!(
        refusal.contains("htj2k chunk removed while it was read"),
        "{refusal}"
    );
}

#[test]
fn absent_chunks_come_back_as_fill() {
    let array = build_array(Arc::new(MemoryStore::new()), "uint16", "lift53");
    let all: Vec<u16> = array
        .retrieve_array_subset(&array.subset_all())
        .expect("retrieve");
    assert!(all.iter().all(|&v| v == 0));
    // A partial read of an absent chunk too (the partial-decoder path).
    let some: Vec<u16> = array
        .retrieve_array_subset(&[0..1, 0..1, 2..4, 2..4])
        .expect("retrieve");
    assert!(some.iter().all(|&v| v == 0));
}

#[test]
fn unimplemented_configurations_are_refused() {
    for config in [
        json!({ "progression": "SNAKE" }),
        json!({ "xy_levels": 40 }),
        json!({ "tiles": 4 }),
    ] {
        let result = codec_from_json(json!({ "name": "htj2k", "configuration": config }));
        assert!(result.is_err(), "{config} must be refused");
    }
    // Lossy configs construct (arrays carrying them stay openable) but
    // refuse to *encode* until the 9/7 path lands.
    let codec = Htj2kCodec::new_with_configuration(
        &serde_json::from_value(json!({ "reversible": false })).unwrap(),
    )
    .expect("lossy config constructs");
    let shape: Vec<NonZeroU64> = [4, 4]
        .iter()
        .map(|&d| NonZeroU64::new(d).unwrap())
        .collect();
    let (dtype, size) = named_data_type("uint8");
    let result = Arc::new(codec).encode(
        ArrayBytes::from(vec![0u8; 16]),
        &shape,
        &dtype,
        &FillValue::new(vec![0u8; size]),
        &CodecOptions::default(),
    );
    assert!(result.is_err(), "lossy encode must be refused");
}

#[test]
fn configuration_round_trips_through_metadata() {
    use zarrs::array::codec::api::CodecTraits;
    let codec = Htj2kCodec::new_with_configuration(
        &serde_json::from_value(json!({ "xy_levels": 3 })).unwrap(),
    )
    .unwrap();
    let configuration = codec
        .configuration(
            zarrs::plugin::ZarrVersion::V3,
            &zarrs::array::codec::api::CodecMetadataOptions::default(),
        )
        .expect("configuration");
    let json = serde_json::to_value(&configuration).unwrap();
    // No `precincts` member unless one was given: metadata written without it is unchanged.
    assert_eq!(
        json,
        json!({ "xy_levels": 3, "reversible": true, "progression": "RPCL", "index": true })
    );

    // Given, the list comes back as written, not expanded to one entry per resolution.
    for precincts in [
        json!([[256, 256]]),
        json!([[32, 64], [128, 128], [256, 512]]),
    ] {
        let codec = Htj2kCodec::new_with_configuration(
            &serde_json::from_value(json!({ "xy_levels": 3, "precincts": precincts })).unwrap(),
        )
        .unwrap();
        let configuration = codec
            .configuration(
                zarrs::plugin::ZarrVersion::V3,
                &zarrs::array::codec::api::CodecMetadataOptions::default(),
            )
            .expect("configuration");
        assert_eq!(
            serde_json::to_value(&configuration).unwrap(),
            json!({
                "xy_levels": 3, "reversible": true, "progression": "RPCL", "index": true,
                "precincts": precincts
            })
        );
    }
}

/// A codec is not created from a `precincts` list the encoder would refuse, so an array
/// carrying one fails when it is opened and not at the first write.
#[test]
fn invalid_precincts_are_refused_when_the_codec_is_created() {
    for (config, reason) in [
        (json!({ "precincts": [] }), "must not be empty"),
        (json!({ "precincts": [[0, 64]] }), "precincts[0] = [0, 64]"),
        (
            json!({ "precincts": [[100, 128]] }),
            "precincts[0] = [100, 128]",
        ),
        (
            json!({ "precincts": [[65536, 65536]] }),
            "precincts[0] = [65536, 65536]",
        ),
        // A side of 1 above resolution 0, directly and through the repeat rule.
        (
            json!({ "precincts": [[64, 64], [1, 64]] }),
            "precincts[1] = [1, 64] applies to resolution 1",
        ),
        (
            json!({ "precincts": [[1, 1]] }),
            "precincts[0] = [1, 1] applies to resolution 1",
        ),
        // More entries than resolutions.
        (
            json!({ "xy_levels": 1, "precincts": [[8, 8], [16, 16], [32, 32]] }),
            "precincts has 3 entries",
        ),
    ] {
        let err = codec_from_json(json!({ "name": "htj2k", "configuration": config }))
            .err()
            .unwrap_or_else(|| panic!("{config} must be refused"));
        assert!(err.to_string().contains(reason), "{config}: {err}");
    }
    // Shapes that are not a list of pairs of integers do not parse at all.
    for config in [
        json!({ "precincts": null }),
        json!({ "precincts": [256, 256] }),
        json!({ "precincts": [[256]] }),
        json!({ "precincts": [[256, 256, 256]] }),
        json!({ "precincts": [[256.5, 256]] }),
    ] {
        let result = codec_from_json(json!({ "name": "htj2k", "configuration": config }));
        assert!(result.is_err(), "{config} must be refused");
    }
    // A side of 1 is valid when resolution 0 is the only resolution.
    codec_from_json(json!({ "name": "htj2k", "configuration": {
        "xy_levels": 0, "precincts": [[1, 1]]
    } }))
    .expect("size 1 at resolution 0");
}

#[test]
fn malformed_chunks_error_cleanly() {
    let codec = Arc::new(
        Htj2kCodec::new_with_configuration(&serde_json::from_value(json!({})).unwrap()).unwrap(),
    );
    let shape: Vec<NonZeroU64> = [4, 8, 8]
        .iter()
        .map(|&d| NonZeroU64::new(d).unwrap())
        .collect();
    let (dtype, size) = named_data_type("uint16");
    let fill = FillValue::new(vec![0u8; size]);
    let options = CodecOptions::default();

    // Garbage, an empty buffer, and a truncated valid chunk.
    let good = codec
        .encode(
            ArrayBytes::from(vec![0u8; 4 * 8 * 8 * 2]),
            &shape,
            &dtype,
            &fill,
            &options,
        )
        .expect("encode");
    let mut cases = vec![vec![], vec![0x42; 64]];
    cases.push(good[..good.len() / 2].to_vec());
    for case in cases {
        let result = codec.decode(
            zarrs::array::codec::api::ArrayBytesRaw::from(case),
            &shape,
            &dtype,
            &fill,
            &options,
        );
        assert!(result.is_err(), "malformed chunk must error, not panic");
    }
}

/// The stored chunk bytes serve byte-range plans: a thumbnail plan is ≤ 3
/// coalesced ranges, and executing it (slicing the planned bytes only)
/// decodes to exactly the full plane's downsampled image.
#[test]
fn stored_chunks_serve_thumbnail_plans() {
    let codec = Arc::new(
        Htj2kCodec::new_with_configuration(
            &serde_json::from_value(json!({ "xy_levels": 2 })).unwrap(),
        )
        .unwrap(),
    );
    let shape: Vec<NonZeroU64> = [4, 32, 32]
        .iter()
        .map(|&d| NonZeroU64::new(d).unwrap())
        .collect();
    let (dtype, size) = named_data_type("uint16");
    let fill = FillValue::new(vec![0u8; size]);
    let options = CodecOptions::default();
    let data: Vec<u16> = (0..4 * 32 * 32)
        .map(|i| u16::try_from((i * 7) % 4096).unwrap())
        .collect();
    let bytes: Vec<u8> = data.iter().flat_map(|v| v.to_ne_bytes()).collect();
    let chunk = codec
        .encode(ArrayBytes::from(bytes), &shape, &dtype, &fill, &options)
        .expect("encode")
        .into_owned();

    let index = RangeIndex::from_chunk_prefix(&chunk).expect("index");
    let plan = index.thumbnail(8).expect("plan");
    assert!(
        plan.ranges.len() <= 3,
        "standard thumbnail plans stay within 3 ranges: {plan:?}"
    );

    // "Fetch" the planned ranges and decode the plane-0 prefix.
    let header_len = ndic_codestream::container::ChunkHeader::parse(&chunk)
        .unwrap()
        .header_len();
    let fetched: Vec<u8> = plan
        .ranges
        .iter()
        .flat_map(|r| {
            chunk[usize::try_from(r.start).unwrap()..=usize::try_from(r.end).unwrap()]
                .iter()
                .copied()
        })
        .collect();
    // Slicing `fetched` below assumes the plan is one contiguous prefix
    // from byte 0 (the plane starts right after the index) — assert that,
    // so a future multi-range plan fails here instead of decoding a
    // discontiguous concatenation.
    assert_eq!(
        plan.ranges.len(),
        1,
        "thumbnail plan must be contiguous: {plan:?}"
    );
    assert_eq!(plan.ranges[0].start, 0);
    let plane_prefix = &fetched[header_len..];
    let thumb = Codestream::parse_prefix(plane_prefix)
        .expect("prefix parses")
        .decode_to_resolution(plan.max_res)
        .expect("prefix decodes");

    // Compare against the full plane, decoded at the same resolution.
    let (_, ranges) = ndic_zarr::htj2k::plane_ranges(&chunk).unwrap();
    let (off, len) = ranges[0];
    let reference = Codestream::parse(&chunk[off..off + len])
        .unwrap()
        .decode_to_resolution(plan.max_res)
        .unwrap();
    assert_eq!(thumb.width, reference.width);
    assert_eq!(thumb.comps, reference.comps);
    assert_eq!(plan.decoded_size, vec![8, 8]);
}

/// The `(2, 16, 16)` uint16 data of the mixed fixture: plane 0 a ramp HT coding shrinks, plane 1
/// hashed noise it cannot.
fn mixed_fixture_data() -> Vec<u8> {
    let ramp = (0..256u32).map(|i| u16::try_from(i * 7 % 4096).expect("< 4096"));
    let noise = (0..256u32).map(|i| {
        let mut h = (i + 1).wrapping_mul(0x9E37_79B1);
        h ^= h >> 16;
        h = h.wrapping_mul(0x85EB_CA6B);
        h ^= h >> 13;
        u16::try_from(h & 0xFFFF).expect("masked")
    });
    ramp.chain(noise).flat_map(u16::to_ne_bytes).collect()
}

/// The committed chunk-container micro-fixture: the version-2 byte layout,
/// with a coded and a stored plane, is pinned — re-encoding the same data
/// must reproduce the file byte-for-byte, and the committed bytes must
/// decode to the same data (see
/// `fixtures/codestreams/tiny-chunk-2x16x16-mixed.ndht.md`).
#[test]
fn chunk_fixture_is_byte_stable() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/codestreams/tiny-chunk-2x16x16-mixed.ndht"
    );
    let committed = std::fs::read(path).expect("committed fixture");
    let shape = [2usize, 16, 16];
    let data = mixed_fixture_data();
    let config = ndic_zarr::htj2k::Htj2kConfig {
        xy_levels: 2,
        ..Default::default()
    };
    let encoded =
        ndic_zarr::htj2k::encode_chunk(&data, &shape, ndic_core::SampleType::U16, &config)
            .expect("encode");
    assert_eq!(
        encoded, committed,
        "the htj2k chunk container layout must stay byte-stable \
         (regenerate the fixture only on a deliberate format bump)"
    );
    let decoded = ndic_zarr::htj2k::decode_chunk(&committed, &shape, ndic_core::SampleType::U16)
        .expect("decode");
    assert_eq!(decoded, data);
}

/// The committed precinct micro-fixture: a plane coded with the `precincts` member is pinned
/// byte-for-byte, here and in the Python and TypeScript binding tests. A binding that dropped
/// the member on its way to the encoder would still round-trip; it would not reproduce this
/// file (see `fixtures/codestreams/tiny-chunk-32x32-precincts.ndht.md`).
#[test]
fn precinct_chunk_fixture_is_byte_stable() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/codestreams/tiny-chunk-32x32-precincts.ndht"
    );
    let committed = std::fs::read(path).expect("committed fixture");
    let shape = [32usize, 32];
    let data: Vec<u8> = (0..32 * 32usize)
        .flat_map(|i| u16::try_from(i * 7 % 4096).expect("< 4096").to_ne_bytes())
        .collect();
    let config = ndic_zarr::htj2k::Htj2kConfig {
        xy_levels: 2,
        precincts: Some(vec![[8, 8], [16, 16]]),
        ..Default::default()
    };
    let encoded =
        ndic_zarr::htj2k::encode_chunk(&data, &shape, ndic_core::SampleType::U16, &config)
            .expect("encode");
    assert_eq!(
        encoded, committed,
        "a chunk coded with explicit precincts must stay byte-stable \
         (regenerate the fixture only on a deliberate format bump)"
    );
    let decoded = ndic_zarr::htj2k::decode_chunk(&committed, &shape, ndic_core::SampleType::U16)
        .expect("decode");
    assert_eq!(decoded, data);

    // The fixture pins precincts only if its plane is a codestream that declares them: a
    // version-1 chunk, `Scod` bit 0, 8 x 8 then 16 x 16 repeated, and six packets.
    assert_eq!(committed[4], ndic_codestream::container::VERSION);
    let (header, ranges) = ndic_zarr::htj2k::plane_ranges(&committed).expect("plane ranges");
    let (offset, len) = ranges[0];
    assert_eq!((offset, len), (40, 511));
    let cs = Codestream::parse(&committed[offset..offset + len]).expect("codestream");
    assert_eq!(cs.cod.scod & 1, 1);
    assert_eq!(cs.cod.precincts, [(3, 3), (4, 4), (4, 4)]);
    let packets: Vec<_> = cs
        .packet_index()
        .expect("packet index")
        .iter()
        .map(|p| (p.res, p.precinct, p.offset, p.len))
        .collect();
    assert_eq!(
        packets,
        [
            (0, (0, 0), 156, 112),
            (1, (0, 0), 268, 103),
            (2, (0, 0), 371, 1),
            (2, (1, 0), 372, 14),
            (2, (0, 1), 386, 69),
            (2, (1, 1), 455, 54),
        ]
    );
    assert_eq!(header.planes.expect("index")[0].prefix, [268, 371, 509]);

    // Without the member the same data is a different, shorter chunk.
    let maximal = ndic_zarr::htj2k::Htj2kConfig {
        xy_levels: 2,
        ..Default::default()
    };
    let plain = ndic_zarr::htj2k::encode_chunk(&data, &shape, ndic_core::SampleType::U16, &maximal)
        .expect("encode");
    assert_eq!(plain.len(), 530);
}

/// Chunks written before stored planes existed stay readable (see
/// `fixtures/codestreams/tiny-chunk-4x8x8.ndht.md`).
#[test]
fn v1_chunk_fixture_still_decodes() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/codestreams/tiny-chunk-4x8x8.ndht"
    );
    let committed = std::fs::read(path).expect("committed fixture");
    assert_eq!(committed[4], ndic_codestream::container::VERSION);
    let shape = [4usize, 8, 8];
    let data: Vec<u8> = (0..shape.iter().product::<usize>())
        .flat_map(|i| u16::try_from(i * 7 % 4096).expect("< 4096").to_ne_bytes())
        .collect();
    let decoded = ndic_zarr::htj2k::decode_chunk(&committed, &shape, ndic_core::SampleType::U16)
        .expect("decode");
    assert_eq!(decoded, data);
}

/// A store authored with the builder's `precincts` option: `codec_series` puts the list in the
/// `htj2k` configuration, zarrs builds the pipeline from that JSON, writes it to `zarr.json`
/// and codes every chunk with the partition. The 64 x 64 chunk plane also takes the path where
/// the builder lowers `xy_levels` (five asked for, three emitted) and leaves the list alone.
#[test]
fn an_array_authored_with_the_builder_precincts_option_round_trips() {
    use ndic_zarr::series::{Axis, Family, SeriesSpec, codec_series};

    let precincts = vec![[16, 16], [32, 32]];
    let axes = vec![Axis::new(0, "z"), Axis::new(1, "y"), Axis::new(2, "x")];
    let mut spec = SeriesSpec::new(axes, vec![2, 64, 64], "uint16", Family::NdLiftHt);
    spec.precincts = Some(precincts.clone());
    let series = codec_series(&spec).expect("series");
    assert_eq!(
        series.last().expect("htj2k")["configuration"],
        json!({
            "xy_levels": 3, "reversible": true, "progression": "RPCL", "index": true,
            "precincts": [[16, 16], [32, 32]]
        })
    );

    let mut array_to_array: Vec<Arc<dyn ArrayToArrayCodecTraits>> = Vec::new();
    let mut array_to_bytes: Option<Arc<dyn ArrayToBytesCodecTraits>> = None;
    for metadata in series {
        match codec_from_json(metadata).expect("registered codec") {
            Codec::ArrayToArray(codec) => array_to_array.push(codec),
            Codec::ArrayToBytes(codec) => array_to_bytes = Some(codec),
            Codec::BytesToBytes(_) => unreachable!(),
        }
    }
    let store = Arc::new(MemoryStore::new());
    let array = ArrayBuilder::new(
        vec![4, 128, 128],
        vec![2, 64, 64],
        data_type::uint16(),
        FillValue::new(vec![0u8; 2]),
    )
    .array_to_array_codecs(array_to_array)
    .array_to_bytes_codec(array_to_bytes.expect("htj2k codec"))
    .dimension_names(["z", "y", "x"].into())
    .build(store.clone(), "/precincts")
    .expect("array builds");
    array.store_metadata().expect("zarr.json");

    let data: Vec<u16> = (0..4 * 128 * 128usize)
        .map(|i| {
            let (z, y, x) = (i >> 14, (i >> 7) & 127, i & 127);
            u16::try_from(z * 40 + (x * 3 + y * 5) % 251 + (x / 9) * 17).expect("fits")
        })
        .collect();
    array
        .store_array_subset(&array.subset_all(), &data)
        .expect("store");

    // Read through the stored metadata, as another reader would.
    let reopened = Array::open(store.clone(), "/precincts").expect("reopen");
    let back: Vec<u16> = reopened
        .retrieve_array_subset(&reopened.subset_all())
        .expect("retrieve");
    assert_eq!(back, data);
    // A window across four chunks.
    let window: Vec<u16> = reopened
        .retrieve_array_subset(&[1..3, 50..80, 60..70])
        .expect("window");
    let expected: Vec<u16> = (1..3usize)
        .flat_map(|z| (50..80usize).flat_map(move |y| (60..70usize).map(move |x| (z, y, x))))
        .map(|(z, y, x)| data[(z << 14) | (y << 7) | x])
        .collect();
    assert_eq!(window, expected);

    // The stored metadata carries the member, as given.
    let key = StoreKey::new("precincts/zarr.json").unwrap();
    let metadata: Value =
        serde_json::from_slice(&store.get(&key).unwrap().expect("zarr.json")).expect("JSON");
    let stored = metadata["codecs"]
        .as_array()
        .and_then(|codecs| codecs.last())
        .expect("codecs");
    assert_eq!(stored["name"], "htj2k");
    assert_eq!(stored["configuration"]["precincts"], json!(precincts));

    // Every chunk holds codestreams (container version 1, no stored plane) whose `COD` declares
    // the partition: 16 x 16 at resolution 0, 32 x 32 repeated above it.
    for (z, y, x) in (0..2).flat_map(|z| (0..2).flat_map(move |y| (0..2).map(move |x| (z, y, x)))) {
        let key = StoreKey::new(format!("precincts/c/{z}/{y}/{x}")).unwrap();
        let chunk = store.get(&key).unwrap().expect("chunk").to_vec();
        assert_eq!(chunk[4], ndic_codestream::container::VERSION, "{key}");
        let (_, ranges) = ndic_zarr::htj2k::plane_ranges(&chunk).expect("plane ranges");
        assert_eq!(ranges.len(), 2, "{key}: two z planes");
        for (offset, len) in ranges {
            let cs = Codestream::parse(&chunk[offset..offset + len]).expect("codestream");
            assert_eq!(cs.cod.scod & 1, 1, "{key}");
            assert_eq!(cs.cod.precincts, [(4, 4), (5, 5), (5, 5), (5, 5)], "{key}");
        }
    }
}

/// Every `htj2k` configuration the cross-language `codec_series` builders
/// emit must construct through the registry.
#[test]
fn accepts_every_series_builder_configuration() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/codec-series/matrix.json"
    );
    let matrix: Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("fixture matrix"))
            .expect("valid JSON");
    let mut seen = 0;
    for case in matrix["cases"].as_array().expect("cases") {
        let Some(expected) = case["expected"].as_array() else {
            continue;
        };
        for codec in expected {
            if codec["name"] == "htj2k" {
                codec_from_json(codec.clone()).unwrap_or_else(|err| {
                    panic!(
                        "builder-emitted htj2k configuration must be accepted \
                         (case {:?}): {err}",
                        case["name"]
                    )
                });
                seen += 1;
            }
        }
    }
    assert!(seen > 0, "the fixture matrix must exercise htj2k configs");
}
