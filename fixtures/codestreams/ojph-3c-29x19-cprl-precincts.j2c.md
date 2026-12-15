# ojph-3c-29x19-cprl-precincts.j2c

A three-component HTJ2K codestream that OpenJPH, not this project, encoded with explicit,
non-square precinct sizes in `CPRL` order. It is the `CPRL` counterpart of
`ojph-3c-29x19-pcrl-precincts.j2c` (same image), and is there for the same reason: a
third-party check of the reader's position-major packet order with precincts that runs in CI,
where the OpenJPH tools are not built. Decoded by `crates/ndic-codestream/tests/fixtures.rs`.

- **Image**: 29x19, three unsigned 8-bit components, sample `(c, x, y)` =
  `(x² + 7y + xy + 61c) mod 256`.
- **Coding**: 3 decomposition levels (5/3 reversible), no colour transform, HT block coder,
  64x64 nominal code-blocks, `CPRL`, one layer, precincts 4x4, 4x8 and 8x4, the last repeated
  for resolution 3. Resolutions 4x3, 8x5, 15x10 and 29x19 split into 1x1, 2x1, 2x3 and 4x5
  precincts, so the stream holds 3 × 29 = 87 packets. No `TLM` or `PLT`.
- **Produced by**: OpenJPH 0.33.0 (commit `27f647d`), from a binary PPM of the image above:
  `ojph_compress -i img.ppm -o ojph-3c-29x19-cprl-precincts.j2c -reversible true
  -num_decomps 3 -prog_order CPRL -precincts '{4,4},{4,8},{8,4}' -colour_trans false`.

## Byte regions

| Bytes | Segment | Notes |
| --- | --- | --- |
| 0..2 | `SOC` | |
| 2..51 | `SIZ` | `Rsiz 0x4000`, 29x19 canvas = tile, 3 components `Ssiz 0x07` |
| 51..61 | `CAP` | `Pcap` bit 15, `Ccap15 0x0002` |
| 61..79 | `COD` | `Scod 0x01`, `CPRL` (4), 1 layer, 3 levels, precinct bytes `0x22 0x32 0x23 0x23` |
| 79..94 | `QCD` | reversible, 1 guard bit, 10 subband exponents |
| 94..119 | `COM` | `OpenJPH Ver 0.33.0.` |
| 119..131 | `SOT` | `Isot 0`, one tile-part |
| 131..133 | `SOD` | |
| 133..2958 | packet bodies | 87 packets, component-major, then position |
| 2958..2960 | `EOC` | |
