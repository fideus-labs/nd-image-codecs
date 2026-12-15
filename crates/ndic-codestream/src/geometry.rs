//! Resolution, subband, code-block and precinct geometry on the reference
//! grid (T.800 §B.5-B.7 and §B.12), for one tile at any image origin.
//!
//! Everything here is derived from the image area
//! `[XOsiz, Xsiz) x [YOsiz, Ysiz)`, a [`Canvas`]. With one tile and no
//! component subsampling that rectangle is also the tile and every
//! tile-component, wherever the tile grid starts, so the tile-grid origin
//! and the tile size enter no formula. `N` is the number of decomposition
//! levels.
//!
//! - **Resolution** `r` is `[ceil(x0 / 2^(N-r)), ceil(x1 / 2^(N-r)))`, the
//!   same in y (eq. B-14).
//! - **Subbands** split a resolution `[a, b)` by the parity of the
//!   coordinate: the low band is the even coordinates,
//!   `[ceil(a / 2), ceil(b / 2))`, the high band the odd ones,
//!   `[floor(a / 2), floor(b / 2))` (eq. B-15). A width alone does not give
//!   these: `[5, 42)` has 18 even and 19 odd coordinates, where 37 samples
//!   at 0 have 19 and 18.
//! - **Code-blocks** and **precincts** are the cells of partitions anchored
//!   at coordinate 0 of the band's and of the resolution's own grid, not at
//!   the first sample. The first row and column of cells are therefore
//!   partial unless the origin falls on a cell boundary, and a precinct can
//!   hold samples of the resolution and none of one of its bands.
//! - A resolution can be **empty** (a 1-wide image at `x0 = 5` has no sample
//!   at an even coordinate). It then has no precinct and no packet.
//!
//! The in-memory Mallat layout does not depend on the origin: at each level
//! the low part comes first, `[LL | HL]` over `[LH | HH]`. Only the number of
//! samples in each part does.
//!
//! An image at the origin is [`Canvas::at_origin`]; the writer encodes
//! nothing else.

extern crate alloc;

use alloc::vec::Vec;

use ndic_htj2k::dwt::level_span;

/// A rectangle `[x0, x1) x [y0, y1)` of absolute coordinates: the image area
/// on the reference grid (`[XOsiz, Xsiz) x [YOsiz, Ysiz)`), or what it becomes
/// at a lower resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Canvas {
    /// First column.
    pub x0: usize,
    /// First row.
    pub y0: usize,
    /// One past the last column.
    pub x1: usize,
    /// One past the last row.
    pub y1: usize,
}

impl Canvas {
    /// A `width x height` area whose first sample is at (0, 0).
    #[must_use]
    pub const fn at_origin(width: usize, height: usize) -> Self {
        Self {
            x0: 0,
            y0: 0,
            x1: width,
            y1: height,
        }
    }

    /// Number of columns.
    #[must_use]
    pub const fn width(&self) -> usize {
        self.x1.saturating_sub(self.x0)
    }

    /// Number of rows.
    #[must_use]
    pub const fn height(&self) -> usize {
        self.y1.saturating_sub(self.y0)
    }

    /// True when the area holds no sample.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    /// The area after `k` decompositions: `[ceil(x0 / 2^k), ceil(x1 / 2^k))`
    /// and the same in y. It is halved one level at a time, so a coordinate
    /// near `usize::MAX` does not overflow.
    #[must_use]
    pub const fn reduced(&self, k: u8) -> Self {
        let (x0, x1) = level_span(self.x0, self.x1, k);
        let (y0, y1) = level_span(self.y0, self.y1, k);
        Self { x0, y0, x1, y1 }
    }

    /// Resolution `res` of an area coded with `levels` decompositions
    /// (T.800 eq. B-14).
    #[must_use]
    pub const fn resolution(&self, levels: u8, res: u8) -> Self {
        self.reduced(levels.saturating_sub(res))
    }
}

/// Cell `k` of a partition with cells of `size`, anchored at coordinate 0, clipped to
/// `[lo, hi)`: `(start, end)`, equal when the cell holds nothing of the interval. The products
/// are taken in `u64`, since `(k + 1) * size` can pass `u32::MAX` on a 32-bit target.
fn clip_cell(k: usize, size: usize, lo: usize, hi: usize) -> (usize, usize) {
    let (k, size) = (k as u64, size as u64);
    let clip = |v: u64| usize::try_from(v).map_or(hi, |v| v.clamp(lo, hi));
    (
        clip(k.saturating_mul(size)),
        clip(k.saturating_add(1).saturating_mul(size)),
    )
}

/// One subband of one resolution, with its position in the Mallat-layout
/// coefficient plane and its origin on its own grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Band {
    /// Resolution number (0 = LL only).
    pub res: u8,
    /// Band code: 0 = LL, 1 = HL, 2 = LH, 3 = HH.
    pub band: u8,
    /// X of the band's top-left corner in the Mallat plane.
    pub x0: usize,
    /// Y of the band's top-left corner in the Mallat plane.
    pub y0: usize,
    /// Band width (may be 0 for degenerate planes).
    pub w: usize,
    /// Band height.
    pub h: usize,
    /// Coordinate of the band's first column on the band's own grid
    /// (`tbx0`). The code-block and precinct partitions are anchored at
    /// coordinate 0 of that grid.
    pub tbx0: usize,
    /// Coordinate of the band's first row on the band's own grid (`tby0`).
    pub tby0: usize,
}

impl Band {
    /// Code-block grid: `(nx, ny)` for `cb = (cbw, cbh)`. The columns are
    /// `floor(tbx0 / cbw) ..< ceil(tbx1 / cbw)` of the partition (T.800
    /// §B.7), the rows likewise.
    #[must_use]
    pub fn grid(&self, cbw: usize, cbh: usize) -> (usize, usize) {
        if self.w == 0 || self.h == 0 {
            (0, 0)
        } else {
            (
                (self.tbx0 + self.w).div_ceil(cbw) - self.tbx0 / cbw,
                (self.tby0 + self.h).div_ceil(cbh) - self.tby0 / cbh,
            )
        }
    }

    /// The rectangle of block (`bx`, `by`) of [`Band::grid`]: `(x, y, w, h)`
    /// in band-local coordinates, clipped to the band on all four sides. A
    /// block outside the grid has no sample.
    #[must_use]
    pub fn block_rect(&self, bx: usize, by: usize, cbw: usize, cbh: usize) -> BlockRect {
        // Saturating: a cell past the index range clips to an empty one all the same.
        let (xs, xe) = clip_cell(
            (self.tbx0 / cbw).saturating_add(bx),
            cbw,
            self.tbx0,
            self.tbx0 + self.w,
        );
        let (ys, ye) = clip_cell(
            (self.tby0 / cbh).saturating_add(by),
            cbh,
            self.tby0,
            self.tby0 + self.h,
        );
        BlockRect {
            x: xs - self.tbx0,
            y: ys - self.tby0,
            w: xe - xs,
            h: ye - ys,
        }
    }
}

/// A code-block rectangle in band-local coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockRect {
    /// Left edge.
    pub x: usize,
    /// Top edge.
    pub y: usize,
    /// Width.
    pub w: usize,
    /// Height.
    pub h: usize,
}

/// The subbands of resolution `res` of `canvas` coded with `levels`
/// decompositions, in packet order (LL, or HL, LH, HH).
///
/// Resolution 0 is the LL band. Above it, the resolution's region `[a, b)`
/// splits by parity (T.800 eq. B-15): the low part holds the even
/// coordinates and comes first in the Mallat plane, the high part the odd
/// ones.
#[must_use]
pub fn bands_of_resolution(canvas: Canvas, levels: u8, res: u8) -> Vec<Band> {
    let mut out = Vec::with_capacity(3);
    let region = canvas.resolution(levels, res);
    if res == 0 {
        out.push(Band {
            res: 0,
            band: 0,
            x0: 0,
            y0: 0,
            w: region.width(),
            h: region.height(),
            tbx0: region.x0,
            tby0: region.y0,
        });
        return out;
    }
    // Low: `[ceil(a / 2), ceil(b / 2))`. High: `[floor(a / 2), floor(b / 2))`, which is
    // whatever the low part leaves.
    let low = region.reduced(1);
    let (wl, hl) = (low.width(), low.height());
    let (wh, hh) = (region.width() - wl, region.height() - hl);
    let high = (region.x0 / 2, region.y0 / 2);
    out.push(Band {
        res,
        band: 1,
        x0: wl,
        y0: 0,
        w: wh,
        h: hl,
        tbx0: high.0,
        tby0: low.y0,
    });
    out.push(Band {
        res,
        band: 2,
        x0: 0,
        y0: hl,
        w: wl,
        h: hh,
        tbx0: low.x0,
        tby0: high.1,
    });
    out.push(Band {
        res,
        band: 3,
        x0: wl,
        y0: hl,
        w: wh,
        h: hh,
        tbx0: high.0,
        tby0: high.1,
    });
    out
}

/// The precincts of one resolution: columns `px0 .. px0 + nx` and rows
/// `py0 .. py0 + ny` of the partition anchored at coordinate 0 of the
/// resolution's grid. An empty resolution has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PrecinctGrid {
    /// Index of the first precinct column, `floor(trx0 / 2^PPx)`.
    pub px0: usize,
    /// Index of the first precinct row.
    pub py0: usize,
    /// Number of precinct columns.
    pub nx: usize,
    /// Number of precinct rows.
    pub ny: usize,
}

/// Precinct grid of resolution `res` (T.800 eq. B-16). `(ppx, ppy)` are the
/// precinct exponents in resolution coordinates.
#[must_use]
pub fn precinct_grid(canvas: Canvas, levels: u8, res: u8, ppx: u8, ppy: u8) -> PrecinctGrid {
    let region = canvas.resolution(levels, res);
    if region.is_empty() {
        return PrecinctGrid::default();
    }
    let (ppx, ppy) = (ppx.min(31), ppy.min(31));
    let (px0, py0) = (region.x0 >> ppx, region.y0 >> ppy);
    PrecinctGrid {
        px0,
        py0,
        nx: region.x1.div_ceil(1 << ppx) - px0,
        ny: region.y1.div_ceil(1 << ppy) - py0,
    }
}

/// The aligned code-block sub-grid a precinct covers within a band:
/// `(bx0, by0, nx, ny)` in the band's block grid ([`Band::grid`]).
///
/// `(px, py)` is the precinct's **absolute** index in its resolution's
/// partition, [`PrecinctGrid::px0`] plus its position in the grid.
/// `pp_log` are the precinct exponents in *band* coordinates (already
/// reduced by one for resolutions above 0); block sizes divide precinct
/// sizes, so precinct edges align with block boundaries.
///
/// The range is empty when the precinct holds no sample of the band. That
/// happens for a resolution's first or last precinct: with a resolution
/// starting at 7 and precincts of 8, precinct 0 holds coordinate 7 only,
/// which is odd, so it has nothing of the bands that are low-pass in x.
#[must_use]
#[allow(clippy::similar_names)]
pub fn precinct_block_range(
    band: &Band,
    ppx_log: u8,
    ppy_log: u8,
    px: usize,
    py: usize,
    cbw: usize,
    cbh: usize,
) -> (usize, usize, usize, usize) {
    if band.w == 0 || band.h == 0 {
        return (0, 0, 0, 0);
    }
    let (x0, x1) = clip_cell(px, 1 << ppx_log.min(31), band.tbx0, band.tbx0 + band.w);
    let (y0, y1) = clip_cell(py, 1 << ppy_log.min(31), band.tby0, band.tby0 + band.h);
    if x0 >= x1 || y0 >= y1 {
        return (0, 0, 0, 0);
    }
    (
        x0 / cbw - band.tbx0 / cbw,
        y0 / cbh - band.tby0 / cbh,
        x1.div_ceil(cbw) - x0 / cbw,
        y1.div_ceil(cbh) - y0 / cbh,
    )
}

/// The packet visit order `(comp, res, px, py)` of a single-tile, single-layer codestream
/// (T.800 §B.12). `progression` is the `SGcod` code, `canvas` the image area and `exp(r)`
/// resolution `r`'s precinct exponents. `(px, py)` is a precinct's position in its resolution's
/// [`PrecinctGrid`], from 0.
///
/// The position-major orders visit a packet where its precinct starts on the reference grid:
/// precinct `P` of resolution `r` at `P * 2^(PP + levels - r)`, or at the image origin for a
/// first precinct that starts before it (§B.12.1.4, the `x = tx0` clause). They sort by that
/// position.
pub fn packet_sequence(
    progression: u8,
    ncomps: usize,
    levels: u8,
    canvas: Canvas,
    exp: impl Fn(u8) -> (u8, u8),
) -> Vec<(usize, u8, usize, usize)> {
    let grids: Vec<PrecinctGrid> = (0..=levels)
        .map(|r| {
            let (ppx, ppy) = exp(r);
            precinct_grid(canvas, levels, r, ppx, ppy)
        })
        .collect();
    let mut order = Vec::new();
    // Resolution-major raster of each resolution's precincts, with component inside or outside
    // the position loop.
    for r in 0..=levels {
        let PrecinctGrid { nx, ny, .. } = grids[usize::from(r)];
        if progression == 2 {
            // RPCL: resolution, position, component.
            for py in 0..ny {
                for px in 0..nx {
                    for c in 0..ncomps {
                        order.push((c, r, px, py));
                    }
                }
            }
        } else {
            // LRCP/RLCP with one layer: resolution, component, position. PCRL/CPRL are sorted
            // below.
            for c in 0..ncomps {
                for py in 0..ny {
                    for px in 0..nx {
                        order.push((c, r, px, py));
                    }
                }
            }
        }
    }
    let position = |r: u8, px: usize, py: usize| {
        let (ppx, ppy) = exp(r);
        let grid = grids[usize::from(r)];
        let at = |first: usize, p: usize, pp: u8, origin: usize| {
            let scale = (u32::from(pp) + u32::from(levels - r)).min(63);
            (((first + p) as u64) << scale).max(origin as u64)
        };
        (
            at(grid.py0, py, ppy, canvas.y0),
            at(grid.px0, px, ppx, canvas.x0),
        )
    };
    match progression {
        // PCRL: position, component, resolution.
        3 => order.sort_by_key(|&(c, r, px, py)| (position(r, px, py), c, r)),
        // CPRL: component, position, resolution.
        4 => order.sort_by_key(|&(c, r, px, py)| (c, position(r, px, py), r)),
        _ => {}
    }
    order
}

/// Effective code-block size within a resolution: the nominal size is
/// halved at resolutions above 0 no further than the precinct allows; with
/// maximal precincts only the nominal size applies (T.800 §B.7).
#[must_use]
pub fn effective_cb(cbw: usize, cbh: usize, ppx: u8, ppy: u8, res: u8) -> (usize, usize) {
    // Precinct size in band coordinates is halved for res > 0.
    let shift = usize::from(res > 0);
    let pw = 1usize << (usize::from(ppx) - shift).min(31);
    let ph = 1usize << (usize::from(ppy) - shift).min(31);
    (cbw.min(pw), cbh.min(ph))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn bands_tile_the_plane() {
        // 65 x 33 with 2 levels: LL 17x9 | r1: HL 16x9, LH 17x8, HH 16x8 |
        // r2: HL 32x17, LH 33x16, HH 32x16.
        let canvas = Canvas::at_origin(65, 33);
        let ll = bands_of_resolution(canvas, 2, 0);
        assert_eq!((ll[0].w, ll[0].h), (17, 9));
        let r1 = bands_of_resolution(canvas, 2, 1);
        assert_eq!((r1[0].w, r1[0].h), (16, 9));
        assert_eq!((r1[0].x0, r1[0].y0), (17, 0));
        assert_eq!((r1[1].w, r1[1].h), (17, 8));
        assert_eq!((r1[2].w, r1[2].h), (16, 8));
        let r2 = bands_of_resolution(canvas, 2, 2);
        assert_eq!((r2[0].w, r2[0].h), (32, 17));
        assert_eq!((r2[1].w, r2[1].h), (33, 16));
        assert_eq!((r2[2].w, r2[2].h), (32, 16));
    }

    #[test]
    fn degenerate_bands_have_zero_blocks() {
        // A 1-wide plane has empty HL/HH bands.
        let r1 = bands_of_resolution(Canvas::at_origin(1, 8), 1, 1);
        assert_eq!(r1[0].grid(64, 64), (0, 0));
        assert_eq!(r1[1].grid(64, 64), (1, 1));
    }

    #[test]
    fn position_major_orders_follow_the_reference_grid() {
        // Two levels with maximal precincts on a 65537-wide row, where resolution 2 splits
        // into three precincts and resolution 1 into two. On the reference grid resolution
        // 2's precincts start at 0, 2^15 and 2^16, resolution 1's at 0 and 2^16, and
        // resolution 0's at 0.
        let canvas = Canvas::at_origin(65537, 1);
        let exp = |_| (15, 15);
        let counts = |r| {
            let grid = precinct_grid(canvas, 2, r, 15, 15);
            (grid.nx, grid.ny)
        };
        assert_eq!([counts(0), counts(1), counts(2)], [(1, 1), (2, 1), (3, 1)]);
        assert_eq!(
            packet_sequence(3, 1, 2, canvas, exp),
            [
                (0, 0, 0, 0),
                (0, 1, 0, 0),
                (0, 2, 0, 0),
                (0, 2, 1, 0),
                (0, 1, 1, 0),
                (0, 2, 2, 0)
            ]
        );
        // PCRL takes every component at a position before the next position.
        let pcrl = packet_sequence(3, 2, 2, canvas, exp);
        assert_eq!(
            pcrl[..4],
            [(0, 0, 0, 0), (0, 1, 0, 0), (0, 2, 0, 0), (1, 0, 0, 0)]
        );
        // CPRL finishes a component's positions before the next component.
        let cprl = packet_sequence(4, 2, 2, canvas, exp);
        assert_eq!(cprl[..6], packet_sequence(3, 1, 2, canvas, exp)[..]);
        assert!(cprl[6..].iter().all(|p| p.0 == 1));
        // RPCL runs each resolution's precincts in raster order.
        assert_eq!(
            packet_sequence(2, 1, 2, canvas, exp),
            [
                (0, 0, 0, 0),
                (0, 1, 0, 0),
                (0, 1, 1, 0),
                (0, 2, 0, 0),
                (0, 2, 1, 0),
                (0, 2, 2, 0)
            ]
        );
    }

    #[test]
    fn block_rects_clip() {
        let b = Band {
            res: 1,
            band: 1,
            x0: 0,
            y0: 0,
            w: 100,
            h: 70,
            tbx0: 0,
            tby0: 0,
        };
        assert_eq!(b.grid(64, 64), (2, 2));
        let r = b.block_rect(1, 1, 64, 64);
        assert_eq!((r.w, r.h), (36, 6));
    }

    /// `[5, 42) x [3, 24)`: a 37 x 21 image at origin (5, 3).
    const ODD: Canvas = Canvas {
        x0: 5,
        y0: 3,
        x1: 42,
        y1: 24,
    };

    #[test]
    fn extents_at_an_odd_origin_follow_the_ceil_rule() {
        // The sizes `ojph_expand -skip_res` returns for this image with 3 levels, where
        // `level_dims(37, 21, k)` gives 19x11, 10x6 and 5x3.
        let size = |r| {
            let region = ODD.resolution(3, r);
            (region.width(), region.height())
        };
        assert_eq!(
            [size(3), size(2), size(1), size(0)],
            [(37, 21), (18, 10), (9, 5), (5, 2)]
        );
        let band = |r, b: usize| {
            let band = bands_of_resolution(ODD, 3, r)[b];
            (band.x0, band.y0, band.w, band.h, band.tbx0, band.tby0)
        };
        // Resolution 3 is [5, 42) x [3, 24): 18 even and 19 odd columns, 10 even and 11 odd
        // rows. The low part comes first in the Mallat plane.
        assert_eq!(band(3, 0), (18, 0, 19, 10, 2, 2)); // HL: odd columns, even rows
        assert_eq!(band(3, 1), (0, 10, 18, 11, 3, 1)); // LH
        assert_eq!(band(3, 2), (18, 10, 19, 11, 2, 1)); // HH
        // Resolution 2 is [3, 21) x [2, 12): 9 and 9 columns, 5 and 5 rows.
        assert_eq!(band(2, 0), (9, 0, 9, 5, 1, 1));
        assert_eq!(band(2, 1), (0, 5, 9, 5, 2, 1));
        assert_eq!(band(2, 2), (9, 5, 9, 5, 1, 1));
        // Resolution 1 is [2, 11) x [1, 6): 5 even and 4 odd columns, 2 even and 3 odd rows.
        assert_eq!(band(1, 0), (5, 0, 4, 2, 1, 1));
        assert_eq!(band(1, 1), (0, 2, 5, 3, 1, 0));
        assert_eq!(band(1, 2), (5, 2, 4, 3, 1, 0));
        // Resolution 0 is the LL band, [1, 6) x [1, 3).
        assert_eq!(band(0, 0), (0, 0, 5, 2, 1, 1));
    }

    #[test]
    fn code_blocks_are_anchored_on_the_band_grid() {
        // HL of resolution 3 is [2, 21) x [2, 12). With 8 x 4 blocks its columns are the
        // cells 0, 1 and 2 of the partition: [2, 8), [8, 16) and [16, 21).
        let hl = bands_of_resolution(ODD, 3, 3)[0];
        assert_eq!(hl.grid(8, 4), (3, 3));
        let rect = |bx, by| {
            let r = hl.block_rect(bx, by, 8, 4);
            (r.x, r.y, r.w, r.h)
        };
        assert_eq!(rect(0, 0), (0, 0, 6, 2));
        assert_eq!(rect(1, 1), (6, 2, 8, 4));
        assert_eq!(rect(2, 2), (14, 6, 5, 4));
        // A block past the grid has no sample.
        assert_eq!(rect(3, 3), (19, 10, 0, 0));
        // Nor does one at the end of the index range, even where the band's first block is
        // a later cell of the partition: HL of [40, 80)^2 at one level is [20, 40) x [20, 40),
        // whose 8 x 8 blocks are the cells 2 to 4.
        let far = Canvas {
            x0: 40,
            y0: 40,
            x1: 80,
            y1: 80,
        };
        let hl = bands_of_resolution(far, 1, 1)[0];
        assert_eq!((hl.tbx0, hl.tby0, hl.grid(8, 8)), (20, 20, (3, 3)));
        for (bx, by) in [(usize::MAX, 0), (0, usize::MAX), (usize::MAX, usize::MAX)] {
            let r = hl.block_rect(bx, by, 8, 8);
            assert_eq!(r.w * r.h, 0, "block ({bx}, {by}): {r:?}");
        }
    }

    #[test]
    fn a_resolution_can_be_empty() {
        // A 1 x 21 image at x0 = 5 has no even column. With one level, resolution 0 has no
        // sample, no precinct and no packet, and the image is in the bands that are
        // high-pass in x.
        let canvas = Canvas {
            x0: 5,
            y0: 0,
            x1: 6,
            y1: 21,
        };
        assert!(canvas.resolution(1, 0).is_empty());
        assert_eq!(precinct_grid(canvas, 1, 0, 15, 15), PrecinctGrid::default());
        let r1 = bands_of_resolution(canvas, 1, 1);
        assert_eq!((r1[0].w, r1[0].h), (1, 11));
        assert_eq!((r1[1].w, r1[1].h), (0, 10));
        assert_eq!((r1[2].w, r1[2].h), (1, 10));
        for progression in 0..5 {
            assert_eq!(
                packet_sequence(progression, 1, 1, canvas, |_| (15, 15)),
                [(0, 1, 0, 0)]
            );
        }
    }

    #[test]
    fn a_first_precinct_can_hold_nothing_of_a_band() {
        // Resolution 1 of one level is the image, [7, 40) x [0, 16). With precincts 8 wide
        // its first one is [0, 8), which holds column 7 only. 7 is odd, so that precinct has
        // a column of HL and HH and nothing of LH, which is low-pass in x.
        let canvas = Canvas {
            x0: 7,
            y0: 0,
            x1: 40,
            y1: 16,
        };
        assert_eq!(
            precinct_grid(canvas, 1, 1, 3, 4),
            PrecinctGrid {
                px0: 0,
                py0: 0,
                nx: 5,
                ny: 1
            }
        );
        let bands = bands_of_resolution(canvas, 1, 1);
        // In band coordinates the precincts are 4 x 8, and so are the blocks at most.
        let (hl, lh) = (&bands[0], &bands[1]);
        assert_eq!((hl.tbx0, hl.w, lh.tbx0, lh.w), (3, 17, 4, 16));
        assert_eq!(precinct_block_range(hl, 2, 3, 0, 0, 4, 4), (0, 0, 1, 2));
        assert_eq!(precinct_block_range(lh, 2, 3, 0, 0, 4, 4), (0, 0, 0, 0));
        // LH starts in precinct 1 with its own first block; HL is at its second there.
        assert_eq!(precinct_block_range(lh, 2, 3, 1, 0, 4, 4), (0, 0, 1, 2));
        assert_eq!(precinct_block_range(hl, 2, 3, 1, 0, 4, 4), (1, 0, 1, 2));
        // No precinct past the grid holds anything.
        assert_eq!(precinct_block_range(hl, 2, 3, 5, 0, 4, 4), (0, 0, 0, 0));
        assert_eq!(
            precinct_block_range(hl, 2, 3, usize::MAX, 0, 4, 4),
            (0, 0, 0, 0)
        );
    }

    #[test]
    fn maximal_precincts_split_an_image_that_straddles_their_boundary() {
        // 16 x 8 at (32760, 0) crosses column 2^15: two maximal precincts, where the same
        // image at the origin has one.
        let canvas = Canvas {
            x0: 32760,
            y0: 0,
            x1: 32776,
            y1: 8,
        };
        let grid = precinct_grid(canvas, 0, 0, 15, 15);
        assert_eq!((grid.px0, grid.nx, grid.ny), (0, 2, 1));
        assert_eq!(precinct_grid(Canvas::at_origin(16, 8), 0, 0, 15, 15).nx, 1);
        let ll = bands_of_resolution(canvas, 0, 0)[0];
        assert_eq!(ll.grid(64, 64), (2, 1));
        assert_eq!(
            precinct_block_range(&ll, 15, 15, 0, 0, 64, 64),
            (0, 0, 1, 1)
        );
        assert_eq!(
            precinct_block_range(&ll, 15, 15, 1, 0, 64, 64),
            (1, 0, 1, 1)
        );
    }

    #[test]
    fn position_major_orders_visit_a_first_precinct_at_the_image_origin() {
        // [13, 29) x [0, 2) with one level. Resolution 1 has precincts 16 wide: [0, 16)
        // and [16, 32), which start at 0 and 16 on the reference grid. Resolution 0 is
        // [7, 15) with precincts 2 wide: the cells 3 to 7, which start at 12, 16, 20, 24
        // and 28. A precinct that starts before the image is visited at the image origin,
        // 13, so the first precincts of both resolutions are visited together and
        // resolution 0 comes first there. Sorting by the raw starts would put resolution
        // 1's first, and anchoring the cells at the first sample would give another order
        // again.
        let canvas = Canvas {
            x0: 13,
            y0: 0,
            x1: 29,
            y1: 2,
        };
        let exp = |r: u8| if r == 0 { (1, 15) } else { (4, 15) };
        let grid = |r| {
            let (ppx, ppy) = exp(r);
            let grid = precinct_grid(canvas, 1, r, ppx, ppy);
            (grid.px0, grid.nx)
        };
        assert_eq!([grid(0), grid(1)], [(3, 5), (0, 2)]);
        assert_eq!(
            packet_sequence(3, 1, 1, canvas, exp),
            [
                (0, 0, 0, 0),
                (0, 1, 0, 0),
                (0, 0, 1, 0),
                (0, 1, 1, 0),
                (0, 0, 2, 0),
                (0, 0, 3, 0),
                (0, 0, 4, 0)
            ]
        );
    }

    #[test]
    fn coordinates_at_the_end_of_the_grid_do_not_overflow() {
        // The largest image area SIZ can declare, with no decomposition: the LL band is the
        // image and its last block column ends past `u32::MAX`.
        let max = u32::MAX as usize;
        let canvas = Canvas {
            x0: max - 100,
            y0: max - 40,
            x1: max,
            y1: max,
        };
        let ll = bands_of_resolution(canvas, 0, 0)[0];
        assert_eq!((ll.w, ll.h), (100, 40));
        let (nx, ny) = ll.grid(64, 64);
        assert_eq!((nx, ny), (2, 1));
        let last = ll.block_rect(nx - 1, ny - 1, 64, 64);
        assert_eq!((last.x + last.w, last.y + last.h), (100, 40));
        let grid = precinct_grid(canvas, 0, 0, 15, 15);
        assert_eq!((grid.nx, grid.ny), (1, 1));
        assert_eq!(
            precinct_block_range(&ll, 15, 15, grid.px0, grid.py0, 64, 64),
            (0, 0, 2, 1)
        );
        assert_eq!(
            packet_sequence(3, 1, 0, canvas, |_| (15, 15)),
            [(0, 0, 0, 0)]
        );
        // 32 levels, the most COD can declare, halve without a shift by the level count.
        assert_eq!(
            canvas.resolution(32, 0),
            Canvas {
                x0: 1,
                y0: 1,
                x1: 1,
                y1: 1
            }
        );
    }

    impl Canvas {
        /// The same area `dx` columns and `dy` rows further.
        fn shifted(self, dx: usize, dy: usize) -> Self {
            Self {
                x0: self.x0 + dx,
                y0: self.y0 + dy,
                x1: self.x1 + dx,
                y1: self.y1 + dy,
            }
        }
    }

    // ---- brute force, written from the definitions and from nothing above ----

    /// The coordinates of the low and of the high band of one axis: the even coordinates and
    /// the odd ones, each renumbered on the band's own grid.
    fn split(coords: &[usize]) -> (Vec<usize>, Vec<usize>) {
        let half = |parity: usize| {
            coords
                .iter()
                .filter(|&&c| c % 2 == parity)
                .map(|&c| c / 2)
                .collect()
        };
        (half(0), half(1))
    }

    /// The coordinates of one axis `[start, end)` at resolution `res` of `levels`.
    fn resolution_coords(start: usize, end: usize, levels: u8, res: u8) -> Vec<usize> {
        let mut coords: Vec<usize> = (start..end).collect();
        for _ in res..levels {
            coords = split(&coords).0;
        }
        coords
    }

    /// The number of cells of size `2^pp` a run of coordinates touches.
    fn cells(coords: &[usize], pp: u8) -> usize {
        let mut cells: Vec<usize> = coords.iter().map(|c| c >> pp).collect();
        cells.dedup();
        cells.len()
    }

    /// The packet order by the loops of T.800 §B.12.1, as the standard writes them: every
    /// position of the tile is visited, and a resolution's next precinct, if one is left, is
    /// taken where the conditions on `x` and `y` hold.
    fn walk(
        progression: u8,
        ncomps: usize,
        levels: u8,
        canvas: Canvas,
        exp: &dyn Fn(u8) -> (u8, u8),
    ) -> Vec<(usize, u8, usize, usize)> {
        struct Res {
            nx: usize,
            ny: usize,
            trx0: usize,
            try0: usize,
        }
        let res: Vec<Res> = (0..=levels)
            .map(|r| {
                let xs = resolution_coords(canvas.x0, canvas.x1, levels, r);
                let ys = resolution_coords(canvas.y0, canvas.y1, levels, r);
                let (ppx, ppy) = exp(r);
                // No precinct when the resolution is empty in either axis.
                let some = !xs.is_empty() && !ys.is_empty();
                Res {
                    nx: if some { cells(&xs, ppx) } else { 0 },
                    ny: if some { cells(&ys, ppy) } else { 0 },
                    trx0: xs.first().copied().unwrap_or(0),
                    try0: ys.first().copied().unwrap_or(0),
                }
            })
            .collect();
        let mut next = vec![0usize; ncomps * res.len()];
        let mut out = Vec::new();
        let mut visit = |c: usize, r: u8, x: usize, y: usize| {
            let Res { nx, ny, trx0, try0 } = res[usize::from(r)];
            let (ppx, ppy) = exp(r);
            let k = u32::from(levels - r);
            // "v divisible by 2^(PP + NL - r), or v = tv0 and trv0 * 2^(NL - r) not divisible
            // by it".
            let on = |v: usize, v0: usize, tr0: usize, pp: u8| {
                let cell = 1u64 << (u32::from(pp) + k);
                (v as u64).is_multiple_of(cell)
                    || (v == v0 && !((tr0 as u64) << k).is_multiple_of(cell))
            };
            if on(y, canvas.y0, try0, ppy) && on(x, canvas.x0, trx0, ppx) {
                let taken = &mut next[c * res.len() + usize::from(r)];
                if *taken < nx * ny {
                    out.push((c, r, *taken % nx, *taken / nx));
                    *taken += 1;
                }
            }
        };
        match progression {
            // One layer: LRCP and RLCP are both resolution, component, precinct.
            0 | 1 => {
                for r in 0..=levels {
                    for c in 0..ncomps {
                        let Res { nx, ny, .. } = res[usize::from(r)];
                        for k in 0..nx * ny {
                            out.push((c, r, k % nx, k / nx));
                        }
                    }
                }
                return out;
            }
            2 => {
                for r in 0..=levels {
                    for y in canvas.y0..canvas.y1 {
                        for x in canvas.x0..canvas.x1 {
                            for c in 0..ncomps {
                                visit(c, r, x, y);
                            }
                        }
                    }
                }
            }
            3 => {
                for y in canvas.y0..canvas.y1 {
                    for x in canvas.x0..canvas.x1 {
                        for c in 0..ncomps {
                            for r in 0..=levels {
                                visit(c, r, x, y);
                            }
                        }
                    }
                }
            }
            _ => {
                for c in 0..ncomps {
                    for y in canvas.y0..canvas.y1 {
                        for x in canvas.x0..canvas.x1 {
                            for r in 0..=levels {
                                visit(c, r, x, y);
                            }
                        }
                    }
                }
            }
        }
        // The walk reached every precinct.
        for c in 0..ncomps {
            for (r, one) in res.iter().enumerate() {
                assert_eq!(next[c * res.len() + r], one.nx * one.ny);
            }
        }
        out
    }

    /// Everything the geometry says about a canvas, for comparing two canvases.
    #[allow(clippy::type_complexity)]
    fn describe(
        canvas: Canvas,
        levels: u8,
        cb: (usize, usize),
        exp: &dyn Fn(u8) -> (u8, u8),
    ) -> (
        Vec<(usize, usize, usize, usize, usize, usize)>,
        Vec<(usize, usize, usize, usize)>,
        Vec<Vec<(usize, u8, usize, usize)>>,
    ) {
        let mut bands_out = Vec::new();
        let mut ranges = Vec::new();
        for r in 0..=levels {
            let (ppx, ppy) = exp(r);
            let (cbw, cbh) = effective_cb(cb.0, cb.1, ppx, ppy, r);
            let grid = precinct_grid(canvas, levels, r, ppx, ppy);
            let shift = u8::from(r > 0);
            for band in bands_of_resolution(canvas, levels, r) {
                let (nx, ny) = band.grid(cbw, cbh);
                bands_out.push((band.x0, band.y0, band.w, band.h, nx, ny));
                for by in 0..ny {
                    for bx in 0..nx {
                        let rect = band.block_rect(bx, by, cbw, cbh);
                        ranges.push((rect.x, rect.y, rect.w, rect.h));
                    }
                }
                for py in 0..grid.ny {
                    for px in 0..grid.nx {
                        ranges.push(precinct_block_range(
                            &band,
                            ppx - shift,
                            ppy - shift,
                            grid.px0 + px,
                            grid.py0 + py,
                            cbw,
                            cbh,
                        ));
                    }
                }
            }
        }
        let orders = (0..5)
            .map(|progression| packet_sequence(progression, 2, levels, canvas, exp))
            .collect();
        (bands_out, ranges, orders)
    }

    /// A canvas of at most 48 x 40 samples somewhere in the first few hundred coordinates.
    fn canvases() -> impl Strategy<Value = Canvas> {
        (0usize..300, 0usize..300, 1usize..=48, 1usize..=40).prop_map(|(x0, y0, w, h)| Canvas {
            x0,
            y0,
            x1: x0 + w,
            y1: y0 + h,
        })
    }

    /// Precinct exponents per resolution, at least 1 as `COD` requires above resolution 0.
    fn exponents() -> impl Strategy<Value = Vec<(u8, u8)>> {
        proptest::collection::vec((1u8..=7, 1u8..=7), 6)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(192))]

        #[test]
        fn prop_bands_are_the_even_and_odd_coordinates(canvas in canvases(), levels in 0u8..=5) {
            let (width, height) = (canvas.width(), canvas.height());
            let mut covered = vec![0u8; width * height];
            for r in 0..=levels {
                let region = canvas.resolution(levels, r);
                let xs = resolution_coords(canvas.x0, canvas.x1, levels, r);
                let ys = resolution_coords(canvas.y0, canvas.y1, levels, r);
                prop_assert_eq!((region.width(), region.height()), (xs.len(), ys.len()));
                let bands = bands_of_resolution(canvas, levels, r);
                // Per band: its coordinates in x and in y.
                let coords: Vec<(Vec<usize>, Vec<usize>)> = if r == 0 {
                    vec![(xs, ys)]
                } else {
                    let ((xl, xh), (yl, yh)) = (split(&xs), split(&ys));
                    vec![(xh.clone(), yl.clone()), (xl, yh.clone()), (xh, yh)]
                };
                prop_assert_eq!(bands.len(), coords.len());
                for (band, (bx, by)) in bands.iter().zip(&coords) {
                    prop_assert_eq!((band.w, band.h), (bx.len(), by.len()), "r{} b{}", r, band.band);
                    if let (Some(&x), Some(&y)) = (bx.first(), by.first()) {
                        prop_assert_eq!((band.tbx0, band.tby0), (x, y), "r{} b{}", r, band.band);
                    }
                    for y in band.y0..band.y0 + band.h {
                        for x in band.x0..band.x0 + band.w {
                            covered[y * width + x] += 1;
                        }
                    }
                }
            }
            // The bands of all resolutions tile the Mallat plane.
            prop_assert!(covered.iter().all(|&n| n == 1));
        }

        #[test]
        fn prop_blocks_tile_each_band_and_belong_to_one_precinct(
            canvas in canvases(),
            levels in 0u8..=5,
            cb in (2u8..=6, 2u8..=6),
            exps in exponents(),
        ) {
            let cb = (1usize << cb.0, 1usize << cb.1);
            for r in 0..=levels {
                let (ppx, ppy) = exps[usize::from(r)];
                let (cbw, cbh) = effective_cb(cb.0, cb.1, ppx, ppy, r);
                let grid = precinct_grid(canvas, levels, r, ppx, ppy);
                let shift = u8::from(r > 0);
                let (bpx, bpy) = (ppx - shift, ppy - shift);
                for band in bands_of_resolution(canvas, levels, r) {
                    let (nx, ny) = band.grid(cbw, cbh);
                    prop_assert_eq!(nx == 0, band.w == 0 || band.h == 0);
                    // Block rectangles tile the band, and none crosses a multiple of the
                    // block size on the band's grid.
                    let mut covered = vec![0u8; band.w * band.h];
                    for by in 0..ny {
                        for bx in 0..nx {
                            let rect = band.block_rect(bx, by, cbw, cbh);
                            prop_assert!(rect.w > 0 && rect.h > 0);
                            let (ax, ay) = (band.tbx0 + rect.x, band.tby0 + rect.y);
                            prop_assert_eq!(ax / cbw, (ax + rect.w - 1) / cbw);
                            prop_assert_eq!(ay / cbh, (ay + rect.h - 1) / cbh);
                            for y in rect.y..rect.y + rect.h {
                                for x in rect.x..rect.x + rect.w {
                                    covered[y * band.w + x] += 1;
                                }
                            }
                        }
                    }
                    prop_assert!(covered.iter().all(|&n| n == 1));
                    // Every block is in exactly one precinct of the resolution: the one
                    // whose cell, in band coordinates, holds the block.
                    let mut owners = vec![0u8; nx * ny];
                    for py in 0..grid.ny {
                        for px in 0..grid.nx {
                            let (bx0, by0, pnx, pny) = precinct_block_range(
                                &band, bpx, bpy, grid.px0 + px, grid.py0 + py, cbw, cbh,
                            );
                            for by in by0..by0 + pny {
                                for bx in bx0..bx0 + pnx {
                                    owners[by * nx + bx] += 1;
                                    let rect = band.block_rect(bx, by, cbw, cbh);
                                    prop_assert_eq!(
                                        ((band.tbx0 + rect.x) >> bpx, (band.tby0 + rect.y) >> bpy),
                                        (grid.px0 + px, grid.py0 + py)
                                    );
                                }
                            }
                        }
                    }
                    prop_assert!(owners.iter().all(|&n| n == 1), "r{} b{}", r, band.band);
                }
            }
        }

        #[test]
        fn prop_precinct_grid_counts_the_cells_a_resolution_touches(
            canvas in canvases(),
            levels in 0u8..=5,
            exps in exponents(),
        ) {
            for r in 0..=levels {
                let (ppx, ppy) = exps[usize::from(r)];
                let xs = resolution_coords(canvas.x0, canvas.x1, levels, r);
                let ys = resolution_coords(canvas.y0, canvas.y1, levels, r);
                let grid = precinct_grid(canvas, levels, r, ppx, ppy);
                if xs.is_empty() || ys.is_empty() {
                    prop_assert_eq!(grid, PrecinctGrid::default());
                } else {
                    prop_assert_eq!(
                        grid,
                        PrecinctGrid {
                            px0: xs[0] >> ppx,
                            py0: ys[0] >> ppy,
                            nx: cells(&xs, ppx),
                            ny: cells(&ys, ppy),
                        }
                    );
                }
            }
        }

        #[test]
        fn prop_packet_order_is_the_walk_of_the_standard(
            canvas in canvases(),
            levels in 0u8..=4,
            ncomps in 1usize..=3,
            exps in exponents(),
        ) {
            let exp = |r: u8| exps[usize::from(r)];
            for progression in 0..5 {
                prop_assert_eq!(
                    packet_sequence(progression, ncomps, levels, canvas, exp),
                    walk(progression, ncomps, levels, canvas, &exp),
                    "progression {}",
                    progression
                );
            }
        }

        #[test]
        fn prop_moving_by_whole_cells_changes_nothing(
            canvas in canvases(),
            levels in 0u8..=5,
            cb in (2u8..=6, 2u8..=6),
            exps in exponents(),
            cells_moved in (0usize..2000, 0usize..2000),
        ) {
            // 2^(levels + 7) is a whole number of precincts, and so of code-blocks, at every
            // resolution: the largest exponent here is 7.
            let cell = 1usize << (levels + 7);
            let moved = canvas.shifted(cells_moved.0 * cell, cells_moved.1 * cell);
            let exp = |r: u8| exps[usize::from(r)];
            let cb = (1usize << cb.0, 1usize << cb.1);
            prop_assert_eq!(
                describe(moved, levels, cb, &exp),
                describe(canvas, levels, cb, &exp)
            );
        }
    }
}
