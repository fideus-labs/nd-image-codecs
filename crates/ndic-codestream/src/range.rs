//! Byte-range plans: thumbnails, planes, and regions from plain HTTP
//! `Range:` requests (`docs/architecture/range-access.md`).
//!
//! A [`RangeIndex`] answers "which bytes do I fetch?" without decoding
//! anything. It is built either from an `htj2k` chunk's coefficient-plane
//! index ([`RangeIndex::from_chunk_prefix`], one small ranged fetch) or from
//! a bare codestream's `TLM`/`PLT` ([`RangeIndex::from_codestream`]). Every
//! plan is a coalesced list of contiguous ranges — a standard 2D thumbnail
//! is 1–3 ranges — that any HTTP client executes with `curl -r`; decode the
//! fetched prefix bytes with
//! [`Codestream::parse_prefix`](crate::reader::Codestream::parse_prefix) +
//! [`decode_to_resolution`](crate::reader::Codestream::decode_to_resolution).
//!
//! A bare codestream's image may start anywhere on the reference grid. The
//! planner then describes the image, not the grid: `dims` is the image size
//! (`Xsiz - XOsiz`), a region rectangle is relative to the image's first
//! sample, and a reduced size is the `ceil` extent `decode_to_resolution`
//! returns, which can be one less than halving. A chunk's planes are always
//! at the origin, where nothing changes.

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;

use ndic_core::{Error, Result};
use ndic_lift::AxisTransform;

use crate::container::{ChunkHeader, PlaneEntry};
use crate::geometry::Canvas;
use crate::reader::Codestream;

/// One contiguous byte range, **end-inclusive** — the HTTP `Range:` /
/// `curl -r` convention, so serialized plans paste straight into requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    /// First byte of the range.
    pub start: u64,
    /// Last byte of the range (inclusive).
    pub end: u64,
}

impl ByteRange {
    /// Bytes the range covers.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.end - self.start + 1
    }

    /// Ranges are never empty; provided for clippy's `len` convention.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        false
    }

    fn of(start: u64, len: u64) -> Option<Self> {
        (len > 0).then(|| Self {
            start,
            end: start + len - 1,
        })
    }
}

/// A byte-range fetch plan: what to request and what the bytes decode to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The plan target: `thumbnail`, `thumbnail_3d`, `plane`, or `region`.
    pub target: String,
    /// Shape of the decoded result, outermost first (`[y, x]` for 2D
    /// targets, `[planes…, y, x]` for `thumbnail_3d`).
    pub decoded_size: Vec<u64>,
    /// Resolutions `0..=max_res` are covered — decode the fetched plane
    /// bytes with `decode_to_resolution(max_res)`.
    pub max_res: u8,
    /// The chunk plane indices the plan fetches, in fetch order (empty for
    /// bare-codestream targets).
    pub planes: Vec<usize>,
    /// The coalesced ranges to fetch, ascending.
    pub ranges: Vec<ByteRange>,
    /// Total bytes fetched (the sum over `ranges`).
    pub total_bytes: u64,
}

impl Plan {
    /// The same plan with every range shifted `delta` bytes — for
    /// codestreams embedded in a `.jph`/`.jp2` box or any other container.
    #[must_use]
    pub fn shifted(mut self, delta: u64) -> Self {
        for r in &mut self.ranges {
            r.start += delta;
            r.end += delta;
        }
        self
    }
}

fn plan(
    target: &str,
    decoded_size: Vec<u64>,
    max_res: u8,
    planes: Vec<usize>,
    ranges: Vec<ByteRange>,
) -> Plan {
    let ranges = coalesce(ranges);
    let total_bytes = ranges.iter().map(ByteRange::len).sum();
    Plan {
        target: target.into(),
        decoded_size,
        max_res,
        planes,
        ranges,
        total_bytes,
    }
}

/// Sort and merge adjacent/overlapping ranges.
fn coalesce(mut ranges: Vec<ByteRange>) -> Vec<ByteRange> {
    ranges.sort_unstable_by_key(|r| r.start);
    let mut out: Vec<ByteRange> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match out.last_mut() {
            Some(last) if r.start <= last.end + 1 => last.end = last.end.max(r.end),
            _ => out.push(r),
        }
    }
    out
}

fn err_unsupported(message: &str) -> Error {
    Error::Unsupported {
        message: message.into(),
    }
}

/// Whether a rectangle of the reference grid, `(x_start, y_start, x_end, y_end)` with both
/// ends inclusive, maps into the precinct at `position` of resolution `res`'s precinct grid.
///
/// The resolution is `[trx0, trx1) x [try0, try1)` on its own grid and its precincts are the
/// cells of a partition anchored at coordinate 0 of that grid, with exponents `exp`. The
/// rectangle is clipped to the image, then taken to the resolution by halving, floor at both
/// ends. A rectangle that starts past the image's last column or row holds no sample of it and
/// hits no precinct, even where halving would floor its start onto the resolution's last
/// sample. Where the origin is not a multiple of `2^(levels - res)`, the image's first columns
/// or rows floor to one before the resolution's first sample and are kept at that sample.
fn precinct_hit(
    canvas: Canvas,
    levels: u8,
    res: u8,
    exp: (u8, u8),
    position: (usize, usize),
    (x_start, y_start, x_end, y_end): (u64, u64, u64, u64),
) -> bool {
    let shift = u32::from(levels - res);
    let region = canvas.resolution(levels, res);
    let x_end = x_end.min(canvas.x1.saturating_sub(1) as u64);
    let y_end = y_end.min(canvas.y1.saturating_sub(1) as u64);
    if region.is_empty() || x_start > x_end || y_start > y_end {
        return false;
    }
    let grid = crate::geometry::precinct_grid(canvas, levels, res, exp.0, exp.1);
    // Halving a sample of the image never passes the resolution's last sample.
    let within = |v: u64, lo: usize| (v >> shift).max(lo as u64);
    let x0 = within(x_start, region.x0);
    let y0 = within(y_start, region.y0);
    let x1 = within(x_end, region.x0);
    let y1 = within(y_end, region.y0);
    // The precinct by its absolute index in the partition.
    let px = (grid.px0 + position.0) as u64;
    let py = (grid.py0 + position.1) as u64;
    let pw = 1u64 << exp.0.min(31);
    let ph = 1u64 << exp.1.min(31);
    px * pw <= x1 && (px + 1) * pw > x0 && py * ph <= y1 && (py + 1) * ph > y0
}

/// Byte-range planner over an `htj2k` chunk (or a single bare codestream).
#[derive(Debug, Clone)]
pub struct RangeIndex {
    /// Chunk shape, transformed order; `[y, x]` for a bare codestream.
    dims: Vec<u32>,
    /// Where a plane's first sample is on the reference grid, `(x, y)`:
    /// (0, 0) for a chunk, `(XOsiz, YOsiz)` for a bare codestream.
    origin: (u32, u32),
    xy_levels: u8,
    /// Bytes of `[header | index]` before the first codestream (0 for a
    /// bare codestream) — every chunk plan fetches it so the executor can
    /// re-derive the index without a second round trip.
    header_len: u64,
    planes: Vec<PlaneEntry>,
}

impl RangeIndex {
    /// Builds the planner from an `htj2k` chunk prefix of at least
    /// [`ChunkHeader::required_len`] bytes.
    ///
    /// # Errors
    /// [`Error::Codestream`] on malformed headers; [`Error::Unsupported`]
    /// when the chunk was written with `index: false`.
    pub fn from_chunk_prefix(prefix: &[u8]) -> Result<Self> {
        let header = ChunkHeader::parse(prefix)?;
        let header_len = header.header_len() as u64;
        let Some(planes) = header.planes else {
            return Err(err_unsupported(
                "chunk was written without a coefficient-plane index (index: false)",
            ));
        };
        Ok(Self {
            dims: header.dims,
            // The chunk header carries no origin: the `htj2k` codec encodes planes at the
            // origin of the reference grid.
            origin: (0, 0),
            xy_levels: header.xy_levels,
            header_len,
            planes,
        })
    }

    /// Builds the planner for one bare codestream from its `TLM`/`PLT`
    /// packet index — a parsed header prefix suffices
    /// ([`Codestream::parse_prefix`]).
    ///
    /// # Errors
    /// [`Error::Unsupported`] when the stream carries no `PLT` index or
    /// exceeds the 4 GiB plane bound; [`Error::Codestream`] when the index
    /// is inconsistent.
    pub fn from_codestream(cs: &Codestream<'_>) -> Result<Self> {
        Ok(Self {
            // The image, not the extent of the reference grid it sits on. `Siz::parse`
            // guarantees the origin is before the extent.
            dims: alloc::vec![cs.siz.ysiz - cs.siz.yosiz, cs.siz.xsiz - cs.siz.xosiz],
            origin: (cs.siz.xosiz, cs.siz.yosiz),
            xy_levels: cs.cod.decomps,
            header_len: 0,
            planes: alloc::vec![PlaneEntry::from_codestream(cs, 0)?],
        })
    }

    /// Number of trailing 2D planes.
    #[must_use]
    pub fn num_planes(&self) -> usize {
        self.planes.len()
    }

    /// The chunk shape the planner describes (`[y, x]` for a bare
    /// codestream).
    #[must_use]
    pub fn dims(&self) -> &[u32] {
        &self.dims
    }

    /// Where a plane's first sample is on the reference grid, `(x, y)`:
    /// (0, 0) for a chunk, `(XOsiz, YOsiz)` for a bare codestream.
    #[must_use]
    pub fn origin(&self) -> (u32, u32) {
        self.origin
    }

    /// In-plane decomposition levels.
    #[must_use]
    pub fn xy_levels(&self) -> u8 {
        self.xy_levels
    }

    /// Bytes of `[header | index]` before the first codestream (0 for a
    /// bare codestream).
    #[must_use]
    pub fn header_len(&self) -> u64 {
        self.header_len
    }

    /// The index entry of plane `i` — what a plan executor needs to slice
    /// fetched bytes back into per-plane codestream prefixes.
    #[must_use]
    pub fn plane_entry(&self, i: usize) -> Option<&PlaneEntry> {
        self.planes.get(i)
    }

    fn plane_width(&self) -> usize {
        self.dims[self.dims.len() - 1] as usize
    }

    fn plane_height(&self) -> usize {
        self.dims[self.dims.len() - 2] as usize
    }

    /// The area a plane covers on the reference grid.
    fn canvas(&self) -> Canvas {
        let (x0, y0) = (self.origin.0 as usize, self.origin.1 as usize);
        Canvas {
            x0,
            y0,
            x1: x0 + self.plane_width(),
            y1: y0 + self.plane_height(),
        }
    }

    /// The largest resolution whose decoded long side fits `max_px`, and its
    /// decoded size. When none fits it is the smallest resolution that holds
    /// a sample: resolution 0 for a plane at the origin, and possibly a
    /// higher one for a plane elsewhere, whose lowest resolutions can be
    /// empty.
    fn resolution_for(&self, max_px: usize) -> (u8, usize, usize) {
        let canvas = self.canvas();
        let size = |r: u8| {
            let region = canvas.resolution(self.xy_levels, r);
            (region.width(), region.height())
        };
        let mut best = None;
        for r in 0..=self.xy_levels {
            let (w, h) = size(r);
            if w > 0 && h > 0 && (best.is_none() || w.max(h) <= max_px) {
                best = Some((r, w, h));
            }
        }
        // Only a plane with no sample at all has no such resolution.
        best.unwrap_or_else(|| {
            let (w, h) = size(0);
            (0, w, h)
        })
    }

    /// The `[header | index]` range every chunk plan leads with.
    fn header_range(&self) -> Option<ByteRange> {
        ByteRange::of(0, self.header_len)
    }

    fn plane_prefix_range(&self, plane: usize, max_res: u8) -> Result<ByteRange> {
        let p = self
            .planes
            .get(plane)
            .ok_or_else(|| Error::InvalidArgument {
                message: alloc::format!(
                    "plane {plane} out of range for a {}-plane chunk",
                    self.planes.len()
                ),
            })?;
        let len = u64::from(p.prefix[usize::from(max_res.min(self.xy_levels))]);
        ByteRange::of(p.offset, len).ok_or_else(|| Error::InvalidArgument {
            message: "plane declares an empty resolution prefix".into(),
        })
    }

    /// A 2D thumbnail: the low-resolution prefix of the chunk's first plane
    /// (the low-pass-most plane under `nd_lift`), longest side ≤ `max_px`.
    ///
    /// When no resolution fits `max_px`, the plan is the smallest resolution
    /// that holds a sample, and its longest side exceeds `max_px`: resolution
    /// 0 for a plane at the origin, possibly a higher one for a plane
    /// elsewhere, whose lowest resolutions can be empty.
    ///
    /// # Errors
    /// [`Error::InvalidArgument`] on an empty chunk.
    pub fn thumbnail(&self, max_px: usize) -> Result<Plan> {
        let (max_res, w, h) = self.resolution_for(max_px);
        let mut ranges: Vec<ByteRange> = self.header_range().into_iter().collect();
        ranges.push(self.plane_prefix_range(0, max_res)?);
        Ok(plan(
            "thumbnail",
            alloc::vec![h as u64, w as u64],
            max_res,
            alloc::vec![0],
            ranges,
        ))
    }

    /// One full plane by chunk plane index (`plane --z K`).
    ///
    /// # Errors
    /// [`Error::InvalidArgument`] when `z` is out of range.
    pub fn plane(&self, z: usize) -> Result<Plan> {
        let p = self.planes.get(z).ok_or_else(|| Error::InvalidArgument {
            message: alloc::format!(
                "plane {z} out of range for a {}-plane chunk",
                self.planes.len()
            ),
        })?;
        let mut ranges: Vec<ByteRange> = self.header_range().into_iter().collect();
        ranges.extend(ByteRange::of(p.offset, u64::from(p.len)));
        Ok(plan(
            "plane",
            alloc::vec![self.plane_height() as u64, self.plane_width() as u64],
            self.xy_levels,
            alloc::vec![z],
            ranges,
        ))
    }

    /// A 3D preview: the low-resolution prefixes of each group's low-pass
    /// plane(s) only — downsampled in x, y, *and* the decorrelated leading
    /// axes, from a handful of ranges. The in-plane resolution is chosen as
    /// [`thumbnail`](Self::thumbnail) chooses it, the same exception included.
    ///
    /// `steps` are the `nd_lift` transforms the chunk was encoded under
    /// (empty when it was not decorrelated: every plane is then its own
    /// low-pass, and the plan fetches all of them).
    ///
    /// # Errors
    /// [`Error::InvalidArgument`] when a step's dimension is not a leading
    /// chunk axis.
    pub fn thumbnail_3d(&self, max_px: usize, steps: &[AxisTransform]) -> Result<Plan> {
        let leading = &self.dims[..self.dims.len() - 2];
        for step in steps {
            if step.dimension >= leading.len() {
                return Err(Error::InvalidArgument {
                    message: alloc::format!(
                        "nd_lift step on dimension {} is not a leading chunk axis \
                         (chunk has {} leading dimensions)",
                        step.dimension,
                        leading.len()
                    ),
                });
            }
        }
        // Per leading axis: which indices hold low-pass planes.
        let masks: Vec<Vec<bool>> = leading
            .iter()
            .enumerate()
            .map(|(d, &extent)| {
                let extent = extent as usize;
                let mut mask = alloc::vec![false; extent];
                match steps.iter().find(|s| s.dimension == d) {
                    Some(step) => {
                        for i in ndic_lift::low_pass_indices(step, extent) {
                            mask[i] = true;
                        }
                    }
                    None => mask.fill(true),
                }
                mask
            })
            .collect();

        let (max_res, w, h) = self.resolution_for(max_px);
        let mut ranges: Vec<ByteRange> = self.header_range().into_iter().collect();
        let mut selected = Vec::new();
        for lin in 0..self.planes.len() {
            let mut rem = lin;
            let keep = masks.iter().rev().all(|mask| {
                let i = rem % mask.len();
                rem /= mask.len();
                mask[i]
            });
            if keep {
                ranges.push(self.plane_prefix_range(lin, max_res)?);
                selected.push(lin);
            }
        }
        let mut decoded_size: Vec<u64> = masks
            .iter()
            .map(|m| m.iter().filter(|&&b| b).count() as u64)
            .collect();
        decoded_size.push(h as u64);
        decoded_size.push(w as u64);
        Ok(plan(
            "thumbnail_3d",
            decoded_size,
            max_res,
            selected,
            ranges,
        ))
    }

    /// A precinct-aligned sub-region plan over one parsed codestream:
    /// resolutions `0..=level`, precincts intersecting `rect` only.
    ///
    /// `rect` is `(x, y, width, height)` in **full-resolution** pixels,
    /// relative to the image's first sample: `(0, 0, ..)` is the top left of
    /// the decoded image wherever the image sits on the reference grid. The
    /// precincts themselves are cells of the reference grid, so the same
    /// `rect` selects different packets for the same image at another
    /// origin. The rectangle is clipped to the image: a `rect` that reaches
    /// past it selects the precincts, and plans the size, of the part inside.
    ///
    /// With the writer's default maximal precincts every resolution is one
    /// whole-plane precinct, so the plan degrades to the resolution prefix;
    /// explicit precincts (e.g. 256×256) are what keep it tight — see the
    /// precinct guidance in `docs/architecture/range-access.md`.
    ///
    /// # Errors
    /// See [`Codestream::packet_index`]; [`Error::InvalidArgument`] for an
    /// empty `rect` or one that starts past the image's last column or row.
    pub fn region(cs: &Codestream<'_>, rect: (u32, u32, u32, u32), level: u8) -> Result<Plan> {
        let (rx, ry, rw, rh) = rect;
        if rw == 0 || rh == 0 {
            return Err(Error::InvalidArgument {
                message: "empty region rectangle".into(),
            });
        }
        let levels = cs.cod.decomps;
        let max_res = level.min(levels);
        let spans = cs.packet_index()?;
        // The rectangle on the reference grid, where the precinct partitions live, clipped
        // to the image. `rect` arrives from CLI arguments: sums may exceed u32, so the
        // coordinates, the last ones inclusive, are computed in u64.
        let canvas = cs.canvas();
        let x_start = canvas.x0 as u64 + u64::from(rx);
        let y_start = canvas.y0 as u64 + u64::from(ry);
        let (last_x, last_y) = (canvas.x1 as u64 - 1, canvas.y1 as u64 - 1);
        if x_start > last_x || y_start > last_y {
            return Err(Error::InvalidArgument {
                message: alloc::format!(
                    "region rectangle starts at ({rx}, {ry}), outside the {}x{} image",
                    canvas.width(),
                    canvas.height()
                ),
            });
        }
        let x_end = (x_start + u64::from(rw) - 1).min(last_x);
        let y_end = (y_start + u64::from(rh) - 1).min(last_y);

        // Main header + every tile-part header.
        let mut ranges: Vec<ByteRange> = ByteRange::of(0, cs.first_tile_offset as u64)
            .into_iter()
            .collect();
        for tp in &cs.tile_parts {
            ranges.extend(ByteRange::of(
                tp.offset as u64,
                (tp.body.start - tp.offset) as u64,
            ));
        }

        for span in &spans {
            if span.res > max_res {
                continue;
            }
            let hit = precinct_hit(
                canvas,
                levels,
                span.res,
                cs.cod.precinct_exp(span.res),
                span.precinct,
                (x_start, y_start, x_end, y_end),
            );
            if hit {
                ranges.extend(ByteRange::of(span.offset as u64, span.len as u64));
            }
        }

        // The rectangle at the plan's resolution, from that resolution's first sample on.
        let shift = u32::from(levels - max_res);
        let region = canvas.resolution(levels, max_res);
        let x0 = (x_start >> shift).max(region.x0 as u64);
        let y0 = (y_start >> shift).max(region.y0 as u64);
        let x1 = (x_end >> shift).max(region.x0 as u64) + 1;
        let y1 = (y_end >> shift).max(region.y0 as u64) + 1;
        // An axis in which the resolution holds no sample, as a low resolution of an image off
        // the origin can, has no extent: the decode of that resolution has none either.
        let width = if region.width() == 0 { 0 } else { x1 - x0 };
        let height = if region.height() == 0 { 0 } else { y1 - y0 };
        Ok(plan(
            "region",
            alloc::vec![height, width],
            max_res,
            Vec::new(),
            ranges,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalescing_merges_adjacent_and_overlapping() {
        let merged = coalesce(alloc::vec![
            ByteRange { start: 10, end: 19 },
            ByteRange { start: 0, end: 9 },
            ByteRange { start: 30, end: 40 },
            ByteRange { start: 35, end: 38 },
        ]);
        assert_eq!(
            merged,
            alloc::vec![
                ByteRange { start: 0, end: 19 },
                ByteRange { start: 30, end: 40 },
            ]
        );
    }

    fn chunk_index() -> RangeIndex {
        // 4 planes of 64×64, 2 levels; header 116 bytes; contiguous planes.
        RangeIndex {
            dims: alloc::vec![4, 64, 64],
            origin: (0, 0),
            xy_levels: 2,
            header_len: 116,
            planes: (0u64..4)
                .map(|i| PlaneEntry {
                    offset: 116 + 1000 * i,
                    len: 1000,
                    prefix: alloc::vec![100, 400, 1000],
                })
                .collect(),
        }
    }

    #[test]
    fn thumbnail_is_few_ranges_and_small() {
        let plan = chunk_index().thumbnail(16).unwrap();
        assert_eq!(plan.max_res, 0);
        assert_eq!(plan.decoded_size, alloc::vec![16, 16]);
        // Header (0..116) and plane 0's R0 prefix (116..216) coalesce.
        assert_eq!(plan.ranges, alloc::vec![ByteRange { start: 0, end: 215 }]);
        assert_eq!(plan.total_bytes, 216);
    }

    #[test]
    fn thumbnail_prefers_the_largest_fitting_resolution() {
        let plan = chunk_index().thumbnail(64).unwrap();
        assert_eq!(plan.max_res, 2);
        assert_eq!(plan.decoded_size, alloc::vec![64, 64]);
        let plan = chunk_index().thumbnail(32).unwrap();
        assert_eq!(plan.max_res, 1);
        // A pixel budget below even R0 still plans R0.
        let plan = chunk_index().thumbnail(1).unwrap();
        assert_eq!(plan.max_res, 0);
        assert_eq!(plan.decoded_size, alloc::vec![16, 16]);
    }

    #[test]
    fn plane_plan_fetches_index_and_one_plane() {
        let plan = chunk_index().plane(2).unwrap();
        assert_eq!(plan.planes, alloc::vec![2]);
        assert_eq!(
            plan.ranges,
            alloc::vec![
                ByteRange { start: 0, end: 115 },
                ByteRange {
                    start: 2116,
                    end: 3115
                },
            ]
        );
        assert!(chunk_index().plane(4).is_err());
    }

    #[test]
    fn thumbnail_3d_selects_low_pass_planes_only() {
        let step = AxisTransform {
            axis: "z".into(),
            dimension: 0,
            kind: ndic_lift::LiftKind::Lift53,
            levels: 2,
            group: 0,
        };
        let plan = chunk_index().thumbnail_3d(16, &[step]).unwrap();
        // 4 planes, 2 levels → the single ⌈4/4⌉ = 1 low-pass plane.
        assert_eq!(plan.planes, alloc::vec![0]);
        assert_eq!(plan.decoded_size, alloc::vec![1, 16, 16]);
        // Without decorrelation every plane participates.
        let plan = chunk_index().thumbnail_3d(16, &[]).unwrap();
        assert_eq!(plan.planes, alloc::vec![0, 1, 2, 3]);
        assert_eq!(plan.decoded_size, alloc::vec![4, 16, 16]);
        assert_eq!(
            plan.ranges.len(),
            4,
            "prefixes of contiguous planes stay separate"
        );
    }

    /// The planner of one bare codestream of `width x height` at `origin`, with prefixes of
    /// 100 bytes per resolution.
    fn bare_index(origin: (u32, u32), width: u32, height: u32, levels: u8) -> RangeIndex {
        let prefix: Vec<u32> = (1..=u32::from(levels) + 1).map(|r| 100 * r).collect();
        RangeIndex {
            dims: alloc::vec![height, width],
            origin,
            xy_levels: levels,
            header_len: 0,
            planes: alloc::vec![PlaneEntry {
                offset: 0,
                len: prefix[usize::from(levels)],
                prefix,
            }],
        }
    }

    #[test]
    fn thumbnail_sizes_at_an_odd_origin_are_the_decoded_sizes() {
        let sizes = |index: &RangeIndex, max_px: usize| {
            let plan = index.thumbnail(max_px).unwrap();
            (plan.max_res, plan.decoded_size)
        };
        // 37 x 21 at (5, 3) with 3 levels decodes to 18x10, 9x5 and 5x2, as OpenJPH does.
        let odd = bare_index((5, 3), 37, 21, 3);
        assert_eq!(sizes(&odd, 37), (3, alloc::vec![21, 37]));
        assert_eq!(sizes(&odd, 18), (2, alloc::vec![10, 18]));
        assert_eq!(sizes(&odd, 17), (1, alloc::vec![5, 9]));
        assert_eq!(sizes(&odd, 5), (0, alloc::vec![2, 5]));
        assert_eq!(sizes(&odd, 1), (0, alloc::vec![2, 5]));
        assert_eq!(odd.plane(0).unwrap().decoded_size, alloc::vec![21, 37]);
        // The same image at the origin halves rounding up: 19x11, 10x6, 5x3. 18 pixels is
        // then one too few for resolution 2.
        let anchored = bare_index((0, 0), 37, 21, 3);
        assert_eq!(sizes(&anchored, 19), (2, alloc::vec![11, 19]));
        assert_eq!(sizes(&anchored, 18), (1, alloc::vec![6, 10]));
        assert_eq!(sizes(&anchored, 5), (0, alloc::vec![3, 5]));
    }

    #[test]
    fn thumbnail_never_plans_an_empty_resolution() {
        // 1 x 21 at (5, 0) has no even column: with two levels only resolution 2 has
        // samples, so a budget nothing fits still plans it and not an image of no sample.
        let narrow = bare_index((5, 0), 1, 21, 2);
        for max_px in [0, 1, 21, 100] {
            let plan = narrow.thumbnail(max_px).unwrap();
            assert_eq!(
                (plan.max_res, &plan.decoded_size),
                (2, &alloc::vec![21, 1]),
                "{max_px}"
            );
        }
        // [5, 7) keeps one column at resolution 1 and none at resolution 0.
        let two = bare_index((5, 0), 2, 21, 2);
        let plan = two.thumbnail(1).unwrap();
        assert_eq!((plan.max_res, plan.decoded_size), (1, alloc::vec![11, 1]));
        let plan = two.thumbnail_3d(11, &[]).unwrap();
        assert_eq!((plan.max_res, plan.decoded_size), (1, alloc::vec![11, 1]));
    }

    #[test]
    fn region_hit_test_at_an_odd_origin_matches_brute_force() {
        // [13, 77) x [7, 52) with 3 levels and precincts of other sizes at each resolution.
        let canvas = Canvas {
            x0: 13,
            y0: 7,
            x1: 77,
            y1: 52,
        };
        let levels = 3u8;
        let exp = |r: u8| [(2u8, 3u8), (3, 2), (3, 3), (4, 3)][usize::from(r)];
        let (mut hits, mut misses) = (0, 0);
        // Rectangles relative to the image's first sample: single samples at the corners and
        // inside, the whole image, bands across it, and rectangles that leave the image on the
        // right or at the bottom, partly or wholly. Its extent, 77 x 52, is not a multiple of
        // any precinct size, so the last precinct of each resolution reaches past the image.
        for (rx, ry, rw, rh) in [
            (0usize, 0usize, 1usize, 1usize),
            (0, 0, 64, 45),
            (5, 9, 7, 3),
            (63, 44, 1, 1),
            (17, 0, 30, 45),
            (0, 20, 64, 1),
            (31, 22, 2, 2),
            (0, 0, 2, 45),
            (60, 40, 10, 10),
            (64, 0, 10, 1),
            (0, 45, 1, 3),
            (70, 50, 5, 5),
        ] {
            let (xs, ys) = (canvas.x0 + rx, canvas.y0 + ry);
            let (xe, ye) = (xs + rw - 1, ys + rh - 1);
            for r in 0..=levels {
                let k = levels - r;
                let region = canvas.resolution(levels, r);
                let (ppx, ppy) = exp(r);
                // Every sample of the rectangle that is in the image, taken to the resolution
                // and kept inside it, and the precinct cell it falls in.
                let mut cells = alloc::collections::BTreeSet::new();
                for y in ys..=ye.min(canvas.y1 - 1) {
                    for x in xs..=xe.min(canvas.x1 - 1) {
                        let u = (x >> k).clamp(region.x0, region.x1 - 1);
                        let v = (y >> k).clamp(region.y0, region.y1 - 1);
                        cells.insert((u >> ppx, v >> ppy));
                    }
                }
                let grid = crate::geometry::precinct_grid(canvas, levels, r, ppx, ppy);
                for py in 0..grid.ny {
                    for px in 0..grid.nx {
                        let want = cells.contains(&(grid.px0 + px, grid.py0 + py));
                        let got = precinct_hit(
                            canvas,
                            levels,
                            r,
                            (ppx, ppy),
                            (px, py),
                            (xs as u64, ys as u64, xe as u64, ye as u64),
                        );
                        assert_eq!(got, want, "rect {rx},{ry},{rw},{rh} r{r} p({px},{py})");
                        if want {
                            hits += 1;
                        } else {
                            misses += 1;
                        }
                    }
                }
            }
        }
        assert!(hits > 50 && misses > 50, "{hits} hits, {misses} misses");
    }

    #[test]
    fn region_on_the_first_column_reaches_every_resolution() {
        // The image's first column is at x = 13. Halved it is 6, one before resolution 2's
        // first sample, 7: the rectangle still maps to that sample and to its precinct.
        let canvas = Canvas {
            x0: 13,
            y0: 0,
            x1: 77,
            y1: 8,
        };
        for res in 0..=3u8 {
            assert!(
                precinct_hit(canvas, 3, res, (2, 15), (0, 0), (13, 0, 13, 7)),
                "resolution {res}"
            );
        }
        // The next precinct of the top resolution starts at 16, which the column is not in.
        assert!(!precinct_hit(canvas, 3, 3, (2, 15), (1, 0), (13, 0, 13, 7)));
    }
}
