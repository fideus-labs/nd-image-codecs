//! The repository's own codec series (and blosc baselines), run through
//! `zarrs` codec chains exactly as a Zarr v3 store would.

use std::num::NonZeroU64;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use zarrs::array::codec::api::{ArrayBytes, ArrayToBytesCodecTraits, CodecOptions};
use zarrs::array::codec::CodecChain;
use zarrs::array::{DataType, FillValue, data_type};
use zarrs::metadata::v3::MetadataV3;

use ndic_zarr::series::{Axis, Decorrelate, DeltaBackend, Family, SeriesSpec, codec_series};

// Naming the codec types links their `inventory` registrations.
#[allow(unused_imports)]
use ndic_zarr::{
    delta_codec::DeltaCodec, htj2k_codec::Htj2kCodec, lift_codec::NdLiftCodec,
    zfp_codec::NdZfpCodec,
};

/// The codec metadata list for a `repo:` pipeline name over a `[z, y, x]`
/// chunk of `chunk` extent.
///
/// # Errors
/// On an unknown name or a builder refusal.
pub fn codecs_for(name: &str, chunk: [u64; 3], dtype: &str) -> Result<Vec<Value>> {
    let axes = || vec![Axis::new(0, "z"), Axis::new(1, "y"), Axis::new(2, "x")];
    let size = match dtype {
        "float32" | "int32" | "uint32" => 4,
        "int16" | "uint16" => 2,
        _ => 1,
    };
    let blosc = |cname: &str, shuffle: &str, clevel: u32| {
        vec![
            json!({"name": "bytes", "configuration": {"endian": "little"}}),
            json!({"name": "blosc", "configuration": {
                "cname": cname, "clevel": clevel, "shuffle": shuffle,
                "typesize": size, "blocksize": 0}}),
        ]
    };
    Ok(match name {
        // What the CZ portal stores today (zarr v2, blosc lz4 + byte shuffle, clevel 5).
        "repo:blosc-lz4-shuffle-5" => blosc("lz4", "shuffle", 5),
        "repo:blosc-zstd-shuffle-5" => blosc("zstd", "shuffle", 5),
        "repo:blosc-zstd-shuffle-1" => blosc("zstd", "shuffle", 1),
        "repo:blosc-zstd-shuffle-3" => blosc("zstd", "shuffle", 3),
        "repo:blosc-zstd-bitshuffle-3" => blosc("zstd", "bitshuffle", 3),
        "repo:blosc-zstd-bitshuffle-5" => blosc("zstd", "bitshuffle", 5),
        "repo:blosc-zstd-bitshuffle-9" => blosc("zstd", "bitshuffle", 9),
        // zarr-python 3's default for numeric arrays (zstd level 0 = 3, no checksum).
        "repo:zstd" => vec![
            json!({"name": "bytes", "configuration": {"endian": "little"}}),
            json!({"name": "zstd", "configuration": {"level": 0, "checksum": false}}),
        ],
        "repo:nd-delta-zstd" | "repo:nd-delta-lz4" => {
            let mut spec = SeriesSpec::new(axes(), chunk.to_vec(), dtype, Family::NdDelta);
            spec.delta_backend = if name.ends_with("lz4") {
                DeltaBackend::Lz4
            } else {
                DeltaBackend::Zstd
            };
            codec_series(&spec)?
        }
        // nd-delta for floats after f2e4985: no delta, and `zyx` stays as it is.
        "repo:nd-delta-zstd-nodelta" | "repo:nd-delta-lz4-nodelta" => {
            let mut c = codecs_for(name.trim_end_matches("-nodelta"), chunk, dtype)?;
            c.retain(|c| c["name"] == "bytes" || c["name"] == "blosc");
            c
        }
        "repo:nd-zfp-reversible" => {
            codec_series(&SeriesSpec::new(axes(), chunk.to_vec(), dtype, Family::NdZfp))?
        }
        "repo:nd-lift-ht" => {
            codec_series(&SeriesSpec::new(axes(), chunk.to_vec(), dtype, Family::NdLiftHt))?
        }
        // No lifting along the leading axis: HTJ2K plane by plane.
        "repo:nd-lift-ht-2d" => {
            let mut spec = SeriesSpec::new(axes(), chunk.to_vec(), dtype, Family::NdLiftHt);
            spec.decorrelate = Decorrelate::Exact(Vec::new());
            codec_series(&spec)?
        }
        other => bail!("unknown repo pipeline {other:?}"),
    })
}

fn named_type(dtype: &str) -> Result<(DataType, FillValue)> {
    Ok(match dtype {
        "float32" => (data_type::float32(), FillValue::from(0f32)),
        "int32" => (data_type::int32(), FillValue::from(0i32)),
        "uint32" => (data_type::uint32(), FillValue::from(0u32)),
        "int8" => (data_type::int8(), FillValue::from(0i8)),
        "uint8" => (data_type::uint8(), FillValue::from(0u8)),
        "int16" => (data_type::int16(), FillValue::from(0i16)),
        "uint16" => (data_type::uint16(), FillValue::from(0u16)),
        other => bail!("unsupported dtype {other:?}"),
    })
}

/// Encodes a chunk's little-endian element bytes through a codec chain and
/// decodes it back. Returns `(encoded, decoded)`.
///
/// # Errors
/// On a codec refusal.
pub fn round_trip(codecs: &[Value], bytes: Vec<u8>, chunk: [u64; 3], dtype: &str) -> Result<(Vec<u8>, Vec<u8>)> {
    round_trip_timed(codecs, bytes, chunk, dtype).map(|(e, d, _, _)| (e, d))
}

/// As [`round_trip`], also returning the encode and decode wall times in
/// milliseconds. Building the chain is not timed.
///
/// # Errors
/// On a codec refusal.
pub fn round_trip_timed(
    codecs: &[Value],
    bytes: Vec<u8>,
    chunk: [u64; 3],
    dtype: &str,
) -> Result<(Vec<u8>, Vec<u8>, f64, f64)> {
    let metadatas: Vec<MetadataV3> = codecs
        .iter()
        .map(|c| serde_json::from_value(c.clone()).context("codec metadata"))
        .collect::<Result<_>>()?;
    let chain = CodecChain::from_metadata(&metadatas).context("building the codec chain")?;
    let (dt, fill) = named_type(dtype)?;
    let shape: Vec<NonZeroU64> = chunk
        .iter()
        .map(|&d| NonZeroU64::new(d).context("zero extent"))
        .collect::<Result<_>>()?;
    let options = CodecOptions::default();
    let input = ArrayBytes::from(bytes);
    let t0 = std::time::Instant::now();
    let encoded = chain
        .encode(input, &shape, &dt, &fill, &options)
        .context("encoding")?
        .into_owned();
    let enc_ms = t0.elapsed().as_secs_f64() * 1e3;
    let copy = encoded.clone();
    let t1 = std::time::Instant::now();
    let decoded = chain
        .decode(copy.into(), &shape, &dt, &fill, &options)
        .context("decoding")?
        .into_fixed()
        .context("fixed-size decode")?
        .into_owned();
    let dec_ms = t1.elapsed().as_secs_f64() * 1e3;
    Ok((encoded, decoded, enc_ms, dec_ms))
}

/// A codec series built once, coding on the calling thread only.
pub struct Series {
    chain: CodecChain,
    shape: Vec<NonZeroU64>,
    dt: DataType,
    fill: FillValue,
    options: CodecOptions,
}

impl Series {
    /// Builds the series `name` (see [`codecs_for`]).
    ///
    /// # Errors
    /// On an unknown series or a codec refusal.
    pub fn new(name: &str, chunk: [u64; 3], dtype: &str) -> Result<Self> {
        let metadatas: Vec<MetadataV3> = codecs_for(name, chunk, dtype)?
            .into_iter()
            .map(|c| serde_json::from_value(c).context("codec metadata"))
            .collect::<Result<_>>()?;
        let chain = CodecChain::from_metadata(&metadatas).context("building the codec chain")?;
        let (dt, fill) = named_type(dtype)?;
        let shape = chunk.iter().map(|&d| NonZeroU64::new(d).context("zero extent")).collect::<Result<_>>()?;
        Ok(Self { chain, shape, dt, fill, options: CodecOptions::default().with_concurrent_target(1) })
    }

    /// Encodes one chunk.
    ///
    /// # Errors
    /// On a codec refusal.
    pub fn encode(&self, bytes: &[u8]) -> Result<Vec<u8>> {
        Ok(self.chain.encode(ArrayBytes::from(bytes), &self.shape, &self.dt, &self.fill, &self.options)?.into_owned())
    }

    /// Decodes one chunk.
    ///
    /// # Errors
    /// On a corrupt stream.
    pub fn decode(&self, bytes: &[u8]) -> Result<Vec<u8>> {
        Ok(self.chain.decode(bytes.into(), &self.shape, &self.dt, &self.fill, &self.options)?.into_fixed()?.into_owned())
    }
}
