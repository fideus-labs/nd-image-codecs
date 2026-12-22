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

A **precinct** is a rectangle of one resolution, and the code-blocks inside it
travel in one packet. By default a precinct is 32768 samples a side, so each
resolution no more than 32768 samples a side is a single precinct and a single
packet; a larger one is several. The `htj2k` codec's `precincts` member sets a
size per resolution, as `[width, height]` in samples, coarsest resolution
first. The writer then sets `Scod` bit 0 and writes one byte per resolution
after the wavelet field, `PPx` in the low nibble and `PPy` in the high one,
each the base-2 logarithm of a side: a 256×256 precinct is `0x88`. Above
resolution 0 a precinct covers half its size in each of the three subbands, and
a code-block is never larger than that, so a precinct smaller than twice the
code-block makes the blocks smaller. With RPCL, a resolution's packets follow
each other in raster order of their precincts. The measured cost and benefit
are in [byte-range
access](./range-access.md#precincts-measured-guidance-for-region-plans).

## Markers emitted

| Marker | Code | Purpose | Notes |
| --- | --- | --- | --- |
| `SOC` | FF4F | Start of codestream | |
| `SIZ` | FF51 | Image/tile grid, components, `Ssiz` dtypes | 2D plane geometry |
| `COD` | FF52 | Coding style: progression, layers, code-block size/style, wavelet, and precinct sizes when `Scod` bit 0 is set | `SPcod` block-coder field selects HT; precinct sizes come from the `precincts` member and are absent by default |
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
plane** of raw little-endian samples. So is a plane whose packet lengths the
`PLT` segments of an indexed codestream cannot hold, although its codestream
may be shorter. A stored plane is exact even when `reversible` is `false`, so
lossy coding is a compression setting and not a way to degrade or de-identify
image content. A chunk holding a stored plane declares container version 2. Its thumbnails are synthesized with the forward 5/3 transform, so
they match what its codestream would have decoded.

## Reader design

The reader is a pull parser over any `Read + Seek` (or async range-fetch)
source:

1. Parse main header markers into typed structs (`Siz`, `Cod`, `Cap`…).
2. Build the packet index from `TLM`/`PLT` when present; otherwise fall back to
   sequential packet-header walking.
3. Decode only requested (resolution, component, precinct) subsets — partial
   decode is the *primary* path, full decode the special case.

The 5/3 path never dequantizes, so it reads only the exponents that range each
subband from `QCD`. It accepts them listed per subband (style 0, what the writer
emits) or as one exponent for the LL band (style 1, scalar derived), from which
T.800 eq. E-5 derives the rest: `eps_b = eps_0 - N_L + n_b`, which falls by one
per finer level and does not depend on `N_L` once counted from the coarse end.
It ignores a style-1 mantissa and refuses style 2 (scalar expounded) as the 9/7
path's signaling.

Malformed input never panics: every parse error surfaces as
`Error::Codestream { offset, message }`, and fuzzing (OSS-Fuzz style, mirroring
[OpenJPH's harness](https://github.com/aous72/OpenJPH/tree/master/fuzzing)) runs
the reader against corpus mutations in CI.
