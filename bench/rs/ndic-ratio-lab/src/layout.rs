//! Byte layouts of a word stream before the LZ backend, and the Hilbert
//! reorder of residual slices.

use crate::Shape;

/// Chunk-wide bit planes, most significant plane first: plane `k` holds bit
/// `31 − k` of every word, eight words per byte (`compressed-image`'s
/// `bitshuffle`, which beat blosc's per-block planes after a sign fold).
#[must_use]
pub fn bitshuffle(v: &[u32]) -> Vec<u8> {
    let n = v.len();
    let pb = n.div_ceil(8);
    let mut out = vec![0u8; 32 * pb];
    for (j, group) in v.chunks(8).enumerate() {
        for bit in 0..32u32 {
            let mut byte = 0u8;
            for (t, &w) in group.iter().enumerate() {
                byte |= (((w >> bit) & 1) as u8) << t;
            }
            out[(31 - bit as usize) * pb + j] = byte;
        }
    }
    out
}

/// Inverse of [`bitshuffle`] for `n` words.
#[must_use]
pub fn unbitshuffle(b: &[u8], n: usize) -> Vec<u32> {
    let pb = n.div_ceil(8);
    let mut out = vec![0u32; n];
    for (j, group) in out.chunks_mut(8).enumerate() {
        for bit in 0..32u32 {
            let byte = b[(31 - bit as usize) * pb + j];
            for (t, w) in group.iter_mut().enumerate() {
                *w |= u32::from((byte >> t) & 1) << bit;
            }
        }
    }
    out
}

/// Byte shuffle: four byte streams, least significant first (blosc
/// `shuffle`).
#[must_use]
pub fn shuffle(v: &[u32]) -> Vec<u8> {
    let n = v.len();
    let mut out = vec![0u8; 4 * n];
    for (i, &w) in v.iter().enumerate() {
        let b = w.to_le_bytes();
        for k in 0..4 {
            out[k * n + i] = b[k];
        }
    }
    out
}

/// Inverse of [`shuffle`].
#[must_use]
pub fn unshuffle(b: &[u8], n: usize) -> Vec<u32> {
    (0..n)
        .map(|i| u32::from_le_bytes([b[i], b[n + i], b[2 * n + i], b[3 * n + i]]))
        .collect()
}

/// [`shuffle`] followed by a byte delta within each stream (blosc2
/// `bytedelta`).
#[must_use]
pub fn shuffle_bytedelta(v: &[u32]) -> Vec<u8> {
    let n = v.len();
    let mut out = shuffle(v);
    for lane in out.chunks_mut(n.max(1)) {
        let mut prev = 0u8;
        for b in lane.iter_mut() {
            let cur = *b;
            *b = cur.wrapping_sub(prev);
            prev = cur;
        }
    }
    out
}

/// Inverse of [`shuffle_bytedelta`].
#[must_use]
pub fn unshuffle_bytedelta(b: &[u8], n: usize) -> Vec<u32> {
    let mut b = b.to_vec();
    for lane in b.chunks_mut(n.max(1)) {
        let mut acc = 0u8;
        for x in lane.iter_mut() {
            acc = acc.wrapping_add(*x);
            *x = acc;
        }
    }
    unshuffle(&b, n)
}

fn hilbert_d2xy(n: usize, d: usize) -> (usize, usize) {
    let (mut x, mut y, mut t) = (0usize, 0usize, d);
    let mut s = 1;
    while s < n {
        let rx = 1 & (t / 2);
        let ry = 1 & (t ^ rx);
        if ry == 0 {
            if rx == 1 {
                x = s - 1 - x;
                y = s - 1 - y;
            }
            std::mem::swap(&mut x, &mut y);
        }
        x += s * rx;
        y += s * ry;
        t /= 4;
        s *= 2;
    }
    (x, y)
}

/// The Hilbert visiting order of one `ny × nx` slice: bands of `tile` rows,
/// a Hilbert curve inside each full `tile × tile` tile, the remainder (the
/// right-edge partial tile, the bottom partial band) in raster order.
/// `perm[j]` is the slice index visited `j`-th.
#[must_use]
pub fn hilbert_perm(ny: usize, nx: usize, tile: usize) -> Vec<u32> {
    let mut perm = Vec::with_capacity(ny * nx);
    let mut y0 = 0;
    while y0 < ny {
        if y0 + tile <= ny {
            let mut x0 = 0;
            while x0 + tile <= nx {
                for d in 0..tile * tile {
                    let (hx, hy) = hilbert_d2xy(tile, d);
                    perm.push(((y0 + hy) * nx + x0 + hx) as u32);
                }
                x0 += tile;
            }
            for y in y0..y0 + tile {
                for x in x0..nx {
                    perm.push((y * nx + x) as u32);
                }
            }
            y0 += tile;
        } else {
            for y in y0..ny {
                for x in 0..nx {
                    perm.push((y * nx + x) as u32);
                }
            }
            y0 = ny;
        }
    }
    perm
}

/// Reorders every slice of `v` along the Hilbert order.
#[must_use]
pub fn hilbert(v: &[u32], s: &Shape) -> Vec<u32> {
    let perm = hilbert_perm(s.ny, s.nx, 64);
    let mut out = Vec::with_capacity(v.len());
    for slice in v.chunks(s.sz()) {
        out.extend(perm.iter().map(|&p| slice[p as usize]));
    }
    out
}

/// Inverse of [`hilbert`].
#[must_use]
pub fn unhilbert(v: &[u32], s: &Shape) -> Vec<u32> {
    let perm = hilbert_perm(s.ny, s.nx, 64);
    let mut out = vec![0u32; v.len()];
    for (dst, src) in out.chunks_mut(s.sz()).zip(v.chunks(s.sz())) {
        for (j, &p) in perm.iter().enumerate() {
            dst[p as usize] = src[j];
        }
    }
    out
}

/// Puts `z` innermost: `[z, y, x]` becomes `[y, x, z]`, as a Zarr
/// `transpose` codec with order `[1, 2, 0]` would before a 1D coder.
#[must_use]
pub fn zinner(v: &[u32], s: &Shape) -> Vec<u32> {
    let mut out = vec![0u32; v.len()];
    for (z, slice) in v.chunks(s.sz()).enumerate() {
        for (j, &w) in slice.iter().enumerate() {
            out[j * s.nz + z] = w;
        }
    }
    out
}

/// Inverse of [`zinner`].
#[must_use]
pub fn unzinner(v: &[u32], s: &Shape) -> Vec<u32> {
    let mut out = vec![0u32; v.len()];
    for (z, slice) in out.chunks_mut(s.sz()).enumerate() {
        for (j, w) in slice.iter_mut().enumerate() {
            *w = v[j * s.nz + z];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zinner_round_trips() {
        let s = Shape::new(3, 4, 5);
        let v: Vec<u32> = (0..s.len() as u32).collect();
        let t = zinner(&v, &s);
        // z is now the fastest axis: (y=0, x=0) for z = 0, 1, 2.
        assert_eq!(&t[..3], &[0, 20, 40]);
        assert_eq!(unzinner(&t, &s), v);
    }

    #[test]
    fn layouts_round_trip_odd_lengths() {
        for n in [0usize, 1, 7, 8, 9, 1000, 1003] {
            let v: Vec<u32> = (0..n as u32).map(|i| i.wrapping_mul(2_654_435_761)).collect();
            assert_eq!(unbitshuffle(&bitshuffle(&v), n), v);
            assert_eq!(unshuffle(&shuffle(&v), n), v);
            assert_eq!(unshuffle_bytedelta(&shuffle_bytedelta(&v), n), v);
        }
    }

    #[test]
    fn hilbert_is_a_permutation() {
        for (ny, nx) in [(64, 64), (130, 200), (10, 300), (256, 118)] {
            let mut p = hilbert_perm(ny, nx, 64);
            assert_eq!(p.len(), ny * nx);
            p.sort_unstable();
            assert!(p.iter().enumerate().all(|(i, &v)| v as usize == i));
        }
        let s = Shape::new(3, 130, 70);
        let v: Vec<u32> = (0..s.len() as u32).collect();
        assert_eq!(unhilbert(&hilbert(&v, &s), &s), v);
    }
}
