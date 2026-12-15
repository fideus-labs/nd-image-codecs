# ojph-origin-empty-resolution-1x21.j2c

A single-tile HTJ2K codestream whose two lower resolutions hold no sample,
written by OpenJPH. CI decodes it for
[issue 36](https://github.com/fideus-labs/nd-image-codecs/issues/36)
(`crates/ndic-codestream/tests/fixtures.rs`).

- **Image**: 1x21, one unsigned 8-bit component, sample `(0, y)` =
  `13y mod 256`.
- **Origin**: `XOsiz = 5`, `YOsiz = 0`. The tile grid starts at (0, 0) with
  one 11x21 tile.
- **Coding**: 2 decomposition levels (5/3 reversible), HT block coder, 64x64
  nominal code-blocks, RPCL, one layer, maximal precincts, no `TLM`/`PLT`.
- **Produced by**: OpenJPH 0.33.0, commit `27f647d`:

  ```bash
  ojph_compress -i image.pgm -o ojph-origin-empty-resolution-1x21.j2c \
    -reversible true -num_decomps 2 -image_offset '{5,0}'
  ```

## What it exercises

The image's only column is at x = 5. An odd coordinate is high-pass, so
nothing of the image is left one level down: resolution 1 is `[3, 3) x [0, 11)`
and resolution 0 is `[2, 2) x [0, 6)`. Neither has a precinct or a packet, and
both decode to an image of no sample, 0x11 and 0x6, as `ojph_expand -skip_res`
writes them. The whole image is in the two bands of resolution 2 that are
high-pass in x, and each of its rows is a one-sample line at an odd
coordinate, which the transform doubles and the inverse halves.

## Byte regions

| Bytes | Segment | Notes |
| --- | --- | --- |
| 0..2 | `SOC` | |
| 2..45 | `SIZ` | `Rsiz 0x4000`, `Xsiz 6`, `Ysiz 21`, `XOsiz 5`, `YOsiz 0`, `XTsiz 11`, `YTsiz 21`, `XTOsiz 0`, `YTOsiz 0`, 1 component `Ssiz 0x07` |
| 45..55 | `CAP` | `Pcap` bit 15, `Ccap15 0x0002` |
| 55..69 | `COD` | RPCL, 1 layer, 2 levels, 64x64 blocks, `cbstyle 0x40` (HT), 5/3 |
| 69..81 | `QCD` | `Sqcd 0x20` (1 guard bit, reversible), 7 subband exponents |
| 81..106 | `COM` | `OpenJPH Ver 0.33.0.` |
| 106..118 | `SOT` | `Isot 0`, `Psot 46`, `TPsot 0`, `TNsot 1` |
| 118..120 | `SOD` | |
| 120..152 | packet bodies | one packet, r2: the HL and HH bands |
| 152..154 | `EOC` | |
