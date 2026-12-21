# tiny-chunk-32x32-precincts.ndht

A committed `htj2k` chunk-container micro-fixture whose one plane is coded
with explicit precincts (the codec's `precincts` member). Regenerating it must
be byte-identical (`precinct_chunk_fixture_is_byte_stable` in
`crates/ndic-zarr/tests/htj2k_zarrs.rs`, plus the Python and TypeScript
binding tests). A binding that dropped the member on its way to the encoder
would still round-trip its own chunks; it would not reproduce this file.

## Content

- Chunk shape `(32, 32)`, dtype `uint16`: one plane.
- Sample `i` holds `(i * 7) mod 4096`. HT coding shrinks the plane, so it is a
  codestream and the chunk is version 1.
- Codec configuration: `xy_levels: 2`, `precincts: [[8, 8], [16, 16]]`,
  `reversible: true`, `progression: "RPCL"`, `index: true` (the last three are
  defaults).
- 551 bytes total. The same plane without `precincts` is 530 bytes.

## Byte regions

| Range | Content |
| --- | --- |
| 0..4 | magic `"ndht"` |
| 4 | version `1` |
| 5 | flags `0x01` (coefficient-plane index present) |
| 6 | `xy_levels` = 2 |
| 7 | ndim = 2 |
| 8..16 | dims, u32 LE each: 32, 32 |
| 16..40 | coefficient-plane index: 1 entry × 24 bytes |
| 40..551 | plane 0, an RPCL `.j2c` codestream |

| Plane | Offset | Len | Prefix (R0, R0..1, R0..2) |
| --- | --- | --- | --- |
| 0 | 40 | 511 | 268, 371, 509 |

## Precincts

The plane's `COD` payload is `01 02 0001 00 02 04 04 40 01 33 44 44`. `Scod`
is `0x01`, so three precinct bytes follow the ten fixed ones, one per
resolution, coarsest first, with `PPx` in the low nibble and `PPy` in the
high:

| Resolution | Size in samples | `precincts` entry | `COD` byte | Precinct | Grid | Packets |
| --- | --- | --- | --- | --- | --- | --- |
| 0 | 8 × 8 | 0, `[8, 8]` | `0x33` | 8 × 8 | 1 × 1 | 1 |
| 1 | 16 × 16 | 1, `[16, 16]` | `0x44` | 16 × 16 | 1 × 1 | 1 |
| 2 | 32 × 32 | 1 again, the last entry repeated | `0x44` | 16 × 16 | 2 × 2 | 4 |

The six packets, in RPCL order, with the lengths `PLT` lists. Offsets are from
the plane's first byte, and the first packet follows `SOD` at 156:

| Packet | Resolution | Precinct `(px, py)` | Offset | Len |
| --- | --- | --- | --- | --- |
| 0 | 0 | (0, 0) | 156 | 112 |
| 1 | 1 | (0, 0) | 268 | 103 |
| 2 | 2 | (0, 0) | 371 | 1 |
| 3 | 2 | (1, 0) | 372 | 14 |
| 4 | 2 | (0, 1) | 386 | 69 |
| 5 | 2 | (1, 1) | 455 | 54 |

Packet 2 is an empty packet, a single zero byte: the plane is a linear ramp
over its top-left quarter, so that precinct's detail coefficients are all
zero. The two-byte `EOC` at 509 ends the plane.
