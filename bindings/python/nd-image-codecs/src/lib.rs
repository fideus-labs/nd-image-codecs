//! `_nd_image_codecs` — the native extension module behind the `nd-image-codecs`
//! Python package.
//!
//! Built with [maturin](https://www.maturin.rs/) against the stable
//! `abi3-py311` ABI. The Python-side codec classes and the pure-Python
//! `codec_series` builder live in `python/nd_image_codecs/`; the `htj2k`
//! zarr codec (`zarr_codec.Htj2kCodec`) calls the chunk functions exported
//! here, which wrap the same feature-free core (`ndic_zarr::htj2k`) as the
//! Rust `zarrs` codec and the WASM binding — every ecosystem produces
//! byte-identical chunks.

use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyBytes};

use ndic_core::SampleType;
use ndic_zarr::htj2k::{Htj2kConfig, decode_chunk, encode_chunk};
use ndic_zfp::{NdZfpConfig, ZfpDtype};

/// Version string reported by `nd_image_codecs.__version__`.
#[pyfunction]
fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn sample_type(dtype: &str) -> PyResult<SampleType> {
    match dtype {
        "uint8" | "|u1" | "u1" => Ok(SampleType::U8),
        "int8" | "|i1" | "i1" => Ok(SampleType::I8),
        "uint16" | "<u2" | "u2" => Ok(SampleType::U16),
        "int16" | "<i2" | "i2" => Ok(SampleType::I16),
        "uint32" | "<u4" | "u4" => Ok(SampleType::U32),
        "int32" | "<i4" | "i4" => Ok(SampleType::I32),
        other => Err(PyValueError::new_err(format!(
            "htj2k has no integer path for dtype {other:?}"
        ))),
    }
}

/// One side of a `precincts` pair: an integer that is not a `bool`.
///
/// `bool` is an `int` in Python, and pyo3 extracts `True` as 1, which is a valid side at
/// resolution 0. The codec classes and the builder refuse a boolean side in Python; this refuses
/// it here too, with the `TypeError` pyo3 gives any other side that is not an integer.
///
/// The boolean scalar of `numpy` (`numpy.bool`, or `numpy.bool_` before `numpy` 2) is refused
/// the same way. It is no `bool` subclass, and before `numpy` 2.3 it converts to an integer with
/// only a warning, so the integer extraction alone would take `np.True_` as 1 there.
struct PrecinctSide(u32);

/// Whether `side` is the boolean scalar of `numpy`, told by its type's module and name so that
/// the binding needs no `numpy` import.
fn is_numpy_bool(side: &Bound<'_, PyAny>) -> bool {
    let ty = side.get_type();
    ty.module()
        .is_ok_and(|m| m.to_str().is_ok_and(|m| m == "numpy"))
        && ty
            .name()
            .is_ok_and(|n| n.to_str().is_ok_and(|n| matches!(n, "bool" | "bool_")))
}

impl<'py> FromPyObject<'py> for PrecinctSide {
    fn extract_bound(side: &Bound<'py, PyAny>) -> PyResult<Self> {
        if side.is_instance_of::<PyBool>() || is_numpy_bool(side) {
            return Err(PyTypeError::new_err(
                "a precinct side must be an integer, not a bool",
            ));
        }
        side.extract().map(Self)
    }
}

/// Encodes a chunk (native-endian elements, C order, trailing dims `(y, x)`)
/// into the `htj2k` container `[header | plane index | codestreams…]`.
///
/// `precincts` is the codec's member of that name: `[width, height]` pairs,
/// coarsest resolution first, the last one repeated. `None` is maximal
/// precincts.
#[pyfunction]
#[pyo3(signature = (chunk, shape, dtype, *, xy_levels=5, reversible=true, progression="RPCL", index=true, precincts=None))]
#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
// `Vec<usize>`: pyo3 extracts owned collections from Python lists.
#[allow(clippy::needless_pass_by_value)]
fn htj2k_encode<'py>(
    py: Python<'py>,
    chunk: &[u8],
    shape: Vec<usize>,
    dtype: &str,
    xy_levels: u8,
    reversible: bool,
    progression: &str,
    index: bool,
    // An array, not a tuple: pyo3 extracts an array from any sequence of two, so the
    // lists a JSON configuration holds and the tuples the codec class stores both arrive.
    precincts: Option<Vec<[PrecinctSide; 2]>>,
) -> PyResult<Bound<'py, PyBytes>> {
    let config = Htj2kConfig {
        xy_levels,
        reversible,
        progression: progression.to_owned(),
        index,
        precincts: precincts.map(|pairs| pairs.into_iter().map(|[w, h]| [w.0, h.0]).collect()),
    };
    let sample_type = sample_type(dtype)?;
    // Release the GIL for the CPU-bound encode: the zarr codec calls this
    // via `asyncio.to_thread`, and holding the GIL there would serialize
    // every worker thread.
    let out = py
        .allow_threads(|| encode_chunk(chunk, &shape, sample_type, &config))
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    Ok(PyBytes::new(py, &out))
}

/// Decodes an `htj2k` chunk back to native-endian elements in C order.
#[pyfunction]
// `Vec<usize>`: pyo3 extracts owned collections from Python lists.
#[allow(clippy::needless_pass_by_value)]
fn htj2k_decode<'py>(
    py: Python<'py>,
    chunk: &[u8],
    shape: Vec<usize>,
    dtype: &str,
) -> PyResult<Bound<'py, PyBytes>> {
    let sample_type = sample_type(dtype)?;
    // See `htj2k_encode`: GIL released for the CPU-bound decode.
    let out = py
        .allow_threads(|| decode_chunk(chunk, &shape, sample_type))
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    Ok(PyBytes::new(py, &out))
}

fn zfp_dtype(dtype: &str) -> PyResult<ZfpDtype> {
    ZfpDtype::from_zarr_name(dtype)
        .ok_or_else(|| PyValueError::new_err(format!("zfp has no path for dtype {dtype:?}")))
}

fn zfp_config(
    mode: &str,
    rate: Option<f64>,
    tolerance: Option<f64>,
    precision: Option<u32>,
    dims: Option<u8>,
) -> NdZfpConfig {
    NdZfpConfig {
        mode: mode.to_owned(),
        rate,
        tolerance,
        precision,
        dims,
    }
}

/// Encodes a chunk (native-endian elements, C order) into a `zfp` ZFP
/// stream (full ZFP header + payload). Without `dims` the chunk shape maps
/// directly onto the 1-4D field (the registered `zfp` semantics); `dims`
/// selects the legacy `nd_zfp` squeeze-and-pad mapping.
#[pyfunction]
#[pyo3(signature = (chunk, shape, dtype, *, mode="reversible", rate=None, tolerance=None, precision=None, dims=None))]
#[allow(clippy::too_many_arguments)]
// `Vec<usize>`: pyo3 extracts owned collections from Python lists.
#[allow(clippy::needless_pass_by_value)]
fn nd_zfp_encode<'py>(
    py: Python<'py>,
    chunk: &[u8],
    shape: Vec<usize>,
    dtype: &str,
    mode: &str,
    rate: Option<f64>,
    tolerance: Option<f64>,
    precision: Option<u32>,
    dims: Option<u8>,
) -> PyResult<Bound<'py, PyBytes>> {
    let config = zfp_config(mode, rate, tolerance, precision, dims);
    let dtype = zfp_dtype(dtype)?;
    // See `htj2k_encode`: GIL released for the CPU-bound encode.
    let out = py
        .allow_threads(|| ndic_zfp::encode_chunk(chunk, &shape, dtype, &config))
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    Ok(PyBytes::new(py, &out))
}

/// Decodes a `zfp` chunk back to native-endian elements in C order.
/// The stream's header must match the configuration.
#[pyfunction]
#[pyo3(signature = (chunk, shape, dtype, *, mode="reversible", rate=None, tolerance=None, precision=None, dims=None))]
#[allow(clippy::too_many_arguments)]
// `Vec<usize>`: pyo3 extracts owned collections from Python lists.
#[allow(clippy::needless_pass_by_value)]
fn nd_zfp_decode<'py>(
    py: Python<'py>,
    chunk: &[u8],
    shape: Vec<usize>,
    dtype: &str,
    mode: &str,
    rate: Option<f64>,
    tolerance: Option<f64>,
    precision: Option<u32>,
    dims: Option<u8>,
) -> PyResult<Bound<'py, PyBytes>> {
    let config = zfp_config(mode, rate, tolerance, precision, dims);
    let dtype = zfp_dtype(dtype)?;
    // See `htj2k_encode`: GIL released for the CPU-bound decode.
    let out = py
        .allow_threads(|| ndic_zfp::decode_chunk(chunk, &shape, dtype, &config))
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    Ok(PyBytes::new(py, &out))
}

/// The native module. Registered as `nd_image_codecs._nd_image_codecs`.
#[pymodule]
// The function carries the Python module's name, underscore and all, and its one use is in
// the code `#[pymodule]` generates.
#[allow(clippy::used_underscore_items)]
fn _nd_image_codecs(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(version, m)?)?;
    m.add_function(wrap_pyfunction!(htj2k_encode, m)?)?;
    m.add_function(wrap_pyfunction!(htj2k_decode, m)?)?;
    m.add_function(wrap_pyfunction!(nd_zfp_encode, m)?)?;
    m.add_function(wrap_pyfunction!(nd_zfp_decode, m)?)?;
    Ok(())
}
