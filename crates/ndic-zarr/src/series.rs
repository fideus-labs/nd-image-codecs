//! Codec-series builder: axis metadata → a complete Zarr v3 codec pipeline.
//!
//! Given each array dimension's **index** and **string axis identifier**
//! (`"t"`, `"c"`, `"z"`, `"y"`, `"x"`, or any custom NGFF axis name) plus the
//! chunk shape, [`codec_series`] produces the codec list for one of the three
//! nd-image-codecs families:
//!
//! - **nd-delta** — `transpose → numcodecs.delta → bytes → blosc(bitshuffle, zstd|lz4)`
//! - **nd-lift-ht** — `transpose → nd_lift → htj2k`
//! - **nd-zfp** — `transpose → reshape → zfp`
//!
//! Defaults (each overridable):
//! - The fastest-moving dimensions are transposed into `(z)yx` order.
//! - `t` is placed immediately before `z` (or `y` when there is no `z`) when
//!   its chunk size — the grouping size — is not 1; otherwise it stays with
//!   the leading, untransformed dimensions.
//! - Decorrelation is applied along `z`, and along `t` when its chunk size is
//!   not 1. [`Decorrelate`] disables these defaults or enables other
//!   dimensions with index lists.
//! - The `htj2k` plane codec gets `xy_levels` decomposition levels, lowered
//!   for a small chunk plane, and maximal precincts.
//!   [`SeriesSpec::precincts`] sets precinct sizes instead; the builder
//!   copies them into the configuration unchanged, after checking them
//!   against the `xy_levels` it emits.
//!
//! The builder is pure metadata. It checks precinct sizes with
//! `ndic_core::precinct_exponents`, the function the codec configuration and
//! the codestream writer use, and depends on no codec crate for it.
//!
//! The same algorithm is mirrored by `nd_image_codecs.codec_series` in the
//! Python package and `codecSeries` in the TypeScript package; CI
//! cross-checks all three. See `docs/architecture/codec-series.md`.

use ndic_lift::LiftKind;
use serde_json::{Value, json};

/// One array dimension: its index in the array shape and its axis name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Axis {
    /// Dimension index into the array/chunk shape.
    pub index: usize,
    /// Axis identifier, e.g. `"t"`, `"c"`, `"z"`, `"y"`, `"x"`.
    pub name: String,
}

impl Axis {
    /// Convenience constructor.
    pub fn new(index: usize, name: &str) -> Self {
        Self {
            index,
            name: name.into(),
        }
    }
}

/// Which nd-image-codecs family the series targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// `transpose → delta → bitshuffle → zstd/lz4` from existing codecs.
    NdDelta,
    /// `transpose → nd_lift → htj2k` coefficient planes.
    NdLiftHt,
    /// `transpose → reshape → zfp` blocks with a brick index.
    NdZfp,
}

/// Decorrelation-axis selection, as dimension-index lists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Decorrelate {
    /// `z`, plus `t` when its chunk size is not 1.
    #[default]
    Defaults,
    /// Exactly these dimension indices (replaces the defaults).
    Exact(Vec<usize>),
    /// The defaults, plus `add`, minus `remove`.
    Adjust {
        /// Dimension indices to additionally decorrelate (e.g. a correlated
        /// channel axis).
        add: Vec<usize>,
        /// Dimension indices to exclude from the defaults.
        remove: Vec<usize>,
    },
}

/// Backend compressor for the nd-delta family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeltaBackend {
    /// Blosc-Zstd (best ratio).
    #[default]
    Zstd,
    /// Blosc-LZ4 (fastest).
    Lz4,
}

/// Everything [`codec_series`] needs.
#[derive(Debug, Clone)]
pub struct SeriesSpec {
    /// One entry per array dimension, any order; indices must cover
    /// `0..ndim` exactly once.
    pub axes: Vec<Axis>,
    /// Chunk shape, indexed by dimension index.
    pub chunk_shape: Vec<u64>,
    /// Zarr v3 data type name, e.g. `"uint16"`.
    pub dtype: String,
    /// Which codec family to build.
    pub family: Family,
    /// Decorrelation-axis selection.
    pub decorrelate: Decorrelate,
    /// Transform kind for decorrelation axes (nd-lift-ht).
    pub lift: LiftKind,
    /// In-plane resolution levels for the htj2k plane codec, at most. [`codec_series`] lowers
    /// them for a small chunk plane so its lowest resolution keeps about 64 samples.
    pub xy_levels: u8,
    /// Precinct sizes for the htj2k plane codec, as its `precincts` member takes them:
    /// `[width, height]` pairs in samples, one per resolution, coarsest first, the last one
    /// repeated for every finer resolution. `None`, the default, is maximal precincts, and
    /// the emitted configuration then has no `precincts` member. Only nd-lift-ht reads it;
    /// the other families ignore it, as they ignore `xy_levels`.
    ///
    /// [`codec_series`] copies the list into the configuration unchanged, after checking it
    /// against the `xy_levels` it emits. That is the requested value lowered for a small
    /// chunk plane, so a list with more entries than the emitted levels allow is refused
    /// even when the requested `xy_levels` would have allowed it. A list of one entry never
    /// is.
    pub precincts: Option<Vec<[u32; 2]>>,
    /// Reversible (lossless) coding.
    pub reversible: bool,
    /// Blosc backend for nd-delta.
    pub delta_backend: DeltaBackend,
    /// ZFP bits-per-value for nd-zfp; `None` = reversible mode.
    pub zfp_rate: Option<f64>,
}

impl SeriesSpec {
    /// A spec with family defaults: 5/3 lifting, 5 xy levels, maximal precincts, reversible.
    pub fn new(axes: Vec<Axis>, chunk_shape: Vec<u64>, dtype: &str, family: Family) -> Self {
        Self {
            axes,
            chunk_shape,
            dtype: dtype.into(),
            family,
            decorrelate: Decorrelate::Defaults,
            lift: LiftKind::Lift53,
            xy_levels: 5,
            precincts: None,
            reversible: true,
            delta_backend: DeltaBackend::default(),
            zfp_rate: None,
        }
    }
}

/// Errors from [`codec_series`].
#[derive(Debug, thiserror::Error)]
pub enum SeriesError {
    /// Axis indices are not a permutation of `0..ndim`, or shape mismatch.
    #[error("invalid axes: {0}")]
    InvalidAxes(String),
    /// The data type is not recognized / not supported by the family.
    #[error("unsupported dtype {dtype:?} for {family:?}")]
    UnsupportedDtype {
        /// Requested Zarr data type name.
        dtype: String,
        /// Requested family.
        family: Family,
    },
    /// A decorrelation override references a bad dimension.
    #[error("invalid decorrelation dimension {0}: {1}")]
    InvalidDecorrelation(usize, String),
    /// nd-zfp supports at most 4 non-singleton chunk dimensions.
    #[error("nd-zfp needs ≤4 non-singleton chunk dimensions, got {0}; reduce chunking")]
    TooManyZfpDims(usize),
    /// [`SeriesSpec::precincts`] is empty, holds a size the `htj2k` codec refuses, or has
    /// more entries than the `xy_levels` the builder emits allow. The message names the
    /// entry, or the emitted level count when the list is too long for a lowered one.
    #[error("{0}")]
    InvalidPrecincts(String),
}

/// (zarr dtype, numpy little-endian code, item size in bytes)
const DTYPES: &[(&str, &str, u32)] = &[
    ("uint8", "|u1", 1),
    ("int8", "|i1", 1),
    ("uint16", "<u2", 2),
    ("int16", "<i2", 2),
    ("uint32", "<u4", 4),
    ("int32", "<i4", 4),
    ("uint64", "<u8", 8),
    ("int64", "<i8", 8),
    ("float32", "<f4", 4),
    ("float64", "<f8", 8),
];

fn dtype_info(dtype: &str) -> Option<(&'static str, u32)> {
    DTYPES
        .iter()
        .find(|(z, ..)| *z == dtype)
        .map(|&(_, np, size)| (np, size))
}

/// Contiguous input-dimension groups collapsing singletons for `reshape`:
/// one group per non-singleton dimension, each absorbing the singleton
/// dimensions before it; trailing singletons merge into the final group,
/// and an all-singleton shape becomes one group (a 1-element 1D field).
/// Mirrored exactly by the Python and TypeScript builders.
fn reshape_groups(shape: &[u64]) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    for (i, &extent) in shape.iter().enumerate() {
        current.push(i);
        if extent > 1 {
            groups.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        if let Some(last) = groups.last_mut() {
            last.append(&mut current);
        } else {
            groups.push(current);
        }
    }
    groups
}

/// The most in-plane levels worth coding in a `height x width` chunk plane, few enough that the
/// lowest resolution keeps about 64 samples, `floor(log2(area) / 2) - 3`. Deeper levels leave
/// bands so small that their fixed costs outweigh their bits, and the plane codes both slower
/// and larger.
fn xy_level_cap(height: u64, width: u64) -> u8 {
    let bits = height.saturating_mul(width).max(1).ilog2();
    u8::try_from((bits / 2).saturating_sub(3)).unwrap_or(u8::MAX)
}

/// Checks [`SeriesSpec::precincts`] with the `htj2k` codec's rules against the `xy_levels` the
/// builder emits for a `height x width` chunk plane, so the builder never emits a
/// configuration the codec refuses.
fn check_precincts(
    precincts: &[[u32; 2]],
    emitted: u8,
    requested: u8,
    height: u64,
    width: u64,
) -> Result<(), SeriesError> {
    // Unset already means maximal precincts; an empty list would be a second spelling of it.
    if precincts.is_empty() {
        return Err(SeriesError::InvalidPrecincts(
            "precincts must not be empty; leave it unset for maximal precincts".into(),
        ));
    }
    // A list that fits the requested levels can be too long for the levels emitted. Shortening
    // it would be a guess (drop the coarsest entries, or the finest?), so it is refused, and
    // the message says where the smaller bound comes from.
    let allowed = usize::from(emitted) + 1;
    if emitted < requested && precincts.len() > allowed {
        return Err(SeriesError::InvalidPrecincts(format!(
            "precincts has {} entries, but the builder lowers xy_levels from {requested} to \
             {emitted} for the {height} x {width} (y, x) chunk plane, and a list for xy_levels \
             = {emitted} has at most {allowed}; shorten it, or give a single entry to use one \
             size at every resolution",
            precincts.len()
        )));
    }
    ndic_core::precinct_exponents(precincts, emitted)
        .map(|_| ())
        .map_err(|err| {
            SeriesError::InvalidPrecincts(match err {
                ndic_core::Error::InvalidArgument { message } => message,
                other => other.to_string(),
            })
        })
}

/// Build the codec pipeline for `spec`. Returns Zarr v3 codec metadata
/// objects, in application order, ready to serialize into array metadata.
///
/// # Errors
/// See [`SeriesError`].
#[allow(clippy::too_many_lines)]
pub fn codec_series(spec: &SeriesSpec) -> Result<Vec<Value>, SeriesError> {
    let ndim = spec.axes.len();
    // -- validate axes ---------------------------------------------------
    if spec.chunk_shape.len() != ndim {
        return Err(SeriesError::InvalidAxes(format!(
            "{ndim} axes but chunk shape has {} entries",
            spec.chunk_shape.len()
        )));
    }
    let mut seen = vec![false; ndim];
    for ax in &spec.axes {
        if ax.index >= ndim || seen[ax.index] {
            return Err(SeriesError::InvalidAxes(format!(
                "axis indices must cover 0..{ndim} exactly once (bad index {})",
                ax.index
            )));
        }
        seen[ax.index] = true;
    }
    let find = |name: &str| spec.axes.iter().find(|a| a.name == name).map(|a| a.index);
    let (Some(x), Some(y)) = (find("x"), find("y")) else {
        return Err(SeriesError::InvalidAxes(
            "an 'x' and a 'y' axis are required".into(),
        ));
    };
    let z = find("z");
    let t = find("t");
    let chunk = |d: usize| spec.chunk_shape[d];
    let (np_dtype, itemsize) =
        dtype_info(&spec.dtype).ok_or_else(|| SeriesError::UnsupportedDtype {
            dtype: spec.dtype.clone(),
            family: spec.family,
        })?;
    if spec.family == Family::NdLiftHt && np_dtype.contains('f') {
        // Float planes need the lossy path; reversible HT coding is integer.
        if spec.reversible {
            return Err(SeriesError::UnsupportedDtype {
                dtype: spec.dtype.clone(),
                family: spec.family,
            });
        }
    }

    // -- decorrelation set (original dimension indices) -------------------
    let mut decorr: Vec<usize> = Vec::new();
    let defaults: Vec<usize> = [z, t]
        .into_iter()
        .flatten()
        .filter(|&d| chunk(d) > 1)
        .collect();
    match &spec.decorrelate {
        Decorrelate::Defaults => decorr = defaults,
        Decorrelate::Exact(list) => decorr.extend(list),
        Decorrelate::Adjust { add, remove } => {
            decorr = defaults;
            for &d in add {
                if !decorr.contains(&d) {
                    decorr.push(d);
                }
            }
            decorr.retain(|d| !remove.contains(d));
        }
    }
    for &d in &decorr {
        if d >= ndim {
            return Err(SeriesError::InvalidDecorrelation(d, "out of range".into()));
        }
        if d == x || d == y {
            return Err(SeriesError::InvalidDecorrelation(
                d,
                "the primary spatial axes (x, y) are decorrelated by the 2D codec itself".into(),
            ));
        }
    }
    decorr.sort_unstable();
    decorr.dedup();

    // -- target dimension order -------------------------------------------
    // [ leading (original order) ... , extra decorrelated ... , t?, z?, y, x ]
    let t_grouped = t.is_some_and(|t| chunk(t) > 1 && decorr.contains(&t));
    let mut trailing: Vec<usize> = Vec::new();
    if let Some(t) = t
        && t_grouped
    {
        trailing.push(t);
    }
    if let Some(z) = z {
        trailing.push(z);
    }
    trailing.push(y);
    trailing.push(x);
    let extra: Vec<usize> = decorr
        .iter()
        .copied()
        .filter(|d| !trailing.contains(d))
        .collect();
    let mut order: Vec<usize> = (0..ndim)
        .filter(|d| !trailing.contains(d) && !extra.contains(d))
        .collect();
    order.extend(&extra);
    order.extend(&trailing);

    // nd-delta: numcodecs.delta differences the flattened chunk, so the delta
    // axis must be the fastest-moving one — move it last.
    if spec.family == Family::NdDelta
        && let Some(a) = [z, t].into_iter().flatten().find(|d| decorr.contains(d))
    {
        order.retain(|&d| d != a);
        order.push(a);
    }

    let mut codecs: Vec<Value> = Vec::new();
    if order.iter().copied().ne(0..ndim) {
        codecs.push(json!({
            "name": "transpose",
            "configuration": { "order": order }
        }));
    }

    // -- family tail -------------------------------------------------------
    let pos_of = |d: usize| order.iter().position(|&o| o == d).unwrap_or(d);
    match spec.family {
        Family::NdDelta => {
            codecs.push(json!({
                "name": "numcodecs.delta",
                "configuration": { "dtype": np_dtype }
            }));
            codecs.push(json!({
                "name": "bytes",
                "configuration": { "endian": "little" }
            }));
            let cname = match spec.delta_backend {
                DeltaBackend::Zstd => "zstd",
                DeltaBackend::Lz4 => "lz4",
            };
            codecs.push(json!({
                "name": "blosc",
                "configuration": {
                    "cname": cname,
                    "clevel": 5,
                    "shuffle": "bitshuffle",
                    "typesize": itemsize,
                    "blocksize": 0
                }
            }));
        }
        Family::NdLiftHt => {
            let transforms: Vec<Value> = decorr
                .iter()
                .map(|&d| {
                    let name = &spec.axes.iter().find(|a| a.index == d).unwrap().name;
                    json!({
                        "axis": name,
                        "dimension": pos_of(d),
                        "kind": spec.lift.as_str(),
                        "levels": if spec.lift == LiftKind::Delta { 0 } else { 2 },
                        "group": 0
                    })
                })
                .collect();
            if !transforms.is_empty() {
                codecs.push(json!({
                    "name": "nd_lift",
                    "configuration": { "version": "0.1", "transforms": transforms }
                }));
            }
            let xy_levels = spec.xy_levels.min(xy_level_cap(chunk(y), chunk(x)));
            let mut configuration = json!({
                "xy_levels": xy_levels,
                "reversible": spec.reversible,
                "progression": "RPCL",
                "index": true
            });
            if let Some(precincts) = &spec.precincts {
                // Checked against the levels emitted, not the levels asked for.
                check_precincts(precincts, xy_levels, spec.xy_levels, chunk(y), chunk(x))?;
                configuration["precincts"] = json!(precincts);
            }
            codecs.push(json!({ "name": "htj2k", "configuration": configuration }));
        }
        Family::NdZfp => {
            let nonsingleton = spec.chunk_shape.iter().filter(|&&c| c > 1).count();
            if nonsingleton > 4 {
                return Err(SeriesError::TooManyZfpDims(nonsingleton));
            }
            // Collapse singleton dimensions with a `reshape` codec so the
            // chunk reaching `zfp` is a direct 1–4D field, as the registered
            // codec specifies. Groups are contiguous post-transpose
            // dimension indices, one per output dimension; trailing
            // singletons merge into the final group.
            let transposed: Vec<u64> = order.iter().map(|&d| spec.chunk_shape[d]).collect();
            if transposed.contains(&1) {
                codecs.push(json!({
                    "name": "reshape",
                    "configuration": { "shape": reshape_groups(&transposed) }
                }));
            }
            let mode = spec.zfp_rate.map_or_else(
                || json!({ "mode": "reversible" }),
                |rate| json!({ "mode": "fixed_rate", "rate": rate }),
            );
            codecs.push(json!({ "name": "zfp", "configuration": mode }));
        }
    }
    Ok(codecs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xy_level_cap_follows_plane_area() {
        // The lowest resolution keeps about 64 samples, by area rather than by the short side, so
        // a narrow but long plane keeps its levels.
        for ((h, w), cap) in [
            ((1, 1), 0),
            ((8, 8), 0),
            ((16, 16), 1),
            ((64, 64), 3),
            ((128, 128), 4),
            ((256, 256), 5),
            ((16, 1024), 4),
            ((1024, 32), 4),
            ((u64::MAX, u64::MAX), 28),
        ] {
            assert_eq!(xy_level_cap(h, w), cap, "{h}x{w}");
        }
    }

    fn tczyx() -> Vec<Axis> {
        ["t", "c", "z", "y", "x"]
            .iter()
            .enumerate()
            .map(|(i, n)| Axis::new(i, n))
            .collect()
    }

    #[test]
    fn lift_ht_tczyx_groups_t_and_z() {
        let spec = SeriesSpec::new(
            tczyx(),
            vec![8, 1, 32, 256, 256],
            "uint16",
            Family::NdLiftHt,
        );
        let codecs = codec_series(&spec).unwrap();
        // c leads; t (grouped) before z; then y, x.
        assert_eq!(codecs[0]["name"], "transpose");
        assert_eq!(codecs[0]["configuration"]["order"], json!([1, 0, 2, 3, 4]));
        assert_eq!(codecs[1]["name"], "nd_lift");
        let tf = codecs[1]["configuration"]["transforms"].as_array().unwrap();
        assert_eq!(tf.len(), 2);
        assert_eq!(
            (tf[0]["axis"].as_str(), tf[0]["dimension"].as_u64()),
            (Some("t"), Some(1))
        );
        assert_eq!(
            (tf[1]["axis"].as_str(), tf[1]["dimension"].as_u64()),
            (Some("z"), Some(2))
        );
        assert_eq!(codecs[2]["name"], "htj2k");
    }

    #[test]
    fn t_chunk_of_one_stays_leading_and_untransformed() {
        let spec = SeriesSpec::new(
            tczyx(),
            vec![1, 1, 32, 256, 256],
            "uint16",
            Family::NdLiftHt,
        );
        let codecs = codec_series(&spec).unwrap();
        // t chunk == 1 → no grouping: order is identity, no transpose.
        assert_eq!(codecs[0]["name"], "nd_lift");
        let tf = codecs[0]["configuration"]["transforms"].as_array().unwrap();
        assert_eq!(tf.len(), 1);
        assert_eq!(tf[0]["axis"].as_str(), Some("z"));
    }

    #[test]
    fn xyz_input_is_transposed_to_zyx() {
        let axes = vec![Axis::new(0, "x"), Axis::new(1, "y"), Axis::new(2, "z")];
        let spec = SeriesSpec::new(axes, vec![256, 256, 32], "float32", Family::NdZfp);
        let codecs = codec_series(&spec).unwrap();
        assert_eq!(codecs[0]["configuration"]["order"], json!([2, 1, 0]));
        // No singleton chunk dimensions → no reshape stage.
        assert_eq!(codecs[1]["name"], "zfp");
        assert_eq!(codecs[1]["configuration"], json!({ "mode": "reversible" }));
    }

    #[test]
    fn delta_axis_moves_fastest() {
        let spec = SeriesSpec::new(tczyx(), vec![8, 1, 32, 256, 256], "uint16", Family::NdDelta);
        let codecs = codec_series(&spec).unwrap();
        // z is the delta axis → transposed to the last (fastest) position.
        assert_eq!(codecs[0]["configuration"]["order"], json!([1, 0, 3, 4, 2]));
        assert_eq!(codecs[1]["name"], "numcodecs.delta");
        assert_eq!(codecs[1]["configuration"]["dtype"], json!("<u2"));
        assert_eq!(codecs[2]["name"], "bytes");
        assert_eq!(codecs[3]["name"], "blosc");
        assert_eq!(codecs[3]["configuration"]["cname"], json!("zstd"));
        assert_eq!(codecs[3]["configuration"]["typesize"], json!(2));
    }

    #[test]
    fn exact_override_decorrelates_channels_only() {
        let spec = SeriesSpec {
            decorrelate: Decorrelate::Exact(vec![1]),
            ..SeriesSpec::new(
                tczyx(),
                vec![1, 4, 32, 256, 256],
                "uint16",
                Family::NdLiftHt,
            )
        };
        let codecs = codec_series(&spec).unwrap();
        // c decorrelated → placed just before the trailing zyx block; t leads.
        assert_eq!(codecs.len(), 2, "identity order → no transpose: {codecs:?}");
        let tf = codecs[0]["configuration"]["transforms"].as_array().unwrap();
        assert_eq!(tf.len(), 1);
        assert_eq!(
            (tf[0]["axis"].as_str(), tf[0]["dimension"].as_u64()),
            (Some("c"), Some(1))
        );
    }

    #[test]
    fn remove_default_disables_z() {
        let spec = SeriesSpec {
            decorrelate: Decorrelate::Adjust {
                add: vec![],
                remove: vec![2],
            },
            ..SeriesSpec::new(
                tczyx(),
                vec![1, 1, 32, 256, 256],
                "uint16",
                Family::NdLiftHt,
            )
        };
        let codecs = codec_series(&spec).unwrap();
        assert_eq!(
            codecs.len(),
            1,
            "no transforms and identity order → htj2k only"
        );
        assert_eq!(codecs[0]["name"], "htj2k");
    }

    #[test]
    fn primary_spatial_axes_are_rejected() {
        let spec = SeriesSpec {
            decorrelate: Decorrelate::Exact(vec![4]),
            ..SeriesSpec::new(
                tczyx(),
                vec![1, 1, 32, 256, 256],
                "uint16",
                Family::NdLiftHt,
            )
        };
        assert!(matches!(
            codec_series(&spec),
            Err(SeriesError::InvalidDecorrelation(4, _))
        ));
    }

    #[test]
    fn zfp_singletons_collapse_via_reshape() {
        let spec = SeriesSpec::new(tczyx(), vec![8, 1, 32, 256, 256], "uint16", Family::NdZfp);
        let codecs = codec_series(&spec).unwrap();
        assert_eq!(codecs[0]["name"], "transpose");
        assert_eq!(codecs[1]["name"], "reshape");
        // Transposed chunk shape is (c=1, t=8, 32, 256, 256): the leading
        // singleton folds into the first group.
        assert_eq!(
            codecs[1]["configuration"]["shape"],
            json!([[0, 1], [2], [3], [4]])
        );
        assert_eq!(codecs[2]["name"], "zfp");
        assert_eq!(codecs[2]["configuration"], json!({ "mode": "reversible" }));
    }

    fn zyx() -> Vec<Axis> {
        ["z", "y", "x"]
            .iter()
            .enumerate()
            .map(|(i, n)| Axis::new(i, n))
            .collect()
    }

    /// The `htj2k` configuration of an nd-lift-ht series built with `precincts`.
    fn htj2k_with(chunk: [u64; 3], xy_levels: u8, precincts: &[[u32; 2]]) -> Value {
        let spec = SeriesSpec {
            xy_levels,
            precincts: Some(precincts.to_vec()),
            ..SeriesSpec::new(zyx(), chunk.to_vec(), "uint16", Family::NdLiftHt)
        };
        let codecs = codec_series(&spec).unwrap();
        let htj2k = codecs.last().unwrap();
        assert_eq!(htj2k["name"], "htj2k");
        htj2k["configuration"].clone()
    }

    fn precinct_refusal(chunk: [u64; 3], xy_levels: u8, precincts: &[[u32; 2]]) -> String {
        let spec = SeriesSpec {
            xy_levels,
            precincts: Some(precincts.to_vec()),
            ..SeriesSpec::new(zyx(), chunk.to_vec(), "uint16", Family::NdLiftHt)
        };
        match codec_series(&spec) {
            Err(SeriesError::InvalidPrecincts(message)) => {
                // `Display` is the message itself, which already starts with the option's name.
                assert_eq!(
                    SeriesError::InvalidPrecincts(message.clone()).to_string(),
                    message
                );
                message
            }
            other => panic!("{precincts:?}: expected InvalidPrecincts, got {other:?}"),
        }
    }

    #[test]
    fn precincts_are_copied_into_the_htj2k_configuration_unchanged() {
        // One entry, a short list, a full list and a non-square entry: each arrives as given,
        // not expanded to one entry per resolution.
        for precincts in [
            vec![[128, 128]],
            vec![[32, 32], [64, 64], [128, 128]],
            vec![[8, 8], [16, 16], [32, 32], [64, 64], [128, 128], [256, 256]],
            vec![[64, 128]],
        ] {
            assert_eq!(
                htj2k_with([32, 256, 256], 5, &precincts),
                json!({
                    "xy_levels": 5, "reversible": true, "progression": "RPCL", "index": true,
                    "precincts": precincts
                })
            );
        }
        // The codec accepts what the builder emits. (`htj2k_zarrs.rs` checks that for every
        // configuration in the fixture matrix; this is the same check for one, in the crate.)
        let config: crate::htj2k::Htj2kConfig =
            serde_json::from_value(htj2k_with([32, 256, 256], 5, &[[128, 128]])).unwrap();
        config.validate().unwrap();
    }

    #[test]
    fn precincts_are_unchanged_when_xy_levels_is_lowered() {
        // A 64 x 64 chunk plane gets three levels, not the five asked for. The list is checked
        // against three, which allows four entries, and is emitted as given.
        assert_eq!(
            htj2k_with([16, 64, 64], 5, &[[16, 16], [32, 32]]),
            json!({
                "xy_levels": 3, "reversible": true, "progression": "RPCL", "index": true,
                "precincts": [[16, 16], [32, 32]]
            })
        );
        assert_eq!(
            htj2k_with([16, 64, 64], 5, &[[8, 8], [16, 16], [32, 32], [64, 64]])["precincts"],
            json!([[8, 8], [16, 16], [32, 32], [64, 64]])
        );
        // An 8 x 8 plane gets no decomposition at all, where a side of 1 is valid.
        assert_eq!(
            htj2k_with([1, 8, 8], 5, &[[1, 1]]),
            json!({
                "xy_levels": 0, "reversible": true, "progression": "RPCL", "index": true,
                "precincts": [[1, 1]]
            })
        );
    }

    #[test]
    fn no_precincts_member_unless_the_option_is_set() {
        let spec = SeriesSpec::new(zyx(), vec![32, 256, 256], "uint16", Family::NdLiftHt);
        assert_eq!(spec.precincts, None);
        let codecs = codec_series(&spec).unwrap();
        assert_eq!(
            codecs.last().unwrap()["configuration"],
            json!({ "xy_levels": 5, "reversible": true, "progression": "RPCL", "index": true })
        );
    }

    #[test]
    fn other_families_ignore_precincts() {
        // As they ignore `xy_levels`: the option is neither emitted nor checked.
        for family in [Family::NdDelta, Family::NdZfp] {
            for precincts in [vec![[128, 128]], vec![[100, 3]], vec![]] {
                let plain = SeriesSpec::new(zyx(), vec![32, 256, 256], "uint16", family);
                let with = SeriesSpec {
                    precincts: Some(precincts),
                    ..plain.clone()
                };
                assert_eq!(
                    codec_series(&with).unwrap(),
                    codec_series(&plain).unwrap(),
                    "{family:?}"
                );
            }
        }
    }

    #[test]
    fn invalid_precincts_are_refused() {
        let chunk = [32, 256, 256];
        assert_eq!(
            precinct_refusal(chunk, 5, &[]),
            "precincts must not be empty; leave it unset for maximal precincts"
        );
        assert_eq!(
            precinct_refusal(chunk, 5, &[[0, 64]]),
            "precincts[0] = [0, 64]: each side must be a power of two from 1 to 32768"
        );
        assert!(precinct_refusal(chunk, 5, &[[100, 128]]).starts_with("precincts[0] = [100, 128]"));
        assert!(
            precinct_refusal(chunk, 5, &[[65536, 65536]])
                .starts_with("precincts[0] = [65536, 65536]")
        );
        // A side of 1 above resolution 0, directly and through the repeat rule.
        assert!(
            precinct_refusal(chunk, 5, &[[64, 64], [1, 64]])
                .starts_with("precincts[1] = [1, 64] applies to resolution 1:")
        );
        assert!(
            precinct_refusal(chunk, 5, &[[1, 1]])
                .starts_with("precincts[0] = [1, 1] applies to resolution 1 (the last entry")
        );
        // More entries than the requested levels allow, where nothing was lowered.
        assert_eq!(
            precinct_refusal(chunk, 5, &[[64, 64]; 7]),
            "precincts has 7 entries, but xy_levels = 5 gives 6 resolutions; give at most one \
             [width, height] per resolution, coarsest first"
        );
        assert!(precinct_refusal(chunk, 2, &[[64, 64]; 4]).starts_with("precincts has 4 entries"));
    }

    #[test]
    fn a_list_too_long_for_lowered_levels_is_refused_with_the_emitted_count() {
        // Five entries fit the five levels asked for (six resolutions), but a 64 x 64 chunk
        // plane gets three levels, which allow four. The message gives the emitted level
        // count, the chunk plane and the most entries allowed.
        assert_eq!(
            precinct_refusal(
                [16, 64, 64],
                5,
                &[[4, 4], [8, 8], [16, 16], [32, 32], [64, 64]]
            ),
            "precincts has 5 entries, but the builder lowers xy_levels from 5 to 3 for the \
             64 x 64 (y, x) chunk plane, and a list for xy_levels = 3 has at most 4; shorten \
             it, or give a single entry to use one size at every resolution"
        );
        // The plane is (y, x): height first.
        let message = precinct_refusal([1, 16, 1024], 5, &[[16, 16]; 6]);
        assert!(
            message.contains("from 5 to 4 for the 16 x 1024 (y, x) chunk plane"),
            "{message}"
        );
        // One entry is never too long, whatever the plane.
        assert_eq!(
            htj2k_with([1, 8, 8], 5, &[[64, 64]])["precincts"],
            json!([[64, 64]])
        );
    }

    #[test]
    fn zfp_rejects_more_than_four_dims() {
        let spec = SeriesSpec::new(tczyx(), vec![8, 4, 32, 256, 256], "float32", Family::NdZfp);
        assert!(matches!(
            codec_series(&spec),
            Err(SeriesError::TooManyZfpDims(5))
        ));
    }
}
