//! The `htj2k` chunk codec core: chunk bytes ⇄ `[header | coefficient-plane
//! index | codestreams…]`.
//!
//! Feature-free on purpose: the `zarrs` codec (`htj2k_codec`), the Python
//! (pyo3) binding, and the WASM (TypeScript) binding all call these
//! functions, so every ecosystem produces byte-identical chunks.
//!
//! A chunk's trailing two dimensions are the 2D plane `(y, x)`; each plane
//! becomes an independent single-component RPCL Part 1/15 codestream via
//! [`ndic_codestream::writer::encode_image_if_indexable`], or is stored when
//! coding would not shrink it or the index cannot hold its packets. Every plane
//! declares its **actual** dynamic range in `Ssiz` (not the storage dtype's
//! nominal width), which is what lets the `int32` coefficient planes
//! `nd_lift` hands down fit the 32-bit HT datapath. The chunk layout and
//! index live in [`ndic_codestream::container`].

use ndic_core::{
    CoeffPlane, EncodeParams, Error, ProgressionOrder, Result, SampleType, precinct_exponents,
};

use ndic_codestream::container::{ChunkHeader, PlaneEntry, StoredPlane};
use ndic_codestream::reader::Codestream;
use ndic_codestream::writer::{
    check_datapath, encode_image_if_indexable, packet_count, sample_depth,
};

/// The `htj2k` codec `configuration` object (Zarr v3), shared verbatim by
/// the Rust, Python, and TypeScript builders.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Htj2kConfig {
    /// In-plane (2D) decomposition levels; resolutions = `xy_levels + 1`.
    #[serde(default = "default_xy_levels")]
    pub xy_levels: u8,
    /// Lossless 5/3 coding. `false` (lossy 9/7) is not yet implemented.
    #[serde(default = "default_true")]
    pub reversible: bool,
    /// Progression order; `RPCL` is what makes byte-range prefixes
    /// meaningful, and the default.
    #[serde(default = "default_progression")]
    pub progression: String,
    /// Write the coefficient-plane index (and per-plane `TLM`/`PLT`).
    #[serde(default = "default_true")]
    pub index: bool,
    /// Precinct sizes for the encoder: `[width, height]` pairs in samples, one per
    /// resolution, coarsest first. Entry `i` partitions resolution `i`, resolution 0 being
    /// the `LL` band, and a list shorter than `xy_levels + 1` repeats its last entry,
    /// unchanged, for every finer resolution. Each side is a power of two from 1 to 32768,
    /// and at least 2 above resolution 0.
    ///
    /// `None`, the default, is maximal precincts: `Scod` bit 0 clear, and the member absent
    /// from serialized metadata. A decoder never reads this member; it takes the partition
    /// from each codestream's `COD`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub precincts: Option<Vec<[u32; 2]>>,
}

/// Deserializes a member that is present as `Some`. An absent member takes the `serde`
/// default, so this is what keeps a JSON `null` from being a second spelling of "absent".
fn present<'de, D, T>(deserializer: D) -> core::result::Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

fn default_xy_levels() -> u8 {
    5
}
fn default_true() -> bool {
    true
}
fn default_progression() -> String {
    "RPCL".into()
}

impl Default for Htj2kConfig {
    fn default() -> Self {
        Self {
            xy_levels: default_xy_levels(),
            reversible: true,
            progression: default_progression(),
            index: true,
            precincts: None,
        }
    }
}

impl Htj2kConfig {
    /// Validates the configuration's structure.
    ///
    /// `reversible: false` (lossy 9/7) passes here — the config is
    /// well-formed and arrays carrying it must stay openable — and is
    /// refused by [`encode_chunk`] until the lossy path lands.
    ///
    /// # Errors
    /// [`Error::Unsupported`] for an unknown progression;
    /// [`Error::InvalidArgument`] for out-of-range levels, an empty
    /// `precincts` list, or one [`precinct_exponents`] refuses for
    /// `xy_levels`.
    pub fn validate(&self) -> Result<()> {
        if self.xy_levels > 32 {
            return Err(Error::InvalidArgument {
                message: "htj2k: xy_levels exceeds the 32-level J2K bound (T.800 SPcod)".into(),
            });
        }
        if let Some(precincts) = &self.precincts {
            // Absent already means maximal precincts; an empty list would be a second
            // spelling of it.
            if precincts.is_empty() {
                return Err(invalid(
                    "htj2k: precincts must not be empty; leave it unset for maximal precincts"
                        .into(),
                ));
            }
            precinct_exponents(precincts, self.xy_levels).map_err(|e| match e {
                Error::InvalidArgument { message } => invalid(format!("htj2k: {message}")),
                other => other,
            })?;
        }
        self.progression_order().map(|_| ())
    }

    /// The parsed progression order.
    ///
    /// # Errors
    /// [`Error::Unsupported`] for an unknown progression name.
    pub fn progression_order(&self) -> Result<ProgressionOrder> {
        match self.progression.as_str() {
            "LRCP" => Ok(ProgressionOrder::Lrcp),
            "RLCP" => Ok(ProgressionOrder::Rlcp),
            "RPCL" => Ok(ProgressionOrder::Rpcl),
            "PCRL" => Ok(ProgressionOrder::Pcrl),
            "CPRL" => Ok(ProgressionOrder::Cprl),
            other => Err(Error::Unsupported {
                message: format!("htj2k: unknown progression order {other:?}"),
            }),
        }
    }

    fn encode_params(&self) -> Result<EncodeParams> {
        Ok(EncodeParams {
            xy_levels: self.xy_levels,
            precincts: self.precincts.clone().unwrap_or_default(),
            progression: self.progression_order()?,
            emit_tlm_plt: self.index,
            ..EncodeParams::default()
        })
    }
}

fn invalid(message: String) -> Error {
    Error::InvalidArgument { message }
}

/// Chunk geometry checks shared by encode and decode: 2..=32 dimensions,
/// all extents non-zero, element count fits the byte buffer.
///
/// The bindings (Python, WASM) pass shapes straight from the caller, so
/// nothing upstream guarantees these — a zero extent would make the
/// byte-length check vacuous while `num_planes` stays an unchecked product,
/// and an over-dimensioned shape could not serialize a parseable header.
fn plane_geometry(
    shape: &[usize],
    dtype: SampleType,
    byte_len: usize,
) -> Result<(usize, usize, usize)> {
    if shape.len() < 2 {
        return Err(invalid(format!(
            "htj2k needs a chunk with trailing 2D (y, x) planes; got {} dimension(s)",
            shape.len()
        )));
    }
    if shape.len() > ndic_codestream::container::MAX_NDIM {
        return Err(invalid(format!(
            "htj2k chunks carry at most {} dimensions; got {}",
            ndic_codestream::container::MAX_NDIM,
            shape.len()
        )));
    }
    if let Some(pos) = shape.iter().position(|&d| d == 0) {
        return Err(invalid(format!(
            "htj2k needs non-zero chunk extents; dimension {pos} of {shape:?} is 0"
        )));
    }
    let height = shape[shape.len() - 2];
    let width = shape[shape.len() - 1];
    let num_planes = shape[..shape.len() - 2].iter().product::<usize>();
    let elements = shape
        .iter()
        .try_fold(1usize, |acc, &d| acc.checked_mul(d))
        .ok_or_else(|| invalid("chunk element count overflows".into()))?;
    let expect = elements
        .checked_mul(dtype.size_bytes())
        .ok_or_else(|| invalid("chunk byte length overflows".into()))?;
    if byte_len != expect {
        return Err(invalid(format!(
            "chunk of shape {shape:?} and dtype {dtype:?} needs {expect} bytes, got {byte_len}"
        )));
    }
    Ok((num_planes, height, width))
}

/// Reads one plane's native-endian elements as `i32` samples.
fn widen_plane(bytes: &[u8], dtype: SampleType) -> Result<Vec<i32>> {
    let size = dtype.size_bytes();
    debug_assert_eq!(bytes.len() % size, 0);
    let out: Result<Vec<i32>> = match dtype {
        SampleType::U8 => Ok(bytes.iter().map(|&b| i32::from(b)).collect()),
        #[allow(clippy::cast_possible_wrap)]
        SampleType::I8 => Ok(bytes.iter().map(|&b| i32::from(b as i8)).collect()),
        SampleType::U16 => Ok(bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| i32::from(u16::from_ne_bytes(c)))
            .collect()),
        SampleType::I16 => Ok(bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| i32::from(i16::from_ne_bytes(c)))
            .collect()),
        SampleType::U32 => bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| {
                let v = u32::from_ne_bytes(c);
                i32::try_from(v).map_err(|_| {
                    invalid(format!(
                        "uint32 sample {v} exceeds the 32-bit HT datapath; \
                         decorrelate or reduce the dynamic range"
                    ))
                })
            })
            .collect(),
        SampleType::I32 => Ok(bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| i32::from_ne_bytes(c))
            .collect()),
        _ => Err(Error::Unsupported {
            message: format!("htj2k does not support dtype {dtype:?}"),
        }),
    };
    out
}

/// Writes decoded `i32` samples back as native-endian `dtype` elements,
/// range-checking (a corrupt chunk, or a data type too narrow for it, must error, not wrap).
///
/// A signed plane decoded at a reduced resolution is not clamped, so a level derived from one
/// can hold values outside its base's data type; the refusal names a data type to declare
/// instead, one that holds `samples` (as `nd_lift`'s refusal does, no narrower than `dtype`).
/// [`decode_chunk`] and the partial decoder name one that holds every plane of the chunk.
///
/// Each arm extends through a `flat_map` over fixed-size arrays, which is
/// `TrustedLen`, so the output grows once rather than once per sample.
pub fn narrow_samples(samples: &[i32], dtype: SampleType, out: &mut Vec<u8>) -> Result<()> {
    fn check(lo: i64, hi: i64, samples: &[i32], name: &str) -> Result<()> {
        // The bounds of i32 samples are i32, so the reduction runs in 32-bit lanes and widens
        // once, after the fold.
        let (min, max) = samples
            .iter()
            .fold((i32::MAX, i32::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
        let (min, max) = (i64::from(min), i64::from(max));
        if !samples.is_empty() && (min < lo || max > hi) {
            return Err(Error::InvalidArgument {
                message: format!(
                    "htj2k decode: samples span [{min}, {max}], which {} holds but {name} does \
                     not; the array's data_type is too narrow for this chunk, or the chunk is \
                     corrupt",
                    crate::lift::holding_dtype(min.into(), max.into(), name)
                ),
            });
        }
        Ok(())
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    match dtype {
        SampleType::U8 => {
            check(0, 0xFF, samples, "uint8")?;
            out.extend(samples.iter().map(|&v| v as u8));
        }
        SampleType::I8 => {
            check(i64::from(i8::MIN), i64::from(i8::MAX), samples, "int8")?;
            out.extend(samples.iter().map(|&v| (v as i8) as u8));
        }
        SampleType::U16 => {
            check(0, 0xFFFF, samples, "uint16")?;
            out.extend(samples.iter().flat_map(|&v| (v as u16).to_ne_bytes()));
        }
        SampleType::I16 => {
            check(i64::from(i16::MIN), i64::from(i16::MAX), samples, "int16")?;
            out.extend(samples.iter().flat_map(|&v| (v as i16).to_ne_bytes()));
        }
        SampleType::U32 => {
            check(0, i64::from(u32::MAX), samples, "uint32")?;
            out.extend(samples.iter().flat_map(|&v| (v as u32).to_ne_bytes()));
        }
        SampleType::I32 => {
            out.extend(samples.iter().flat_map(|&v| v.to_ne_bytes()));
        }
        _ => {
            return Err(Error::Unsupported {
                message: format!("htj2k does not support dtype {dtype:?}"),
            });
        }
    }
    Ok(())
}

/// Encodes a chunk (native-endian `dtype` elements, C order, trailing dims
/// `(y, x)`) into the `htj2k` container.
///
/// A plane is stored rather than coded when its codestream would be at least as long, or when
/// the index cannot hold its packet lengths.
///
/// # Errors
/// [`Error::InvalidArgument`] on geometry/byte-length mismatches,
/// [`Error::Unsupported`] when a plane's dynamic range exceeds the HT
/// datapath, the dtype has no integer path, or the configuration requests
/// unimplemented coding.
pub fn encode_chunk(
    bytes: &[u8],
    shape: &[usize],
    dtype: SampleType,
    config: &Htj2kConfig,
) -> Result<Vec<u8>> {
    config.validate()?;
    if !config.reversible {
        return Err(Error::Unsupported {
            message: "htj2k: lossy (reversible: false) coding lands with a later phase".into(),
        });
    }
    let params = config.encode_params()?;
    let (num_planes, height, width) = plane_geometry(shape, dtype, bytes.len())?;
    let plane_bytes = height * width * dtype.size_bytes();
    let signed = dtype.is_signed();

    let stored_len = StoredPlane::stored_len(height * width, dtype.size_bytes())
        .ok_or_else(|| invalid("chunk byte length overflows".into()))?;
    // Each plane is a codestream, or its raw samples when coding does not shrink it or the index
    // cannot hold its packet lengths.
    let coded = worth_coding(
        packet_count(width, height, 1, &params)?,
        config.index,
        plane_bytes,
    );
    let mut planes = Vec::with_capacity(num_planes);
    let mut any_stored = false;
    for p in 0..num_planes {
        let in_plane = |e| match e {
            Error::Unsupported { message } => Error::Unsupported {
                message: format!("htj2k plane {p}: {message}"),
            },
            other => other,
        };
        let raw = &bytes[p * plane_bytes..(p + 1) * plane_bytes];
        // Widened either way: it refuses the data types and samples `htj2k` cannot read back.
        let samples = widen_plane(raw, dtype)?;
        let depth = sample_depth(&samples, signed);
        // `None` when the codestream would be no shorter, or the index cannot hold its packets.
        let stream = if coded {
            let plane = CoeffPlane::new(&samples, width, height)?;
            encode_image_if_indexable(&[plane], depth, signed, &params)
                .map_err(in_plane)?
                .filter(|stream| stream.len() < stored_len)
        } else {
            None
        };
        if let Some(stream) = stream {
            planes.push((stream, false));
        } else {
            // The writer's sample-depth bound, which a reduced-resolution read of the stored
            // plane relies on, so a plane that is not coded is refused as coding refuses it.
            check_datapath(config.xy_levels, depth).map_err(in_plane)?;
            planes.push((store_plane(raw, dtype), true));
            any_stored = true;
        }
    }

    let dims = shape
        .iter()
        .map(|&d| u32::try_from(d).map_err(|_| invalid(format!("chunk extent {d} exceeds u32"))))
        .collect::<Result<Vec<u32>>>()?;
    let mut header = ChunkHeader {
        dims,
        xy_levels: config.xy_levels,
        planes: None,
        stored: any_stored,
    };
    if config.index {
        // Offsets need the index size, which needs the plane count only.
        let mut offset = ChunkHeader::fixed_len(shape.len()) as u64
            + (num_planes * ChunkHeader::entry_len(config.xy_levels)) as u64;
        let mut entries = Vec::with_capacity(num_planes);
        for (plane, stored) in &planes {
            let entry = if *stored {
                let len = u32::try_from(plane.len()).map_err(|_| Error::Unsupported {
                    message: "stored plane exceeds the 4 GiB plane index bound".into(),
                })?;
                PlaneEntry::stored(offset, len, config.xy_levels)
            } else {
                PlaneEntry::from_codestream(&Codestream::parse(plane)?, offset)?
            };
            offset += u64::from(entry.len);
            entries.push(entry);
        }
        header.planes = Some(entries);
    }

    let mut out = header.to_bytes();
    for (plane, _) in &planes {
        out.extend_from_slice(plane);
    }
    Ok(out)
}

/// Whether a plane of `raw_len` sample bytes, whose codestream has `packets` packets, is worth
/// coding, against storing it.
///
/// Every packet takes a header byte, and with the index a `PLT` byte too, so the packet count
/// alone can show that the codestream would not be shorter than the stored plane. Such a plane
/// is stored without coding it, which gives the bytes coding would have, as such a codestream
/// is discarded. Only tiny precincts do this. (That the index cannot hold the packets is the
/// writer's to say: [`encode_image_if_indexable`] returns `None` before it codes a block when
/// the count alone shows it.)
///
/// The packets are weighed against the raw samples, not the stored plane: its
/// [`StoredPlane::HEADER_LEN`] bytes are matched by the `SOC` and `EOC` markers every
/// codestream carries besides its packets.
fn worth_coding(packets: usize, index: bool, raw_len: usize) -> bool {
    packets.saturating_mul(1 + usize::from(index)) < raw_len
}

/// A stored plane of one plane's native-endian `dtype` elements.
fn store_plane(raw: &[u8], dtype: SampleType) -> Vec<u8> {
    let size = dtype.size_bytes();
    let mut out = Vec::with_capacity(StoredPlane::HEADER_LEN + raw.len());
    StoredPlane::write_header(&mut out, size, dtype.is_signed());
    if cfg!(target_endian = "little") {
        out.extend_from_slice(raw);
    } else {
        out.extend(raw.chunks_exact(size).flat_map(|c| c.iter().rev()));
    }
    out
}

/// Parses a chunk's header and returns each plane's `(offset, len)` within
/// `chunk` — from the index when present, else by walking the concatenated
/// planes.
///
/// # Errors
/// [`Error::Codestream`] on malformed containers.
pub fn plane_ranges(chunk: &[u8]) -> Result<(ChunkHeader, Vec<(usize, usize)>)> {
    let header = ChunkHeader::parse(chunk)?;
    let num_planes = header.num_planes();
    let mut ranges = Vec::with_capacity(num_planes);
    if let Some(planes) = &header.planes {
        for p in planes {
            let start = usize::try_from(p.offset)
                .map_err(|_| invalid("plane offset exceeds usize".into()))?;
            let end = start
                .checked_add(p.len as usize)
                .filter(|&e| e <= chunk.len())
                .ok_or_else(|| Error::Codestream {
                    offset: start,
                    message: "plane byte range exceeds the chunk".into(),
                })?;
            ranges.push((start, end - start));
        }
    } else {
        let mut offset = header.header_len();
        for _ in 0..num_planes {
            let rest = chunk.get(offset..).ok_or_else(|| Error::Codestream {
                offset,
                message: "chunk ends before all planes".into(),
            })?;
            let len = match header.stored_plane(rest)? {
                Some(stored) => stored.total_len(),
                None => Codestream::parse(rest)?.total_len(),
            };
            ranges.push((offset, len));
            offset += len;
        }
    }
    Ok((header, ranges))
}

/// Decodes one plane, a codestream or a stored plane, to `i32` samples, checking geometry
/// against the chunk header.
///
/// # Errors
/// [`Error::Codestream`] on malformed planes or geometry drift.
pub fn decode_plane(header: &ChunkHeader, plane_bytes: &[u8]) -> Result<Vec<i32>> {
    if let Some(stored) = header.stored_plane(plane_bytes)? {
        return stored.widen();
    }
    let codestream = Codestream::parse(plane_bytes)?;
    // Compared before decoding, because decoding allocates the planes `SIZ` declares: a plane
    // of a few bytes can declare 32768 x 32768, while the chunk header's plane is the array's.
    let siz = &codestream.siz;
    if (siz.comps.len(), siz.ysiz, siz.xsiz) != (1, header.plane_height(), header.plane_width()) {
        return Err(Error::Codestream {
            offset: 0,
            message: format!(
                "plane declares {}x{}x{}, chunk header declares {}x{}x1",
                siz.comps.len(),
                siz.ysiz,
                siz.xsiz,
                header.plane_height(),
                header.plane_width()
            ),
        });
    }
    // A full decode is the size `SIZ` declares.
    Ok(codestream.decode()?.comps.swap_remove(0))
}

/// Decodes an `htj2k` chunk back to native-endian `dtype` elements in C
/// order.
///
/// # Errors
/// [`Error::Codestream`] on malformed chunks or a shape mismatch;
/// [`Error::InvalidArgument`] when the samples do not fit `dtype`, naming the range the samples
/// of every plane span and a data type that holds it.
pub fn decode_chunk(chunk: &[u8], shape: &[usize], dtype: SampleType) -> Result<Vec<u8>> {
    let (header, ranges) = plane_ranges(chunk)?;
    if header.dims.len() != shape.len()
        || header
            .dims
            .iter()
            .zip(shape)
            .any(|(&d, &s)| d as usize != s)
    {
        return Err(Error::Codestream {
            offset: 0,
            message: format!(
                "chunk header declares shape {:?}, decode expects {shape:?}",
                header.dims
            ),
        });
    }
    let elements = shape.iter().product::<usize>();
    let mut out = Vec::with_capacity(elements * dtype.size_bytes());
    for (p, &(offset, len)) in ranges.iter().enumerate() {
        let plane = &chunk[offset..offset + len];
        // A stored plane already holds the dtype's little-endian elements.
        if let Some(stored) = header.stored_plane(plane)?
            && stored.size == dtype.size_bytes()
            && stored.signed == dtype.is_signed()
            && cfg!(target_endian = "little")
        {
            out.extend_from_slice(stored.samples);
            continue;
        }
        let samples = decode_plane(&header, plane)?;
        if let Err(err) = narrow_samples(&samples, dtype, &mut out) {
            let Error::InvalidArgument { .. } = err else {
                return Err(err);
            };
            // The span of the whole chunk: this plane's, then the earlier planes', read back one
            // plane at a time from `out` (narrowing writes nothing it refuses, so `out` holds
            // exactly those planes, and the refused plane has samples), then the later planes',
            // each decoded in turn. A stored plane copied as is was never range-checked, so one
            // that does not read back is decoded instead, which returns its decode error.
            let mut span = widen_span(EMPTY_SPAN, &samples);
            let earlier = out.chunks_exact(samples.len() * dtype.size_bytes());
            for (earlier, &(offset, len)) in earlier.zip(&ranges[..p]) {
                let earlier = widen_plane(earlier, dtype)
                    .or_else(|_| decode_plane(&header, &chunk[offset..offset + len]))?;
                span = widen_span(span, &earlier);
            }
            for &(offset, len) in &ranges[p + 1..] {
                span = widen_span(span, &decode_plane(&header, &chunk[offset..offset + len])?);
            }
            return Err(chunk_refusal(span, dtype, err));
        }
    }
    Ok(out)
}

/// The span of no samples, which [`widen_span`] widens to the first sample's.
pub(crate) const EMPTY_SPAN: (i32, i32) = (i32::MAX, i32::MIN);

/// `span` widened to hold every sample of `samples`.
pub(crate) fn widen_span(span: (i32, i32), samples: &[i32]) -> (i32, i32) {
    samples
        .iter()
        .fold(span, |(lo, hi), &v| (lo.min(v), hi.max(v)))
}

/// The refusal for a chunk whose samples do not fit `dtype`, from `span`, the range the samples
/// of every plane of the chunk span.
///
/// A plane's own range can name a data type that another plane leaves, so the callers widen the
/// refused plane's span by every other plane, one at a time: [`decode_chunk`] reads back the
/// planes it has already narrowed and decodes the rest, and the partial decoder, which narrowed
/// only a window of each, decodes the others again. Only a refused read pays for that. A plane
/// that does not decode makes the chunk malformed, which no data type fixes, so the callers
/// return its error instead. `refused` is the plane's own refusal.
pub(crate) fn chunk_refusal(span: (i32, i32), dtype: SampleType, refused: Error) -> Error {
    // The span holds the refused plane's samples, so narrowing it refuses too, over the chunk.
    narrow_samples(&[span.0, span.1], dtype, &mut Vec::new()).map_or_else(|err| err, |()| refused)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ndic_codestream::writer::{MAX_INDEXED_PACKETS, encode_image_with_depth};

    /// A reduced-resolution level derived from an `htj2k`-only `int16` array. A signed plane is
    /// not clamped at a reduced resolution, so samples at the type's limits beside a sharp edge
    /// give a level outside `int16`. The refusal names the type that holds it, and that type
    /// reads the same stored chunk.
    #[test]
    fn a_signed_derived_level_names_the_data_type_that_holds_it() {
        use ndic_codestream::reader::Codestream;

        let shape = [2, 32, 32];
        let bytes: Vec<u8> = (0..shape.iter().product::<usize>())
            .map(|i| if i % 4 == 0 { i16::MAX } else { i16::MIN })
            .flat_map(i16::to_ne_bytes)
            .collect();
        let levels = |xy_levels| Htj2kConfig {
            xy_levels,
            ..Htj2kConfig::default()
        };
        let base = encode_chunk(&bytes, &shape, SampleType::I16, &levels(2)).unwrap();
        let (_, ranges) = plane_ranges(&base).unwrap();
        let reduced: Vec<u8> = ranges
            .into_iter()
            .flat_map(|(offset, len)| {
                Codestream::parse(&base[offset..offset + len])
                    .unwrap()
                    .decode_to_resolution(1)
                    .unwrap()
                    .comps
                    .swap_remove(0)
            })
            .flat_map(i32::to_ne_bytes)
            .collect();
        let shape = [2, 16, 16];
        let derived = encode_chunk(&reduced, &shape, SampleType::I32, &levels(1)).unwrap();

        let err = decode_chunk(&derived, &shape, SampleType::I16).unwrap_err();
        assert_eq!(
            err.to_string(),
            "invalid argument: htj2k decode: samples span [-49151, 16384], which int32 holds but \
             int16 does not; the array's data_type is too narrow for this chunk, or the chunk is \
             corrupt"
        );
        assert_eq!(
            decode_chunk(&derived, &shape, SampleType::I32).unwrap(),
            reduced
        );
    }

    /// The same derivation from an `htj2k`-only `uint16` array keeps its data type: the reader
    /// clamps an unsigned plane at a reduced resolution, so the band that falls below zero beside
    /// a sharp edge (the signed case above) stops at 0, and the level reads as `uint16`.
    #[test]
    fn an_unsigned_derived_level_keeps_its_data_type() {
        use ndic_codestream::reader::Codestream;

        let shape = [2, 32, 32];
        let bytes: Vec<u8> = (0..shape.iter().product::<usize>())
            .map(|i| if i % 4 == 0 { u16::MAX } else { 0 })
            .flat_map(u16::to_ne_bytes)
            .collect();
        let levels = |xy_levels| Htj2kConfig {
            xy_levels,
            ..Htj2kConfig::default()
        };
        let base = encode_chunk(&bytes, &shape, SampleType::U16, &levels(2)).unwrap();
        let (_, ranges) = plane_ranges(&base).unwrap();
        let reduced: Vec<i32> = ranges
            .into_iter()
            .flat_map(|(offset, len)| {
                Codestream::parse(&base[offset..offset + len])
                    .unwrap()
                    .decode_to_resolution(1)
                    .unwrap()
                    .comps
                    .swap_remove(0)
            })
            .collect();
        assert_eq!(
            reduced.iter().min(),
            Some(&0),
            "the clamp stops the band at 0"
        );
        let reduced: Vec<u8> = reduced
            .into_iter()
            .flat_map(|v| u16::try_from(v).unwrap().to_ne_bytes())
            .collect();
        let shape = [2, 16, 16];
        let derived = encode_chunk(&reduced, &shape, SampleType::U16, &levels(1)).unwrap();

        assert_eq!(
            decode_chunk(&derived, &shape, SampleType::U16).unwrap(),
            reduced
        );
    }

    /// The refusal names a data type for the whole chunk, not for the plane that failed first:
    /// a later plane can reach further, and the type that holds the first would refuse it.
    #[test]
    fn the_refusal_names_a_data_type_that_holds_every_plane() {
        let shape = [2, 8, 8];
        let mut values = vec![0_i32; 2 * 8 * 8];
        values[0] = -1;
        values[64 + 63] = -40_000;
        values[64] = 9;
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let chunk = encode_chunk(&bytes, &shape, SampleType::I32, &Htj2kConfig::default()).unwrap();

        let err = decode_chunk(&chunk, &shape, SampleType::U16).unwrap_err();
        assert_eq!(
            err.to_string(),
            "invalid argument: htj2k decode: samples span [-40000, 9], which int32 holds but \
             uint16 does not; the array's data_type is too narrow for this chunk, or the chunk is \
             corrupt"
        );
        assert_eq!(
            decode_chunk(&chunk, &shape, SampleType::I32).unwrap(),
            bytes
        );
    }

    /// The planes before the refused one are read back from the decoded output rather than
    /// decoded again, and the planes after it are decoded: the span holds every one of them. Here
    /// the maximum lies in the second of two planes that fit `uint8` and the minimum after the
    /// refused third plane, so a span that missed either names a different range.
    #[test]
    fn the_refusal_spans_the_planes_before_and_after_the_refused_one() {
        let shape = [4, 8, 8];
        let mut values = vec![0_i32; 4 * 8 * 8];
        values[3] = 100;
        values[64 + 5] = 255;
        values[2 * 64 + 9] = -1;
        values[3 * 64 + 63] = -200;
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let chunk = encode_chunk(&bytes, &shape, SampleType::I32, &Htj2kConfig::default()).unwrap();

        let err = decode_chunk(&chunk, &shape, SampleType::U8).unwrap_err();
        assert_eq!(
            err.to_string(),
            "invalid argument: htj2k decode: samples span [-200, 255], which int16 holds but \
             uint8 does not; the array's data_type is too narrow for this chunk, or the chunk is \
             corrupt"
        );
    }

    /// Each refusing arm prints its own Zarr name, which `holding_dtype` parses back into a width
    /// and a sign; a name it does not know falls through to 64 bits, so a mistyped one would name
    /// a type `htj2k` cannot read. One row per data type that can refuse (`int32` holds every
    /// sample), with the rows of `lift::tests::the_refusal_names_every_narrowing_data_type`.
    #[test]
    fn the_refusal_names_every_narrowing_data_type() {
        for (dtype, samples, expected) in [
            (
                SampleType::U8,
                [-1, 3],
                "span [-1, 3], which int8 holds but uint8 does not",
            ),
            (
                SampleType::I8,
                [0, 200],
                "span [0, 200], which int16 holds but int8 does not",
            ),
            (
                SampleType::U16,
                [1, 70_000],
                "span [1, 70000], which uint32 holds but uint16 does not",
            ),
            (
                SampleType::I16,
                [-40_000, 0],
                "span [-40000, 0], which int32 holds but int16 does not",
            ),
            (
                SampleType::U32,
                [-5, 10],
                "span [-5, 10], which int32 holds but uint32 does not",
            ),
        ] {
            let err = narrow_samples(&samples, dtype, &mut Vec::new()).unwrap_err();
            assert!(
                matches!(err, Error::InvalidArgument { .. }),
                "{dtype:?}: {err}"
            );
            assert!(err.to_string().contains(expected), "{dtype:?}: {err}");
        }
    }

    /// A refused chunk whose later plane does not decode is malformed, which no data type fixes:
    /// the refusal gives way to that plane's decode error rather than naming a data type.
    #[test]
    fn a_refused_chunk_with_a_plane_that_does_not_decode_reports_the_plane() {
        let shape = [3, 8, 8];
        let mut values = vec![0_i32; 3 * 8 * 8];
        values[0] = -1;
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let mut chunk =
            encode_chunk(&bytes, &shape, SampleType::I32, &Htj2kConfig::default()).unwrap();
        // The index still locates plane 1, so the first pass refuses plane 0 before reaching it.
        let (header, ranges) = plane_ranges(&chunk).unwrap();
        let (offset, len) = ranges[1];
        chunk[offset..offset + len].fill(0);
        let corrupt = decode_plane(&header, &chunk[offset..offset + len]).unwrap_err();

        let err = decode_chunk(&chunk, &shape, SampleType::U16).unwrap_err();
        assert!(matches!(err, Error::Codestream { .. }), "{err}");
        assert_eq!(err.to_string(), corrupt.to_string());
    }

    /// A plane whose `SIZ` declares more than the chunk header is refused before it is decoded.
    /// Patched to 32768 x 32768, the all-zero plane is still one empty packet, so decoding it
    /// first would allocate 4 GiB of coefficients only to find the mismatch.
    #[test]
    fn a_plane_declaring_more_than_the_chunk_header_is_refused_before_decoding() {
        let shape = [16, 16];
        let bytes = vec![0_u8; 16 * 16 * 2];
        let config = Htj2kConfig {
            xy_levels: 0,
            ..Htj2kConfig::default()
        };
        let mut chunk = encode_chunk(&bytes, &shape, SampleType::U16, &config).unwrap();
        let (header, ranges) = plane_ranges(&chunk).unwrap();
        let (offset, len) = ranges[0];
        // `SOC`, then `SIZ`: its marker, `Lsiz` and `Rsiz`, then `Xsiz` and `Ysiz`, the image
        // offsets, and `XTsiz` and `YTsiz`, the one tile's size.
        assert_eq!(chunk[offset..offset + 4], [0xFF, 0x4F, 0xFF, 0x51]);
        for field in [8, 12, 24, 28].map(|at| offset + at) {
            assert_eq!(chunk[field..field + 4], 16_u32.to_be_bytes());
            chunk[field..field + 4].copy_from_slice(&32768_u32.to_be_bytes());
        }
        let plane = &chunk[offset..offset + len];
        assert_eq!(
            Codestream::parse(plane)
                .unwrap()
                .packet_index()
                .unwrap()
                .len(),
            1
        );

        let err = decode_plane(&header, plane).unwrap_err();
        assert_eq!(
            err.to_string(),
            "malformed codestream at byte 0: plane declares 1x32768x32768, chunk header declares \
             16x16x1"
        );
        let err = decode_chunk(&chunk, &shape, SampleType::U16).unwrap_err();
        assert!(
            err.to_string().contains("plane declares 1x32768x32768"),
            "{err}"
        );
    }

    /// The same holds for an earlier plane that does not decode: a stored `uint32` plane is
    /// copied into the output as is, never range-checked, so a sample above `i32::MAX` (which
    /// `encode_chunk` refuses, but another writer or a corrupt chunk can hold) surfaces only when
    /// a later plane is refused. That read reports the stored plane's decode error, as an `int32`
    /// read of the chunk and the partial decoder do, not the encoder's range advice. With a
    /// sample that fits, the stored plane is read back into the span like any other.
    #[test]
    fn a_refused_chunk_with_an_earlier_stored_plane_that_does_not_decode_reports_the_plane() {
        let (h, w) = (16, 16);
        let shape = [2, h, w];
        let config = Htj2kConfig {
            index: false,
            ..Htj2kConfig::default()
        };
        let header = ChunkHeader {
            dims: vec![2, 16, 16],
            xy_levels: config.xy_levels,
            planes: None,
            stored: true,
        };
        // Plane 0 is a stored `uint32` plane whose first sample is `first`; plane 1 is a coded
        // plane holding −1, which `uint32` refuses.
        let mut second = vec![0_i32; h * w];
        second[0] = -1;
        let second: Vec<u8> = second.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let coded = encode_chunk(&second, &[1, h, w], SampleType::I32, &config).unwrap();
        let (_, ranges) = plane_ranges(&coded).unwrap();
        let (offset, len) = ranges[0];
        assert!(!StoredPlane::is_stored(&coded[offset..]));
        let chunk = |first: u32| {
            let mut plane = vec![0_u32; h * w];
            plane[0] = first;
            let plane: Vec<u8> = plane.iter().flat_map(|v| v.to_ne_bytes()).collect();
            let stored = store_plane(&plane, SampleType::U32);
            let mut chunk = header.to_bytes();
            chunk.extend_from_slice(&stored);
            chunk.extend_from_slice(&coded[offset..offset + len]);
            (chunk, stored)
        };

        let (malformed, stored) = chunk(3_000_000_000);
        let corrupt = decode_plane(&header, &stored).unwrap_err();
        for dtype in [SampleType::U32, SampleType::I32] {
            let err = decode_chunk(&malformed, &shape, dtype).unwrap_err();
            assert!(matches!(err, Error::Codestream { .. }), "{dtype:?}: {err}");
            assert_eq!(err.to_string(), corrupt.to_string(), "{dtype:?}");
        }

        let (refused, _) = chunk(7);
        let err = decode_chunk(&refused, &shape, SampleType::U32).unwrap_err();
        assert_eq!(
            err.to_string(),
            "invalid argument: htj2k decode: samples span [-1, 7], which int32 holds but uint32 \
             does not; the array's data_type is too narrow for this chunk, or the chunk is corrupt"
        );
    }

    fn ramp_u16(shape: &[usize]) -> Vec<u8> {
        let n: usize = shape.iter().product();
        (0..n)
            .flat_map(|i| u16::try_from((i * 7) % 4096).expect("< 4096").to_ne_bytes())
            .collect()
    }

    #[test]
    fn chunk_round_trips_u16() {
        let shape = [4, 33, 61];
        let bytes = ramp_u16(&shape);
        let config = Htj2kConfig {
            xy_levels: 3,
            ..Htj2kConfig::default()
        };
        let chunk = encode_chunk(&bytes, &shape, SampleType::U16, &config).unwrap();
        assert!(ChunkHeader::is_container(&chunk));
        // Every plane shrinks, so the chunk keeps the version-1 layout.
        assert_eq!(chunk[4], ndic_codestream::container::VERSION);
        let back = decode_chunk(&chunk, &shape, SampleType::U16).unwrap();
        assert_eq!(back, bytes);
    }

    #[test]
    fn chunk_round_trips_without_index() {
        let shape = [3, 16, 16];
        let bytes = ramp_u16(&shape);
        let config = Htj2kConfig {
            index: false,
            xy_levels: 2,
            ..Htj2kConfig::default()
        };
        let chunk = encode_chunk(&bytes, &shape, SampleType::U16, &config).unwrap();
        let (header, ranges) = plane_ranges(&chunk).unwrap();
        assert!(header.planes.is_none());
        assert_eq!(ranges.len(), 3);
        let back = decode_chunk(&chunk, &shape, SampleType::U16).unwrap();
        assert_eq!(back, bytes);
    }

    /// Hashed noise bytes, which HT coding cannot shrink.
    fn noise_bytes(n: usize) -> Vec<u8> {
        (0..n)
            .map(|i| {
                let mut h = u32::try_from(i + 1).unwrap().wrapping_mul(0x9E37_79B1);
                h ^= h >> 16;
                h = h.wrapping_mul(0x85EB_CA6B);
                h ^= h >> 13;
                h.to_le_bytes()[0]
            })
            .collect()
    }

    #[test]
    fn incompressible_planes_are_stored() {
        let (h, w) = (48, 40);
        for (dtype, index) in [
            (SampleType::U8, true),
            (SampleType::I16, true),
            (SampleType::I16, false),
        ] {
            let size = dtype.size_bytes();
            let plane = h * w * size;
            // Plane 0 is smooth, planes 1 and 2 are noise.
            let mut bytes: Vec<u8> = (0..h * w)
                .flat_map(|i| {
                    let v = u16::try_from(i % 97).unwrap();
                    v.to_ne_bytes().into_iter().take(size)
                })
                .collect();
            bytes.extend(noise_bytes(2 * plane));
            let shape = [3, h, w];
            let config = Htj2kConfig {
                xy_levels: 3,
                index,
                ..Htj2kConfig::default()
            };
            let chunk = encode_chunk(&bytes, &shape, dtype, &config).unwrap();
            assert_eq!(chunk[4], ndic_codestream::container::VERSION_STORED);
            let (header, ranges) = plane_ranges(&chunk).unwrap();
            let stored: Vec<bool> = ranges
                .iter()
                .map(|&(o, _)| StoredPlane::is_stored(&chunk[o..]))
                .collect();
            assert_eq!(stored, [false, true, true], "{dtype:?}");
            assert_eq!(ranges[1].1, StoredPlane::HEADER_LEN + plane);
            if let Some(entries) = &header.planes {
                assert_eq!(entries[2].prefix, [entries[2].len; 4]);
            }
            // The copy fast path and the widening plane decoder agree.
            assert_eq!(decode_chunk(&chunk, &shape, dtype).unwrap(), bytes);
            let (o, l) = ranges[2];
            let samples = decode_plane(&header, &chunk[o..o + l]).unwrap();
            assert_eq!(samples, widen_plane(&bytes[2 * plane..], dtype).unwrap());
            // A version-1 chunk may not hold a stored plane.
            let mut v1 = chunk.clone();
            v1[4] = ndic_codestream::container::VERSION;
            assert!(decode_chunk(&v1, &shape, dtype).is_err());
        }
    }

    #[test]
    fn coding_is_skipped_at_the_size_floor() {
        // What the index can hold is the writer's to say, not this bound's.
        assert!(worth_coding(MAX_INDEXED_PACKETS + 1, true, usize::MAX));
        // At least two bytes a packet with the index, one without, against the raw sample
        // bytes (the stored plane's header is matched by the codestream's `SOC` and `EOC`).
        assert!(!worth_coding(1000, true, 2000));
        assert!(worth_coding(1000, true, 2001));
        assert!(!worth_coding(1000, false, 1000));
        assert!(worth_coding(1000, false, 1001));
        assert!(!worth_coding(usize::MAX, false, usize::MAX));
    }

    #[test]
    fn a_plane_the_index_cannot_hold_is_stored_without_coding() {
        // 4096 x 4096 samples at 1 x 1 precincts and no levels: 16,777,216 packets, past the
        // 16,639,744 the PLT segments of one tile-part hold. The writer turns that stream down
        // before it codes a block, so the chunk stores the plane rather than failing the write.
        // In uint32 the samples are twice the packets' two bytes each, so only the index bound
        // stores it. (Fewer packets can need more segments too, when enough of them take
        // two-byte entries; the writer's unit tests cover that, and the chunk takes the same
        // `None`.)
        let (h, w) = (4096, 4096);
        let shape = [1, h, w];
        let config = Htj2kConfig {
            xy_levels: 0,
            precincts: Some(vec![[1, 1]]),
            ..Htj2kConfig::default()
        };
        let params = config.encode_params().unwrap();
        let packets = packet_count(w, h, 1, &params).unwrap();
        assert!(packets > MAX_INDEXED_PACKETS);
        assert!(worth_coding(packets, true, h * w * 4));

        let bytes: Vec<u8> = (0..h * w)
            .flat_map(|i| u32::try_from(i % 4099).unwrap().to_ne_bytes())
            .collect();
        let samples = widen_plane(&bytes, SampleType::U32).unwrap();
        let plane = CoeffPlane::new(&samples, w, h).unwrap();
        let depth = sample_depth(&samples, false);
        assert_eq!(
            encode_image_if_indexable(&[plane], depth, false, &params).unwrap(),
            None
        );
        let chunk = encode_chunk(&bytes, &shape, SampleType::U32, &config).unwrap();
        assert_eq!(chunk[4], ndic_codestream::container::VERSION_STORED);
        let (header, ranges) = plane_ranges(&chunk).unwrap();
        assert!(header.planes.is_some());
        assert!(StoredPlane::is_stored(&chunk[ranges[0].0..]));
        assert_eq!(
            decode_chunk(&chunk, &shape, SampleType::U32).unwrap(),
            bytes
        );
        // The samples are still checked before the plane is stored: a uint32 sample past the
        // 32-bit datapath would not read back.
        let mut wide = vec![0u8; h * w * 4];
        wide[..4].copy_from_slice(&(1u32 << 31).to_ne_bytes());
        assert!(matches!(
            encode_chunk(&wide, &shape, SampleType::U32, &config),
            Err(Error::InvalidArgument { message }) if message.contains("exceeds the 32-bit HT")
        ));
    }

    #[test]
    fn a_plane_whose_packets_alone_outgrow_it_is_stored_as_coding_would_store_it() {
        // uint8 at 1 x 1 precincts and no levels: one packet a sample, each at least a header
        // byte and a PLT byte, so the codestream is at least twice the plane. Coding it would
        // be discarded; the shortcut stores the same plane without coding it.
        let (h, w) = (40, 48);
        let shape = [2, h, w];
        let mut bytes: Vec<u8> = (0..h * w).map(|i| u8::try_from(i % 251).unwrap()).collect();
        bytes.extend(noise_bytes(h * w));
        let config = Htj2kConfig {
            xy_levels: 0,
            precincts: Some(vec![[1, 1]]),
            ..Htj2kConfig::default()
        };
        let params = config.encode_params().unwrap();
        let stored_len = StoredPlane::stored_len(h * w, 1).unwrap();
        for plane in bytes.chunks(h * w) {
            let samples = widen_plane(plane, SampleType::U8).unwrap();
            let depth = sample_depth(&samples, false);
            let coeffs = CoeffPlane::new(&samples, w, h).unwrap();
            let stream = encode_image_with_depth(&[coeffs], depth, false, &params).unwrap();
            assert!(
                stream.len() >= stored_len,
                "{} < {stored_len}",
                stream.len()
            );
        }

        let chunk = encode_chunk(&bytes, &shape, SampleType::U8, &config).unwrap();
        let (_, ranges) = plane_ranges(&chunk).unwrap();
        assert!(
            ranges
                .iter()
                .all(|&(o, _)| StoredPlane::is_stored(&chunk[o..]))
        );
        assert_eq!(decode_chunk(&chunk, &shape, SampleType::U8).unwrap(), bytes);
        // The bound is a floor, not an estimate: without the index a packet takes one byte, and
        // a uint16 plane of ones, zero after the level shift and every packet empty, still
        // comes out a codestream.
        let flat: Vec<u8> = (0..h * w).flat_map(|_| 1u16.to_ne_bytes()).collect();
        let config = Htj2kConfig {
            index: false,
            ..config
        };
        let chunk = encode_chunk(&flat, &[1, h, w], SampleType::U16, &config).unwrap();
        assert_eq!(chunk[4], ndic_codestream::container::VERSION);
        assert_eq!(
            decode_chunk(&chunk, &[1, h, w], SampleType::U16).unwrap(),
            flat
        );
    }

    #[test]
    fn packets_as_long_as_the_samples_are_stored_without_coding() {
        // The two cases where the packets' floor equals the raw samples: uint8 without the
        // index (one byte a packet) and uint16 with it (two), at one packet a sample. The
        // codestream adds its markers to that floor, so it is never shorter than the stored
        // plane and coding it would be discarded; the shortcut stores the plane uncoded.
        let (h, w) = (24, 40);
        for (dtype, index) in [(SampleType::U8, false), (SampleType::U16, true)] {
            let size = dtype.size_bytes();
            let config = Htj2kConfig {
                xy_levels: 0,
                precincts: Some(vec![[1, 1]]),
                index,
                ..Htj2kConfig::default()
            };
            let params = config.encode_params().unwrap();
            let packets = packet_count(w, h, 1, &params).unwrap();
            assert_eq!(packets * (1 + usize::from(index)), h * w * size);
            assert!(!worth_coding(packets, index, h * w * size), "{dtype:?}");

            // A plane of ones, every packet empty: the shortest codestream these planes have.
            let bytes: Vec<u8> = match dtype {
                SampleType::U8 => vec![1; h * w],
                _ => (0..h * w).flat_map(|_| 1u16.to_ne_bytes()).collect(),
            };
            let samples = widen_plane(&bytes, dtype).unwrap();
            let coeffs = CoeffPlane::new(&samples, w, h).unwrap();
            let depth = sample_depth(&samples, false);
            let stream = encode_image_with_depth(&[coeffs], depth, false, &params).unwrap();
            let stored_len = StoredPlane::stored_len(h * w, size).unwrap();
            assert!(stream.len() >= stored_len, "{dtype:?}: {}", stream.len());

            let chunk = encode_chunk(&bytes, &[1, h, w], dtype, &config).unwrap();
            assert_eq!(chunk[4], ndic_codestream::container::VERSION_STORED);
            assert_eq!(decode_chunk(&chunk, &[1, h, w], dtype).unwrap(), bytes);
        }
    }

    #[test]
    fn a_stored_plane_past_the_ht_datapath_is_refused_as_coding_refuses_it() {
        // A 1 x 2 int32 plane at i32::MAX has 6 packets under 5 levels, 12 bytes with the
        // index, as many as its samples, so it is stored without coding. Coding it would have
        // been refused: its depth puts a subband past the 32-bit datapath, which a
        // reduced-resolution read of the stored plane also needs. The shortcut refuses it too.
        let bytes: Vec<u8> = [i32::MAX; 2].iter().flat_map(|v| v.to_ne_bytes()).collect();
        for precincts in [None, Some(vec![[2, 2]])] {
            let config = Htj2kConfig {
                precincts,
                ..Htj2kConfig::default()
            };
            let params = config.encode_params().unwrap();
            assert!(!worth_coding(
                packet_count(2, 1, 1, &params).unwrap(),
                true,
                8
            ));
            let err = encode_chunk(&bytes, &[1, 1, 2], SampleType::I32, &config).unwrap_err();
            assert!(
                matches!(&err, Error::Unsupported { message }
                    if message == "htj2k plane 0: bit depth exceeds the 32-bit HT datapath \
                                   (K_max > 30)"),
                "{err}"
            );
        }
        // Within the datapath the shortcut still stores, and the stored plane reads back at
        // every resolution.
        let bytes: Vec<u8> = [-5i32, 1 << 20]
            .iter()
            .flat_map(|v| v.to_ne_bytes())
            .collect();
        let config = Htj2kConfig::default();
        let chunk = encode_chunk(&bytes, &[1, 1, 2], SampleType::I32, &config).unwrap();
        let (header, ranges) = plane_ranges(&chunk).unwrap();
        let stored = header.stored_plane(&chunk[ranges[0].0..]).unwrap().unwrap();
        for r in 0..=config.xy_levels {
            stored
                .decode_to_resolution(2, 1, config.xy_levels, r)
                .unwrap();
        }
        assert_eq!(
            decode_chunk(&chunk, &[1, 1, 2], SampleType::I32).unwrap(),
            bytes
        );
    }

    #[test]
    fn stored_planes_range_check_a_mismatched_dtype() {
        // uint8 noise stored, then read as int8: values above 127 must err, not wrap.
        let shape = [1, 32, 32];
        let bytes = noise_bytes(32 * 32);
        let chunk = encode_chunk(&bytes, &shape, SampleType::U8, &Htj2kConfig::default()).unwrap();
        assert_eq!(chunk[4], ndic_codestream::container::VERSION_STORED);
        assert!(decode_chunk(&chunk, &shape, SampleType::I8).is_err());
    }

    #[test]
    fn int32_planes_with_narrow_range_encode() {
        // The post-nd_lift shape: int32 storage, small actual values.
        let shape = [2, 16, 16];
        let values: Vec<i32> = (0..512).map(|i| (i % 61) - 30).collect();
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let chunk = encode_chunk(&bytes, &shape, SampleType::I32, &Htj2kConfig::default()).unwrap();
        let back = decode_chunk(&chunk, &shape, SampleType::I32).unwrap();
        assert_eq!(back, bytes);
    }

    #[test]
    fn full_range_int32_is_refused_with_context() {
        let shape = [1, 4, 4];
        let values: Vec<i32> = (0..16).map(|i| i32::MAX - i).collect();
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let err =
            encode_chunk(&bytes, &shape, SampleType::I32, &Htj2kConfig::default()).unwrap_err();
        assert!(err.to_string().contains("htj2k plane 0"), "{err}");
    }

    #[test]
    fn config_defaults_match_the_series_builder() {
        let config: Htj2kConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(config, Htj2kConfig::default());
        assert_eq!(config.xy_levels, 5);
        assert!(config.reversible && config.index);
        assert_eq!(config.progression, "RPCL");
        // Unknown fields refuse to parse.
        assert!(serde_json::from_str::<Htj2kConfig>(r#"{"tiles": 2}"#).is_err());
        // Lossy configs are well-formed (arrays carrying them stay
        // openable) but encode is honestly refused, not silently lossless.
        let lossy = Htj2kConfig {
            reversible: false,
            ..Htj2kConfig::default()
        };
        assert!(lossy.validate().is_ok());
        let err = encode_chunk(&[0u8; 16], &[4, 4], SampleType::U8, &lossy).unwrap_err();
        assert!(err.to_string().contains("lossy"), "{err}");
    }

    #[test]
    fn precincts_are_omitted_from_metadata_unless_set() {
        // Unset, the configuration serializes to the four members it always had, so metadata
        // written before the member existed is what is still written.
        let default = Htj2kConfig::default();
        assert_eq!(default.precincts, None);
        assert_eq!(
            serde_json::to_string(&default).unwrap(),
            r#"{"xy_levels":5,"reversible":true,"progression":"RPCL","index":true}"#
        );

        // Set, it round-trips as given: lists of `[width, height]`, not expanded.
        let json = r#"{"xy_levels":5,"reversible":true,"progression":"RPCL","index":true,"precincts":[[256,256]]}"#;
        let config: Htj2kConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.precincts, Some(vec![[256, 256]]));
        assert!(config.validate().is_ok());
        assert_eq!(serde_json::to_string(&config).unwrap(), json);
        let config: Htj2kConfig =
            serde_json::from_str(r#"{"xy_levels":1,"precincts":[[8,16],[32,64]]}"#).unwrap();
        assert_eq!(config.precincts, Some(vec![[8, 16], [32, 64]]));

        // An entry is a pair of non-negative integers, and `null` is not a list.
        for bad in [
            r#"{"precincts":null}"#,
            r#"{"precincts":256}"#,
            r#"{"precincts":[256,256]}"#,
            r#"{"precincts":[[256]]}"#,
            r#"{"precincts":[[256,256,256]]}"#,
            r#"{"precincts":[[256.5,256]]}"#,
            r#"{"precincts":[[-256,256]]}"#,
            r#"{"precincts":[["256","256"]]}"#,
        ] {
            assert!(serde_json::from_str::<Htj2kConfig>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn invalid_precincts_are_refused_when_the_configuration_is_validated() {
        let refusal = |xy_levels: u8, precincts: &[[u32; 2]]| {
            let config = Htj2kConfig {
                xy_levels,
                precincts: Some(precincts.to_vec()),
                ..Htj2kConfig::default()
            };
            let message = match config.validate() {
                Err(Error::InvalidArgument { message }) => message,
                other => panic!("{precincts:?}: expected a refusal, got {other:?}"),
            };
            // `encode_chunk` refuses the same configuration with the same message.
            let err = encode_chunk(&[0u8; 16], &[4, 4], SampleType::U8, &config).unwrap_err();
            assert_eq!(err.to_string(), format!("invalid argument: {message}"));
            message
        };
        assert_eq!(
            refusal(5, &[]),
            "htj2k: precincts must not be empty; leave it unset for maximal precincts"
        );
        assert_eq!(
            refusal(5, &[[0, 64]]),
            "htj2k: precincts[0] = [0, 64]: each side must be a power of two from 1 to 32768"
        );
        assert!(refusal(5, &[[64, 64], [64, 100]]).starts_with("htj2k: precincts[1] = [64, 100]"));
        assert!(refusal(5, &[[65536, 65536]]).starts_with("htj2k: precincts[0] = [65536, 65536]"));
        assert!(refusal(5, &[[u32::MAX, 2]]).starts_with("htj2k: precincts[0] = [4294967295, 2]"));
        // A side of 1 above resolution 0, directly and through the repeat rule.
        assert!(
            refusal(5, &[[64, 64], [1, 64]])
                .starts_with("htj2k: precincts[1] = [1, 64] applies to resolution 1:")
        );
        assert!(refusal(5, &[[1, 1]]).starts_with(
            "htj2k: precincts[0] = [1, 1] applies to resolution 1 (the last entry repeats"
        ));
        // More entries than resolutions.
        assert!(refusal(5, &[[64, 64]; 7]).starts_with("htj2k: precincts has 7 entries"));
        assert!(refusal(0, &[[64, 64]; 2]).starts_with("htj2k: precincts has 2 entries"));

        // What is valid: one entry, a full list, a side of 1 when there is one resolution.
        for (xy_levels, precincts) in [
            (5, vec![[256, 256]]),
            (
                5,
                vec![[1, 1], [2, 2], [4, 4], [8, 8], [16, 16], [32768, 32768]],
            ),
            (0, vec![[1, 1]]),
        ] {
            let config = Htj2kConfig {
                xy_levels,
                precincts: Some(precincts),
                ..Htj2kConfig::default()
            };
            assert!(config.validate().is_ok(), "{config:?}");
        }
    }

    #[test]
    fn chunk_with_precincts_round_trips_and_its_prefixes_decode() {
        let shape = [3, 70, 100];
        let bytes = ramp_u16(&shape);
        for index in [true, false] {
            let config = Htj2kConfig {
                xy_levels: 3,
                index,
                precincts: Some(vec![[16, 16], [32, 32]]),
                ..Htj2kConfig::default()
            };
            let chunk = encode_chunk(&bytes, &shape, SampleType::U16, &config).unwrap();
            // Codestreams, not stored planes: a stored plane has no precincts to test.
            assert_eq!(chunk[4], ndic_codestream::container::VERSION);
            assert_eq!(
                decode_chunk(&chunk, &shape, SampleType::U16).unwrap(),
                bytes
            );

            let (header, ranges) = plane_ranges(&chunk).unwrap();
            assert_eq!(header.planes.is_some(), index);
            for (p, &(offset, len)) in ranges.iter().enumerate() {
                let plane = &chunk[offset..offset + len];
                let cs = Codestream::parse(plane).unwrap();
                // The member reached the writer: `COD` declares the sizes, last one repeated.
                assert_eq!(cs.cod.scod & 1, 1, "plane {p}");
                assert_eq!(cs.cod.precincts, [(4, 4), (5, 5), (5, 5), (5, 5)]);
                // Without the index there is no `PLT` to count packets from. With it:
                // resolutions 13x9, 25x18, 50x35, 100x70 in grids 1x1, 1x1, 2x2, 4x3.
                if !index {
                    continue;
                }
                assert_eq!(cs.packet_index().unwrap().len(), 18);

                // Each `prefix[r]` of the plane's index entry decodes resolution `r`.
                let entry = &header.planes.as_ref().unwrap()[p];
                assert_eq!(entry.prefix.len(), 4);
                for (r, &prefix) in (0u8..).zip(&entry.prefix) {
                    let full = cs.decode_to_resolution(r).unwrap();
                    let partial = Codestream::parse_prefix(&plane[..prefix as usize])
                        .unwrap()
                        .decode_to_resolution(r)
                        .unwrap();
                    assert_eq!(partial.comps, full.comps, "plane {p} resolution {r}");
                }
            }
        }

        // Without the member the same chunk has one packet per resolution.
        let config = Htj2kConfig {
            xy_levels: 3,
            ..Htj2kConfig::default()
        };
        let chunk = encode_chunk(&bytes, &shape, SampleType::U16, &config).unwrap();
        let (_, ranges) = plane_ranges(&chunk).unwrap();
        let (offset, len) = ranges[0];
        let cs = Codestream::parse(&chunk[offset..offset + len]).unwrap();
        assert_eq!(cs.cod.scod & 1, 0);
        assert_eq!(cs.packet_index().unwrap().len(), 4);
    }
}
