//! Encode-side parameter structs describing a codestream configuration.

#[cfg(not(feature = "std"))]
use alloc::format;

use crate::{Error, Result};

/// Progression order — the order in which packets are laid out in the
/// codestream. nd-image-codecs defaults to **RPCL** because it front-loads
/// whole low-resolution levels, so a single HTTP Range request can pull a
/// thumbnail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProgressionOrder {
    /// Layer / Resolution / Component / Position.
    Lrcp,
    /// Resolution / Layer / Component / Position.
    Rlcp,
    /// Resolution / Position / Component / Layer — the nd-image-codecs default.
    #[default]
    Rpcl,
    /// Position / Component / Resolution / Layer.
    Pcrl,
    /// Component / Position / Resolution / Layer.
    Cprl,
}

/// Which wavelet kernel to use for the in-plane (x/y) 2D transform. (Cross-
/// axis decorrelation is configured on the `nd_lift` codec, not here.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WaveletKind {
    /// Reversible Le Gall 5/3 — bit-exact/lossless.
    #[default]
    Reversible53,
    /// Irreversible Cohen–Daubechies–Feauveau 9/7 — lossy, higher ratio.
    Irreversible97,
}

/// Code-block coding-style flags (`SPcod`/`SPcoc` `cbstyle` bits). HT-specific
/// behaviour is signaled separately via the `CAP`/`Scap` marker; these are the
/// classic Part-1 toggles nd-image-codecs honours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CodeBlockStyle {
    /// Use vertically-causal context (bit 3).
    pub vertically_causal: bool,
    /// Reset context probabilities on each pass (bit 1) — HT ignores.
    pub reset_on_pass: bool,
}

/// The full set of knobs the 2D plane encoder reads. Sensible OME-Zarr-
/// friendly defaults are provided by [`EncodeParams::default`].
#[derive(Debug, Clone, PartialEq)]
pub struct EncodeParams {
    /// Number of wavelet decomposition levels in x/y (resolutions = this + 1).
    pub xy_levels: u8,
    /// Code-block dimensions (power of two, 4..=1024, product ≤ 4096) — HT uses
    /// 64×64 by default, matching `OpenJPH`.
    pub code_block: (u16, u16),
    /// Precinct sizes in samples, one `[width, height]` pair per resolution, coarsest first:
    /// entry `i` partitions resolution `i`, and resolution 0 is the `LL` band. A list shorter
    /// than `xy_levels + 1` repeats its last entry, unchanged, for every finer resolution.
    /// Empty ⇒ maximal precincts (`2^15 x 2^15`), which is what `COD` means with `Scod` bit 0
    /// clear.
    ///
    /// Each side is a power of two from 1 to 32768, and at least 2 above resolution 0. A list
    /// longer than `xy_levels + 1` is refused. [`precinct_exponents`] states these rules and
    /// turns the sizes into the `PPx`/`PPy` exponents `COD` carries.
    pub precincts: AllocVec<[u32; 2]>,
    /// Progression order.
    pub progression: ProgressionOrder,
    /// In-plane and inter-slice wavelet kernel.
    pub wavelet: WaveletKind,
    /// Number of quality layers.
    pub quality_layers: u16,
    /// Emit `TLM` (main-header tile-part lengths) and `PLT` (tile-part packet
    /// lengths) marker segments so a reader can index the codestream and issue
    /// byte-range reads without decoding.
    pub emit_tlm_plt: bool,
    /// Code-block style toggles.
    pub cbstyle: CodeBlockStyle,
}

impl Default for EncodeParams {
    /// Streaming-friendly defaults: RPCL, 5 xy levels, 64×64 HT code-blocks,
    /// reversible 5/3, and indexing markers on so byte-range thumbnail access
    /// works out of the box.
    fn default() -> Self {
        Self {
            xy_levels: 5,
            code_block: (64, 64),
            precincts: AllocVec::new(),
            progression: ProgressionOrder::Rpcl,
            wavelet: WaveletKind::Reversible53,
            quality_layers: 1,
            emit_tlm_plt: true,
            cbstyle: CodeBlockStyle::default(),
        }
    }
}

/// The largest precinct side, in samples: `PPx` and `PPy` are four-bit exponents.
pub const MAX_PRECINCT_SIDE: u32 = 1 << 15;

/// The most decomposition levels a `COD` can declare (T.800 `SPcod`).
pub const MAX_XY_LEVELS: u8 = 32;

/// Checks a list of precinct sizes against `xy_levels` and returns the `(PPx, PPy)` exponents
/// of each resolution, coarsest first, as `COD` carries them.
///
/// `sizes` holds one `[width, height]` pair per resolution in samples of that resolution's
/// own grid, starting at resolution 0 (the `LL` band). A list shorter than `xy_levels + 1`
/// repeats its last entry for every finer resolution. An empty list means maximal precincts
/// and yields an empty result; otherwise the result has exactly `xy_levels + 1` pairs.
///
/// This is the one statement of the rules: the codestream writer, the `htj2k` codec
/// configuration and the `codec_series` builder all call it. The writer calls it for every
/// stream, with or without precincts, so the level bound below is what keeps it from writing a
/// `COD` no reader accepts.
///
/// # Errors
/// [`Error::InvalidArgument`] when `xy_levels` exceeds [`MAX_XY_LEVELS`], whatever the list,
/// and, naming the entry and its value, when
/// - the list has more than `xy_levels + 1` entries;
/// - a side is 0, is not a power of two, or exceeds [`MAX_PRECINCT_SIDE`];
/// - a side of 1 applies above resolution 0, given directly or through the repeat rule
///   (T.800 requires `PPx, PPy >= 1` there, because a subband's precinct is half the size).
pub fn precinct_exponents(sizes: &[[u32; 2]], xy_levels: u8) -> Result<AllocVec<(u8, u8)>> {
    // First, so that a list never expands to more resolutions than a `COD` can carry.
    if xy_levels > MAX_XY_LEVELS {
        return Err(Error::InvalidArgument {
            message: format!(
                "xy_levels must be an integer in 0..={MAX_XY_LEVELS}, got {xy_levels}"
            ),
        });
    }
    let Some(last) = sizes.len().checked_sub(1) else {
        return Ok(AllocVec::new());
    };
    let resolutions = usize::from(xy_levels) + 1;
    if sizes.len() > resolutions {
        return Err(Error::InvalidArgument {
            message: format!(
                "precincts has {} entries, but xy_levels = {xy_levels} gives {resolutions} \
                 resolution{}; give at most one [width, height] per resolution, coarsest first",
                sizes.len(),
                if resolutions == 1 { "" } else { "s" },
            ),
        });
    }
    let exponent = |side: u32| {
        // `trailing_zeros` of a power of two no larger than 2^15 is at most 15.
        #[allow(clippy::cast_possible_truncation)]
        (side.is_power_of_two() && side <= MAX_PRECINCT_SIDE).then(|| side.trailing_zeros() as u8)
    };
    let mut exponents = AllocVec::with_capacity(resolutions);
    for r in 0..resolutions {
        let entry = r.min(last);
        let [w, h] = sizes[entry];
        let (Some(ppx), Some(ppy)) = (exponent(w), exponent(h)) else {
            return Err(Error::InvalidArgument {
                message: format!(
                    "precincts[{entry}] = [{w}, {h}]: each side must be a power of two from 1 \
                     to {MAX_PRECINCT_SIDE}"
                ),
            });
        };
        if r > 0 && (ppx == 0 || ppy == 0) {
            let repeated = if entry == r {
                ""
            } else {
                " (the last entry repeats for every finer resolution)"
            };
            return Err(Error::InvalidArgument {
                message: format!(
                    "precincts[{entry}] = [{w}, {h}] applies to resolution {r}{repeated}: a \
                     side of 1 is allowed only at resolution 0"
                ),
            });
        }
        exponents.push((ppx, ppy));
    }
    Ok(exponents)
}

#[cfg(feature = "std")]
type AllocVec<T> = std::vec::Vec<T>;
#[cfg(not(feature = "std"))]
extern crate alloc;
#[cfg(not(feature = "std"))]
type AllocVec<T> = alloc::vec::Vec<T>;

#[cfg(test)]
mod tests {
    #[cfg(not(feature = "std"))]
    use alloc::string::String;

    use super::*;

    #[test]
    fn default_is_streaming_friendly() {
        let p = EncodeParams::default();
        assert_eq!(p.progression, ProgressionOrder::Rpcl);
        assert_eq!(p.code_block, (64, 64));
        assert!(p.emit_tlm_plt, "indexing markers on by default");
        assert!(p.precincts.is_empty(), "maximal precincts by default");
    }

    fn refusal(sizes: &[[u32; 2]], xy_levels: u8) -> String {
        match precinct_exponents(sizes, xy_levels) {
            Err(Error::InvalidArgument { message }) => message,
            other => panic!("{sizes:?} with {xy_levels} levels: expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn no_precincts_means_no_exponents() {
        for levels in [0, 5, 32] {
            assert_eq!(precinct_exponents(&[], levels).unwrap(), []);
        }
    }

    #[test]
    fn exponents_are_per_resolution_with_the_last_entry_repeated() {
        // One entry covers every resolution.
        assert_eq!(precinct_exponents(&[[256, 256]], 2).unwrap(), [(8, 8); 3]);
        // Width first, then height: `PPx` then `PPy`.
        assert_eq!(
            precinct_exponents(&[[64, 128]], 1).unwrap(),
            [(6, 7), (6, 7)]
        );
        // Entry `i` is resolution `i`; the last one repeats, unchanged.
        assert_eq!(
            precinct_exponents(&[[8, 8], [16, 32]], 3).unwrap(),
            [(3, 3), (4, 5), (4, 5), (4, 5)]
        );
        // A full list is taken as given.
        assert_eq!(
            precinct_exponents(&[[1, 1], [2, 2], [32768, 32768]], 2).unwrap(),
            [(0, 0), (1, 1), (15, 15)]
        );
        // A side of 1 is fine when resolution 0 is the only resolution.
        assert_eq!(precinct_exponents(&[[1, 2]], 0).unwrap(), [(0, 1)]);
    }

    #[test]
    fn invalid_sides_are_refused_by_entry() {
        assert_eq!(
            refusal(&[[64, 64], [0, 64]], 5),
            "precincts[1] = [0, 64]: each side must be a power of two from 1 to 32768"
        );
        assert_eq!(
            refusal(&[[100, 128]], 5),
            "precincts[0] = [100, 128]: each side must be a power of two from 1 to 32768"
        );
        assert_eq!(
            refusal(&[[64, 65536]], 0),
            "precincts[0] = [64, 65536]: each side must be a power of two from 1 to 32768"
        );
        // `u32::MAX` must not wrap into a valid exponent.
        assert!(refusal(&[[u32::MAX, 64]], 0).starts_with("precincts[0] = [4294967295, 64]"));
    }

    #[test]
    fn a_side_of_one_is_refused_above_resolution_zero() {
        // Given directly.
        assert_eq!(
            refusal(&[[4, 4], [2, 1]], 1),
            "precincts[1] = [2, 1] applies to resolution 1: a side of 1 is allowed only at \
             resolution 0"
        );
        // Through the repeat rule.
        assert_eq!(
            refusal(&[[1, 1]], 5),
            "precincts[0] = [1, 1] applies to resolution 1 (the last entry repeats for every \
             finer resolution): a side of 1 is allowed only at resolution 0"
        );
    }

    #[test]
    fn more_levels_than_cod_can_carry_are_refused_whatever_the_list() {
        // 32 levels is the bound, and a one-entry list expands to its 33 resolutions.
        assert_eq!(precinct_exponents(&[[256, 256]], 32).unwrap(), [(8, 8); 33]);
        let message = "xy_levels must be an integer in 0..=32, got 33";
        assert_eq!(refusal(&[], 33), message, "no precincts");
        assert_eq!(refusal(&[[256, 256]], 33), message, "one entry");
        assert_eq!(refusal(&[[256, 256]; 34], 33), message, "a full list");
        assert_eq!(
            refusal(&[[256, 256]], u8::MAX),
            "xy_levels must be an integer in 0..=32, got 255"
        );
    }

    #[test]
    fn more_entries_than_resolutions_are_refused() {
        assert_eq!(
            refusal(&[[64, 64]; 3], 1),
            "precincts has 3 entries, but xy_levels = 1 gives 2 resolutions; give at most one \
             [width, height] per resolution, coarsest first"
        );
        assert_eq!(
            refusal(&[[64, 64]; 2], 0),
            "precincts has 2 entries, but xy_levels = 0 gives 1 resolution; give at most one \
             [width, height] per resolution, coarsest first"
        );
        // The length is checked before the entries.
        assert!(refusal(&[[0, 0]; 7], 5).starts_with("precincts has 7 entries"));
    }
}
