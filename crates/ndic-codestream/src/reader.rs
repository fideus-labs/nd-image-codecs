//! Codestream reader: a pull parser over an in-memory codestream with a
//! `TLM`/`PLT`-driven packet index and partial (by-resolution) decode.
//!
//! Supported scope: single tile anchored at the canvas origin, HT blocks,
//! one quality layer, reversible 5/3, maximal or explicit precincts under
//! any of the five progression orders, as `COD` names it (no `POC`).
//! Decoding takes unsigned components of up to 31 bits (the samples decode
//! to `i32`); the packet index takes any depth. Multi-component streams
//! decode independently, with the reversible colour transform (RCT)
//! inverted when `COD` signals it.

extern crate alloc;

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::vec::Vec;

use ndic_core::{Error, Result};
use ndic_htj2k::{BlockPasses, dwt};

use crate::geometry::{
    bands_of_resolution, effective_cb, packet_visits, precinct_block_range, precinct_grid,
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

/// `ncomps` zeroed planes of `width x height` coefficients, or an error where
/// they cannot be had.
///
/// A valid stream of a few bytes declares a plane of up to 2^30 samples per
/// byte: one empty packet covers a 32768 x 32768 precinct. So the planes are
/// sized with checked arithmetic and reserved fallibly. `vec!` would abort the
/// process where the allocator gives out, and on wasm32, whose allocations stop
/// at `isize::MAX` (2 GiB), would trap the instance before asking it.
fn zeroed_planes(ncomps: usize, width: usize, height: usize) -> Result<Vec<Vec<i32>>> {
    let refuse = || Error::Unsupported {
        message: alloc::format!(
            "{ncomps} plane(s) of {width} x {height} coefficients do not fit in memory"
        ),
    };
    let samples = width.checked_mul(height).ok_or_else(refuse)?;
    let mut planes = Vec::new();
    planes.try_reserve_exact(ncomps).map_err(|_| refuse())?;
    for _ in 0..ncomps {
        let mut plane = Vec::new();
        plane.try_reserve_exact(samples).map_err(|_| refuse())?;
        plane.resize(samples, 0);
        planes.push(plane);
    }
    Ok(planes)
}

/// Undoes the DC level shift of an unsigned `depth`-bit component (`1..=31`) and clamps each
/// sample to `0..2^depth`.
///
/// A coefficient takes up to 31 magnitude bits, so raising it by half the range can pass
/// `i32::MAX`. Saturating there gives what wider arithmetic gives after the clamp, because the
/// clamp's top is at most `i32::MAX`, and it keeps the loop in 32-bit lanes.
fn restore_dc_level(plane: &mut [i32], depth: u8) {
    let half = 1i32 << (depth - 1);
    let max = i32::MAX >> (31 - depth);
    for v in plane {
        *v = v.saturating_add(half).clamp(0, max);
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
    /// Whether the body bytes of the *whole* stream are known: `EOC` closed it,
    /// or every tile-part `TNsot` counts is on hand and none is open-ended
    /// (`Psot == 0`). A prefix that stops before a later tile-part, or inside
    /// an open-ended one, leaves it unknown.
    extent_known: bool,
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
    /// Whether a `PPM` or `PPT` segment moved packet headers out of the tile
    /// bodies. The stream still parses, but the index and the decoder refuse it.
    packed_headers: bool,
    /// Whether a `POC` segment reorders the packets against `COD`'s progression. The stream
    /// still parses, but the index and the decoder, which visit `COD`'s order, refuse it.
    progression_changes: bool,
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
    /// Precinct grid position `(px, py)` within the resolution.
    pub precinct: (usize, usize),
    /// Byte offset within the codestream.
    pub offset: usize,
    /// Packet length (header + bodies).
    pub len: usize,
}

/// A fully or partially decoded image.
#[derive(Debug, Clone)]
pub struct Decoded {
    /// Decoded width (of the requested resolution).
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
        let mut packed_headers = false;
        let mut progression_changes = false;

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
                markers::QCD => quant = Some((Quant::parse(payload, pos)?, pos)),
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
                markers::PPM => packed_headers = true,
                markers::POC => progression_changes = true,
                _ => {} // skip unknown segments (CRG, ...)
            }
            pos = next;
        }

        let siz = siz.ok_or_else(|| err(pos, "missing SIZ"))?;
        let cod = cod.ok_or_else(|| err(pos, "missing COD"))?;
        let (quant, qcd_pos) = quant.ok_or_else(|| err(pos, "missing QCD"))?;
        quant.check_levels(cod.decomps, qcd_pos)?;
        let first_tile_offset = pos;

        // ---- tile-parts ------------------------------------------------
        let mut tile_parts: Vec<TilePart> = Vec::new();
        let total_len;
        let mut reached_eoc = false;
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
                reached_eoc = true;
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
                    markers::PPT => packed_headers = true,
                    markers::POC => progression_changes = true,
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
        // A strict parse always ends at `EOC`. A prefix knows the whole extent
        // only when the tile-part set is complete (`TNsot == 0` states no
        // count) and each one declared its length.
        let extent_known = reached_eoc
            || (tile_parts.iter().all(|tp| tp.sot.psot != 0)
                && tile_parts
                    .first()
                    .is_some_and(|tp| usize::from(tp.sot.tnsot) == tile_parts.len()));

        Ok(Self {
            data,
            total_len,
            extent_known,
            siz,
            cod,
            quant,
            cap,
            comment,
            tlm,
            packed_headers,
            progression_changes,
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

    /// Validates that the stream is within the supported decoding scope.
    fn check_supported(&self) -> Result<()> {
        if self.siz.tile_grid() != (1, 1)
            || self.siz.xosiz != 0
            || self.siz.yosiz != 0
            || self.siz.xtosiz != 0
            || self.siz.ytosiz != 0
        {
            return Err(Error::Unsupported {
                message: "multi-tile or offset-canvas codestreams".into(),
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
        if self.cod.wavelet != 1 {
            return Err(Error::Unsupported {
                message: "irreversible (9/7) codestreams".into(),
            });
        }
        // The 5/3 path never dequantizes: it reads only the exponents that
        // range each subband, given one per subband (style 0) or derived from
        // the LL band's (style 1, whose mantissa it ignores). Expounded step
        // sizes (style 2) are the 9/7 path's signaling.
        if self.quant.style > 1 {
            return Err(Error::Unsupported {
                message: "scalar-expounded quantization (QCD style 2) of a 5/3 codestream".into(),
            });
        }
        if self.cod.layers != 1 {
            return Err(Error::Unsupported {
                message: "multiple quality layers".into(),
            });
        }
        // Packet headers are read inline, and the index and decode bounds
        // count at least the empty-packet byte per packet. Packed headers
        // leave an empty packet zero bytes in the body.
        if self.packed_headers {
            return Err(Error::Unsupported {
                message: "packed packet headers (PPM/PPT)".into(),
            });
        }
        // Packets are visited in `COD`'s progression only; under a `POC` that order would
        // map each packet to the wrong precinct and decode wrong samples without an error.
        if self.progression_changes {
            return Err(Error::Unsupported {
                message: "progression order changes (POC)".into(),
            });
        }
        Ok(())
    }

    /// Precinct grid of resolution `r`: `(npx, npy)`.
    fn precinct_grid(&self, r: u8) -> (usize, usize) {
        let (ppx, ppy) = self.cod.precinct_exp(r);
        precinct_grid(
            self.siz.xsiz as usize,
            self.siz.ysiz as usize,
            self.cod.decomps,
            r,
            ppx,
            ppy,
        )
    }

    /// The packet visit order, `(comp, res, px, py)` per the progression
    /// (T.800 §B.12, single tile, one layer), generated as it is visited.
    fn packet_order(&self) -> Box<dyn Iterator<Item = (usize, u8, usize, usize)> + '_> {
        packet_visits(
            self.cod.progression,
            self.siz.comps.len(),
            self.cod.decomps,
            |r| self.precinct_grid(r),
            |r| self.cod.precinct_exp(r),
        )
    }

    /// Packets of resolutions `0..=max_res` across all components, counted
    /// from the precinct grids without enumerating them (saturating).
    fn packets_through(&self, max_res: u8) -> usize {
        (0..=max_res)
            .map(|r| {
                let (nx, ny) = self.precinct_grid(r);
                nx.saturating_mul(ny)
            })
            .fold(0usize, usize::saturating_add)
            .saturating_mul(self.siz.comps.len())
    }

    /// Reconstructs the packet index purely from `TLM`/`PLT` — no packet
    /// header is decoded.
    ///
    /// # Errors
    /// [`Error::Unsupported`] when the stream carries no `TLM`/`PLT`, packs
    /// its packet headers (`PPM`/`PPT`) or is otherwise outside the decoding
    /// scope; [`Error::Codestream`] when the index is inconsistent or lists a
    /// zero-length packet.
    pub fn packet_index(&self) -> Result<Vec<PacketSpan>> {
        self.check_supported()?;
        if self.tile_parts.iter().any(|tp| tp.plt.is_empty()) {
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

        // Compare counts before enumerating: a header of a few bytes can
        // declare a billion 1x1 precincts, and the sequence would be
        // allocated in full before a short `PLT` was noticed.
        let listed: usize = self.tile_parts.iter().map(|tp| tp.plt.len()).sum();
        let expected = self.packets_through(self.cod.decomps);
        if listed != expected {
            let at = self
                .tile_parts
                .first()
                .map_or(self.data.len(), |tp| tp.body.start);
            return Err(err(
                at,
                if listed > expected {
                    "PLT lists more packets than expected"
                } else {
                    "PLT covers fewer packets than expected"
                },
            ));
        }

        // The counts agree, so the order has exactly one packet per `PLT`
        // entry and the zip below pairs them all. It is generated as it is
        // zipped: held whole, it would cost as much again as the spans.
        let mut spans = Vec::with_capacity(listed);
        let mut order = self.packet_order();
        for tp in &self.tile_parts {
            let mut off = tp.body.start;
            for (&len, (comp, res, px, py)) in tp.plt.iter().zip(order.by_ref()) {
                // An inline packet header is at least one byte (the
                // empty-packet bit), and `check_supported` refuses packed
                // ones, so a zero entry is malformed even when the count and
                // the total still match: a plan would skip its packet and
                // fetch the next one's bytes in its place.
                if len == 0 {
                    return Err(err(off, "PLT lists a zero-length packet"));
                }
                spans.push(PacketSpan {
                    comp,
                    res,
                    precinct: (px, py),
                    offset: off,
                    len: len as usize,
                });
                off += len as usize;
            }
            if off != tp.body.end {
                return Err(err(off, "PLT lengths do not cover the tile-part body"));
            }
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
    /// # Errors
    /// [`Error::Codestream`] on malformed packets or block data;
    /// [`Error::Unsupported`] for a stream this reader does not decode, or
    /// planes larger than the target can allocate.
    #[allow(clippy::too_many_lines, clippy::similar_names)]
    pub fn decode_to_resolution(&self, max_res: u8) -> Result<Decoded> {
        self.check_supported()?;
        // Samples decode to `i32`. A signed sample is its coefficient, which the QCD datapath
        // bound keeps in range; an unsigned one is raised by half its range, so past 31 bits it
        // would not fit. Only the samples are limited: the packet index and the range plans
        // built on it never restore one, so they serve such a stream.
        if self.siz.comps.iter().any(|c| !c.signed && c.depth > 31) {
            return Err(Error::Unsupported {
                message: "unsigned components deeper than 31 bits".into(),
            });
        }
        let max_res = max_res.min(self.cod.decomps);
        let levels = self.cod.decomps;
        let width = self.siz.xsiz as usize;
        let height = self.siz.ysiz as usize;
        let ncomps = self.siz.comps.len();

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

        // Every packet is at least one byte (the empty-packet bit of its
        // inline header: `check_supported` refuses packed ones). So the
        // packets of resolutions `0..=max_res` are on hand, prefix or not, and
        // when the whole stream's extent is known its tile-parts declare a
        // byte at least for every packet. Both are checked before anything is
        // allocated, so a short stream whose header declares a huge precinct
        // grid is refused, whichever resolution is asked for. A prefix missing
        // later tile-parts is held to the on-hand check alone: the packets it
        // visits each take a byte on hand, and the planes are sized for
        // `max_res` only.
        let declared = self
            .tile_parts
            .iter()
            .map(|tp| tp.body.len())
            .fold(0usize, usize::saturating_add);
        if (self.extent_known && self.packets_through(levels) > declared)
            || self.packets_through(max_res) > body.len()
        {
            return Err(err(body.len(), "packet body truncated"));
        }

        // Resolutions `0..=max_res` fill the top-left `out_w x out_h` of the
        // Mallat plane, so that region is all a reduced decode allocates.
        let (out_w, out_h) = dwt::level_dims(width, height, levels - max_res);
        let mut planes = zeroed_planes(ncomps, out_w, out_h)?;
        let (cbw_n, cbh_n) = self.cod.cb_size();
        let uses_sop = self.cod.scod & 2 != 0;
        let uses_eph = self.cod.scod & 4 != 0;
        let stripe_causal = self.cod.stripe_causal();

        // Stop after the last packet the requested resolutions need: under
        // LRCP/RLCP/RPCL that is the last packet before any higher
        // resolution, under PCRL/CPRL the last component's. This is what
        // makes a byte-range *prefix* decodable — the packets past it need
        // not exist. The visit order is generated as it goes, so the packets
        // past it are never enumerated either, and the ones before it are
        // each a byte on hand.
        let mut unread = self.packets_through(max_res);
        let visits = self.packet_order();

        let mut cursor = 0usize;
        // One block buffer for the whole decode. `decode_block` fully overwrites its
        // `width x height` region, so a reused buffer needs no zeroing between blocks.
        let mut out: Vec<u32> = Vec::new();
        let mut block_decoder = ndic_htj2k::BlockDecoder::new();
        for (comp, res, ppx_i, ppy_i) in visits {
            if unread == 0 {
                break;
            }
            if cursor > body.len() {
                return Err(err(cursor, "packet body truncated"));
            }
            let bands = bands_of_resolution(width, height, levels, res);
            let (ppx, ppy) = self.cod.precinct_exp(res);
            let (ecbw, ecbh) = effective_cb(cbw_n, cbh_n, ppx, ppy, res);
            // Per band: the precinct's aligned code-block sub-grid
            // (origin bx0/by0 and extent nx/ny in the band's global grid).
            // Cod::parse rejects zero exponents above resolution 0, so
            // the saturation here is belt-and-braces only.
            let shift = u8::from(res > 0);
            let sub_grids: Vec<(usize, usize, usize, usize)> = bands
                .iter()
                .map(|b| {
                    precinct_block_range(
                        b.w,
                        b.h,
                        ppx.saturating_sub(shift),
                        ppy.saturating_sub(shift),
                        ppx_i,
                        ppy_i,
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
                    let dst_start = (band.y0 + rect.y + y) * out_w + band.x0 + rect.x;
                    let dst = &mut plane[dst_start..dst_start + rect.w];
                    let src = &out[y * rect.w..(y + 1) * rect.w];
                    for (d, &s) in dst.iter_mut().zip(src) {
                        *d = ndic_htj2k::sign_magnitude_to_coeff(s, shift);
                    }
                }
            }
            cursor = p;
            if res <= max_res {
                unread -= 1;
            }
        }

        // Inverse wavelet over the decoded region.
        let mut comps_out = planes;
        for region in &mut comps_out {
            dwt::simd::inverse_53(region, out_w, out_h, max_res)?;
        }

        // Inverse RCT, then the DC level un-shift with clamping.
        if self.cod.mct == 1 && ncomps >= 3 {
            let (y_plane, rest) = comps_out.split_at_mut(1);
            let (cb_plane, cr_plane) = rest.split_at_mut(1);
            for ((y, cb), cr) in y_plane[0]
                .iter_mut()
                .zip(cb_plane[0].iter_mut())
                .zip(cr_plane[0].iter_mut())
            {
                let g = *y - ((*cb + *cr) >> 2);
                let r = *cr + g;
                let bl = *cb + g;
                *y = r;
                *cb = g;
                *cr = bl;
            }
        }
        for (ci, plane) in comps_out.iter_mut().enumerate() {
            let cs = self.siz.comps[ci.min(self.siz.comps.len() - 1)];
            if !cs.signed {
                restore_dc_level(plane, cs.depth);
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
    use alloc::string::ToString;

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

    /// A plane the target cannot hold is an error, not an abort, and is
    /// refused without being allocated: these sizes would not fit any
    /// address space.
    #[test]
    fn planes_too_large_to_allocate_are_refused() {
        let planes = zeroed_planes(3, 5, 4).unwrap();
        assert_eq!(planes, alloc::vec![alloc::vec![0i32; 20]; 3]);
        assert!(
            zeroed_planes(0, usize::MAX, usize::MAX).is_err(),
            "product overflows"
        );
        // `usize::MAX / 4` samples is more than `isize::MAX` bytes of `i32`.
        let message = zeroed_planes(1, usize::MAX / 4, 1).unwrap_err().to_string();
        assert!(message.contains("do not fit in memory"), "{message}");
    }

    /// The level un-shift clamps as wide arithmetic would, at both ends of the depths the
    /// reader accepts, and does not overflow on the largest coefficients.
    #[test]
    fn the_dc_level_is_restored_without_overflow() {
        let coeffs = [i32::MIN, -129, -128, 0, 127, 128, i32::MAX - 1, i32::MAX];
        let mut plane = coeffs;
        restore_dc_level(&mut plane, 8);
        assert_eq!(plane, [0, 0, 0, 128, 255, 255, 255, 255]);

        let mut plane = coeffs;
        restore_dc_level(&mut plane, 31);
        let h = 1 << 30;
        assert_eq!(
            plane,
            [0, h - 129, h - 128, h, h + 127, h + 128, i32::MAX, i32::MAX]
        );

        let mut plane = [-2, -1, 0, 1, i32::MAX];
        restore_dc_level(&mut plane, 1);
        assert_eq!(plane, [0, 0, 1, 1, 1]);
    }
}
