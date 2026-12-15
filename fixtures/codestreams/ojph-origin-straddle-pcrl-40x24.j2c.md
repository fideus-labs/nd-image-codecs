# ojph-origin-straddle-pcrl-40x24.j2c

A single-tile HTJ2K codestream whose image straddles a multiple of 2^15 in
both axes, in a position-major progression, written by OpenJPH. CI decodes it
for [issue 36](https://github.com/fideus-labs/nd-image-codecs/issues/36)
(`crates/ndic-codestream/tests/fixtures.rs`).

- **Image**: 40x24, one unsigned 8-bit component, sample `(x, y)` =
  `(7x + 13y + (xy mod 31)) mod 256`, `(x, y)` counted from the image's first
  sample.
- **Origin**: `XOsiz = 32760`, `YOsiz = 32765`. The tile grid starts at (0, 0)
  with one 65560x65554 tile.
- **Coding**: 2 decomposition levels (5/3 reversible), HT block coder, 64x64
  nominal code-blocks, PCRL, one layer, maximal precincts, no `TLM`/`PLT`.
- **Produced by**: OpenJPH 0.33.0, commit `27f647d`:

  ```bash
  ojph_compress -i image.pgm -o ojph-origin-straddle-pcrl-40x24.j2c \
    -reversible true -num_decomps 2 -image_offset '{32760,32765}' -prog_order PCRL
  ```

## What it exercises

A maximal precinct is 2^15 samples of its resolution, anchored at coordinate
0. An image this small at the origin has one precinct per resolution. Here the
top resolution, `[32760, 32800) x [32765, 32789)`, crosses 32768 in both axes
and splits into four precincts, and a 64x64 code-block grid anchored at 0
splits each of its bands into four blocks. The two lower resolutions,
`[16380, 16400) x [16383, 16395)` and `[8190, 8200) x [8192, 8198)`, have one
precinct each. PCRL visits a precinct where it starts on the reference grid,
or at the image origin when it starts before it: the first precincts of all
three resolutions are visited there, then the other three of the top
resolution.

## Byte regions

| Bytes | Segment | Notes |
| --- | --- | --- |
| 0..2 | `SOC` | |
| 2..45 | `SIZ` | `Rsiz 0x4000`, `Xsiz 32800`, `Ysiz 32789`, `XOsiz 32760`, `YOsiz 32765`, `XTsiz 65560`, `YTsiz 65554`, `XTOsiz 0`, `YTOsiz 0`, 1 component `Ssiz 0x07` |
| 45..55 | `CAP` | `Pcap` bit 15, `Ccap15 0x0002` |
| 55..69 | `COD` | PCRL, 1 layer, 2 levels, 64x64 blocks, `cbstyle 0x40` (HT), 5/3 |
| 69..81 | `QCD` | `Sqcd 0x20` (1 guard bit, reversible), 7 subband exponents |
| 81..106 | `COM` | `OpenJPH Ver 0.33.0.` |
| 106..118 | `SOT` | `Isot 0`, `Psot 990`, `TPsot 0`, `TNsot 1` |
| 118..120 | `SOD` | |
| 120..1096 | packet bodies | 6 packets: r0, r1 and the first precinct of r2, then r2's other three |
| 1096..1098 | `EOC` | |
