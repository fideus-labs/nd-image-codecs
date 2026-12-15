//! Codestream writer: encodes 2D planes into a single-tile HTJ2K `.j2c`
//! codestream with always-on `TLM`/`PLT` indexing.
//!
//! The writer emits `SOC SIZ COD QCD CAP COM TLM / SOT PLT SOD <packets> EOC`
//! with RPCL progression by default, one quality layer, and cleanup-only HT
//! code-blocks — the same shape `OpenJPH` produces, plus the indexing
//! markers. Precincts are maximal unless [`EncodeParams::precincts`] gives
//! their sizes, in which case `COD` carries them (`Scod` bit 0) and each
//! precinct is one packet.

extern crate alloc;

use alloc::vec::Vec;

use ndic_core::{
    CoeffPlane, EncodeParams, Error, ProgressionOrder, Result, SampleType, precinct_exponents,
};
use ndic_htj2k::dwt;

use crate::geometry::{
    Band, bands_of_resolution, effective_cb, packet_sequence, precinct_block_range, precinct_grid,
};
use crate::markers::{
    self, Cap, Cod, ComponentSiz, Siz, com_payload, plt_payload, push_segment, tlm_payload,
};
use crate::packet::{BandBlocks, CodedBlock, packet_header};
use crate::quant::Quant;

/// The most bytes the writer puts in one `PLT` payload, the `Zplt` byte included, keeping each
/// segment within its 16-bit length.
const PLT_PAYLOAD_MAX: usize = 65_000;

/// The most packets one tile-part's `PLT` segments can index: 256 of them (`Zplt` is one
/// byte), each holding at most 64,999 one-byte entries. [`encode_image`] writes one tile-part,
/// so with `emit_tlm_plt` it refuses a stream whose [`packet_count`] exceeds this.
pub const MAX_INDEXED_PACKETS: usize = 256 * (PLT_PAYLOAD_MAX - 1);

/// The number of packets [`encode_image`] writes for `components` planes of `width` × `height`
/// samples under `params`: one per precinct of each resolution and component.
///
/// It is counted from the geometry alone, before any block is coded, and it bounds the
/// codestream's length from below: a packet header takes at least one byte, and with
/// `emit_tlm_plt` the packet's `PLT` entry takes one more. Saturates rather than overflowing.
///
/// # Errors
/// [`Error::InvalidArgument`] when [`precinct_exponents`] refuses `params.precincts` or
/// `params.xy_levels`.
pub fn packet_count(
    width: usize,
    height: usize,
    components: usize,
    params: &EncodeParams,
) -> Result<usize> {
    let levels = params.xy_levels;
    // Empty for maximal precincts, else one pair per resolution, as `Cod::precinct_exp` reads.
    let exponents = precinct_exponents(&params.precincts, levels)?;
    Ok((0..=levels)
        .map(|r| {
            let (ppx, ppy) = exponents.get(usize::from(r)).copied().unwrap_or((15, 15));
            let (nx, ny) = precinct_grid(width, height, levels, r, ppx, ppy);
            nx.saturating_mul(ny)
        })
        .fold(0usize, usize::saturating_add)
        .saturating_mul(components))
}

/// Encodes one or more equally-sized component planes into a codestream.
///
/// Components are coded independently (no colour transform), losslessly
/// with the 5/3 wavelet.
///
/// # Errors
/// [`Error::InvalidArgument`] on inconsistent inputs, including precinct
/// sizes or a level count [`precinct_exponents`] refuses, and precincts that
/// give more packets than `PLT` can index when `emit_tlm_plt` is set;
/// [`Error::Unsupported`] for parameter combinations the writer does not
/// support (9/7, multiple layers).
pub fn encode_image(
    comps: &[CoeffPlane<'_>],
    dtype: SampleType,
    params: &EncodeParams,
) -> Result<Vec<u8>> {
    encode_image_with_depth(comps, dtype.bit_depth(), dtype.is_signed(), params)
}

/// [`encode_image`] with an explicit `Ssiz` sample format instead of a
/// [`SampleType`].
///
/// JPEG 2000 declares per-component precision freely (1–38 bits), so callers
/// holding `i32` planes whose *actual* dynamic range is narrower — post
/// `nd_lift` coefficient planes above all — declare just the bits they use.
/// The 32-bit HT datapath admits declared depths up to `30 - X` bits, where
/// `X` is the 5/3 ranging gain (2–4 bits); a full 32-bit declaration is
/// rejected, values that *fit* a narrower declaration are not.
///
/// # Errors
/// See [`encode_image`]; additionally [`Error::InvalidArgument`] when a
/// sample falls outside the declared range and [`Error::Unsupported`] when
/// `bit_depth` exceeds the HT datapath.
#[allow(clippy::too_many_lines, clippy::similar_names)]
pub fn encode_image_with_depth(
    comps: &[CoeffPlane<'_>],
    bit_depth: u8,
    signed: bool,
    params: &EncodeParams,
) -> Result<Vec<u8>> {
    let Some(first) = comps.first() else {
        return Err(Error::InvalidArgument {
            message: "at least one component required".into(),
        });
    };
    let (width, height) = (first.width, first.height);
    if width == 0 || height == 0 {
        return Err(Error::InvalidArgument {
            message: "empty image".into(),
        });
    }
    if comps.iter().any(|c| c.width != width || c.height != height) {
        return Err(Error::InvalidArgument {
            message: "all components must have identical dimensions".into(),
        });
    }
    if params.wavelet != ndic_core::WaveletKind::Reversible53 {
        return Err(Error::Unsupported {
            message: "writer is lossless (5/3) only".into(),
        });
    }
    if params.quality_layers != 1 {
        return Err(Error::Unsupported {
            message: "writer emits a single quality layer".into(),
        });
    }
    let levels = params.xy_levels;
    // Empty for maximal precincts, otherwise one `(PPx, PPy)` per resolution. Every exponent
    // above resolution 0 is at least 1, which the band-coordinate halving below relies on.
    // This also refuses more levels than `COD` can declare, with or without precincts.
    let precincts = precinct_exponents(&params.precincts, levels)?;
    let (cbw, cbh) = (
        usize::from(params.code_block.0),
        usize::from(params.code_block.1),
    );
    if !(4..=1024).contains(&cbw)
        || !(4..=1024).contains(&cbh)
        || !cbw.is_power_of_two()
        || !cbh.is_power_of_two()
        || cbw * cbh > 4096
    {
        return Err(Error::InvalidArgument {
            message: "code-block sides must be powers of two in 4..=1024, area <= 4096".into(),
        });
    }

    if !(1..=38).contains(&bit_depth) {
        return Err(Error::InvalidArgument {
            message: "declared bit depth must be in 1..=38".into(),
        });
    }
    // Validate the sample range against the declared format; out-of-range
    // values would overflow the ranging bounds.
    let (lo, hi) = if signed {
        (-(1i64 << (bit_depth - 1)), (1i64 << (bit_depth - 1)) - 1)
    } else {
        (0, (1i64 << bit_depth) - 1)
    };
    for comp in comps {
        // A min/max reduction vectorizes, where an early-exit scan loads one sample at a time.
        let (min, max) = comp
            .samples
            .iter()
            .fold((i32::MAX, i32::MIN), |(min, max), &v| {
                (min.min(v), max.max(v))
            });
        if !comp.samples.is_empty() && (i64::from(min) < lo || i64::from(max) > hi) {
            return Err(Error::InvalidArgument {
                message: "sample outside the declared dtype range".into(),
            });
        }
    }

    let quant = check_datapath(levels, bit_depth)?;

    // `COD` is built first: it is where the reader takes each resolution's precinct exponents
    // from, so the writer reads them through the same `Cod::precinct_exp`.
    #[allow(clippy::cast_possible_truncation)] // cb sides are 4..=1024
    let (cbw_exp, cbh_exp) = (
        (cbw.trailing_zeros() - 2) as u8,
        (cbh.trailing_zeros() - 2) as u8,
    );
    let cod = Cod {
        scod: u8::from(!precincts.is_empty()),
        progression: progression_code(params.progression),
        layers: 1,
        mct: 0,
        decomps: levels,
        cb_width_exp: cbw_exp,
        cb_height_exp: cbh_exp,
        cb_style: 0x40
            | if params.cbstyle.vertically_causal {
                0x08
            } else {
                0
            },
        wavelet: 1,
        precincts,
    };
    if params.emit_tlm_plt {
        // Every packet takes at least one byte of `PLT`, so small precincts on a large plane can
        // need more entries than the tile-part's `PLT` segments hold. Counted from the geometry,
        // so such a stream is refused before any block is coded rather than after.
        let packets = packet_count(width, height, comps.len(), params)?;
        if packets > MAX_INDEXED_PACKETS {
            return Err(Error::InvalidArgument {
                message: format!(
                    "the precincts give {packets} packets, more than the {MAX_INDEXED_PACKETS} \
                     the PLT segments of one tile-part can index; use larger precincts, or \
                     write no PLT index"
                ),
            });
        }
    }

    let layouts: Vec<ResolutionLayout> = (0..=levels)
        .map(|r| ResolutionLayout::new(width, height, levels, r, &cod, (cbw, cbh)))
        .collect();

    // ---- per-component wavelet transform + block coding ---------------
    let mut resolutions: Vec<Vec<Vec<BandBlocks>>> = Vec::new(); // [comp][res][band]
    let mut coder = ndic_htj2k::BlockEncoder::new();
    for comp in comps {
        let mut plane = level_shifted(comp, bit_depth, signed);
        // The SIMD lane is bit-identical to the scalar reference
        // (differential-tested) and substantially faster.
        dwt::simd::forward_53(&mut plane, width, height, levels)?;
        let mut per_res = Vec::with_capacity(layouts.len());
        for layout in &layouts {
            let (ecbw, ecbh) = layout.cb;
            let mut band_blocks = Vec::with_capacity(layout.bands.len());
            for band in &layout.bands {
                band_blocks.push(code_band(
                    &mut coder, &plane, width, band, ecbw, ecbh, &quant,
                )?);
            }
            per_res.push(band_blocks);
        }
        resolutions.push(per_res);
    }

    // ---- packets in progression order ---------------------------------
    // A resolution wider or taller than its precinct size splits into several precincts, each a
    // packet holding its share of every band's code-blocks. That holds for explicit sizes and
    // for the maximal 2^15 alike.
    let packet_order = packet_sequence(
        cod.progression,
        comps.len(),
        levels,
        |r| {
            let (ppx, ppy) = cod.precinct_exp(r);
            precinct_grid(width, height, levels, r, ppx, ppy)
        },
        |r| cod.precinct_exp(r),
    );
    // Headers come first, so the tile-part's length and its PLT are known before any block data
    // is written, and the data moves once, straight into the codestream. Small precincts make a
    // packet per few samples, so what a packet keeps until then is its header bytes, in one
    // buffer shared by all, and its length; its blocks stay in the band grids.
    let mut headers = Vec::new();
    let mut header_ends = Vec::with_capacity(packet_order.len());
    let mut packet_lengths = Vec::with_capacity(packet_order.len());
    let mut body_len = 0usize;
    // The precinct a header is built from. Each block belongs to one precinct, so it moves in
    // from its grid and back out, never copied; the vectors are reused from packet to packet.
    let mut precinct: Vec<BandBlocks> = Vec::new();
    for &(c, r, px, py) in &packet_order {
        let layout = &layouts[usize::from(r)];
        let grids = &mut resolutions[c][usize::from(r)];
        precinct.resize_with(grids.len(), BandBlocks::default);
        for ((band, grid), held) in layout.bands.iter().zip(grids.iter_mut()).zip(&mut precinct) {
            let range = layout.precinct_range(band, px, py);
            (held.nx, held.ny) = (range.2, range.3);
            // Empty: the blocks went back after the previous packet.
            held.blocks
                .extend(grid_indices(range, grid.nx).map(|i| grid.blocks[i].take()));
        }
        let header_start = headers.len();
        headers.extend_from_slice(&packet_header(&precinct));
        header_ends.push(headers.len());
        let len = headers.len() - header_start
            + included(&precinct).map(|cb| cb.data.len()).sum::<usize>();
        #[allow(clippy::cast_possible_truncation)]
        packet_lengths.push(len as u32);
        body_len += len;
        for ((band, grid), held) in layout.bands.iter().zip(grids.iter_mut()).zip(&mut precinct) {
            let range = layout.precinct_range(band, px, py);
            for (i, block) in grid_indices(range, grid.nx).zip(held.blocks.drain(..)) {
                grid.blocks[i] = block;
            }
        }
    }

    // ---- tile-part header ---------------------------------------------
    let mut plt = Vec::new();
    if params.emit_tlm_plt {
        // A PLT payload is bounded by the 16-bit segment length; split the
        // packet list across as many PLT segments (Zplt 0, 1, ...) as needed.
        let mut zplt = 0u8;
        let mut start = 0usize;
        loop {
            let mut end = start;
            let mut payload_len = 1usize; // the Zplt byte
            while end < packet_lengths.len() {
                let bits = 32 - (packet_lengths[end] | 1).leading_zeros() as usize;
                let vlen = bits.div_ceil(7);
                if payload_len + vlen > PLT_PAYLOAD_MAX {
                    break;
                }
                payload_len += vlen;
                end += 1;
            }
            push_segment(
                &mut plt,
                markers::PLT,
                &plt_payload(zplt, &packet_lengths[start..end]),
            )?;
            start = end;
            if start >= packet_lengths.len() {
                break;
            }
            // Reached only with millions of packets, enough of them 128 bytes or longer that
            // their entries take two bytes or more.
            zplt = zplt.checked_add(1).ok_or_else(|| Error::InvalidArgument {
                message: format!(
                    "the {} packet lengths need more than the 256 PLT segments of one \
                     tile-part; use larger precincts, or write no PLT index",
                    packet_lengths.len()
                ),
            })?;
        }
    }
    let tile_part_len = 12 + plt.len() + 2 + body_len; // SOT seg + PLT + SOD + body
    // `Psot` and the `TLM` entry are 32-bit, so a single tile-part holds at most 4 GiB.
    let psot = u32::try_from(tile_part_len).map_err(|_| Error::Unsupported {
        message: "tile-part exceeds the 4 GiB a 32-bit Psot can declare".into(),
    })?;

    // ---- main header --------------------------------------------------
    let w32 = u32::try_from(width).map_err(|_| Error::InvalidArgument {
        message: "width exceeds u32".into(),
    })?;
    let h32 = u32::try_from(height).map_err(|_| Error::InvalidArgument {
        message: "height exceeds u32".into(),
    })?;
    let mut out = Vec::with_capacity(tile_part_len + 128);
    out.extend_from_slice(&markers::SOC.to_be_bytes());
    let siz = Siz {
        rsiz: 0x4000,
        xsiz: w32,
        ysiz: h32,
        xosiz: 0,
        yosiz: 0,
        xtsiz: w32,
        ytsiz: h32,
        xtosiz: 0,
        ytosiz: 0,
        comps: comps
            .iter()
            .map(|_| ComponentSiz {
                depth: bit_depth,
                signed,
                xr: 1,
                yr: 1,
            })
            .collect(),
    };
    push_segment(&mut out, markers::SIZ, &siz.to_bytes())?;
    push_segment(&mut out, markers::COD, &cod.to_bytes())?;
    push_segment(&mut out, markers::QCD, &quant.to_bytes())?;
    push_segment(
        &mut out,
        markers::CAP,
        &Cap::new(false, quant.magb()).to_bytes(),
    )?;
    push_segment(
        &mut out,
        markers::COM,
        &com_payload("nd-image-codecs ndic-codestream"),
    )?;
    if params.emit_tlm_plt {
        push_segment(&mut out, markers::TLM, &tlm_payload(&[psot]))?;
    }

    // ---- tile-part ----------------------------------------------------
    push_segment(
        &mut out,
        markers::SOT,
        &markers::Sot {
            isot: 0,
            psot,
            tpsot: 0,
            tnsot: 1,
        }
        .to_bytes(),
    )?;
    out.extend_from_slice(&plt);
    out.extend_from_slice(&markers::SOD.to_be_bytes());
    // Each packet's header, then its included blocks' data, band by band and each band's blocks
    // in raster order: the order `included` gave its length in.
    let mut header_start = 0;
    for (&(c, r, px, py), &header_end) in packet_order.iter().zip(&header_ends) {
        out.extend_from_slice(&headers[header_start..header_end]);
        header_start = header_end;
        let layout = &layouts[usize::from(r)];
        for (band, grid) in layout.bands.iter().zip(&resolutions[c][usize::from(r)]) {
            for i in grid_indices(layout.precinct_range(band, px, py), grid.nx) {
                if let Some(cb) = &grid.blocks[i] {
                    out.extend_from_slice(&cb.data);
                }
            }
        }
    }
    out.extend_from_slice(&markers::EOC.to_be_bytes());
    Ok(out)
}

/// One resolution's bands and how its precincts partition them into code-blocks.
struct ResolutionLayout {
    bands: Vec<Band>,
    /// The precinct exponents in band coordinates: a subband of a resolution above 0 has half
    /// the resolution's extent.
    band_exp: (u8, u8),
    /// The code-block size, no larger than the precinct in band coordinates (T.800 B.7).
    cb: (usize, usize),
}

impl ResolutionLayout {
    fn new(
        width: usize,
        height: usize,
        levels: u8,
        r: u8,
        cod: &Cod,
        (cbw, cbh): (usize, usize),
    ) -> Self {
        let (ppx, ppy) = cod.precinct_exp(r);
        // Every exponent above resolution 0 is at least 1, which `precinct_exponents` checks.
        let halved = u8::from(r > 0);
        Self {
            bands: bands_of_resolution(width, height, levels, r),
            band_exp: (ppx - halved, ppy - halved),
            cb: effective_cb(cbw, cbh, ppx, ppy, r),
        }
    }

    /// The `(bx0, by0, nx, ny)` range of `band`'s code-blocks that precinct `(px, py)` holds.
    fn precinct_range(&self, band: &Band, px: usize, py: usize) -> (usize, usize, usize, usize) {
        let ((bpx, bpy), (cbw, cbh)) = (self.band_exp, self.cb);
        precinct_block_range(band.w, band.h, bpx, bpy, px, py, cbw, cbh)
    }
}

/// The indices, in raster order, of the `(bx0, by0, nx, ny)` range of a block grid `grid_nx`
/// blocks wide.
fn grid_indices(
    (bx0, by0, nx, ny): (usize, usize, usize, usize),
    grid_nx: usize,
) -> impl Iterator<Item = usize> {
    (by0..by0 + ny).flat_map(move |by| (bx0..bx0 + nx).map(move |bx| by * grid_nx + bx))
}

/// The included code-blocks of a precinct's bands, in the order their data follows the packet
/// header.
fn included(bands: &[BandBlocks]) -> impl Iterator<Item = &CodedBlock> {
    bands.iter().flat_map(|band| band.blocks.iter().flatten())
}

/// Progression order code for `SGcod`.
fn progression_code(p: ProgressionOrder) -> u8 {
    match p {
        ProgressionOrder::Lrcp => 0,
        ProgressionOrder::Rlcp => 1,
        ProgressionOrder::Rpcl => 2,
        ProgressionOrder::Pcrl => 3,
        ProgressionOrder::Cprl => 4,
    }
}

/// The reversible quantization for `levels` decompositions of `bit_depth` samples, refused when
/// a subband would exceed the 32-bit HT datapath.
///
/// [`encode_image_with_depth`] applies it to every stream, and a reduced-resolution read of a
/// [`StoredPlane`](crate::container::StoredPlane) to the plane it lifts, so a caller that
/// stores a plane instead of coding it checks the plane's [`sample_depth`] with it first.
///
/// # Errors
/// [`Error::Unsupported`] when `K_max` exceeds 30.
pub fn check_datapath(levels: u8, bit_depth: u8) -> Result<Quant> {
    let quant = Quant::reversible(levels, bit_depth, false)?;
    // The scalar HT coder uses a 32-bit datapath: K_max <= 30.
    let k_max_max = (0..=levels)
        .flat_map(|r| (u8::from(r > 0)..=if r > 0 { 3 } else { 0 }).map(move |b| (r, b)))
        .map(|(r, b)| quant.k_max(r, b))
        .max()
        .unwrap_or(0);
    if k_max_max > 30 {
        return Err(Error::Unsupported {
            message: "bit depth exceeds the 32-bit HT datapath (K_max > 30)".into(),
        });
    }
    Ok(quant)
}

/// The narrowest `Ssiz` depth covering the samples' actual range.
#[must_use]
pub fn sample_depth(samples: &[i32], signed: bool) -> u8 {
    let (lo, hi) = samples
        .iter()
        .fold((0i32, 0i32), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    // Both bounds are non-negative here, so a bit length is `32 - leading_zeros`. The signed
    // range also needs a sign bit and must hold `!lo = -lo - 1`, the largest magnitude below zero.
    let bit_len = |v: i32| 32 - v.leading_zeros();
    let depth = if signed {
        bit_len(hi.max(!lo)) + 1
    } else {
        bit_len(hi)
    };
    #[allow(clippy::cast_possible_truncation)] // clamped to 1..=32
    {
        depth.clamp(1, 32) as u8
    }
}

/// Applies the DC level shift and returns an owned working plane.
fn level_shifted(comp: &CoeffPlane<'_>, bit_depth: u8, signed: bool) -> Vec<i32> {
    let mut v = comp.samples.to_vec();
    if !signed {
        let half = 1i32 << (bit_depth - 1);
        for s in &mut v {
            *s -= half;
        }
    }
    v
}

/// Codes every code-block of one band from the Mallat plane.
fn code_band(
    coder: &mut ndic_htj2k::BlockEncoder,
    plane: &[i32],
    plane_width: usize,
    band: &Band,
    cbw: usize,
    cbh: usize,
    quant: &Quant,
) -> Result<BandBlocks> {
    let (nx, ny) = band.grid(cbw, cbh);
    let mut blocks = Vec::with_capacity(nx * ny);
    let k_max = quant.k_max(band.res, band.band);
    let shift = 31 - u32::from(k_max);
    // One block buffer for the whole band. The copy below writes every sample, so a reused
    // buffer needs no zeroing between blocks.
    let mut buf: Vec<u32> = Vec::new();
    for by in 0..ny {
        for bx in 0..nx {
            let r = band.block_rect(bx, by, cbw, cbh);
            buf.resize(r.w * r.h, 0);
            let mut mv = 0u32;
            for y in 0..r.h {
                // Row slices hoist the index math and bounds checks out of the sample loop.
                let src_start = (band.y0 + r.y + y) * plane_width + band.x0 + r.x;
                let src = &plane[src_start..src_start + r.w];
                let dst = &mut buf[y * r.w..(y + 1) * r.w];
                for (d, &s) in dst.iter_mut().zip(src) {
                    let sm = ndic_htj2k::coeff_to_sign_magnitude(s, shift);
                    mv |= sm & 0x7FFF_FFFF;
                    *d = sm;
                }
            }
            if mv < (1 << shift) {
                blocks.push(None); // nothing significant at any coded bitplane
                continue;
            }
            let data = coder.encode(&buf, r.w, r.h, r.w, u32::from(k_max) - 1)?;
            #[allow(clippy::cast_possible_truncation)]
            blocks.push(Some(CodedBlock {
                missing_msbs: k_max - 1,
                num_passes: 1,
                len_cleanup: data.len() as u32,
                len_refinement: 0,
                data,
            }));
        }
    }
    Ok(BandBlocks { nx, ny, blocks })
}
