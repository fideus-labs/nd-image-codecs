# ojph-3c-29x19-pcrl-precincts.j2c

A three-component HTJ2K codestream that OpenJPH, not this project, encoded with explicit
precinct sizes in `PCRL` order. It keeps a third-party check of the reader's position-major
packet order with precincts in every CI run: the OpenJPH interop tests
(`crates/ndic-codestream/tests/openjph_interop.rs`) skip where the OpenJPH tools are not built,
and CI does not build them. Decoded by `crates/ndic-codestream/tests/fixtures.rs`.

- **Image**: 29x19, three unsigned 8-bit components, sample `(c, x, y)` =
  `(x² + 7y + xy + 61c) mod 256`. Every resolution has partial precincts at its bottom edge,
  and resolutions 1 and 2 at their right edge too; resolution 0 is 8 samples wide, a whole
  number of its 2-sample precincts, so its right column is full.
- **Coding**: 2 decomposition levels (5/3 reversible), no colour transform, HT block coder,
  64x64 nominal code-blocks, `PCRL`, one layer, precincts 2x2, 4x4 and 8x8 for resolutions
  0, 1 and 2. Resolutions 8x5, 15x10 and 29x19 each split into 4x3 precincts, so the stream
  holds 3 × 3 × 12 = 108 packets. No `TLM` or `PLT`.
- **Produced by**: OpenJPH 0.33.0 (commit `27f647d`), from a binary PPM of the image above:
  `ojph_compress -i img.ppm -o ojph-3c-29x19-pcrl-precincts.j2c -reversible true
  -num_decomps 2 -prog_order PCRL -precincts '{2,2},{4,4},{8,8}' -colour_trans false`.

## Byte regions

| Bytes | Segment | Notes |
| --- | --- | --- |
| 0..2 | `SOC` | |
| 2..51 | `SIZ` | `Rsiz 0x4000`, 29x19 canvas = tile, 3 components `Ssiz 0x07` |
| 51..61 | `CAP` | `Pcap` bit 15, `Ccap15 0x0002` |
| 61..78 | `COD` | `Scod 0x01`, `PCRL` (3), 1 layer, 2 levels, precinct bytes `0x11 0x22 0x33` |
| 78..90 | `QCD` | reversible, 1 guard bit, 7 subband exponents |
| 90..115 | `COM` | `OpenJPH Ver 0.33.0.` |
| 115..127 | `SOT` | `Isot 0`, one tile-part |
| 127..129 | `SOD` | |
| 129..3007 | packet bodies | 108 packets, position-major |
| 3007..3009 | `EOC` | |
