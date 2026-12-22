//! A pipeline = value transform → optional reorder → byte layout → backend,
//! written as a `|`-separated spec, e.g.
//! `int:fmap:MED:signmag|hilbert|bitshuffle|zstd-19` or
//! `flt:lsq-s10:smag|rc`.

use anyhow::{Context, Result, bail};

use crate::Shape;
use crate::bits::{Fold, common_trailing_zeros, fmap_w, funmap_w, trim, untrim};
use crate::entropy::{self, PcoDelta};
use crate::layout;
use crate::predict::{self, FloatPred, IntPred, Neigh, Resid};
use crate::rangecoder;

/// The value transform: float bits in, residual words (+ side info) out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transform {
    /// The float bits as they are.
    Raw,
    /// [`fmap`] only.
    Fmap,
    /// Integer-domain prediction on raw or order-mapped words.
    Int {
        /// Order-map the words first.
        fmap: bool,
        /// Predictor.
        pred: IntPred,
        /// Residual fold.
        fold: Fold,
    },
    /// Float-domain prediction.
    Float {
        /// Predictor.
        pred: FloatPred,
        /// Residual mapping.
        resid: Resid,
    },
}

/// The byte layout handed to an LZ backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Little-endian words.
    Bytes,
    /// Four byte streams.
    Shuffle,
    /// Chunk-wide bit planes.
    Bitshuffle,
    /// Byte streams with a per-stream byte delta.
    Bytedelta,
}

/// The entropy backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// No compression.
    Store,
    /// zstd at a level.
    Zstd(i32),
    /// LZ4 block.
    Lz4,
    /// The adaptive context-model range coder (ignores the layout).
    Rc,
    /// Float prediction fused with a prediction-aware range coder; needs a
    /// `flt:<pred>:smag` transform and no reorder.
    Rcp,
    /// pcodec at a compression level (ignores the layout). Words are coded as
    /// `f32` after a `raw` transform without trim, as `u32` otherwise.
    Pco {
        /// Compression level, 0 to 12 (pcodec's default is 8).
        level: usize,
        /// Delta encoding choice.
        delta: PcoDelta,
    },
}

/// A parsed pipeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pipeline {
    /// The spec it was parsed from (its report name).
    pub spec: String,
    /// Drop the chunk's common trailing zero bits first (`trim+` prefix).
    pub trim: bool,
    /// Value transform.
    pub transform: Transform,
    /// Hilbert-reorder residual slices.
    pub hilbert: bool,
    /// Put `z` innermost before the backend (`zinner`), as a Zarr transpose
    /// would before a 1D coder.
    pub zinner: bool,
    /// Byte layout.
    pub layout: Layout,
    /// Backend.
    pub backend: Backend,
}

fn parse_fold(s: &str) -> Result<Fold> {
    Ok(match s {
        "twos" => Fold::None,
        "zigzag" => Fold::Zigzag,
        "signmag" => Fold::Signmag,
        other => bail!("unknown fold {other:?}"),
    })
}

fn parse_int_pred(s: &str) -> Result<IntPred> {
    Ok(match s {
        "W" => IntPred::W,
        "N" => IntPred::N,
        "U" => IntPred::U,
        "MED" => IntPred::Med,
        "MEDxz" => IntPred::MedXz,
        "avgWN" => IntPred::AvgWn,
        "avgWNU" => IntPred::AvgWnu,
        "avgWU" => IntPred::AvgWu,
        "lorenzo2" => IntPred::Lorenzo2,
        "lorenzo3" => IntPred::Lorenzo3,
        other => bail!("unknown integer predictor {other:?}"),
    })
}

fn parse_float_pred(s: &str) -> Result<FloatPred> {
    Ok(match s {
        "fU" => FloatPred::U,
        "fW" => FloatPred::W,
        "favgUW" => FloatPred::AvgUw,
        "florenzoXZ" => FloatPred::LorenzoXz,
        "fMED" => FloatPred::Med,
        _ => {
            let rest = s
                .strip_prefix("lsq-")
                .with_context(|| format!("unknown float predictor {s:?}"))?;
            let (n, slab) = match rest.split_once("-slab") {
                Some((n, slab)) => (n, slab.parse::<usize>()?),
                None => (rest, 0),
            };
            let neigh = match n {
                "z3" => Neigh::Z3,
                "p6" => Neigh::P6,
                "s10" => Neigh::S10,
                "s19" => Neigh::S19,
                "p12" => Neigh::P12,
                other if other.starts_with("chan") => {
                    let (wide, k) = match other[4..].strip_prefix('w') {
                        Some(k) => (true, k),
                        None => (false, &other[4..]),
                    };
                    let planes: u8 = k.parse().with_context(|| format!("chan needs chan[w]<planes>, got {other:?}"))?;
                    if planes == 0 {
                        bail!("chan needs at least one previous plane");
                    }
                    Neigh::Chan { planes, wide }
                }
                "auto" => Neigh::Auto,
                other if other.starts_with("geo") => {
                    let (d, w) = other[3..].split_once('w').with_context(|| format!("geo needs geo<depth>w<width>, got {other:?}"))?;
                    Neigh::Geo { depth: d.parse()?, width: w.parse()? }
                }
                other => {
                    let (rest, yz, cone) = if let Some(r) = other.strip_prefix("rxz") {
                        (r, false, false)
                    } else if let Some(r) = other.strip_prefix("ryz") {
                        (r, true, false)
                    } else if let Some(r) = other.strip_prefix("cxz") {
                        (r, false, true)
                    } else if let Some(r) = other.strip_prefix("cyz") {
                        (r, true, true)
                    } else {
                        bail!("unknown neighbourhood {other:?}")
                    };
                    let (d, w) = rest.split_once('w').with_context(|| format!("ridge needs r<plane><depth>w<width>, got {other:?}"))?;
                    Neigh::Ridge { depth: d.parse()?, width: w.parse()?, yz, cone }
                }
            };
            FloatPred::Lsq(neigh, slab)
        }
    })
}

fn parse_resid(s: &str) -> Result<Resid> {
    Ok(match s {
        "xor" => Resid::Xor,
        "smag" => Resid::Smag,
        "int" => Resid::Int,
        _ => Resid::Ulp(parse_fold(
            s.strip_prefix("ulp-")
                .with_context(|| format!("unknown residual {s:?}"))?,
        )?),
    })
}

impl Pipeline {
    /// Parses a spec.
    ///
    /// # Errors
    /// On an unknown stage.
    pub fn parse(spec: &str) -> Result<Self> {
        let parts: Vec<&str> = spec.split('|').collect();
        let (trim, head) = match parts[0].strip_prefix("trim+") {
            Some(rest) => (true, rest),
            None => (false, parts[0]),
        };
        let transform = {
            let t: Vec<&str> = head.split(':').collect();
            match t.as_slice() {
                ["raw"] => Transform::Raw,
                ["fmap"] => Transform::Fmap,
                ["int", map, pred, fold] => Transform::Int {
                    fmap: match *map {
                        "fmap" => true,
                        "raw" => false,
                        other => bail!("unknown map {other:?}"),
                    },
                    pred: parse_int_pred(pred)?,
                    fold: parse_fold(fold)?,
                },
                ["flt", pred, resid] => Transform::Float {
                    pred: parse_float_pred(pred)?,
                    resid: parse_resid(resid)?,
                },
                _ => bail!("unknown transform {:?}", parts[0]),
            }
        };
        let mut hilbert = false;
        let mut zinner = false;
        let mut layout = Layout::Bytes;
        let mut backend = None;
        for p in &parts[1..] {
            match *p {
                "hilbert" => hilbert = true,
                "zinner" => zinner = true,
                "bytes" => layout = Layout::Bytes,
                "shuffle" => layout = Layout::Shuffle,
                "bitshuffle" => layout = Layout::Bitshuffle,
                "bytedelta" => layout = Layout::Bytedelta,
                "lz4" => backend = Some(Backend::Lz4),
                "rc" => backend = Some(Backend::Rc),
                "rcp" => backend = Some(Backend::Rcp),
                "store" => backend = Some(Backend::Store),
                other if other.starts_with("pco-") => {
                    // pco-<level>[-conv<k>|-nodelta]
                    let mut it = other[4..].split('-');
                    let level = it.next().unwrap_or("").parse::<usize>().with_context(|| format!("pco level in {other:?}"))?;
                    let delta = match it.next() {
                        None => PcoDelta::Auto,
                        Some("nodelta") => PcoDelta::None,
                        Some(d) => PcoDelta::Conv1(
                            d.strip_prefix("conv")
                                .with_context(|| format!("unknown pco option {d:?}"))?
                                .parse()?,
                        ),
                    };
                    backend = Some(Backend::Pco { level, delta });
                }
                other => {
                    let level = other
                        .strip_prefix("zstd-")
                        .with_context(|| format!("unknown stage {other:?}"))?
                        .parse::<i32>()?;
                    backend = Some(Backend::Zstd(level));
                }
            }
        }
        if backend == Some(Backend::Rcp)
            && (hilbert || zinner || !matches!(transform, Transform::Float { resid: Resid::Smag | Resid::Int, .. }))
        {
            bail!("rcp needs a flt:<pred>:smag or flt:<pred>:int transform and no reorder");
        }
        Ok(Self {
            spec: spec.to_string(),
            trim,
            transform,
            hilbert,
            zinner,
            layout,
            backend: backend.context("a pipeline needs a backend")?,
        })
    }

    /// Encodes float bits to `[side_len: u32 | side | payload]`.
    #[must_use]
    pub fn encode(&self, bits: &[u32], s: &Shape) -> Vec<u8> {
        // `int` residuals: one byte says whether this chunk qualifies. Where
        // it does, `trim` means the integers' own grid instead: their common
        // power-of-two factor (e.g. 8-bit data shifted into 16 bits) is
        // divided out first, and its exponent takes the trim byte.
        let int_mode = match self.transform {
            Transform::Float { resid: Resid::Int, .. } => Some(predict::integer_valued(bits)),
            _ => None,
        };
        let int_tz = if self.trim && int_mode == Some(true) { predict::int_trailing_zeros(bits) } else { 0 };
        let scaled: Vec<u32>;
        let bits: &[u32] = if int_tz > 0 {
            scaled = bits.iter().map(|&b| predict::int_shift(b, -(int_tz as i32))).collect();
            &scaled
        } else {
            bits
        };
        let tz = if self.trim && int_mode != Some(true) { common_trailing_zeros(bits) } else { 0 };
        let trim_byte = if int_mode == Some(true) { int_tz } else { tz } as u8;
        let w = 32 - tz;
        if let (Backend::Rcp, Transform::Float { pred, .. }) = (self.backend, self.transform) {
            let (mut side, payload) = crate::fused::encode(bits, s, pred, tz, int_mode == Some(true));
            if let Some(m) = int_mode {
                side.insert(0, u8::from(m));
            }
            if self.trim {
                side.insert(0, trim_byte);
            }
            let mut out = Vec::with_capacity(4 + side.len() + payload.len());
            out.extend_from_slice(&(side.len() as u32).to_le_bytes());
            out.extend_from_slice(&side);
            out.extend_from_slice(&payload);
            return out;
        }
        let (mut words, mut side) = match self.transform {
            Transform::Raw => (bits.iter().map(|&b| trim(b, tz)).collect(), Vec::new()),
            Transform::Fmap => (bits.iter().map(|&b| fmap_w(trim(b, tz), w)).collect(), Vec::new()),
            Transform::Int { fmap: m, pred, fold } => {
                let vals: Vec<u32> = if m {
                    bits.iter().map(|&b| fmap_w(trim(b, tz), w)).collect()
                } else {
                    bits.iter().map(|&b| trim(b, tz)).collect()
                };
                (predict::int_forward(&vals, s, pred, fold), Vec::new())
            }
            Transform::Float { pred, resid } => {
                let resid = if int_mode == Some(false) { Resid::Smag } else { resid };
                predict::float_forward(bits, s, pred, resid, tz)
            }
        };
        if let Some(m) = int_mode {
            side.insert(0, u8::from(m));
        }
        if self.trim {
            side.insert(0, trim_byte);
        }
        if self.hilbert {
            words = layout::hilbert(&words, s);
        }
        if self.zinner {
            words = layout::zinner(&words, s);
        }
        let payload = if self.backend == Backend::Rc {
            rangecoder::encode_residuals(&words, s)
        } else if let Backend::Pco { level, delta } = self.backend {
            entropy::pco_compress(&words, self.pco_floats(), level, delta)
        } else {
            let bytes = match self.layout {
                Layout::Bytes => bytemuck::cast_slice::<u32, u8>(&words).to_vec(),
                Layout::Shuffle => layout::shuffle(&words),
                Layout::Bitshuffle => layout::bitshuffle(&words),
                Layout::Bytedelta => layout::shuffle_bytedelta(&words),
            };
            match self.backend {
                Backend::Store => bytes,
                Backend::Zstd(level) => entropy::zstd_compress(&bytes, level),
                Backend::Lz4 => entropy::lz4_compress(&bytes),
                Backend::Rc | Backend::Rcp | Backend::Pco { .. } => unreachable!(),
            }
        };
        let mut out = Vec::with_capacity(4 + side.len() + payload.len());
        out.extend_from_slice(&(side.len() as u32).to_le_bytes());
        out.extend_from_slice(&side);
        out.extend_from_slice(&payload);
        out
    }

    /// Whether pcodec sees the words as `f32` (the float bits as they are) or
    /// as `u32` (trimmed bits or residuals).
    fn pco_floats(&self) -> bool {
        self.transform == Transform::Raw && !self.trim
    }

    /// Decodes what [`Pipeline::encode`] produced.
    #[must_use]
    pub fn decode(&self, enc: &[u8], s: &Shape) -> Vec<u32> {
        let out = self.decode_grid(enc, s);
        // Integer chunks trimmed to a coarser grid: scale back.
        if self.trim && matches!(self.transform, Transform::Float { resid: Resid::Int, .. }) {
            let (g, int) = (i32::from(enc[4]), enc[5] == 1);
            if int && g > 0 {
                return out.into_iter().map(|b| predict::int_shift(b, g)).collect();
            }
        }
        out
    }

    fn decode_grid(&self, enc: &[u8], s: &Shape) -> Vec<u32> {
        let n = s.len();
        let side_len = u32::from_le_bytes(enc[0..4].try_into().unwrap()) as usize;
        let mut side = &enc[4..4 + side_len];
        let tz = if self.trim {
            let tz = u32::from(side[0]);
            side = &side[1..];
            tz
        } else {
            0
        };
        let int_mode = match self.transform {
            Transform::Float { resid: Resid::Int, .. } => {
                let m = side[0] == 1;
                side = &side[1..];
                Some(m)
            }
            _ => None,
        };
        // In integer mode the trim byte is the integer grid, handled in `decode`.
        let tz = if int_mode == Some(true) { 0 } else { tz };
        let w = 32 - tz;
        let payload = &enc[4 + side_len..];
        if let (Backend::Rcp, Transform::Float { pred, .. }) = (self.backend, self.transform) {
            return crate::fused::decode(side, payload, s, pred, tz, int_mode == Some(true));
        }
        let mut words = if self.backend == Backend::Rc {
            rangecoder::decode_residuals(payload, s)
        } else if let Backend::Pco { .. } = self.backend {
            entropy::pco_decompress(payload, self.pco_floats())
        } else {
            let raw_len = match self.layout {
                Layout::Bitshuffle => 32 * n.div_ceil(8),
                _ => 4 * n,
            };
            let bytes = match self.backend {
                Backend::Store => payload.to_vec(),
                Backend::Zstd(_) => entropy::zstd_decompress(payload, raw_len),
                Backend::Lz4 => entropy::lz4_decompress(payload),
                Backend::Rc | Backend::Rcp | Backend::Pco { .. } => unreachable!(),
            };
            match self.layout {
                Layout::Bytes => bytemuck::pod_collect_to_vec::<u8, u32>(&bytes),
                Layout::Shuffle => layout::unshuffle(&bytes, n),
                Layout::Bitshuffle => layout::unbitshuffle(&bytes, n),
                Layout::Bytedelta => layout::unshuffle_bytedelta(&bytes, n),
            }
        };
        if self.zinner {
            words = layout::unzinner(&words, s);
        }
        if self.hilbert {
            words = layout::unhilbert(&words, s);
        }
        match self.transform {
            Transform::Raw => words.iter().map(|&t| untrim(t, tz)).collect(),
            Transform::Fmap => words.iter().map(|&t| untrim(funmap_w(t, w), tz)).collect(),
            Transform::Int { fmap: m, pred, fold } => {
                let vals = predict::int_inverse(&words, s, pred, fold);
                if m {
                    vals.iter().map(|&v| untrim(funmap_w(v, w), tz)).collect()
                } else {
                    vals.iter().map(|&v| untrim(v, tz)).collect()
                }
            }
            Transform::Float { pred, resid } => {
                let resid = if int_mode == Some(false) { Resid::Smag } else { resid };
                predict::float_inverse(&words, side, s, pred, resid, tz)
            }
        }
    }
}
