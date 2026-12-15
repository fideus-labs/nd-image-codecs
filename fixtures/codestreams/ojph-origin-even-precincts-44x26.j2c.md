# ojph-origin-even-precincts-44x26.j2c

A single-tile HTJ2K codestream at an even origin that is not a power of two,
with explicit precincts and small code-blocks, written by OpenJPH. CI decodes
it for [issue 36](https://github.com/fideus-labs/nd-image-codecs/issues/36)
(`crates/ndic-codestream/tests/fixtures.rs`).

- **Image**: 44x26, one unsigned 8-bit component, sample `(x, y)` =
  `(7x + 13y + (xy mod 31)) mod 256`, `(x, y)` counted from the image's first
  sample.
- **Origin**: `XOsiz = 38`, `YOsiz = 26`. The tile grid starts at (0, 0) with
  one 120x78 tile.
- **Coding**: 3 decomposition levels (5/3 reversible), HT block coder, 8x4
  nominal code-blocks, RPCL, one layer, precincts of 8x8 at resolution 0 and
  16x16 above, no `TLM`/`PLT`.
- **Produced by**: OpenJPH 0.33.0, commit `27f647d`:

  ```bash
  ojph_compress -i image.pgm -o ojph-origin-even-precincts-44x26.j2c \
    -reversible true -num_decomps 3 -image_offset '{38,26}' \
    -block_size '{8,4}' -precincts '{8,8},{16,16}'
  ```

## What it exercises

The origin is even at full resolution and odd one level down (`38 / 2 = 19`,
`26 / 2 = 13`), so the parity of the first sample changes from level to level.
The precincts and the code-blocks are cells of partitions anchored at
coordinate 0, not at the image's first sample. The first row and column of
cells are therefore partial, and the image lies past the first precinct, so
the first cell a resolution touches is not cell 0 at the two upper
resolutions:

| Resolution | Region on its grid | Size | Precinct cells (x by y) | Packets |
| --- | --- | --- | --- | --- |
| 3 | `[38, 82) x [26, 52)` | 44x26 | 2 to 5 by 1 to 3 | 12 |
| 2 | `[19, 41) x [13, 26)` | 22x13 | 1 to 2 by 0 to 1 | 4 |
| 1 | `[10, 21) x [7, 13)` | 11x6 | 0 to 1 by 0 | 2 |
| 0 | `[5, 11) x [4, 7)` | 6x3 | 0 to 1 by 0 | 2 |

The sizes are those `ojph_expand -skip_res` writes. A reader that numbers a
resolution's precincts from its first sample instead of from coordinate 0
gives every code-block of resolutions 2 and 3 to the wrong precinct.

## Byte regions

| Bytes | Segment | Notes |
| --- | --- | --- |
| 0..2 | `SOC` | |
| 2..45 | `SIZ` | `Rsiz 0x4000`, `Xsiz 82`, `Ysiz 52`, `XOsiz 38`, `YOsiz 26`, `XTsiz 120`, `YTsiz 78`, `XTOsiz 0`, `YTOsiz 0`, 1 component `Ssiz 0x07` |
| 45..55 | `CAP` | `Pcap` bit 15, `Ccap15 0x0002` |
| 55..73 | `COD` | `Scod 0x01` (explicit precincts), RPCL, 1 layer, 3 levels, 8x4 blocks, `cbstyle 0x40` (HT), 5/3, precinct bytes `0x33 0x44 0x44 0x44` |
| 73..88 | `QCD` | `Sqcd 0x20` (1 guard bit, reversible), 10 subband exponents |
| 88..113 | `COM` | `OpenJPH Ver 0.33.0.` |
| 113..125 | `SOT` | `Isot 0`, `Psot 1473`, `TPsot 0`, `TNsot 1` |
| 125..127 | `SOD` | |
| 127..1586 | packet bodies | 20 packets, r0 to r3, each resolution's precincts in raster order |
| 1586..1588 | `EOC` | |
