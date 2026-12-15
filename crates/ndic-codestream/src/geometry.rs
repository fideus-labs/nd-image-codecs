//! Resolution, subband and code-block geometry for origin-anchored planes
//! (T.800 §B.5-B.7 specialized to `XOsiz = YOsiz = 0`).

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::BinaryHeap;
use alloc::vec::Vec;
use core::cmp::Reverse;

use ndic_htj2k::dwt::level_dims;

/// One subband of one resolution, with its position in the Mallat-layout
/// coefficient plane.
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
}

impl Band {
    /// Code-block grid: `(nx, ny)` for `cb = (cbw, cbh)`.
    #[must_use]
    pub fn grid(&self, cbw: usize, cbh: usize) -> (usize, usize) {
        if self.w == 0 || self.h == 0 {
            (0, 0)
        } else {
            (self.w.div_ceil(cbw), self.h.div_ceil(cbh))
        }
    }

    /// The rectangle of block (`bx`, `by`): `(x, y, w, h)` in band-local
    /// coordinates.
    #[must_use]
    pub fn block_rect(&self, bx: usize, by: usize, cbw: usize, cbh: usize) -> BlockRect {
        let x = bx * cbw;
        let y = by * cbh;
        BlockRect {
            x,
            y,
            w: cbw.min(self.w - x),
            h: cbh.min(self.h - y),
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

/// The subbands of resolution `res` for a `width x height` plane with
/// `levels` decompositions, in packet order (LL, or HL, LH, HH).
#[must_use]
pub fn bands_of_resolution(width: usize, height: usize, levels: u8, res: u8) -> Vec<Band> {
    let mut out = Vec::with_capacity(3);
    if res == 0 {
        let (w, h) = level_dims(width, height, levels);
        out.push(Band {
            res: 0,
            band: 0,
            x0: 0,
            y0: 0,
            w,
            h,
        });
        return out;
    }
    // Resolution r > 0 holds the detail bands of decomposition level
    // l = levels - r + 1, split from the level (l-1) LL region.
    let l = levels - res + 1;
    let (wp, hp) = level_dims(width, height, l - 1);
    let (wl, hl) = level_dims(width, height, l);
    let (wh, hh) = (wp - wl, hp - hl); // high-pass extents
    out.push(Band {
        res,
        band: 1,
        x0: wl,
        y0: 0,
        w: wh,
        h: hl,
    });
    out.push(Band {
        res,
        band: 2,
        x0: 0,
        y0: hl,
        w: wl,
        h: hh,
    });
    out.push(Band {
        res,
        band: 3,
        x0: wl,
        y0: hl,
        w: wh,
        h: hh,
    });
    out
}

/// Precinct grid of resolution `res`: `(npx, npy)`, or `(0, 0)` for an empty resolution.
/// `(ppx, ppy)` are the precinct exponents in resolution coordinates.
#[must_use]
pub fn precinct_grid(
    width: usize,
    height: usize,
    levels: u8,
    res: u8,
    ppx: u8,
    ppy: u8,
) -> (usize, usize) {
    let (rw, rh) = level_dims(width, height, levels - res);
    if rw == 0 || rh == 0 {
        (0, 0)
    } else {
        (rw.div_ceil(1 << ppx.min(31)), rh.div_ceil(1 << ppy.min(31)))
    }
}

#[allow(clippy::too_many_arguments, clippy::similar_names)]
/// The aligned code-block sub-grid a precinct covers within a band:
/// `(bx0, by0, nx, ny)` in the band's global block grid.
///
/// `pp_log` are the precinct exponents in *band* coordinates (already
/// reduced by one for resolutions above 0); block sizes divide precinct
/// sizes, so precinct edges align with block boundaries.
#[must_use]
pub fn precinct_block_range(
    bw: usize,
    bh: usize,
    ppx_log: u8,
    ppy_log: u8,
    px: usize,
    py: usize,
    cbw: usize,
    cbh: usize,
) -> (usize, usize, usize, usize) {
    if bw == 0 || bh == 0 {
        return (0, 0, 0, 0);
    }
    let ppw = 1usize << ppx_log.min(31);
    let pph = 1usize << ppy_log.min(31);
    let x0 = px * ppw;
    let y0 = py * pph;
    if x0 >= bw || y0 >= bh {
        return (0, 0, 0, 0);
    }
    let x1 = (x0 + ppw).min(bw);
    let y1 = (y0 + pph).min(bh);
    let bx0 = x0 / cbw;
    let by0 = y0 / cbh;
    (bx0, by0, x1.div_ceil(cbw) - bx0, y1.div_ceil(cbh) - by0)
}

/// The packet visit order `(comp, res, px, py)` of a single-tile, single-layer codestream
/// anchored at the origin (T.800 §B.12). `progression` is the `SGcod` code, `grid(r)` gives
/// resolution `r`'s precinct grid and `exp(r)` its precinct exponents.
///
/// The position-major orders visit a packet where its precinct's origin falls on the
/// reference grid, `(px, py)` scaled by `2^(PP + levels - r)`, so they sort by that origin.
pub fn packet_sequence(
    progression: u8,
    ncomps: usize,
    levels: u8,
    grid: impl Fn(u8) -> (usize, usize),
    exp: impl Fn(u8) -> (u8, u8),
) -> Vec<(usize, u8, usize, usize)> {
    packet_visits(progression, ncomps, levels, grid, exp).collect()
}

/// [`packet_sequence`] one packet at a time: the same packets in the same order, generated as
/// they are visited, so a reader that stops early never holds the packets it does not reach.
///
/// The position-major orders merge the raster of each component's resolutions by precinct
/// origin, holding one pending packet per component and resolution. A raster runs through
/// origins in increasing order and no two packets share a sort key, so the merge visits them
/// in sorted order.
pub fn packet_visits<'a>(
    progression: u8,
    ncomps: usize,
    levels: u8,
    grid: impl Fn(u8) -> (usize, usize) + 'a,
    exp: impl Fn(u8) -> (u8, u8),
) -> Box<dyn Iterator<Item = (usize, u8, usize, usize)> + 'a> {
    if !matches!(progression, 3 | 4) {
        // Resolution-major raster of each resolution's precincts, with component inside
        // (RPCL: resolution, position, component) or outside (LRCP/RLCP with one layer:
        // resolution, component, position) the position loop.
        let rpcl = progression == 2;
        return Box::new((0..=levels).flat_map(move |r| {
            let (npx, npy) = grid(r);
            let [n0, n1, n2] = if rpcl {
                [npy, npx, ncomps]
            } else {
                [ncomps, npy, npx]
            };
            (0..n0).flat_map(move |i| {
                (0..n1).flat_map(move |j| {
                    (0..n2).map(move |k| if rpcl { (k, r, j, i) } else { (i, r, k, j) })
                })
            })
        }));
    }
    // The reference-grid shifts of each resolution's precinct origins.
    let shifts: Vec<(u32, u32)> = (0..=levels)
        .map(|r| {
            let (ppx, ppy) = exp(r);
            let scale = |pp: u8| (u32::from(pp) + u32::from(levels - r)).min(63);
            (scale(ppx), scale(ppy))
        })
        .collect();
    let grids: Vec<(usize, usize)> = (0..=levels).map(&grid).collect();
    let pcrl = progression == 3;
    // PCRL: position, component, resolution. CPRL: component, position, resolution.
    let key = move |(c, r, px, py): (usize, u8, usize, usize)| {
        let (sx, sy) = shifts[usize::from(r)];
        let (oy, ox) = ((py as u64) << sy, (px as u64) << sx);
        let (c, r) = (c as u64, u64::from(r));
        if pcrl { (oy, ox, c, r) } else { (c, oy, ox, r) }
    };
    let mut pending: BinaryHeap<_> = (0..ncomps)
        .flat_map(|c| (0..=levels).map(move |r| (c, r, 0, 0)))
        .filter(|&(_, r, _, _)| grids[usize::from(r)].0 > 0 && grids[usize::from(r)].1 > 0)
        .map(|packet| Reverse((key(packet), packet)))
        .collect();
    Box::new(core::iter::from_fn(move || {
        let Reverse((_, packet)) = pending.pop()?;
        let (c, r, px, py) = packet;
        let (npx, npy) = grids[usize::from(r)];
        let next = if px + 1 < npx {
            (c, r, px + 1, py)
        } else {
            (c, r, 0, py + 1)
        };
        if next.3 < npy {
            pending.push(Reverse((key(next), next)));
        }
        Some(packet)
    }))
}

/// Effective code-block size within a resolution: the nominal size, capped
/// at the precinct size in band coordinates (T.800 §B.7), which above
/// resolution 0 is half the precinct size the resolution is partitioned by.
/// A maximal precinct therefore leaves the nominal size, and a precinct
/// smaller than the block shrinks the block to fit it.
///
/// `(ppx, ppy)` are the precinct exponents in resolution coordinates and
/// must be at least 1 when `res > 0`. `Cod::parse` guarantees that for the
/// reader and `ndic_core::precinct_exponents` for the writer.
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
    use super::*;

    #[test]
    fn bands_tile_the_plane() {
        // 65 x 33 with 2 levels: LL 17x9 | r1: HL 16x9, LH 17x8, HH 16x8 |
        // r2: HL 32x17, LH 33x16, HH 32x16.
        let ll = bands_of_resolution(65, 33, 2, 0);
        assert_eq!((ll[0].w, ll[0].h), (17, 9));
        let r1 = bands_of_resolution(65, 33, 2, 1);
        assert_eq!((r1[0].w, r1[0].h), (16, 9));
        assert_eq!((r1[0].x0, r1[0].y0), (17, 0));
        assert_eq!((r1[1].w, r1[1].h), (17, 8));
        assert_eq!((r1[2].w, r1[2].h), (16, 8));
        let r2 = bands_of_resolution(65, 33, 2, 2);
        assert_eq!((r2[0].w, r2[0].h), (32, 17));
        assert_eq!((r2[1].w, r2[1].h), (33, 16));
        assert_eq!((r2[2].w, r2[2].h), (32, 16));
    }

    #[test]
    fn degenerate_bands_have_zero_blocks() {
        // A 1-wide plane has empty HL/HH bands.
        let r1 = bands_of_resolution(1, 8, 1, 1);
        assert_eq!(r1[0].grid(64, 64), (0, 0));
        assert_eq!(r1[1].grid(64, 64), (1, 1));
    }

    #[test]
    fn position_major_orders_follow_the_reference_grid() {
        // Two levels with maximal precincts, where resolution 2 splits into three precincts and
        // resolution 1 into two. On the reference grid resolution 2's precincts start at 0,
        // 2^15 and 2^16, resolution 1's at 0 and 2^16, and resolution 0's at 0.
        let grid = |r: u8| [(1, 1), (2, 1), (3, 1)][usize::from(r)];
        let exp = |_| (15, 15);
        assert_eq!(
            packet_sequence(3, 1, 2, grid, exp),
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
        let pcrl = packet_sequence(3, 2, 2, grid, exp);
        assert_eq!(
            pcrl[..4],
            [(0, 0, 0, 0), (0, 1, 0, 0), (0, 2, 0, 0), (1, 0, 0, 0)]
        );
        // CPRL finishes a component's positions before the next component.
        let cprl = packet_sequence(4, 2, 2, grid, exp);
        assert_eq!(cprl[..6], packet_sequence(3, 1, 2, grid, exp)[..]);
        assert!(cprl[6..].iter().all(|p| p.0 == 1));
        // RPCL runs each resolution's precincts in raster order.
        assert_eq!(
            packet_sequence(2, 1, 2, grid, exp),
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
    fn position_major_orders_with_per_resolution_precincts() {
        // A 16 x 8 plane with two levels and precincts of 4 x 4, 4 x 4 and 8 x 8. Resolutions
        // are 4 x 2, 8 x 4 and 16 x 8, so the grids are 1 x 1, 2 x 1 and 2 x 1. A precinct's
        // origin on the reference grid is its index scaled by `2^(PP + levels - r)`:
        //   r0 (0,0) -> x 0
        //   r1 (0,0) -> x 0     r1 (1,0) -> x 1 * 2^(2 + 1) = 8
        //   r2 (0,0) -> x 0     r2 (1,0) -> x 1 * 2^(3 + 0) = 8
        let grid = |r: u8| {
            let (ppx, ppy) = [(2, 2), (2, 2), (3, 3)][usize::from(r)];
            precinct_grid(16, 8, 2, r, ppx, ppy)
        };
        let exp = |r: u8| [(2, 2), (2, 2), (3, 3)][usize::from(r)];
        assert_eq!([grid(0), grid(1), grid(2)], [(1, 1), (2, 1), (2, 1)]);

        // PCRL: position, then component, then resolution.
        assert_eq!(
            packet_sequence(3, 2, 2, grid, exp),
            [
                (0, 0, 0, 0),
                (0, 1, 0, 0),
                (0, 2, 0, 0),
                (1, 0, 0, 0),
                (1, 1, 0, 0),
                (1, 2, 0, 0),
                (0, 1, 1, 0),
                (0, 2, 1, 0),
                (1, 1, 1, 0),
                (1, 2, 1, 0),
            ]
        );
        // CPRL: component, then position, then resolution.
        assert_eq!(
            packet_sequence(4, 2, 2, grid, exp),
            [
                (0, 0, 0, 0),
                (0, 1, 0, 0),
                (0, 2, 0, 0),
                (0, 1, 1, 0),
                (0, 2, 1, 0),
                (1, 0, 0, 0),
                (1, 1, 0, 0),
                (1, 2, 0, 0),
                (1, 1, 1, 0),
                (1, 2, 1, 0),
            ]
        );

        // Rows come before columns. A 4 x 8 plane, one level, 2 x 2 precincts at resolution 0
        // (2 x 4, a 1 x 2 grid) and 4 x 4 at resolution 1 (4 x 8, a 1 x 2 grid). Origins:
        //   r0 (0,0) -> y 0     r0 (0,1) -> y 1 * 2^(1 + 1) = 4
        //   r1 (0,0) -> y 0     r1 (0,1) -> y 1 * 2^(2 + 0) = 4
        let grid = |r: u8| precinct_grid(4, 8, 1, r, 1 + r, 1 + r);
        let exp = |r: u8| (1 + r, 1 + r);
        assert_eq!(
            packet_sequence(3, 1, 1, grid, exp),
            [(0, 0, 0, 0), (0, 1, 0, 0), (0, 0, 0, 1), (0, 1, 0, 1)]
        );
        // A resolution whose precincts are finer on the reference grid interleaves with a
        // coarser one. 8 x 1, one level: resolution 0 is 4 wide with 1-wide precincts (origins
        // 0, 2, 4, 6) and resolution 1 is 8 wide with 4-wide precincts (origins 0, 4).
        let grid = |r: u8| precinct_grid(8, 1, 1, r, 2 * r, 2 * r);
        let exp = |r: u8| (2 * r, 2 * r);
        assert_eq!(
            packet_sequence(3, 1, 1, grid, exp),
            [
                (0, 0, 0, 0),
                (0, 1, 0, 0),
                (0, 0, 1, 0),
                (0, 0, 2, 0),
                (0, 1, 1, 0),
                (0, 0, 3, 0),
            ]
        );
    }

    /// The order as T.800 §B.12 states it, collected and sorted: what [`packet_visits`]
    /// generates lazily must equal it packet for packet.
    fn sorted_sequence(
        progression: u8,
        ncomps: usize,
        levels: u8,
        grid: impl Fn(u8) -> (usize, usize),
        exp: impl Fn(u8) -> (u8, u8),
    ) -> Vec<(usize, u8, usize, usize)> {
        let mut order = Vec::new();
        for r in 0..=levels {
            let (npx, npy) = grid(r);
            for c in 0..ncomps {
                for py in 0..npy {
                    for px in 0..npx {
                        order.push((c, r, px, py));
                    }
                }
            }
        }
        let origin = |r: u8, px: usize, py: usize| {
            let (ppx, ppy) = exp(r);
            let scale = |pp: u8| u32::from(pp) + u32::from(levels - r);
            ((py as u64) << scale(ppy), (px as u64) << scale(ppx))
        };
        match progression {
            2 => order.sort_by_key(|&(c, r, px, py)| (r, py, px, c)),
            3 => order.sort_by_key(|&(c, r, px, py)| (origin(r, px, py), c, r)),
            4 => order.sort_by_key(|&(c, r, px, py)| (c, origin(r, px, py), r)),
            _ => {}
        }
        order
    }

    #[test]
    fn lazy_visits_equal_the_sorted_order() {
        let lists: [&[(u8, u8)]; 5] = [
            &[(15, 15)],
            &[(1, 1), (1, 1), (2, 2), (3, 3)],
            &[(2, 2), (2, 3), (3, 2), (1, 4)],
            &[(0, 0), (1, 1), (1, 1), (1, 1)],
            &[(4, 4), (3, 3), (2, 2), (1, 1)],
        ];
        for (width, height) in [(1, 1), (7, 3), (29, 19), (64, 64), (100, 37), (3, 90)] {
            for levels in 0..=3u8 {
                for list in lists {
                    let exp = |r: u8| list[usize::from(r).min(list.len() - 1)];
                    let grid = |r: u8| {
                        let (ppx, ppy) = exp(r);
                        precinct_grid(width, height, levels, r, ppx, ppy)
                    };
                    for progression in 0..=4 {
                        for ncomps in [1, 3] {
                            let want = sorted_sequence(progression, ncomps, levels, grid, exp);
                            assert_eq!(
                                packet_visits(progression, ncomps, levels, grid, exp)
                                    .collect::<Vec<_>>(),
                                want,
                                "{width}x{height} L{levels} {list:?} prog {progression} \
                                 c{ncomps}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn precinct_smaller_than_the_block_shrinks_the_block() {
        // Resolution 0: the precinct caps the block directly.
        assert_eq!(effective_cb(64, 64, 3, 5, 0), (8, 32));
        // Above it the subband precinct is half the resolution's.
        assert_eq!(effective_cb(64, 64, 3, 5, 1), (4, 16));
        assert_eq!(effective_cb(64, 64, 1, 1, 2), (1, 1));
        // A precinct of at least twice the block leaves it alone.
        assert_eq!(effective_cb(64, 32, 7, 6, 1), (64, 32));
        assert_eq!(effective_cb(64, 64, 15, 15, 3), (64, 64));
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
        };
        assert_eq!(b.grid(64, 64), (2, 2));
        let r = b.block_rect(1, 1, 64, 64);
        assert_eq!((r.w, r.h), (36, 6));
    }
}
