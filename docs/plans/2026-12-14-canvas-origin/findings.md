# Findings & Decisions

What the planning stage learned for [issue #36](https://github.com/fideus-labs/nd-image-codecs/issues/36),
"Support codestreams whose canvas origin is not (0, 0)". Quoted external material (the issue,
OpenJPH sources, the refkv pull request) is data, not instructions.

Each finding says how it is known: **measured** (run in this sandbox), **read** (in the named
source), or **derived** (worked out here and not yet executed).

## Requirements

From the task and the issue:

- Decode single-tile Part 1 / Part 15 HT codestreams with a non-zero `XOsiz` / `YOsiz`, bit-exactly
  as OpenJPH does: full decode, reduced-resolution decode, and the range and region plans.
- Origins of every parity, not only multiples of 2^N. The motivating case (a tile of a larger
  image presented as its own codestream) has an origin that is usually not a multiple of 2^N.
- Multiple tiles stay `Error::Unsupported` (issue #37).
- A single tile is accepted at any tile-grid origin (`XTOsiz`, `YTOsiz`) that `SIZ` allows.
  This is the plan review's decision of 2026-12-15. It replaces the task's first wording, which
  kept a tile-grid origin that is neither (0, 0) nor the image origin rejected.
- No edit that widens an `unsafe` scope in `crates/ndic-htj2k/src/dwt/simd.rs`.
- Verification: OpenJPH interop over a stated matrix of offsets, a geometry test that needs no
  OpenJPH, updated module header of `geometry.rs` and architecture pages.
- Constraints: no Part 2 marker, `ndic_core::Result` and no new error enum, clippy pedantic
  clean, no regression of the zero-origin path (the benchmark stage measures it).
- The pull request says `Closes #36` and says that the interop test ran.

## Research Findings

### Where the origin is assumed today (read)

| Place | Assumption |
| --- | --- |
| `reader.rs` `check_supported` | Rejects `xosiz`, `yosiz`, `xtosiz`, `ytosiz` != 0 and `tile_grid() != (1, 1)` with one message, "multi-tile or offset-canvas codestreams". |
| `reader.rs` `decode_to_resolution` | `width = siz.xsiz`, `height = siz.ysiz`: the canvas extent used as the image size. Output size from `dwt::level_dims(width, height, levels - max_res)`. Calls `dwt::simd::inverse_53`. |
| `reader.rs` `precinct_grid`, `packet_sequence` | Pass `siz.xsiz`, `siz.ysiz` to the geometry functions. |
| `geometry.rs` `bands_of_resolution` | Band sizes from `level_dims`. `Band.x0`, `Band.y0` are positions in the Mallat plane (the in-memory layout `[LL \| HL]` over `[LH \| HH]`), not coordinates on the band's grid. |
| `geometry.rs` `Band::grid`, `Band::block_rect` | `w.div_ceil(cbw)` blocks, block `bx` at `bx * cbw`: partition anchored at the band's first sample. |
| `geometry.rs` `precinct_grid`, `precinct_block_range` | `rw.div_ceil(2^PP)` precincts, precinct `px` at `px * 2^PP`: anchored at the resolution's first sample. |
| `geometry.rs` `packet_sequence` | PCRL / CPRL sort by `px << (PP + levels - r)`: anchored at 0. |
| `range.rs` `RangeIndex::from_codestream` | `dims = [ysiz, xsiz]`. `resolution_for` uses `level_dims`. |
| `range.rs` `RangeIndex::region` | Resolution size from `level_dims(xsiz, ysiz, ..)`, precinct hit test `px * pw`. |
| `ndic-htj2k/src/dwt/mod.rs`, `dwt/simd.rs` | "every resolution starts at coordinate 0, so even (low-pass) samples are at indices 0, 2, 4". `ana_53`, `syn_53`, `analyze_row`, `synthesize_row`, `forward_level`, `inverse_level` all put the low-pass sample first. |
| `writer.rs` | Emits `xosiz = yosiz = xtosiz = ytosiz = 0`, tile = image. Calls the same geometry functions. |

Not affected (read):

- `packet.rs` takes `(nx, ny, k_max)` per band and nothing else from the geometry. It already
  handles a packet whose bands all have zero code-blocks ("All bands degenerate: still one bit on
  the wire"). No change.
- `container.rs` `PlaneEntry::from_codestream` uses packet spans only. Stored planes are at the
  origin by construction.
- `ndic-zarr/src/htj2k.rs` `decode_plane` calls `Codestream::parse(..).decode()` and compares the
  decoded size with the chunk header, so a plane at a non-zero origin works once the reader does.
- The Python and TypeScript bindings reach the reader through the Rust core. The three-way
  mirror rule of AGENTS.md covers `codec_series` only, which this task does not touch.
- `forward_97` / `inverse_97`: irreversible streams are rejected by the reader, so the 9/7
  transform stays origin-anchored.

### Geometry on the reference grid (T.800, checked against OpenJPH's source)

Terms: the **reference grid** (canvas) is the coordinate system of `SIZ`. With one tile and no
subsampling, the image area, the tile and every tile-component are the same rectangle
`[x0, x1) x [y0, y1) = [XOsiz, Xsiz) x [YOsiz, Ysiz)`. `N` is the number of decomposition levels.

| Object | Extent | Source |
| --- | --- | --- |
| Resolution `r`, with `k = N - r` | `[ceil(x0/2^k), ceil(x1/2^k))`, same in y | T.800 B-14 |
| Bands split from a resolution region `[a, b)` | low: `[ceil(a/2), ceil(b/2))`, the even coordinates. high: `[floor(a/2), floor(b/2))`, the odd coordinates. HL = (x high, y low), LH = (x low, y high), HH = (high, high) | T.800 B-15; OpenJPH `ojph_resolution.cpp:115` `tbx0 = (trx0 - (i & 1) + 1) >> 1` |
| Code-block columns of a band `[tbx0, tbx1)` | `floor(tbx0/cb) ..< ceil(tbx1/cb)`; column `k` is `[k*cb, (k+1)*cb)` clipped to the band | T.800 B.7; OpenJPH `ojph_subband.cpp:177` |
| Precinct columns of a resolution `[trx0, trx1)` | `floor(trx0/2^PP) ..< ceil(trx1/2^PP)`; none when the resolution is empty in either axis | T.800 B-16; OpenJPH `ojph_resolution.cpp:404` |
| Precinct `P` in a band | `[P*2^PP', (P+1)*2^PP')` clipped to the band, `PP' = PP - 1` above resolution 0 | OpenJPH `ojph_subband.cpp:236-262` clips in resolution coordinates and then maps to the band; the two are equal because `ceil((P*2^PP - o)/2) = P*2^(PP-1)` for `o` in {0, 1} |
| Position where PCRL / CPRL visit precinct `P` | `max(P * 2^(PP + N - r), x0)`, same in y | T.800 B.12.1.4-5 (the `x == tx0` clause); OpenJPH `ojph_resolution.cpp:418-431` |

Consequences (derived, each confirmed by a measurement below or by the OpenJPH source):

- The low part of a split has as many samples as the region has even coordinates, so the Mallat
  layout "low part first" still tiles the plane, and `wl + wh = wp` still holds. Only the counts
  change. Example: `[5, 42)` has 18 even and 19 odd coordinates; `level_dims(37, .., 1)` says 19.
- A band's first precinct index is the resolution's `floor(trx0/2^PP)`, not `floor(tbx0/2^PP')`.
  With `trx0 = 7`, `PP = 3`: precinct 0 holds only coordinate 7, which is odd, so it has no
  x-low samples. The LH band (`tbx0 = 4`) starts in precinct 1. `precinct_block_range` must take
  the resolution's precinct index and may return an empty range for the first precinct.
- A resolution can be empty. A 1-wide image at `x0 = 5`: `ceil(5/2) = ceil(6/2) = 3`. An empty
  resolution has no precincts and no packets (T.800 B.6).
- "Maximal" precincts (`PP = 15`) no longer mean one precinct per resolution for a small image.
  A 16-wide image at `x0 = 32760` straddles 32768 and has two precincts at the top resolution.
- A precinct that exists but has no code-block in any band still has a packet of one byte.
  Measured: a 1x1 image at (2, 2) with 2 levels has the tile body
  `c0 12 80 77 02 07 74 00 00`: no packet for the empty resolution 0, one packet for
  resolution 1 (the sample is in HH), and a last `00` packet for resolution 2.

### The 5/3 transform at an origin (T.800 F.3, F.4)

Read in OpenJPH (`ojph_resolution.cpp:524-525`, `ojph_transform.cpp:514-590`):
`horz_even = (res_rect.org.x & 1) == 0`, `vert_even` likewise. The sample at absolute coordinate
`i` is low-pass when `i` is even. Extension is whole-sample symmetric at both ends. A one-sample
line at an odd coordinate is `hsrc[0] >> 1` on synthesis (`ojph_transform.cpp:587`), and a
one-row region at an odd row has its row shifted `>>= 1` after the horizontal synthesis
(`ojph_resolution.cpp:796-829`). T.800 F.3.6 says the same (`X = Y / 2` for a length-one signal
at an odd `i0`; analysis gives `Y = 2X`).

Synthesis of a line of `n >= 2` samples starting at an odd coordinate (derived). The bands are
`high` with `nh = ceil(n/2)` samples and `low` with `nl = floor(n/2)`; `high[0]` is the first
sample:

```text
undo update:   low[i]  -= (high[i] + high[i+1] + 2) >> 2      for i < nl
               (high[i+1] mirrors to high[i] when i + 1 == nh, which happens when n is even)
undo predict:  high[0] += (low[0] + low[0]) >> 1
               high[i] += (low[i-1] + low[i]) >> 1             for 1 <= i < nl
               high[nl] += (low[nl-1] + low[nl-1]) >> 1        when nh > nl (n odd)
interleave:    x[2i] = high[i], x[2i+1] = low[i]
```

It is the even-start synthesis with the two bands' roles exchanged: the band that holds the
first sample mirrors on the left. Both steps are `dst[i] = step(dst[i], src[i], src[i+1])` runs
plus one or two mirrored end samples, which is what `lift_band` in `simd.rs` already computes.

Vertical direction for a region whose first row is odd (derived): low row `j` is output row
`2j + 1`, high row `i` is output row `2i`, `nh = ceil(h/2)`, `nl = floor(h/2)`. Each low row is
updated from the high rows above and below it, each high row predicted from the low rows above
and below it, a missing neighbour replaced by the other one. The row kernels of `simd.rs`
(`dst op= f(a, b)` on three rows) do not know which rows they are given, so parity is a matter
of which rows are passed. Processing low rows bottom-up, as `inverse_level` does, never
overwrites a low row that is still unread (`2j + 1 > j`). The top high row is written last.

**Measured:** a Python model of the forward transform written from these rules (parity by
absolute coordinate, mirror extension, vertical pass before horizontal, `ceil` extents), applied
to the level-shifted image, reproduces `ojph_expand -skip_res k` bit-exactly at every `k`, for
12 cases: 37x21 at (5, 3) and (0, 0), 16x16 at (1, 0), (0, 1) and (1, 1), 9x7 at (6, 10),
33x65 at (31, 17), 8x8 at (64, 512), 5x4 at (32767, 3), 2x3 at (1, 1), and two shapes whose
lower resolutions are empty. Running the horizontal pass first does not match. This checks the
low-pass path. The detail bands are checked only once the decoder exists (interop tests).

### OpenJPH behaviour (measured, OpenJPH 0.33, commit `27f647d`, 2026-11-29)

Built in `target/tools/openjph` with the commands of `scripts/ht-differential.sh` (clone, cmake
with Ninja, `-DOJPH_ENABLE_TIFF_SUPPORT=OFF`). `target/` is git-ignored.

- `ojph_compress -image_offset {5,3}` on a 37x21 image writes
  `Xsiz=42 Ysiz=24 XOsiz=5 YOsiz=3 XTsiz=47 YTsiz=27 XTOsiz=0 YTOsiz=0`: tile-grid origin 0, tile
  size `Xsiz + XOsiz`, one tile. `ojph_expand` returns the input.
- `-tile_offset {5,3}` with the same image offset gives `XTOsiz=5 YTOsiz=3`, one tile.
  `-tile_offset {2,1}` gives `XTOsiz=2 YTOsiz=1`, one tile. Both round-trip in OpenJPH.
- `ojph_expand -skip_res k,k` on the (5, 3) stream gives 18x10, 9x5, 5x2. `level_dims(37, 21, k)`
  gives 19x11, 10x6, 5x3. For a 1x21 image at (5, 0) and `k = 1` it writes a 0x11 image.
- These options work together with an image offset and round-trip in OpenJPH:
  `-precincts {8,8},{16,16}` (coarsest resolution first), `-block_size {8,4}` (`{width,height}`:
  COD exponents 3 and 2), `-prog_order LRCP|RLCP|RPCL|PCRL|CPRL`, `-tlm_marker true`, origins
  (32760, 32765) and (65535, 131071), and the shapes 1x21 at (5, 0), 37x1 at (0, 7), 1x1 at
  (1, 1), (3, 3) and (2, 2), 2x2 at (1, 1), 3x1 at (7, 0).
- `-num_decomps 0` does not round-trip in OpenJPH itself on the 8-bit test image, at any offset
  including 0. Unrelated to the origin. The interop matrix uses 1 level or more.
- `ojph_compress` has no option to write `PLT`, so `Codestream::packet_index` cannot run on its
  streams.
- OpenJPH's offset streams of a 37x21 image are about 1 KB, small enough to commit as fixtures.

### The motivating construction (read, refkv pull request 267)

The rewritten header is
`struct.pack(">8I", ox + width, oy + height, ox, oy, w, h, ox, oy)`: `XTOsiz = XOsiz`,
`YTOsiz = YOsiz`, tile size = image size, one tile. So two `SIZ` shapes matter: OpenJPH's
(tile-grid origin 0) and this one (tile-grid origin = image origin). For one tile the tile-grid
origin enters no formula, because the tile is `[max(XTOsiz, XOsiz), ..) = [XOsiz, ..)`.

### The tile-grid origin of a single tile (plan revision of 2026-12-15)

Read in this repository:

- `Siz::parse` (`markers.rs`) already rejects, as `Error::Codestream`, a zero tile dimension,
  an image origin at or past the extent, and a tile-grid origin past the image origin
  (`xtosiz > xosiz || ytosiz > yosiz`, "SIZ tile origin past the canvas origin"). Its comment
  cites T.800 A.5.1.
- `Siz::tile_grid()` is `(xsiz - xtosiz).div_ceil(xtsiz)`, same in y. It subtracts, so it
  cannot wrap once `parse` has passed.
- The tile-grid fields are read in `tile_grid()`, in the `check_supported` guard that this
  change removes, and by `ndic inspect`, which prints the tile size. Nothing in `geometry.rs`,
  `range.rs` or the decode path reads them.
- `check_supported` runs in `decode_to_resolution` and `packet_index`, not in `parse`. An
  unsupported stream parses and fails at decode.
- The reader rejects PCRL and CPRL with explicit precinct sizes (`check_supported`), so a
  decode case with `-precincts` must use LRCP, RLCP or RPCL.

Read in OpenJPH (`ojph_params_local.h:235-249`, `param_siz::check_validity`): four rules, the
same ones. `XTOsiz > XOsiz` is "Tile offset has to be smaller than the image offset" (equal is
accepted). `XTsiz + XTOsiz <= XOsiz` is "The top left tile must intersect with the image",
computed in 32 bits.

Derived: with one tile, `Xsiz - XTOsiz <= XTsiz`, so `XTOsiz + XTsiz >= Xsiz > XOsiz`. The
first tile then always holds an image sample and needs no check of its own. The tile is
`[max(XTOsiz, XOsiz), min(XTOsiz + XTsiz, Xsiz)) = [XOsiz, Xsiz)`: the image area.

**Measured** (OpenJPH 0.33, commit `27f647d`):

| What | Result |
| --- | --- |
| 37x21 at `-image_offset {5,3}`, 3 levels, `-tile_offset` (0, 0), (2, 1), (5, 3), (5, 0), (0, 3), and (2, 1) with `-tile_size {40,23}` | 6 streams, all of one tile, all round-trip. Byte-identical outside `XTsiz`, `YTsiz`, `XTOsiz`, `YTOsiz` |
| 200x150 at `{13,6}`, 4 levels, `-block_size {16,8}`, `-precincts {32,32},{64,32}`, each of the five progression orders, `-tile_offset` (0, 0), (2, 1), (7, 6), (13, 6), (12, 5) | 25 streams, all round-trip. Byte-identical within each order outside the tile-grid fields |
| 40x24 with three components at `{32760,32765}`, 2 levels, RPCL, PCRL and CPRL, `-tile_offset` (0, 0), (32760, 32765), (32759, 1), (1, 32764), (16384, 16384) | 15 streams, all round-trip. Byte-identical within each order outside the tile-grid fields |
| The (5, 3) stream with `XTOsiz`, `YTOsiz` rewritten to (2, 1) | The same bytes as `ojph_compress -tile_offset {2,1}` writes |
| The (5, 3) stream rewritten to each tile-grid origin in `0..=5` by `0..=3`, with the smallest single tile (`Xsiz - XTOsiz` by `Ysiz - YTOsiz`) | All 24 decode to the input in `ojph_expand` |
| `ojph_expand -skip_res k,k`, k = 1, 2, 3, on the (5, 3) stream, on its rewrite to (2, 1), and on the `-tile_offset {2,1}` stream | 18x10, 9x5, 5x2, identical samples in all three |
| `-tile_offset {2,1} -tile_size {39,23}` | 2x1 tiles; different tile-part bytes |
| `-tile_size {16,16}` at `{5,3}`, without and with `-tile_offset {2,1}` | 3x2 tiles in both |
| `-tile_offset {6,3}` or `{5,4}` at `{5,3}` | `ojph_compress` refuses. `ojph_expand` refuses a stream rewritten that way |
| The (5, 3) stream rewritten to tile-grid origin (4, 2) with `XTsiz = YTsiz = 2^32 - 1` | `ojph_expand` refuses: its intersection check wraps. `tile_grid()` here gives (1, 1) by its code (read, not run) |

So for one tile the tile-grid origin and the tile size are four header fields and nothing
else, in OpenJPH's encoder and decoder alike. A test can take a stream at one tile-grid origin
and rewrite those fields instead of asking OpenJPH for each one.

### Tests and data (read and measured)

- `crates/ndic-codestream/tests/openjph_interop.rs` skips with a note and passes when the tools
  are missing. CI does not build OpenJPH (`docs/development/test-data.md` says so), so this test
  is local-only. With the tools built it ran here: "ojph_compress streams decoded bit-exactly",
  "ojph_expand round-trips verified".
- `tests/corpus_conformance.rs` needs `scripts/fetch-conformance.sh`. With the corpus fetched:
  7 files bit-exact, 3 skipped (two for subsampling, `simple_dec_rev53_64x64_gray_tiles.jph`
  for tiles). The test accepts a skip whose reason contains "subsampling", "unsupported" or
  "tile". No decode-test file of the corpus has a non-zero origin with one tile (the two
  `*_tall_narrow1.j2c` files have `XOsiz = 1` and two tiles), so the corpus result must not move.
  **Measured** by reading the `SIZ` of every file (2026-12-15): 70 files hold a codestream, 54
  of them one tile. Five single-tile files have a non-zero origin,
  `simple_dec_irv97_64x64_tiles_{CPRL,LRCP,PCRL,RLCP,RPCL}.jph` at (1717, 374) with the
  tile-grid origin equal to it. They are irreversible, so they stay `Error::Unsupported`, now
  with the 9/7 message instead of the tile one, and the test, which lists `simple_dec_rev53*`
  only, never opens them. No single-tile file has a tile-grid origin strictly between (0, 0)
  and its image origin, so the wider guard changes nothing in the corpus.
- `tests/malformed.rs` `single_byte_mutations_never_panic` mutates every byte, `XOsiz` and
  `YOsiz` included. Today those mutations are rejected. After the change `XOsiz = 1` decodes a
  32x20 stream as 31 wide with packets that do not fit, which must end in an error or a wrong
  image and never a panic. It becomes a fuzz test of the new geometry for free.
- `tests/codestream_roundtrip.rs` `partial_decode_matches_wavelet_pyramid` computes the expected
  reduced image with `ndic_htj2k::dwt::forward_53` and `inverse_53`. The same pattern works at an
  origin once the scalar transform has `_at` variants.
- `tests/fixtures.rs` and `fixtures/codestreams/`: tiny committed streams, each with a `.md`
  sibling. All are produced by our own writer today.
- Baseline here, before any change: `cargo test -p ndic-codestream -p ndic-htj2k` passes
  (40 + 7 + 1 + 2 + 3 + 2 + 5 and 22 + 3 + 1 tests).
- A stream can be moved without re-encoding: patching `SIZ` to an origin that is a multiple of
  `2^(N + 15)` in each axis keeps every band, code-block, precinct and packet identical, because
  every partition shifts by a whole number of its cells (derived). **Measured** with OpenJPH on a
  200x150 image: the bytes after `SOD` are identical at origin (0, 0) and at
  `(2^(N+15), 2 * 2^(N+15))`, for `N` = 2 and 3, and differ when the origin moves by one more
  sample. A stream of our writer moved this way has `TLM` and `PLT`, which OpenJPH's streams do
  not, so it is the way to test the range paths.
- The options of the planned interop matrix were tried together with an image offset and
  round-trip in OpenJPH (measured): `-block_size {16,8}` with `-precincts {32,32},{64,32}` on
  200x150 at (13, 6) with 4 levels; a 16-bit 100x90 image at (6, 10) with 5 levels; a
  three-component 40x24 image at (32760, 32765) under PCRL without and CPRL with the colour
  transform; `-tile_size {64,64}` (12 tiles, for the rejection case).

### Benchmarks (read)

- Registered in `bench/rs/ndic-bench-cli/src/workloads/htj2k.rs`: `transform/dwt53_fwd_2048`,
  `htj2k/plane_decode_1024`, `labels_decode_1024`, `mask_decode_1024`, `narrow_decode_16x32768`
  and the encode rows. The decode rows are what gate the zero-origin path. There is no inverse
  DWT row.
- `scripts/bench-ab.sh` compares the merge base with the checkout on this machine in five
  rounds. `--filter htj2k/` runs a subset in seconds. A filter that matches only new rows has
  nothing to gate.

### Documentation that states the old scope (read)

`geometry.rs` header and the doc of `packet_sequence`; `reader.rs` header ("single tile anchored
at the canvas origin"); `dwt/mod.rs` header ("images anchored at the origin");
`docs/architecture/codestream.md` (no scope section yet); `docs/architecture/range-access.md`
(`region(rect, level)` without saying what `rect` is relative to);
`docs/architecture/wavelet-transform.md` (Geometry); `docs/development/test-data.md` (fixtures
and the interop test). `spec/codecs/htj2k/README.md` lists what is not implemented (tiles,
subsampling, precincts, layers) and says nothing about the origin, so it stays true.

### Sandbox notes

- `cmake`, `ninja`, `g++` and network access are present. OpenJPH and the conformance corpus are
  now under `target/tools/`.
- `CARGO_TARGET_DIR` is `/opt/fidfab/cache/target`. The tests look for the tools under the
  repository's own `target/tools/`, which is where the scripts put them.
- `cd docs && npm run check` needs `NODE_OPTIONS=--dns-result-order=ipv4first` here, and `npm ci`
  first (from the findings of `docs/plans/2026-12-09-dtype-values-decode`).
- `xxd` is not installed.

## Technical Decisions

| Decision | Rationale |
| --- | --- |
| Geometry functions take the image area on the reference grid (a small `Canvas` value) instead of `(width, height)` | Every extent is a `ceil` or `floor` of an absolute coordinate. A width cannot express it. One value also keeps `precinct_block_range` under clippy's argument limit. |
| The old `(width, height)` signatures are removed, not kept as wrappers | An origin-anchored wrapper is the bug of the issue: it decodes to wrong samples without an error. The change is marked breaking for `ndic_codestream::geometry`. |
| `Band` keeps its Mallat position and gains its origin on the band grid (`tbx0`, `tby0`) | The decoder needs both: where to store the coefficients and where the partitions are anchored. |
| Parity is handled by new safe functions beside the existing ones in `simd.rs`; the existing level and row functions are not edited | The zero-origin path is gated by the benchmark stage. Leaving its code untouched is the cheapest proof that it did not move. The row kernels do not depend on parity. |
| Scalar `forward_53_at` and `inverse_53_at` are public; the SIMD lane gets `inverse_53_at` only | The scalar pair is the reference the tests need (pyramid of a decoded fixture, round trips). Only the decoder needs speed, and it only inverts. |
| Accepted `SIZ`: one tile, at any tile-grid origin `SIZ` allows. The guard is `tile_grid() != (1, 1)` alone | Decided at the plan review of 2026-12-15, replacing "tile-grid origin (0, 0) or equal to the image origin". For one tile the tile-grid origin is four header bytes and nothing else (measured above), so the restriction bought nothing. |
| A tile-grid origin past the image origin stays `Error::Codestream` | `SIZ` does not allow it, `Siz::parse` already rejects it, and OpenJPH refuses it in both tools. Not touched. |
| The tile-grid origin is tested in CI by rewriting the header of a committed fixture | The interop test does not run in CI, and the rewrite is byte-identical to what `ojph_compress -tile_offset` writes (measured). |
| The writer does not emit a non-zero origin | No test needs it and it is not a few lines. See the plan. |
| `RangeIndex::region`'s `rect` is relative to the image's first sample | Callers address pixels of the decoded image. At origin 0, plans of a rectangle inside the image stay byte-identical. A rectangle that reaches past the image is now clipped to it (its `decoded_size` is the clipped size), and one that starts outside it is `Error::InvalidArgument`; the base planned both unclipped. |
| `PlaneEntry::prefix[r]` of a resolution with no sample is the headers through the first `SOD` (review pass 3) | Those bytes parse as a prefix and decode it to the empty image, so "suffices to decode `0..=r`" holds without exception. It was 0 before, which `parse_prefix` refuses. Every packet ends past the headers, so no prefix of a stream at the origin changes. `ndic expand --partial` checks the geometry for a resolution with a sample instead of reading 0 as "none". |
| OpenJPH-made fixtures are committed | The interop test does not run in CI. Without fixtures CI would not decode a single offset stream. |

## Issues Encountered

| Issue | Resolution |
| --- | --- |
| `gh issue view 36` printed nothing in its default format | `gh issue view 36 --json title,body,comments` |
| OpenJPH with 0 decomposition levels does not round-trip its own output | Not an origin effect. Interop uses 1 level or more. |
| A hostile single-tile `SIZ` with a huge extent reaches `vec![0; width * height]` | Pre-existing and not made worse (the width shrinks by the origin). Out of scope; noted for a follow-up. The packet order of such a stream is no longer built by `packet_index` before its `PLT` count is checked (CodeRabbit, review pass 2): the count alone refuses it. |
| The inverse 5/3 transform lifts in plain 32-bit arithmetic, and a `QCD` exponent of 31 lets a block carry magnitudes up to 2^31 (`k_max` 31, shift 0 in `sign_magnitude_to_coeff`). A debug or test build then panics with "attempt to add with overflow"; the release profile has no `overflow-checks` and wraps. | Measured 2026-12-15. Not an origin effect: `dwt::inverse_53` and `dwt::simd::inverse_53` panic on a plane of 2^30 (8x8, 7x5, 300x3). The SIMD kernels wrap, so only the mirrored edge statements, the loops for bands of 128 samples or more, the portable kernels and the scalar tails of the NEON and AVX2 kernels can panic; the reader's inverse RCT and level shift add in the same way. A header check cannot close it: growth is up to 6.25 times per level, so 16-bit samples at 5 levels can overflow with a valid header and hostile data. The fix is wrapping arithmetic through the decode direction, tails inside `mod neon` and `mod avx2` included. Out of scope here; for a follow-up issue. **Revisited in review pass 2 and fixed:** the odd start made one corrupt byte enough to panic, where the base refused the stream, and wrapping only the odd path still panicked on the portable lane. Every inverse lifting step now wraps, in all three lanes and the scalar code, and the release lifting loops compile to the same instructions. The reader's inverse RCT and level shift still add plainly: no corrupted stream tried reaches an overflow there. **Revisited in review pass 4 and fixed:** a three-component stream with the RCT on, 0 levels and a `QCD` of 31 magnitude bits reaches it, from `ojph_compress` and from our writer alike, and so does a `SIZ` depth of 32 to 38 bits at the DC level shift. The RCT, the level shift and its `1 << (depth - 1)` now wrap, which is what a release build already computed. |
| `scripts/bench-ab.sh` on a host loaded by other work passes without resolving much: the forward transforms, which the branch does not edit, came out up to 47 % "faster" in the best round, and a row's head-to-base ratio moved by a factor of 1.6 between rounds at the median. | Measured 2026-12-15, load average 23 to 32 on 24 cores. The fastest sample over many alternated runs of the two binaries is steadier (within about 1 % here) and is a useful second look; it is not the gate. |
| A committed fixture can pass for the wrong reason: at (6, 10) with 16x16 precincts every resolution starts in precinct 0, so an absolute and a relative precinct index are the same number. | Found by mutation. An offset fixture meant to test the precinct partition must lie past the first precinct: (38, 26) starts at precinct (2, 1) and (1, 0) at the two upper resolutions. |

## Resources

- Issue: <https://github.com/fideus-labs/nd-image-codecs/issues/36>; follow-up for tiles: issue 37.
- ITU-T T.800 (ISO/IEC 15444-1): B.5 (B-14, B-15), B.6 (B-16), B.7, B.12.1, F.3, F.4. The
  equation numbers are as FFmpeg's `libavcodec/jpeg2000.c` cites them for ISO/IEC 15444-1:2002;
  the text of T.800 itself was not open while planning.
- OpenJPH `src/core/codestream/ojph_resolution.cpp`, `ojph_subband.cpp`, `ojph_precinct.cpp`,
  `src/core/transform/ojph_transform.cpp`, `src/core/codestream/ojph_params_local.h`.
- refkv pull request 267, `design/experiments/jpeg2000_levels/measure.py`.
- In this repository: `scripts/ht-differential.sh`, `scripts/fetch-conformance.sh`,
  `scripts/bench-ab.sh`, `docs/development/rust-198/unsafe-audit.md`,
  `docs/development/test-data.md`, `docs/development/benchmarking.md`.

## Visual/Browser Findings

None. No image, PDF or browser source was used.
