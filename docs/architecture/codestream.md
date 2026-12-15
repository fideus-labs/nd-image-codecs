---
title: Codestream Syntax
description: How the htj2k codec reads and writes raw JPEG 2000 codestreams and JPH boxes, following ITU-T T.800 Annex A with the Part 15 additions of T.814 — and never a Part 2 MCT marker.
---

**Crate:** [`ndic-codestream`](https://github.com/fideus-labs/nd-image-codecs/tree/main/crates/ndic-codestream)

The `htj2k` codec reads and writes raw JPEG 2000 codestreams (`.j2c`) and the
JPH box format (`.jph`, the Part 15 analogue of `.jp2`) for each trailing 2D
plane. The syntax layer follows [ITU-T T.800](https://www.itu.int/rec/T-REC-T.800)
Annex A with Part 15 additions from [T.814](https://www.itu.int/rec/T-REC-T.814).

**No JPEG 2000 Part 2 (MCT) markers are ever emitted or parsed.** Cross-axis
decorrelation lives entirely in the `nd_lift` codec upstream (see
[the cross-axis transform](./nd-transform.md)), so every codestream this crate produces
is pure Part 1 + Part 15.

## Anatomy

```text
SOC ─ SIZ ─ COD ─ [COC…] ─ QCD ─ [QCC…] ─ CAP ─ [COM] ─ TLM
 └ main header                                          │
SOT ─ [PLT…] ─ SOD ─ packet packet packet …            ◄┘
EOC
```

A **packet** is the atomic unit of the body: the code-block contributions for
one (resolution, precinct, layer, component). The progression order dictates
packet interleaving; the codec defaults to **RPCL** so all packets of resolution
0 precede resolution 1, and so on (see [byte-range access](./range-access.md)).

## Markers emitted

| Marker | Code | Purpose | Notes |
| --- | --- | --- | --- |
| `SOC` | FF4F | Start of codestream | |
| `SIZ` | FF51 | Image/tile grid, components, `Ssiz` dtypes | 2D plane geometry |
| `COD` | FF52 | Coding style: progression, layers, code-block size/style, wavelet | `SPcod` block-coder field selects HT |
| `COC` | FF53 | Per-component coding overrides | |
| `QCD`/`QCC` | FF5C/5D | Quantization (9/7) / ranging (5/3) | |
| `CAP` | FF50 | Extended capabilities: `Pcap` bit 15 for Part 15; `Ccap15` carries `MAGB`, HTONLY/HTDECLARED, MIXED | **Mandatory** for HT codestreams ([T.814](https://www.itu.int/rec/T-REC-T.814)) |
| `COM` | FF64 | Comment: writer name/version | |
| `TLM` | FF55 | Tile-part lengths in the **main header** | Always emitted (`emit_tlm_plt`) |
| `SOT`/`SOD` | FF90/93 | Tile-part header bounds | |
| `PLT` | FF58 | Packet lengths in the **tile-part header** | Always emitted |
| `EOC` | FFD9 | End of codestream | |

`TLM` + `PLT` are what turn a codestream into a *random-access file*: together
they give the byte offset of every packet without decoding anything (see
[byte-range access](./range-access.md)). We make them the default rather than an
option.

## HT signaling specifics

- `CAP`'s `Pcap` sets bit 15 (Part 15 capability); `Ccap15` declares whether
  *all* blocks are HT (`HTONLY`) or mixed, whether HT Sets can carry multiple
  refinements, and `MAGB` — the magnitude-bit bound the decoder uses to size its
  datapaths.
- `COD`/`COC` `SPcod` selects the block-coder per tile-component: J2K-1, HT, or
  MIXED — the mechanism that keeps HTJ2K a strict syntactic superset of Part 1
  ([HTJ2K white paper](https://ds.jpeg.org/whitepapers/jpeg-htj2k-whitepaper.pdf)).

## Coefficient-plane index

Because a chunk holds many trailing 2D planes (one per z, and per grouped t),
the `htj2k` codec writes an outer **coefficient-plane index**: a small table of
the byte range of each plane's codestream within the chunk. This is what lets
`RangeIndex::plane(z)` locate a single plane, and what a 3D-thumbnail plan walks
to gather each group's low-pass plane (see
[byte-range access](./range-access.md)).

A plane that HT coding would not shrink, such as noise, is kept as a **stored
plane** of raw little-endian samples, and the chunk declares container
version 2. Its thumbnails are synthesized with the forward 5/3 transform, so
they match what its codestream would have decoded.

## Decoding scope and the canvas origin

JPEG 2000 places an image on a **reference grid**. `SIZ` gives the image area
as `[XOsiz, Xsiz) x [YOsiz, Ysiz)`, and the first sample need not be at
(0, 0). The reader decodes an image wherever it starts, bit-exactly as OpenJPH
does:

| `SIZ` | Reader |
| --- | --- |
| One tile, image origin anywhere | Decoded |
| One tile, tile-grid origin anywhere `SIZ` allows (`XTOsiz <= XOsiz`, `YTOsiz <= YOsiz`) | Decoded. With one tile, the tile-grid origin and the tile size enter no formula |
| Several tiles | `Error::Unsupported` ([issue 37](https://github.com/fideus-labs/nd-image-codecs/issues/37)) |
| Tile-grid origin past the image origin | `Error::Codestream`: not a valid `SIZ` |

An origin is not a translation of the samples. It changes the coefficients
themselves, because everything below the image is defined by absolute
coordinates on the grid (T.800 Annex B):

- Resolution `r` of `N` levels is `[ceil(x0 / 2^(N-r)), ceil(x1 / 2^(N-r)))`,
  which is not the image width halved `N - r` times. A 1x21 image at (5, 0)
  with two levels has resolutions of 0x6 and 0x11 samples: a resolution **can
  be empty**, and decoding it returns planes of no sample.
- A low-pass sample is one at an **even coordinate**, so the low band of
  `[a, b)` is `[ceil(a / 2), ceil(b / 2))` and the high band
  `[floor(a / 2), floor(b / 2))`. A region that starts at an odd coordinate
  starts with a high-pass sample (see
  [the in-plane wavelet](./wavelet-transform.md)).
- Code-blocks and precincts are cells of partitions **anchored at coordinate
  0** of the band and of the resolution, not at their first sample. The first
  row and column of cells are partial, a precinct can hold no code-block of a
  band, and the first precinct a resolution touches need not be precinct 0.
- The position-major orders, PCRL and CPRL, visit a precinct at its corner on
  the reference grid, clamped to the image origin.

[`geometry.rs`](https://github.com/fideus-labs/nd-image-codecs/blob/main/crates/ndic-codestream/src/geometry.rs)
holds these rules as functions of a `Canvas`, the image area on the reference
grid, and both the reader and the writer take every extent from it. The
writer always emits an image at the origin, with the tile grid at (0, 0) too.

`Decoded::width` and `Decoded::height` are the size of the image, `Xsiz - XOsiz`
by `Ysiz - YOsiz` at full resolution. The origin is `Codestream::canvas()`.

What the reader refuses, each with `Error::Unsupported`: several tiles,
component subsampling, the legacy J2K-1 block coder, irreversible (9/7)
streams, more than one quality layer, and PCRL or CPRL with explicit precinct
sizes.

## Reader design

The reader is a pull parser over any `Read + Seek` (or async range-fetch)
source:

1. Parse main header markers into typed structs (`Siz`, `Cod`, `Cap`…).
2. Build the packet index from `TLM`/`PLT` when present; otherwise fall back to
   sequential packet-header walking.
3. Decode only requested (resolution, component, precinct) subsets — partial
   decode is the *primary* path, full decode the special case.

Malformed input never panics: every parse error surfaces as
`Error::Codestream { offset, message }`, and fuzzing (OSS-Fuzz style, mirroring
[OpenJPH's harness](https://github.com/aous72/OpenJPH/tree/master/fuzzing)) runs
the reader against corpus mutations in CI.
