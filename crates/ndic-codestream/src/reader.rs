//! Codestream reader: a pull parser over an in-memory codestream with a
//! `TLM`/`PLT`-driven packet index and partial (by-resolution) decode.
//!
//! Supported scope: a single tile, HT blocks, one quality layer, reversible
//! 5/3, no component subsampling. The image may start anywhere on the
//! reference grid (`XOsiz`, `YOsiz` of any parity), and the tile grid may
//! start anywhere `SIZ` allows (`XTOsiz <= XOsiz`, `YTOsiz <= YOsiz`): with
//! one tile the image area `[XOsiz, Xsiz) x [YOsiz, Ysiz)` is the tile, so
//! the tile-grid origin and the tile size enter no formula. Several tiles
//! are [`Error::Unsupported`]. Precincts may be explicit under LRCP, RLCP and
//! RPCL. Multi-component streams decode independently, with the reversible
//! colour transform (RCT) inverted when `COD` signals it.
//!
//! The geometry is that of [`crate::geometry`], on the reference grid, and
//! the inverse transform is `ndic_htj2k::dwt::simd::inverse_53_at`. A
//! decoded image is `Xsiz - XOsiz` by `Ysiz - YOsiz` samples; at a reduced
//! resolution `r` it is `ceil(Xsiz / 2^k) - ceil(XOsiz / 2^k)` wide with
//! `k = levels - r`, which can be one less than halving the width `k` times
//! and can be zero.

extern crate alloc;

use alloc::borrow::Cow;
use alloc::vec::Vec;

use ndic_core::{Error, Result};
use ndic_htj2k::{BlockPasses, dwt};

use crate::geometry::{
    Canvas, PrecinctGrid, bands_of_resolution, effective_cb, packet_sequence, precinct_block_range,
    precinct_grid,
};
use crate::markers::{self, Cap, Cod, Siz, Sot, parse_com, parse_plt, parse_tlm};
use crate::packet::{ParseBand, parse_packet_header};
use crate::quant::Quant;

fn err(offset: usize, message: &str) -> Error {
    Error::Codestream {
        offset,
        message: message.into(),
    }
}

/// The payload of the marker segment at `pos` whose `Lmar` is `len`, paired
/// with the offset of the byte just past the segment.
///
/// Both come out of one slicing operation. The payload is taken from `data`
/// once, and the position the caller resumes at is read back off *that
/// slice* with [`slice::subslice_range`] instead of being recomputed as
/// `pos + 2 + len`: a cursor derived from the bytes that were actually
/// parsed cannot drift from them the way a second, independent expression
/// can. `None` covers exactly the two malformed shapes the callers reject —
/// an `Lmar` smaller than the two length bytes it counts itself (an
/// inverted range) and a segment running past the end of `data`.
fn segment(data: &[u8], pos: usize, len: usize) -> Option<(&[u8], usize)> {
    let payload = data.get(pos + 4..pos + 2 + len)?;
    Some((payload, data.subslice_range(payload)?.end))
}

/// One tile-part located during parsing.
#[derive(Debug, Clone)]
pub struct TilePart {
    /// The `SOT` fields.
    pub sot: Sot,
    /// Offset of the `SOT` marker in the codestream.
    pub offset: usize,
    /// Packet-body byte range within the codestream.
    pub body: core::ops::Range<usize>,
    /// Packet lengths from `PLT` segments, in order (empty if absent).
    pub plt: Vec<u32>,
}

/// A parsed codestream: main-header parameters plus located tile-parts.
#[derive(Debug)]
pub struct Codestream<'a> {
    data: &'a [u8],
    /// Bytes this codestream spans from its first byte (`SOC`) through `EOC`.
    /// For a [`Codestream::parse_prefix`] of a truncated stream this is the
    /// *declared* extent (from `Psot`), which may exceed the bytes on hand.
    total_len: usize,
    /// The `SIZ` marker.
    pub siz: Siz,
    /// The `COD` marker.
    pub cod: Cod,
    /// The `QCD` parameters.
    pub quant: Quant,
    /// The `CAP` marker, when present.
    pub cap: Option<Cap>,
    /// Comment text from `COM`, when present.
    pub comment: Option<alloc::string::String>,
    /// Tile-part lengths from `TLM` (empty if absent).
    pub tlm: Vec<u32>,
    /// Offset of the first `SOT` (end of the main header).
    pub first_tile_offset: usize,
    /// Tile-parts in codestream order.
    pub tile_parts: Vec<TilePart>,
}

/// One packet's byte span, from the `TLM`/`PLT` index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PacketSpan {
    /// Component of the packet.
    pub comp: usize,
    /// Resolution of the packet.
    pub res: u8,
    /// Precinct grid position `(px, py)` within the resolution, from 0: its
    /// place in [`Codestream::precinct_grid`], not its absolute index in the
    /// resolution's partition.
    pub precinct: (usize, usize),
    /// Byte offset within the codestream.
    pub offset: usize,
    /// Packet length (header + bodies).
    pub len: usize,
}

/// A fully or partially decoded image.
#[derive(Debug, Clone)]
pub struct Decoded {
    /// Decoded width (of the requested resolution). Zero when the image has
    /// no sample at that resolution, which only an image that does not start
    /// at the origin can have.
    pub width: usize,
    /// Decoded height.
    pub height: usize,
    /// One plane per component.
    pub comps: Vec<Vec<i32>>,
}

impl<'a> Codestream<'a> {
    /// Parses the main header and locates every tile-part.
    ///
    /// # Errors
    /// [`Error::Codestream`] on malformed streams, [`Error::Unsupported`]
    /// for syntax outside the reader's supported scope.
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        Self::parse_impl(data, true)
    }

    /// Parses a codestream **prefix**: a truncated stream whose main header
    /// and tile-part headers are intact but whose packet bodies (and `EOC`)
    /// may be cut short — the shape a byte-range plan fetches.
    ///
    /// Tile-part [`TilePart::body`] ranges keep their *declared* extent (from
    /// `Psot`), so [`Codestream::packet_index`] still reconstructs the full
    /// packet map from a header-only prefix; decode clamps reads to the bytes
    /// on hand and [`Codestream::decode_to_resolution`] stops at the last
    /// resolution the prefix covers.
    ///
    /// # Errors
    /// [`Error::Codestream`] when even the retained headers are malformed.
    pub fn parse_prefix(data: &'a [u8]) -> Result<Self> {
        Self::parse_impl(data, false)
    }

    #[allow(clippy::too_many_lines)]
    fn parse_impl(data: &'a [u8], strict: bool) -> Result<Self> {
        let rd16 = |pos: usize| -> Result<u16> {
            data.get(pos..pos + 2)
                .map(|b| u16::from_be_bytes([b[0], b[1]]))
                .ok_or_else(|| err(pos, "unexpected end of codestream"))
        };
        if rd16(0)? != markers::SOC {
            return Err(err(0, "missing SOC"));
        }
        let mut pos = 2;
        let mut siz = None;
        let mut cod = None;
        let mut quant = None;
        let mut cap = None;
        let mut comment = None;
        let mut tlm = Vec::new();

        // ---- main header ----------------------------------------------
        loop {
            let marker = rd16(pos)?;
            if marker == markers::SOT {
                break;
            }
            if marker < 0xFF00 {
                return Err(err(pos, "expected a marker in the main header"));
            }
            let len = usize::from(rd16(pos + 2)?);
            let Some((payload, next)) = segment(data, pos, len) else {
                return Err(err(pos, "marker segment length out of bounds"));
            };
            match marker {
                markers::SIZ => siz = Some(Siz::parse(payload, pos)?),
                markers::COD => cod = Some(Cod::parse(payload, pos)?),
                markers::QCD => quant = Some(Quant::parse(payload, pos)?),
                markers::CAP => cap = Some(Cap::parse(payload, pos)?),
                markers::COM => comment = Some(parse_com(payload)),
                markers::TLM => {
                    for (_, l) in parse_tlm(payload, pos)? {
                        tlm.push(l);
                    }
                }
                markers::COC | markers::QCC => {
                    return Err(Error::Unsupported {
                        message: "per-component COC/QCC overrides".into(),
                    });
                }
                _ => {} // skip unknown segments (PPM, CRG, ...)
            }
            pos = next;
        }

        let siz = siz.ok_or_else(|| err(pos, "missing SIZ"))?;
        let cod = cod.ok_or_else(|| err(pos, "missing COD"))?;
        let quant = quant.ok_or_else(|| err(pos, "missing QCD"))?;
        let first_tile_offset = pos;

        // ---- tile-parts ------------------------------------------------
        let mut tile_parts: Vec<TilePart> = Vec::new();
        let total_len;
        // The declared full-stream extent from the tile-parts on hand:
        // `Psot`-carrying tile-parts end at a known byte and the last one is
        // followed by `EOC`; an open-ended (`Psot == 0`) tile-part in a
        // prefix declares nothing beyond the bytes present, so its extent
        // is just what we hold (no phantom `EOC` accounting).
        let declared_len = |tile_parts: &[TilePart]| {
            tile_parts
                .iter()
                .map(|tp| {
                    if tp.sot.psot == 0 {
                        tp.body.end
                    } else {
                        tp.body.end + 2
                    }
                })
                .max()
                .unwrap_or(data.len())
        };
        loop {
            if !strict && pos >= data.len() {
                // The prefix ends inside (or exactly at the end of) a packet
                // body; the declared extent still tells the full stream size.
                total_len = declared_len(&tile_parts);
                break;
            }
            let marker = match rd16(pos) {
                Ok(marker) => marker,
                Err(_) if !strict => {
                    total_len = declared_len(&tile_parts);
                    break;
                }
                Err(e) => return Err(e),
            };
            if marker == markers::EOC {
                total_len = pos + 2;
                break;
            }
            if marker != markers::SOT {
                return Err(err(pos, "expected SOT or EOC"));
            }
            let sot_off = pos;
            let lsot = usize::from(rd16(pos + 2)?);
            if lsot != 10 {
                return Err(err(pos, "SOT with unexpected length"));
            }
            let sot_payload = data
                .get(pos + 4..pos + 12)
                .ok_or_else(|| err(pos, "truncated SOT segment"))?;
            let sot = Sot::parse(sot_payload, pos)?;
            pos += 12;

            // Tile-part header markers until SOD.
            let mut plt = Vec::new();
            loop {
                let marker = rd16(pos)?;
                if marker == markers::SOD {
                    pos += 2;
                    break;
                }
                let len = usize::from(rd16(pos + 2)?);
                let Some((payload, next)) = segment(data, pos, len) else {
                    return Err(err(pos, "tile-part marker length out of bounds"));
                };
                match marker {
                    markers::PLT => plt.extend(parse_plt(payload, pos)?),
                    markers::COD | markers::QCD | markers::COC | markers::QCC => {
                        return Err(Error::Unsupported {
                            message: "tile-part coding-style overrides".into(),
                        });
                    }
                    _ => {}
                }
                pos = next;
            }

            let body_end = if sot.psot == 0 {
                // Open-ended last tile-part: runs to EOC (which a prefix
                // may not carry).
                if strict || data.ends_with(&markers::EOC.to_be_bytes()) {
                    data.len().saturating_sub(2)
                } else {
                    data.len()
                }
            } else {
                sot_off + sot.psot as usize
            };
            if body_end < pos || (strict && body_end > data.len()) {
                return Err(err(sot_off, "Psot out of bounds"));
            }
            tile_parts.push(TilePart {
                sot,
                offset: sot_off,
                body: pos..body_end,
                plt,
            });
            pos = body_end;
        }

        Ok(Self {
            data,
            total_len,
            siz,
            cod,
            quant,
            cap,
            comment,
            tlm,
            first_tile_offset,
            tile_parts,
        })
    }

    /// Bytes the whole codestream spans, `SOC` through `EOC` inclusive.
    ///
    /// After [`Codestream::parse`] this is the consumed length — callers
    /// walking concatenated codestreams resume at the next byte. After
    /// [`Codestream::parse_prefix`] it is the *declared* full-stream length,
    /// which the bytes on hand may not reach.
    #[must_use]
    pub fn total_len(&self) -> usize {
        self.total_len
    }

    /// The image area on the reference grid, `[XOsiz, Xsiz) x [YOsiz, Ysiz)`.
    ///
    /// With one tile and no subsampling this is also the tile and every
    /// tile-component, so it is all the geometry needs. The tile-grid fields
    /// of `SIZ` are deliberately not read here.
    #[must_use]
    pub fn canvas(&self) -> Canvas {
        Canvas {
            x0: self.siz.xosiz as usize,
            y0: self.siz.yosiz as usize,
            x1: self.siz.xsiz as usize,
            y1: self.siz.ysiz as usize,
        }
    }

    /// Validates that the stream is within the supported decoding scope.
    fn check_supported(&self) -> Result<()> {
        // One tile, wherever the image and the tile grid start. `Siz::parse` has already
        // refused a tile-grid origin past the image origin, so a single tile is the image
        // area; `tile_grid` subtracts and cannot wrap.
        let (tiles_x, tiles_y) = self.siz.tile_grid();
        if (tiles_x, tiles_y) != (1, 1) {
            return Err(Error::Unsupported {
                message: alloc::format!("multi-tile codestreams ({tiles_x}x{tiles_y} tiles)"),
            });
        }
        if self.siz.comps.iter().any(|c| c.xr != 1 || c.yr != 1) {
            return Err(Error::Unsupported {
                message: "component subsampling".into(),
            });
        }
        if !self.cod.is_ht() {
            return Err(Error::Unsupported {
                message: "non-HT (legacy J2K-1) block coding".into(),
            });
        }
        if self.cod.wavelet != 1 || self.quant.style != 0 {
            return Err(Error::Unsupported {
                message: "irreversible (9/7) codestreams".into(),
            });
        }
        if self.cod.layers != 1 {
            return Err(Error::Unsupported {
                message: "multiple quality layers".into(),
            });
        }
        if matches!(self.cod.progression, 3 | 4) && self.cod.scod & 1 != 0 {
            return Err(Error::Unsupported {
                message: "PCRL/CPRL with explicit precinct sizes".into(),
            });
        }
        Ok(())
    }

    /// Precinct grid of resolution `r`. A [`PacketSpan::precinct`] `(px, py)`
    /// is a position in this grid: precinct `(px0 + px, py0 + py)` of the
    /// resolution's partition.
    #[must_use]
    pub fn precinct_grid(&self, r: u8) -> PrecinctGrid {
        let (ppx, ppy) = self.cod.precinct_exp(r);
        precinct_grid(self.canvas(), self.cod.decomps, r, ppx, ppy)
    }

    /// The packet visit order: `(comp, res, px, py)` per the progression
    /// (T.800 §B.12, single tile, one layer).
    fn packet_sequence(&self) -> Vec<(usize, u8, usize, usize)> {
        packet_sequence(
            self.cod.progression,
            self.siz.comps.len(),
            self.cod.decomps,
            self.canvas(),
            |r| self.cod.precinct_exp(r),
        )
    }

    /// Reconstructs the packet index purely from `TLM`/`PLT` — no packet
    /// header is decoded.
    ///
    /// # Errors
    /// [`Error::Unsupported`] when the stream carries no `TLM`/`PLT`;
    /// [`Error::Codestream`] when the index is inconsistent.
    pub fn packet_index(&self) -> Result<Vec<PacketSpan>> {
        self.check_supported()?;
        // A tile-part with no packet needs no entry: an encoder that writes a tile-part per
        // resolution writes an empty one for a resolution with no sample.
        if self
            .tile_parts
            .iter()
            .any(|tp| tp.plt.is_empty() && !tp.body.is_empty())
        {
            return Err(Error::Unsupported {
                message: "codestream has no PLT index".into(),
            });
        }
        // Cross-check TLM against the located tile-parts when present.
        if !self.tlm.is_empty() {
            let mut off = self.first_tile_offset;
            for (i, &len) in self.tlm.iter().enumerate() {
                let Some(tp) = self.tile_parts.get(i) else {
                    return Err(err(off, "TLM lists more tile-parts than found"));
                };
                if tp.offset != off {
                    return Err(err(off, "TLM offsets disagree with SOT positions"));
                }
                off += len as usize;
            }
        }

        // Count the packets the geometry implies before building their order: a hostile `SIZ`
        // with small precincts implies more than memory holds, and `PLT` says how many there
        // are. Overflow is "more than `PLT` lists".
        let listed: usize = self.tile_parts.iter().map(|tp| tp.plt.len()).sum();
        let expected = (0..=self.cod.decomps).try_fold(0usize, |n, r| {
            let grid = self.precinct_grid(r);
            grid.nx
                .checked_mul(grid.ny)?
                .checked_mul(self.siz.comps.len())?
                .checked_add(n)
        });
        match expected {
            Some(expected) if listed > expected => {
                return Err(err(
                    self.first_tile_offset,
                    "PLT lists more packets than expected",
                ));
            }
            Some(expected) if listed == expected => {}
            _ => {
                return Err(err(
                    self.data.len(),
                    "PLT covers fewer packets than expected",
                ));
            }
        }

        let order = self.packet_sequence();
        let mut spans = Vec::with_capacity(order.len());
        let mut oi = 0;
        for tp in &self.tile_parts {
            let mut off = tp.body.start;
            for &len in &tp.plt {
                let Some(&(comp, res, px, py)) = order.get(oi) else {
                    return Err(err(off, "PLT lists more packets than expected"));
                };
                spans.push(PacketSpan {
                    comp,
                    res,
                    precinct: (px, py),
                    offset: off,
                    len: len as usize,
                });
                off += len as usize;
                oi += 1;
            }
            if off != tp.body.end {
                return Err(err(off, "PLT lengths do not cover the tile-part body"));
            }
        }
        if oi != order.len() {
            return Err(err(
                self.data.len(),
                "PLT covers fewer packets than expected",
            ));
        }
        Ok(spans)
    }

    /// Decodes the full image.
    ///
    /// # Errors
    /// See [`Codestream::decode_to_resolution`].
    pub fn decode(&self) -> Result<Decoded> {
        self.decode_to_resolution(self.cod.decomps)
    }

    /// Decodes resolutions `0..=max_res`, returning the reduced image.
    ///
    /// The result is the image area at that resolution,
    /// `[ceil(XOsiz / 2^k), ceil(Xsiz / 2^k))` by the same in y with
    /// `k = levels - max_res`. For an image that does not start at the origin
    /// it can hold no sample: the result then has a zero width or height and
    /// empty planes.
    ///
    /// # Errors
    /// [`Error::Codestream`] on malformed packets or block data.
    #[allow(clippy::too_many_lines, clippy::similar_names)]
    pub fn decode_to_resolution(&self, max_res: u8) -> Result<Decoded> {
        self.check_supported()?;
        let max_res = max_res.min(self.cod.decomps);
        let levels = self.cod.decomps;
        let canvas = self.canvas();
        let width = canvas.width();
        let height = canvas.height();
        let ncomps = self.siz.comps.len();
        // The region to return, on the grid of resolution `max_res`. When it is empty so is
        // every lower resolution, and there is no packet to read and nothing to transform.
        let out_region = canvas.resolution(levels, max_res);
        let (out_w, out_h) = (out_region.width(), out_region.height());
        if out_region.is_empty() {
            return Ok(Decoded {
                width: out_w,
                height: out_h,
                comps: alloc::vec![Vec::new(); ncomps],
            });
        }

        // Concatenated packet bodies across tile-parts, clamped to the bytes
        // on hand (a parsed prefix declares more body than it carries). A
        // single tile-part's body is already contiguous, so it is borrowed.
        let clamped = |tp: &TilePart| {
            &self.data[tp.body.start.min(self.data.len())..tp.body.end.min(self.data.len())]
        };
        let body: Cow<'_, [u8]> = match self.tile_parts.as_slice() {
            [tp] => Cow::Borrowed(clamped(tp)),
            tps => {
                let mut body = Vec::new();
                for tp in tps {
                    body.extend_from_slice(clamped(tp));
                }
                Cow::Owned(body)
            }
        };

        let mut planes = alloc::vec![alloc::vec![0i32; width * height]; ncomps];
        let (cbw_n, cbh_n) = self.cod.cb_size();
        let uses_sop = self.cod.scod & 2 != 0;
        let uses_eph = self.cod.scod & 4 != 0;
        let stripe_causal = self.cod.stripe_causal();

        // Stop after the last packet the requested resolutions need: under
        // LRCP/RLCP/RPCL that is the last packet before any higher
        // resolution, under PCRL/CPRL the last component's. This is what
        // makes a byte-range *prefix* decodable — the packets past it need
        // not exist.
        let sequence = self.packet_sequence();
        let last_needed = sequence.iter().rposition(|&(_, res, _, _)| res <= max_res);

        let mut cursor = 0usize;
        // One block buffer for the whole decode. `decode_block` fully overwrites its
        // `width x height` region, so a reused buffer needs no zeroing between blocks.
        let mut out: Vec<u32> = Vec::new();
        let mut block_decoder = ndic_htj2k::BlockDecoder::new();
        for (i, (comp, res, ppx_i, ppy_i)) in sequence.into_iter().enumerate() {
            if last_needed.is_none_or(|last| i > last) {
                break;
            }
            if cursor > body.len() {
                return Err(err(cursor, "packet body truncated"));
            }
            let bands = bands_of_resolution(canvas, levels, res);
            let (ppx, ppy) = self.cod.precinct_exp(res);
            let (ecbw, ecbh) = effective_cb(cbw_n, cbh_n, ppx, ppy, res);
            // The packet's precinct by its absolute index in the resolution's partition,
            // which is anchored at coordinate 0 and not at the resolution's first sample.
            let grid = precinct_grid(canvas, levels, res, ppx, ppy);
            let (px, py) = (grid.px0 + ppx_i, grid.py0 + ppy_i);
            // Per band: the precinct's aligned code-block sub-grid
            // (origin bx0/by0 and extent nx/ny in the band's global grid).
            // Cod::parse rejects zero exponents above resolution 0, so
            // the saturation here is belt-and-braces only.
            let shift = u8::from(res > 0);
            let sub_grids: Vec<(usize, usize, usize, usize)> = bands
                .iter()
                .map(|b| {
                    precinct_block_range(
                        b,
                        ppx.saturating_sub(shift),
                        ppy.saturating_sub(shift),
                        px,
                        py,
                        ecbw,
                        ecbh,
                    )
                })
                .collect();
            let parse_bands: Vec<ParseBand> = bands
                .iter()
                .zip(&sub_grids)
                .map(|(b, &(_, _, nx, ny))| ParseBand {
                    nx,
                    ny,
                    k_max: self.quant.k_max(b.res, b.band),
                })
                .collect();

            let packet =
                parse_packet_header(&body[cursor..], &parse_bands, uses_sop, uses_eph, cursor)?;
            let mut p = cursor + packet.header_len;

            for blk in &packet.blocks {
                let band = &bands[blk.band];
                let (bx0, by0, _, _) = sub_grids[blk.band];
                let rect = band.block_rect(bx0 + blk.bx, by0 + blk.by, ecbw, ecbh);
                let seg_len = (blk.len_cleanup + blk.len_refinement) as usize;
                let Some(seg) = body.get(p..p + seg_len) else {
                    return Err(err(p, "packet body truncated"));
                };
                p += seg_len;
                if res > max_res {
                    continue;
                }

                out.resize(rect.w * rect.h, 0);
                block_decoder.decode(
                    seg,
                    &mut out,
                    rect.w,
                    rect.h,
                    rect.w,
                    u32::from(blk.missing_msbs),
                    &BlockPasses {
                        num_passes: u32::from(blk.num_passes),
                        len_cleanup: blk.len_cleanup as usize,
                        len_refinement: blk.len_refinement as usize,
                    },
                    stripe_causal,
                )?;

                let k_max = self.quant.k_max(band.res, band.band);
                let shift = 31 - u32::from(k_max);
                // A slice, not the `Vec`, so its pointer and length stay in registers across the
                // stores. Row slices hoist the index math and bounds checks out of the sample loop.
                let plane = planes[comp].as_mut_slice();
                for y in 0..rect.h {
                    let dst_start = (band.y0 + rect.y + y) * width + band.x0 + rect.x;
                    let dst = &mut plane[dst_start..dst_start + rect.w];
                    let src = &out[y * rect.w..(y + 1) * rect.w];
                    for (d, &s) in dst.iter_mut().zip(src) {
                        *d = ndic_htj2k::sign_magnitude_to_coeff(s, shift);
                    }
                }
            }
            cursor = p;
        }

        // Inverse wavelet over the decoded region: the top left of the Mallat plane, whose
        // first sample is at the resolution's own origin. That origin decides which samples
        // of each level are low-pass.
        let out_origin = (out_region.x0, out_region.y0);
        let mut comps_out = Vec::with_capacity(ncomps);
        for plane in &mut planes {
            // At full width the region is the plane's leading rows, so it is taken in place
            // rather than copied into a fresh buffer.
            let mut region = if out_w == width {
                let mut region = core::mem::take(plane);
                region.truncate(out_w * out_h);
                region
            } else {
                let mut region = alloc::vec![0i32; out_w * out_h];
                for y in 0..out_h {
                    region[y * out_w..(y + 1) * out_w]
                        .copy_from_slice(&plane[y * width..y * width + out_w]);
                }
                region
            };
            dwt::simd::inverse_53_at(&mut region, out_origin, out_w, out_h, max_res)?;
            comps_out.push(region);
        }

        // Inverse RCT, then the DC level un-shift with clamping. Both wrap, as the inverse
        // lifting does: a hostile stream can declare 31 magnitude bits, or a depth past 31 bits,
        // which no valid one reaches, and a build with overflow checks must not panic on it. A
        // build without them already wrapped, so the samples do not change.
        if self.cod.mct == 1 && ncomps >= 3 {
            let (y_plane, rest) = comps_out.split_at_mut(1);
            let (cb_plane, cr_plane) = rest.split_at_mut(1);
            for ((y, cb), cr) in y_plane[0]
                .iter_mut()
                .zip(cb_plane[0].iter_mut())
                .zip(cr_plane[0].iter_mut())
            {
                let g = y.wrapping_sub(cb.wrapping_add(*cr) >> 2);
                let r = cr.wrapping_add(g);
                let bl = cb.wrapping_add(g);
                *y = r;
                *cb = g;
                *cr = bl;
            }
        }
        for (ci, plane) in comps_out.iter_mut().enumerate() {
            let cs = self.siz.comps[ci.min(self.siz.comps.len() - 1)];
            if !cs.signed {
                let half = 1i32.wrapping_shl(u32::from(cs.depth) - 1);
                // An i32 sample never exceeds a wider depth's maximum, so the bound saturates at
                // i32::MAX and the clamp runs in 32-bit lanes, four samples per vector.
                let max = i32::try_from((1i64 << cs.depth) - 1).unwrap_or(i32::MAX);
                for v in plane.iter_mut() {
                    *v = v.wrapping_add(half).clamp(0, max);
                }
            }
        }

        Ok(Decoded {
            width: out_w,
            height: out_h,
            comps: comps_out,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `segment` must answer exactly what the `pos + 2 + len` arithmetic it
    /// replaced answered — including on the shapes that arithmetic rejected
    /// with an explicit `len < 2` guard.
    #[test]
    fn segment_payload_and_cursor_match_the_declared_length() {
        let data: Vec<u8> = (0u8..32).collect();
        // `Lmar` counts its own two bytes: the payload spans
        // `[pos + 4, pos + 2 + len)` and the next marker sits at its end.
        assert_eq!(segment(&data, 4, 10), Some((&data[8..16], 16)));
        // `Lmar == 2` is an empty but well-formed payload (bare `COM`s).
        assert_eq!(segment(&data, 4, 2), Some((&data[8..8], 8)));
        // A segment ending exactly at the last byte still parses.
        assert_eq!(segment(&data, 4, 26), Some((&data[8..32], 32)));
        // One byte past the end does not.
        assert_eq!(segment(&data, 4, 27), None);
        // `Lmar` below the two bytes it counts itself.
        assert_eq!(segment(&data, 4, 1), None);
        assert_eq!(segment(&data, 4, 0), None);
    }
}
