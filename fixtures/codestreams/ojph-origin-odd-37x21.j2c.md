# ojph-origin-odd-37x21.j2c

A single-tile HTJ2K codestream whose image does not start at the origin of the
reference grid, written by OpenJPH. It is what CI decodes for
[issue 36](https://github.com/fideus-labs/nd-image-codecs/issues/36), since CI
has no OpenJPH (`crates/ndic-codestream/tests/fixtures.rs`). Unlike the
`tiny-*` fixtures it is not re-encoded by the test: our writer encodes at the
origin only.

- **Image**: 37x21, one unsigned 8-bit component, sample `(x, y)` =
  `(7x + 13y + (xy mod 31)) mod 256`, `(x, y)` counted from the image's first
  sample.
- **Origin**: `XOsiz = 5`, `YOsiz = 3`, odd in both axes. The tile grid starts
  at (0, 0) with one 47x27 tile, OpenJPH's default.
- **Coding**: 3 decomposition levels (5/3 reversible), HT block coder, 64x64
  nominal code-blocks, RPCL, one layer, maximal precincts, no `TLM`/`PLT`.
- **Produced by**: OpenJPH 0.33.0, commit `27f647d`:

  ```bash
  ojph_compress -i image.pgm -o ojph-origin-odd-37x21.j2c -reversible true \
    -num_decomps 3 -image_offset '{5,3}'
  ```

## What it exercises

| Resolution | Region on its grid | Size | Same image at the origin |
| --- | --- | --- | --- |
| 3 | `[5, 42) x [3, 24)` | 37x21 | 37x21 |
| 2 | `[3, 21) x [2, 12)` | 18x10 | 19x11 |
| 1 | `[2, 11) x [1, 6)` | 9x5 | 10x6 |
| 0 | `[1, 6) x [1, 3)` | 5x2 | 5x3 |

Every level but the last starts on an odd coordinate in at least one axis, so
its first sample there is high-pass and the bands hold `floor(n / 2)` low and
`ceil(n / 2)` high samples. The test also rewrites the four tile-grid fields
of `SIZ` in memory to each of the 24 tile-grid origins `SIZ` allows
(`0..=5` by `0..=3`): OpenJPH writes exactly those bytes for `-tile_offset`,
and the image must not change.

## Byte regions

| Bytes | Segment | Notes |
| --- | --- | --- |
| 0..2 | `SOC` | |
| 2..45 | `SIZ` | `Rsiz 0x4000`, `Xsiz 42`, `Ysiz 24`, `XOsiz 5`, `YOsiz 3`, `XTsiz 47`, `YTsiz 27`, `XTOsiz 0`, `YTOsiz 0`, 1 component `Ssiz 0x07` |
| 45..55 | `CAP` | `Pcap` bit 15, `Ccap15 0x0002` |
| 55..69 | `COD` | RPCL, 1 layer, 3 levels, 64x64 blocks, `cbstyle 0x40` (HT), 5/3 |
| 69..84 | `QCD` | `Sqcd 0x20` (1 guard bit, reversible), 10 subband exponents |
| 84..109 | `COM` | `OpenJPH Ver 0.33.0.` |
| 109..121 | `SOT` | `Isot 0`, `Psot 765`, `TPsot 0`, `TNsot 1` |
| 121..123 | `SOD` | |
| 123..874 | packet bodies | r0 to r3, one precinct each |
| 874..876 | `EOC` | |
