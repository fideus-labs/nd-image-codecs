//! The `nd_lift` chunk transform core: element bytes ⇄ coefficient-plane
//! bytes.
//!
//! Feature-free on purpose: the `zarrs` codec (`lift_codec`) and the WASM
//! (TypeScript) binding both call these functions, so every ecosystem
//! produces byte-identical coefficient planes. Elements and coefficients are
//! little-endian, C order — the same convention as [`crate::htj2k`].
//!
//! On encode the chunk is widened into its coefficient plane (`int32` for
//! input data types of at most 32 bits, `int64` for 64-bit input) and
//! decorrelated by [`ndic_lift::forward`]; decode runs the inverse transform
//! and narrows back, refusing coefficients outside the element type's range.

use ndic_core::{Error, Result};
use ndic_lift::{NdLiftConfig, PlaneSample};

/// Element data types the `nd_lift` codec transforms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiftDtype {
    /// `uint8` → `int32` plane.
    U8,
    /// `int8` → `int32` plane.
    I8,
    /// `uint16` → `int32` plane.
    U16,
    /// `int16` → `int32` plane.
    I16,
    /// `uint32` → `int32` plane (values above `i32::MAX` are refused).
    U32,
    /// `int32` → `int32` plane (identity width).
    I32,
    /// `uint64` → `int64` plane (values above `i64::MAX` are refused).
    U64,
    /// `int64` → `int64` plane (identity width).
    I64,
}

impl LiftDtype {
    /// Parse a Zarr v3 data type name or a NumPy-style descr code.
    pub fn from_zarr_name(name: &str) -> Option<Self> {
        Some(match name {
            "uint8" | "|u1" | "u1" => Self::U8,
            "int8" | "|i1" | "i1" => Self::I8,
            "uint16" | "<u2" | "u2" => Self::U16,
            "int16" | "<i2" | "i2" => Self::I16,
            "uint32" | "<u4" | "u4" => Self::U32,
            "int32" | "<i4" | "i4" => Self::I32,
            "uint64" | "<u8" | "u8" => Self::U64,
            "int64" | "<i8" | "i8" => Self::I64,
            _ => return None,
        })
    }

    /// The element size in bytes.
    pub fn size_bytes(self) -> usize {
        match self {
            Self::U8 | Self::I8 => 1,
            Self::U16 | Self::I16 => 2,
            Self::U32 | Self::I32 => 4,
            Self::U64 | Self::I64 => 8,
        }
    }

    /// The widened coefficient's size in bytes (`int32` or `int64`).
    pub fn plane_size_bytes(self) -> usize {
        match self {
            Self::U64 | Self::I64 => 8,
            _ => 4,
        }
    }
}

/// Conversion between a little-endian element type and its widened
/// coefficient plane.
///
/// The only value checks that exist — `u32`/`u64` widening into the signed
/// plane, and every narrow on decode — run as min/max reductions before a
/// bulk cast, never as a branch per element.
trait PlaneConvert<P>: Sized {
    /// Read little-endian samples from `bytes`, widened into the plane.
    ///
    /// # Errors
    /// [`Error::InvalidArgument`] when a sample does not fit the plane
    /// (unsigned input at or above the plane's sign bit) — the
    /// overflow-budget refusal.
    fn widen_le(bytes: &[u8]) -> Result<Vec<P>>;

    /// Narrow the plane back to samples, as little-endian bytes.
    ///
    /// # Errors
    /// [`Error::InvalidArgument`] when a coefficient is outside the element
    /// type's range (a data type too narrow for the chunk, or a corrupt chunk).
    fn narrow_le(plane: &[P]) -> Result<Vec<u8>>;
}

/// The narrowing refusal: the range the values span, the data type to declare instead (see
/// [`holding_dtype`]), and the data type the array declares.
///
/// The declared data type comes first among the causes because it is the likely one. A level
/// built from the reduced resolutions of an `htj2k` chunk holds 5/3 low-pass values, which fall
/// below zero where the samples approach it, so an unsigned type inherited from the base array
/// cannot hold them. The chunk is then intact and the metadata is what needs to change.
fn narrow_error(lo: i128, hi: i128, dtype: &str) -> Error {
    Error::InvalidArgument {
        message: format!(
            "nd_lift decode: coefficients span [{lo}, {hi}], which {} holds but {dtype} does \
             not; the array's data_type is too narrow for this chunk, or the chunk is corrupt",
            holding_dtype(lo, hi, dtype)
        ),
    }
}

/// The Zarr name of the data type to declare instead of `declared` for values spanning
/// `[lo, hi]`: the smallest integer type that holds the span, is at least as wide as `declared`,
/// and is signed when `declared` is or `lo` is negative.
///
/// The smallest type that holds the span alone can be narrower than `declared` or of the other
/// sign (`[-5, 10]` under `uint16` would be `int8`), and another chunk can then need `declared`
/// back, so two refusals name each other. A type no narrower than the declared one, and signed
/// if it is, is never named twice, so following the refusals ends.
///
/// The type reads the same plane as `declared`. For a type of at most 32 bits the plane is
/// `int32`, whose span a type of at most 32 bits holds; of the 64-bit types, which read an
/// `int64` plane, only `uint64` refuses one (a negative value), and `int64` is named.
pub(crate) fn holding_dtype(lo: i128, hi: i128, declared: &str) -> &'static str {
    let bits = |v: i128| i128::BITS - v.leading_zeros();
    let at_least = match declared.trim_start_matches('u') {
        "int8" => 8,
        "int16" => 16,
        "int32" => 32,
        _ => 64,
    };
    let (need, names) = if lo < 0 || !declared.starts_with('u') {
        // Two's complement reaches one further down than up, hence `-lo - 1`. The sign takes
        // one more bit.
        let magnitude = hi.max(-lo - 1);
        (bits(magnitude) + 1, ["int8", "int16", "int32", "int64"])
    } else {
        (bits(hi), ["uint8", "uint16", "uint32", "uint64"])
    };
    names[match need.max(at_least) {
        0..=8 => 0,
        9..=16 => 1,
        17..=32 => 2,
        _ => 3,
    }]
}

/// Little-endian byte I/O for the plane types (`to_le_bytes` widths differ,
/// so the generic code goes through this trait).
trait PlaneLe: Copy {
    /// Emit a plane slice as little-endian bytes.
    fn plane_bytes_le(plane: &[Self]) -> Vec<u8>;
    /// Read one value from a little-endian slice of the type's width.
    fn from_le_slice(bytes: &[u8]) -> Self;
}

macro_rules! plane_le {
    ($p:ty) => {
        impl PlaneLe for $p {
            fn plane_bytes_le(plane: &[Self]) -> Vec<u8> {
                // A `flat_map` over fixed-size arrays is `TrustedLen`, so `collect` sizes the
                // buffer once and the loop carries no per-element capacity checks.
                plane.iter().flat_map(|v| v.to_le_bytes()).collect()
            }
            fn from_le_slice(bytes: &[u8]) -> Self {
                Self::from_le_bytes(bytes.try_into().unwrap())
            }
        }
    };
}
plane_le!(i32);
plane_le!(i64);

/// Element types strictly narrower than the plane: widening cannot fail;
/// narrowing range-checks via one min/max scan, then bulk-casts.
macro_rules! plane_convert_narrower {
    ($in:ty => $p:ty, $name:literal) => {
        impl PlaneConvert<$p> for $in {
            fn widen_le(bytes: &[u8]) -> Result<Vec<$p>> {
                Ok(bytes
                    .chunks_exact(size_of::<$in>())
                    .map(|c| <$p>::from(<$in>::from_le_bytes(c.try_into().unwrap())))
                    .collect())
            }
            fn narrow_le(plane: &[$p]) -> Result<Vec<u8>> {
                const LO: $p = <$in>::MIN as $p;
                const HI: $p = <$in>::MAX as $p;
                let lo = plane.iter().copied().min().unwrap_or(LO);
                let hi = plane.iter().copied().max().unwrap_or(HI);
                if lo < LO || hi > HI {
                    return Err(narrow_error(lo.into(), hi.into(), $name));
                }
                // Range-checked above, so the truncating cast is exact.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let out = plane
                    .iter()
                    .flat_map(|&v| (v as $in).to_le_bytes())
                    .collect();
                Ok(out)
            }
        }
    };
}

/// The identity pairs (`i32 → i32`, `i64 → i64`).
macro_rules! plane_convert_identity {
    ($t:ty) => {
        impl PlaneConvert<$t> for $t {
            fn widen_le(bytes: &[u8]) -> Result<Vec<$t>> {
                Ok(bytes
                    .chunks_exact(size_of::<$t>())
                    .map(|c| <$t>::from_le_bytes(c.try_into().unwrap()))
                    .collect())
            }
            fn narrow_le(plane: &[$t]) -> Result<Vec<u8>> {
                Ok(<$t>::plane_bytes_le(plane))
            }
        }
    };
}

/// Unsigned element types as wide as the plane (`u32 → i32`, `u64 → i64`):
/// both directions range-check via one min/max scan, then bulk-cast.
macro_rules! plane_convert_unsigned_full_width {
    ($in:ty => $p:ty, $name:literal) => {
        impl PlaneConvert<$p> for $in {
            fn widen_le(bytes: &[u8]) -> Result<Vec<$p>> {
                #[allow(clippy::cast_sign_loss)]
                const PLANE_MAX: $in = <$p>::MAX as $in;
                let decode = |c: &[u8]| <$in>::from_le_bytes(c.try_into().unwrap());
                let max = bytes
                    .chunks_exact(size_of::<$in>())
                    .map(decode)
                    .max()
                    .unwrap_or(0);
                if max > PLANE_MAX {
                    return Err(Error::InvalidArgument {
                        message: format!(
                            "nd_lift overflow budget: input value {max} does not fit the widened \
                             {} coefficient plane",
                            stringify!($p),
                        ),
                    });
                }
                // Range-checked above, so the wrapping cast is exact.
                #[allow(clippy::cast_possible_wrap)]
                let out = bytes
                    .chunks_exact(size_of::<$in>())
                    .map(|c| decode(c) as $p)
                    .collect();
                Ok(out)
            }
            fn narrow_le(plane: &[$p]) -> Result<Vec<u8>> {
                let lo = plane.iter().copied().min().unwrap_or(0);
                if lo < 0 {
                    let hi = plane.iter().copied().max().unwrap_or(0);
                    return Err(narrow_error(lo.into(), hi.into(), $name));
                }
                // Non-negative per the check above, so the cast is exact.
                #[allow(clippy::cast_sign_loss)]
                let out = plane
                    .iter()
                    .flat_map(|&v| (v as $in).to_le_bytes())
                    .collect();
                Ok(out)
            }
        }
    };
}

plane_convert_identity!(i32);
plane_convert_identity!(i64);
plane_convert_narrower!(u8 => i32, "uint8");
plane_convert_narrower!(i8 => i32, "int8");
plane_convert_narrower!(u16 => i32, "uint16");
plane_convert_narrower!(i16 => i32, "int16");
plane_convert_unsigned_full_width!(u32 => i32, "uint32");
plane_convert_unsigned_full_width!(u64 => i64, "uint64");

/// Widen `bytes` as `In` elements to the plane type `P`, transform, and emit
/// the plane's little-endian bytes (or the reverse).
fn transform_bytes<In, P>(
    bytes: &[u8],
    shape: &[usize],
    config: &NdLiftConfig,
    forward: bool,
) -> Result<Vec<u8>>
where
    In: PlaneConvert<P>,
    P: PlaneSample + PlaneLe,
{
    config.validate(shape.len())?;
    let n = shape
        .iter()
        .try_fold(1usize, |acc, &d| acc.checked_mul(d))
        .and_then(|n| n.checked_mul(size_of::<P>()).map(|_| n))
        .ok_or_else(|| Error::InvalidArgument {
            message: format!("nd_lift: chunk shape {shape:?} overflows usize"),
        })?;
    if forward {
        if bytes.len() != n * size_of::<In>() {
            return Err(Error::InvalidArgument {
                message: format!(
                    "nd_lift encode: got {} bytes for {n} elements of {} bytes",
                    bytes.len(),
                    size_of::<In>()
                ),
            });
        }
        let mut plane = In::widen_le(bytes)?;
        ndic_lift::forward(&mut plane, shape, &config.transforms)?;
        Ok(P::plane_bytes_le(&plane))
    } else {
        if bytes.len() != n * size_of::<P>() {
            return Err(Error::InvalidArgument {
                message: format!(
                    "nd_lift decode: got {} bytes for {n} coefficients of {} bytes",
                    bytes.len(),
                    size_of::<P>()
                ),
            });
        }
        // 1.98's `chunks_exact_to_as_chunks` fires here and suggests
        // `as_chunks::<size_of::<P>()>()`, which does not compile: a const
        // generic argument may not depend on a generic type parameter without
        // `generic_const_exprs`, still unstable. The lint does not model that,
        // so this one call site opts out.
        #[allow(clippy::chunks_exact_to_as_chunks)]
        let mut plane: Vec<P> = bytes
            .chunks_exact(size_of::<P>())
            .map(|c| P::from_le_slice(c))
            .collect();
        ndic_lift::inverse(&mut plane, shape, &config.transforms)?;
        In::narrow_le(&plane)
    }
}

fn run(
    bytes: &[u8],
    shape: &[usize],
    dtype: LiftDtype,
    config: &NdLiftConfig,
    forward: bool,
) -> Result<Vec<u8>> {
    match dtype {
        LiftDtype::U8 => transform_bytes::<u8, i32>(bytes, shape, config, forward),
        LiftDtype::I8 => transform_bytes::<i8, i32>(bytes, shape, config, forward),
        LiftDtype::U16 => transform_bytes::<u16, i32>(bytes, shape, config, forward),
        LiftDtype::I16 => transform_bytes::<i16, i32>(bytes, shape, config, forward),
        LiftDtype::U32 => transform_bytes::<u32, i32>(bytes, shape, config, forward),
        LiftDtype::I32 => transform_bytes::<i32, i32>(bytes, shape, config, forward),
        LiftDtype::U64 => transform_bytes::<u64, i64>(bytes, shape, config, forward),
        LiftDtype::I64 => transform_bytes::<i64, i64>(bytes, shape, config, forward),
    }
}

/// Encodes a chunk (little-endian `dtype` elements, C order) into its
/// widened, decorrelated coefficient plane (little-endian `int32` or
/// `int64`).
///
/// # Errors
/// [`Error::InvalidArgument`] for a byte/shape mismatch, an invalid
/// configuration, or input exceeding the overflow budget;
/// [`Error::Unsupported`] for an unimplemented configuration version.
pub fn forward_chunk(
    bytes: &[u8],
    shape: &[usize],
    dtype: LiftDtype,
    config: &NdLiftConfig,
) -> Result<Vec<u8>> {
    run(bytes, shape, dtype, config, true)
}

/// Decodes a coefficient plane back to little-endian `dtype` elements in C
/// order, undoing [`forward_chunk`] exactly.
///
/// # Errors
/// [`Error::InvalidArgument`] for a byte/shape mismatch, an invalid
/// configuration, or coefficients that do not narrow back to `dtype`;
/// [`Error::Unsupported`] for an unimplemented configuration version.
pub fn inverse_chunk(
    bytes: &[u8],
    shape: &[usize],
    dtype: LiftDtype,
    config: &NdLiftConfig,
) -> Result<Vec<u8>> {
    run(bytes, shape, dtype, config, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ndic_lift::{AxisTransform, LiftKind};

    fn config() -> NdLiftConfig {
        NdLiftConfig::new(vec![AxisTransform {
            axis: "z".into(),
            dimension: 0,
            kind: LiftKind::Lift53,
            levels: 1,
            group: 0,
        }])
    }

    #[test]
    fn round_trips_u16() {
        let shape = [4, 3, 3];
        let values: Vec<u16> = (0..36).map(|i| (i * 7) % 4096).collect();
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let plane = forward_chunk(&bytes, &shape, LiftDtype::U16, &config()).unwrap();
        assert_eq!(plane.len(), 36 * 4, "u16 widens to an int32 plane");
        let back = inverse_chunk(&plane, &shape, LiftDtype::U16, &config()).unwrap();
        assert_eq!(back, bytes);
    }

    #[test]
    fn round_trips_u64_in_the_i64_plane() {
        let shape = [4, 2, 2];
        let values: Vec<u64> = (0..16u64).map(|i| i * 3_000_000_000).collect();
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let plane = forward_chunk(&bytes, &shape, LiftDtype::U64, &config()).unwrap();
        assert_eq!(plane.len(), 16 * 8);
        let back = inverse_chunk(&plane, &shape, LiftDtype::U64, &config()).unwrap();
        assert_eq!(back, bytes);
    }

    #[test]
    fn refuses_unsigned_input_beyond_the_plane() {
        let bytes = u32::MAX.to_le_bytes();
        let err = forward_chunk(&bytes, &[1], LiftDtype::U32, &NdLiftConfig::new(Vec::new()))
            .expect_err("u32::MAX does not fit an int32 plane");
        assert!(err.to_string().contains("overflow budget"), "{err}");
    }

    #[test]
    fn refuses_coefficients_that_do_not_narrow() {
        let plane = 70_000i32.to_le_bytes();
        let err = inverse_chunk(&plane, &[1], LiftDtype::U16, &NdLiftConfig::new(Vec::new()))
            .expect_err("70000 does not narrow back to uint16");
        assert!(
            err.to_string()
                .contains("coefficients span [70000, 70000], which uint32 holds but uint16 does"),
            "{err}"
        );
    }

    /// The whole text, which the Python port raises too (`test_nd_lift.py` pins the same string).
    #[test]
    fn the_refusal_names_the_span_and_the_data_type_that_holds_it() {
        let values = [-279i32, 0, 91, 2907];
        let plane: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let identity = NdLiftConfig::new(Vec::new());
        let err = inverse_chunk(&plane, &[4], LiftDtype::U16, &identity)
            .expect_err("uint16 does not hold -279");
        let Error::InvalidArgument { message } = err else {
            panic!("unexpected error: {err}");
        };
        assert_eq!(
            message,
            "nd_lift decode: coefficients span [-279, 2907], which int16 holds but uint16 does \
             not; the array's data_type is too narrow for this chunk, or the chunk is corrupt"
        );
        // The data type the message names decodes the same plane.
        let back = inverse_chunk(&plane, &[4], LiftDtype::I16, &identity).unwrap();
        let expect: Vec<u8> = [-279i16, 0, 91, 2907]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        assert_eq!(back, expect);
    }

    /// Every narrowing data type names itself by its Zarr name, each through its own macro
    /// instantiation, so each is checked once. The `i32` plane rows match the Python port's
    /// `test_decode_refusal_for_each_kind_of_data_type`.
    #[test]
    fn the_refusal_names_every_narrowing_data_type() {
        let identity = NdLiftConfig::new(Vec::new());
        let i32_plane =
            |values: &[i32]| -> Vec<u8> { values.iter().flat_map(|v| v.to_le_bytes()).collect() };
        for (dtype, plane, expected) in [
            (
                LiftDtype::U8,
                i32_plane(&[-1, 3]),
                "span [-1, 3], which int8 holds but uint8 does not",
            ),
            (
                LiftDtype::I8,
                i32_plane(&[0, 200]),
                "span [0, 200], which int16 holds but int8 does not",
            ),
            (
                LiftDtype::U16,
                i32_plane(&[1, 70_000]),
                "span [1, 70000], which uint32 holds but uint16 does not",
            ),
            (
                LiftDtype::I16,
                i32_plane(&[-40_000, 0]),
                "span [-40000, 0], which int32 holds but int16 does not",
            ),
            // The unsigned types as wide as their plane refuse only negative coefficients, and
            // the type named is the signed one of the same width.
            (
                LiftDtype::U32,
                i32_plane(&[-5, 10]),
                "span [-5, 10], which int32 holds but uint32 does not",
            ),
            (
                LiftDtype::U64,
                [-5i64, 10].iter().flat_map(|v| v.to_le_bytes()).collect(),
                "span [-5, 10], which int64 holds but uint64 does not",
            ),
        ] {
            let err = inverse_chunk(&plane, &[2], dtype, &identity).unwrap_err();
            assert!(err.to_string().contains(expected), "{dtype:?}: {err}");
        }
    }

    /// `uint8` adds nothing to the span, so these rows are the span's own smallest type.
    #[test]
    fn holding_dtype_is_the_smallest_that_contains_the_range() {
        let (i32_min, i32_max) = (i128::from(i32::MIN), i128::from(i32::MAX));
        let u32_max = i128::from(u32::MAX);
        for (lo, hi, name) in [
            (0, 0, "uint8"),
            (0, 255, "uint8"),
            (0, 256, "uint16"),
            (0, 65_535, "uint16"),
            (1, 70_000, "uint32"),
            (0, u32_max, "uint32"),
            (0, u32_max + 1, "uint64"),
            (0, i128::from(i64::MAX), "uint64"),
            (-1, -1, "int8"),
            (-128, 127, "int8"),
            (-129, 0, "int16"),
            (-1, 128, "int16"),
            (-279, 2907, "int16"),
            (-32_768, 32_767, "int16"),
            (-32_769, 0, "int32"),
            (-1, 32_768, "int32"),
            (i32_min, i32_max, "int32"),
            (i32_min - 1, 0, "int64"),
            (-1, i32_max + 1, "int64"),
            (i128::from(i64::MIN), i128::from(i64::MAX), "int64"),
        ] {
            assert_eq!(holding_dtype(lo, hi, "uint8"), name, "[{lo}, {hi}]");
        }
    }

    /// The type named is no narrower than the declared one and signed if it is, so a refusal
    /// never names a type whose own refusal would name the declared one back. The Python port's
    /// `test_holding_dtype_is_no_narrower_than_the_declared_type` has the same rows.
    #[test]
    fn holding_dtype_is_no_narrower_than_the_declared_type() {
        for (lo, hi, declared, name) in [
            (-279, 2907, "uint16", "int16"),
            (-5, 10, "uint16", "int16"),
            (0, 2907, "int8", "int16"),
            (0, 200, "int8", "int16"),
            (0, 40_000, "int16", "int32"),
            (-40_000, 9, "uint16", "int32"),
            (-5, 10, "uint32", "int32"),
            (-5, 10, "uint64", "int64"),
            (0, 300, "uint8", "uint16"),
            (0, 70_000, "uint16", "uint32"),
        ] {
            assert_eq!(
                holding_dtype(lo, hi, declared),
                name,
                "[{lo}, {hi}] under {declared}"
            );
        }
    }

    /// A reduced-resolution level derived from an nd-lift-ht chunk of unsigned samples.
    ///
    /// Each coefficient plane is reduced by one resolution and coded again as a plane of the
    /// smaller level's chunk. The 5/3 low-pass is not bounded by its input's range, so the level
    /// holds negative values although the base array is `uint16`. Declaring the level `uint16`
    /// refuses to decode. A signed data type decodes it, from the same stored bytes.
    #[test]
    fn a_derived_level_needs_a_signed_data_type() {
        use crate::htj2k::{Htj2kConfig, decode_chunk, encode_chunk, plane_ranges};
        use ndic_codestream::reader::Codestream;
        use ndic_core::SampleType;

        // Bright columns four samples apart on a zero background, drifting a little along z:
        // the low-pass undershoots zero half way between the columns.
        let (depth, height, width) = (4usize, 32usize, 32usize);
        let samples: Vec<u16> = (0..depth * height * width)
            .map(|i| {
                let (z, x) = (i / (height * width), i % width);
                if x % 4 == 0 {
                    2500 + 3 * u16::try_from(z).unwrap()
                } else {
                    0
                }
            })
            .collect();
        let bytes: Vec<u8> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
        let lift = config();
        let base_shape = [depth, height, width];
        let plane = forward_chunk(&bytes, &base_shape, LiftDtype::U16, &lift).unwrap();
        let levels = |xy_levels| Htj2kConfig {
            xy_levels,
            ..Htj2kConfig::default()
        };
        let base = encode_chunk(&plane, &base_shape, SampleType::I32, &levels(2)).unwrap();

        let shape = [depth, height / 2, width / 2];
        let (_, ranges) = plane_ranges(&base).unwrap();
        let mut reduced = Vec::new();
        for (offset, len) in ranges {
            let decoded = Codestream::parse(&base[offset..offset + len])
                .unwrap()
                .decode_to_resolution(1)
                .unwrap();
            assert_eq!((decoded.height, decoded.width), (shape[1], shape[2]));
            reduced.extend(decoded.comps[0].iter().flat_map(|v| v.to_le_bytes()));
        }
        let derived = encode_chunk(&reduced, &shape, SampleType::I32, &levels(1)).unwrap();

        // Reading the level: `htj2k` hands `nd_lift` the int32 plane whatever the array declares.
        let coeffs = decode_chunk(&derived, &shape, SampleType::I32).unwrap();
        let err = inverse_chunk(&coeffs, &shape, LiftDtype::U16, &lift)
            .expect_err("the level holds values below zero");
        assert!(
            err.to_string()
                .contains("which int16 holds but uint16 does not"),
            "{err}"
        );
        let as_i16: Vec<i32> = inverse_chunk(&coeffs, &shape, LiftDtype::I16, &lift)
            .unwrap()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| i32::from(i16::from_le_bytes(c)))
            .collect();
        let as_i32: Vec<i32> = inverse_chunk(&coeffs, &shape, LiftDtype::I32, &lift)
            .unwrap()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| i32::from_le_bytes(c))
            .collect();
        assert_eq!(
            as_i16, as_i32,
            "the data type selects only the narrowing target"
        );
        assert!(as_i32.iter().any(|&v| v < 0));
    }
}
