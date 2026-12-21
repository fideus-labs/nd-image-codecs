//! `numcodecs.delta` as a registered `zarrs` codec: plugin-registry
//! construction, the full nd-delta series (`transpose → numcodecs.delta →
//! bytes → blosc`) round-tripping representative dtypes including wrapping
//! integer deltas, the delta-free float series reading back bit for bit, a
//! store with the old float delta series reading as numcodecs reads it,
//! sub-chunk reads, and refusal of unsupported configurations.
#![cfg(feature = "zarrs")]

use std::num::NonZeroU64;
use std::sync::Arc;

use serde_json::{Value, json};
use zarrs::array::codec::api::{
    ArrayBytes, ArrayToArrayCodecTraits, ArrayToBytesCodecTraits, BytesToBytesCodecTraits, Codec,
    CodecOptions,
};
use zarrs::array::{Array, ArrayBuilder, DataType, Element, ElementOwned, FillValue, data_type};
use zarrs::metadata::v3::MetadataV3;
use zarrs::storage::store::MemoryStore;

// Using the crate's codec type links its `inventory` submission into the
// test binary.
use ndic_zarr::delta_codec::DeltaCodec;
use ndic_zarr::series::{Axis, Family, SeriesSpec, codec_series};

fn codec_from_json(metadata: Value) -> Result<Codec, zarrs::plugin::PluginCreateError> {
    let metadata: MetadataV3 = serde_json::from_value(metadata).expect("codec metadata");
    Codec::from_metadata(&metadata)
}

fn named_data_type(dtype_name: &str) -> (DataType, usize) {
    match dtype_name {
        "uint8" => (data_type::uint8(), 1),
        "uint16" => (data_type::uint16(), 2),
        "int32" => (data_type::int32(), 4),
        "int64" => (data_type::int64(), 8),
        "float32" => (data_type::float32(), 4),
        "float64" => (data_type::float64(), 8),
        other => panic!("unexpected dtype {other}"),
    }
}

/// The builder's own nd-delta series for a `(z, y, x)` chunk of 4 × 8 × 8, so the tests
/// exercise exactly what the builder emits.
fn builder_series(dtype_name: &str) -> Vec<Value> {
    let axes = vec![Axis::new(0, "z"), Axis::new(1, "y"), Axis::new(2, "x")];
    let spec = SeriesSpec::new(axes, vec![4, 8, 8], dtype_name, Family::NdDelta);
    codec_series(&spec).expect("series builds")
}

/// Build a `(z, y, x)` array of `shape` and `chunk_shape` from the codec metadata `codecs`.
fn build_array(
    store: Arc<MemoryStore>,
    dtype_name: &str,
    codecs: Vec<Value>,
    shape: Vec<u64>,
    chunk_shape: Vec<u64>,
) -> Array<MemoryStore> {
    let (data_type, size) = named_data_type(dtype_name);
    let mut array_to_array: Vec<Arc<dyn ArrayToArrayCodecTraits>> = Vec::new();
    let mut array_to_bytes: Option<Arc<dyn ArrayToBytesCodecTraits>> = None;
    let mut bytes_to_bytes: Vec<Arc<dyn BytesToBytesCodecTraits>> = Vec::new();
    for metadata in codecs {
        match codec_from_json(metadata).expect("registered codec") {
            Codec::ArrayToArray(codec) => array_to_array.push(codec),
            Codec::ArrayToBytes(codec) => array_to_bytes = Some(codec),
            Codec::BytesToBytes(codec) => bytes_to_bytes.push(codec),
        }
    }
    ArrayBuilder::new(
        shape,
        chunk_shape,
        data_type,
        FillValue::new(vec![0u8; size]),
    )
    .array_to_array_codecs(array_to_array)
    .array_to_bytes_codec(array_to_bytes.expect("bytes codec"))
    .bytes_to_bytes_codecs(bytes_to_bytes)
    .dimension_names(["z", "y", "x"].into())
    .build(store, "/nd_delta")
    .expect("array builds")
}

fn roundtrip_dtype<T>(dtype_name: &str, values: impl Fn(usize) -> T)
where
    T: Element + ElementOwned + PartialEq + std::fmt::Debug + Clone,
{
    roundtrip_by(dtype_name, values, Clone::clone);
}

/// Round-trip through the builder's series, comparing elements by `key`: the element itself for
/// an integer, its bit pattern for a float, where `==` would pass a `0.0` read back for `-0.0`
/// and fail a `NaN` read back intact.
fn roundtrip_by<T, K>(dtype_name: &str, values: impl Fn(usize) -> T, key: impl Fn(&T) -> K)
where
    T: Element + ElementOwned,
    K: PartialEq + std::fmt::Debug,
{
    let keys = |elements: &[T]| elements.iter().map(&key).collect::<Vec<K>>();
    let array = build_array(
        Arc::new(MemoryStore::new()),
        dtype_name,
        builder_series(dtype_name),
        vec![8, 8, 8],
        vec![4, 8, 8],
    );
    let data: Vec<T> = (0..8 * 8 * 8).map(values).collect();
    let subset = array.subset_all();
    array.store_array_subset(&subset, &data).expect("store");
    let back: Vec<T> = array.retrieve_array_subset(&subset).expect("retrieve");
    assert_eq!(
        keys(&back),
        keys(&data),
        "{dtype_name} must round-trip exactly"
    );
    // The partial-decode path (sub-chunk read under `transpose → delta`).
    let sub = zarrs::array::ArraySubset::new_with_ranges(&[1..3, 2..7, 3..8]);
    let got: Vec<T> = array.retrieve_array_subset(&sub).expect("sub-read");
    let mut want = Vec::new();
    for z in 1..3usize {
        for y in 2..7usize {
            for x in 3..8usize {
                want.push(key(&data[z * 64 + y * 8 + x]));
            }
        }
    }
    assert_eq!(keys(&got), want, "{dtype_name} sub-chunk read");
}

#[test]
fn roundtrips_representative_dtypes_through_the_series() {
    roundtrip_dtype::<u8>("uint8", |i| u8::try_from(i % 251).unwrap());
    roundtrip_dtype::<u16>("uint16", |i| u16::try_from((i * 7) % 4096).unwrap());
    roundtrip_dtype::<i32>("int32", |i| i32::try_from(i).unwrap() * 1_000 - 250_000);
    roundtrip_dtype::<i64>("int64", |i| i64::try_from(i).unwrap() * 30_000_000_000);
}

/// Values a float delta does not survive: neighbours far more than a factor of two apart,
/// zeros of both signs, sign changes, and the values arithmetic treats specially.
#[allow(clippy::cast_precision_loss)]
fn awkward_float(i: usize) -> f64 {
    let x = i as f64;
    match i % 8 {
        0 => 0.0,
        1 => -0.0,
        2 => x * 1e-3 - 0.123_456_7,
        3 => 4000.0 / 3.0 + x,
        4 => -1e-30 * (x + 1.0),
        5 => 1e30 / (x + 1.0),
        6 => -x.sqrt() / 7.0,
        // A subnormal of each width: the `f64` one is `0.0` as an `f32`, `2^-128` is a
        // subnormal `f32` and a normal `f64`.
        _ => [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MIN_POSITIVE / 4.0,
            f64::from(f32::MIN_POSITIVE) / 4.0,
        ][(i / 8) % 5],
    }
}

#[test]
fn float_series_reads_back_bit_for_bit() {
    for dtype_name in ["float32", "float64"] {
        let names: Vec<String> = builder_series(dtype_name)
            .iter()
            .map(|codec| codec["name"].as_str().expect("name").to_owned())
            .collect();
        assert_eq!(names, ["bytes", "blosc"], "{dtype_name}: no float delta");
    }
    #[allow(clippy::cast_possible_truncation)]
    roundtrip_by::<f32, _>("float32", |i| awkward_float(i) as f32, |v| v.to_bits());
    roundtrip_by::<f64, _>("float64", awkward_float, |v| v.to_bits());
}

/// Encode and decode `input` (little-endian elements) through a bare `numcodecs.delta` of
/// `dtype` on an array of `dtype_name`, giving the encoded and the decoded bytes.
fn delta_through(dtype: &str, dtype_name: &str, input: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let Codec::ArrayToArray(codec) = codec_from_json(json!({
        "name": "numcodecs.delta",
        "configuration": { "dtype": dtype }
    }))
    .expect("registered") else {
        panic!("numcodecs.delta is an array-to-array codec");
    };
    let (data_type, width) = named_data_type(dtype_name);
    let fill_value = FillValue::new(vec![0u8; width]);
    let options = CodecOptions::default();
    let shape = [NonZeroU64::new((input.len() / width) as u64).unwrap()];
    let encoded = codec
        .encode(
            ArrayBytes::from(input.to_vec()),
            &shape,
            &data_type,
            &fill_value,
            &options,
        )
        .expect("encode")
        .into_fixed()
        .expect("fixed-size elements")
        .into_owned();
    let decoded = codec
        .decode(
            ArrayBytes::from(encoded.clone()),
            &shape,
            &data_type,
            &fill_value,
            &options,
        )
        .expect("decode")
        .into_fixed()
        .expect("fixed-size elements")
        .into_owned();
    (encoded, decoded)
}

#[test]
fn float_delta_rounds_as_numcodecs_does() {
    // The codec keeps its float path to read the stores that carry it, with numcodecs' own
    // arithmetic, which is why the builder no longer emits it: `1.0 - 1e8` rounds to `-1e8` in
    // `f32` (`1.0 - 1e17` in `f64`), so the running sum reads the `1.0` back as `0.0` and every
    // later value is off by one. The expected values are numcodecs 0.17.1's, compared as bytes
    // so that the sign of a zero counts: like NumPy's cumsum, the decode copies a leading `-0.0`
    // rather than adding it to `0.0`.
    let f4 = |values: &[f32]| -> Vec<u8> { values.iter().flat_map(|v| v.to_le_bytes()).collect() };
    let f8 = |values: &[f64]| -> Vec<u8> { values.iter().flat_map(|v| v.to_le_bytes()).collect() };
    assert_eq!(
        delta_through("<f4", "float32", &f4(&[1.0e8, 1.0, 0.5, -3.25])),
        (
            f4(&[1.0e8, -1.0e8, -0.5, -3.75]),
            f4(&[1.0e8, 0.0, -0.5, -4.25])
        )
    );
    assert_eq!(
        delta_through("<f4", "float32", &f4(&[-0.0, 2.0])),
        (f4(&[-0.0, 2.0]), f4(&[-0.0, 2.0]))
    );
    assert_eq!(
        delta_through("<f8", "float64", &f8(&[1.0e17, 1.0, 0.5, -3.25])),
        (
            f8(&[1.0e17, -1.0e17, -0.5, -3.75]),
            f8(&[1.0e17, 0.0, -0.5, -4.25])
        )
    );
    assert_eq!(
        delta_through("<f8", "float64", &f8(&[-0.0, 2.0])),
        (f8(&[-0.0, 2.0]), f8(&[-0.0, 2.0]))
    );
    // Copied, a leading signalling NaN keeps its bits both ways, as in numcodecs. The next
    // element is arithmetic on a NaN, whose bits nothing pins.
    let snan = f4(&[f32::from_bits(0x7f80_0123), 1.5]);
    let (encoded, decoded) = delta_through("<f4", "float32", &snan);
    assert_eq!((&encoded[..4], &decoded[..4]), (&snan[..4], &snan[..4]));
}

#[test]
fn reads_a_float_delta_store_as_numcodecs_does() {
    // A store the builder wrote before issue #48: its `float32` `(z, y, x)` series, delta and
    // all, which a reader still has to open and read as it always did. The chunk is 4 × 1 × 2;
    // the transpose puts `z` fastest, so the delta runs down the column `x = 0`, then on into
    // `x = 1`. `1.0` reads back as `0.0` and every later value is one less, the `-0.0` of the
    // second column included. The expected values are what zarr-python 3.4.2 with numcodecs
    // 0.17.1 reads from the same array and series, compared as bits.
    let codecs = vec![
        json!({ "name": "transpose", "configuration": { "order": [1, 2, 0] } }),
        json!({ "name": "numcodecs.delta", "configuration": { "dtype": "<f4" } }),
        json!({ "name": "bytes", "configuration": { "endian": "little" } }),
        json!({ "name": "blosc", "configuration": {
            "cname": "zstd", "clevel": 5, "shuffle": "bitshuffle", "typesize": 4, "blocksize": 0
        } }),
    ];
    let array = build_array(
        Arc::new(MemoryStore::new()),
        "float32",
        codecs,
        vec![4, 1, 2],
        vec![4, 1, 2],
    );
    let bits = |values: &[f32]| values.iter().map(|v| v.to_bits()).collect::<Vec<u32>>();
    let data: [f32; 8] = [1.0e8, 2.5, 1.0, -0.0, 0.5, 7.0, -3.25, 0.25];
    let read: [f32; 8] = [1.0e8, 1.5, 0.0, -1.0, -0.5, 6.0, -4.25, -0.75];
    array
        .store_array_subset(&array.subset_all(), &data)
        .expect("store");
    let back: Vec<f32> = array
        .retrieve_array_subset(&array.subset_all())
        .expect("retrieve");
    assert_eq!(bits(&back), bits(&read));
    let sub = zarrs::array::ArraySubset::new_with_ranges(&[1..3, 0..1, 0..2]);
    let got: Vec<f32> = array.retrieve_array_subset(&sub).expect("sub-read");
    assert_eq!(bits(&got), bits(&read[2..6]), "sub-chunk read");
}

#[test]
fn wrapping_deltas_round_trip() {
    // Alternating extremes force every delta to overflow; NumPy's modular
    // arithmetic (and ours) must still restore the input exactly.
    roundtrip_dtype::<u8>("uint8", |i| if i % 2 == 0 { 0 } else { 255 });
    roundtrip_dtype::<i32>("int32", |i| if i % 2 == 0 { i32::MIN } else { i32::MAX });
}

#[test]
fn constructs_from_the_plugin_registry() {
    let codec = codec_from_json(json!({
        "name": "numcodecs.delta",
        "configuration": { "dtype": "<u2" }
    }))
    .expect("registered");
    assert!(matches!(codec, Codec::ArrayToArray(_)));
    // Explicit astype equal to dtype is the numcodecs default spelled out.
    assert!(
        codec_from_json(json!({
            "name": "numcodecs.delta",
            "configuration": { "dtype": "<u2", "astype": "<u2" }
        }))
        .is_ok()
    );
}

#[test]
fn refuses_unsupported_configurations() {
    for configuration in [
        json!({ "dtype": "<c8" }),
        json!({ "dtype": "<u2", "astype": "<i4" }),
        json!({ "dtype": "<u2", "unknown": 1 }),
        json!({}),
    ] {
        assert!(
            codec_from_json(json!({ "name": "numcodecs.delta", "configuration": configuration }))
                .is_err(),
            "{configuration} must be refused"
        );
    }
}

#[test]
fn metadata_round_trips() {
    use zarrs::array::codec::api::{CodecMetadataOptions, CodecTraits};
    let codec = DeltaCodec::new_with_configuration(
        &serde_json::from_value(json!({ "dtype": "<u2" })).expect("configuration"),
    )
    .expect("codec");
    let configuration = codec
        .configuration(
            zarrs::plugin::ZarrVersion::V3,
            &CodecMetadataOptions::default(),
        )
        .expect("configuration");
    assert_eq!(
        serde_json::to_value(configuration).unwrap(),
        json!({ "dtype": "<u2" }),
        "astype is omitted when unset, matching the builder's output"
    );
}
