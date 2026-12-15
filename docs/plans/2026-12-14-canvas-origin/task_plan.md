# Task Plan: Decode codestreams whose canvas origin is not (0, 0) (issue #36)

## Goal

`ndic-codestream` decodes single-tile Part 1 / Part 15 HT codestreams whose image origin
(`XOsiz`, `YOsiz`) is not zero, at full and reduced resolution and through the range and region
plans, with exactly the samples OpenJPH gives, for origins of every parity and for every
tile-grid origin (`XTOsiz`, `YTOsiz`) that `SIZ` allows. Several tiles stay
`Error::Unsupported`. Closes
[issue #36](https://github.com/fideus-labs/nd-image-codecs/issues/36).

## Plan Review

Reviewed at the plan gate on 2026-12-15. Decisions 2, 3 and 4 (the breaking geometry
signatures, the committed OpenJPH fixtures, the image-relative `rect`) are approved as planned.
Decision 1 is revised: a single-tile stream is accepted with **any** tile-grid origin that `SIZ`
allows, not only (0, 0) and the image origin. This replaces the task's original wording, which
kept other tile-grid origins rejected.

What changed in this file for that revision: the goal sentence, the measurement in Context,
the first paragraph of Design, "Supported `SIZ`", the guard, the `ndic inspect` line and the
`canvas_origin.rs` items of Phase 4, the tile-grid items and the fixture check of Phase 5, the
documentation and pull-request items, A3, A6 and A14, three risks, Key Questions, Open
Questions and the decision table. The transform, the geometry, the encoder decision, the
fixtures and the benchmark are as approved.

## Next Step

The implementation is done and committed (Phases 1 to 6). What is left is the pull request
of Phase 7, which the workflow's pull-request stage opens: it must carry the statements
listed in progress.md under "For the pull request".

## Current Phase

Phase 7 (Phases 1 to 6 are complete; the pull request is opened by a later stage)

## Context

The reader rejects any non-zero `XOsiz`, `YOsiz`, `XTOsiz` or `YTOsiz` in `check_supported`
(`reader.rs`). Behind that guard four things assume the origin, and all four must change
(findings.md has the table of places):

1. **Sizes.** `reader.rs` takes `Xsiz` as the image width. The width is `Xsiz - XOsiz`.
2. **Subband extents.** `geometry.rs` sizes bands with `level_dims(width, height, l)`. T.800
   derives every extent from absolute coordinates with `ceil` and `floor`.
3. **Partitions and packet order.** Code-blocks, precincts and the position-major packet orders
   are anchored at the first sample instead of at multiples on the reference grid.
4. **Lifting parity.** Both 5/3 lanes in `ndic-htj2k::dwt` put the low-pass sample first. T.800
   makes the sample at an *even absolute coordinate* low-pass.

Measured while planning, with OpenJPH 0.33 built in the sandbox: on a 37x21 image at origin
(5, 3), `ojph_expand -skip_res 1` returns 18x10, where `level_dims` says 19x11. A model of the
lifting written from the rules below matches OpenJPH's reduced output bit-exactly on 12 origins.
OpenJPH's packet bytes are identical when the origin moves by a multiple of `2^(N + 15)` and
differ one sample further, which is what the `SIZ` patch test of Phase 4 relies on.

Measured for the revision, same OpenJPH: 46 single-tile streams in 9 groups, each group one
image and one set of options compressed with several `-tile_offset` values, are byte-identical
within a group outside the four tile-grid fields of `SIZ` (`XTsiz`, `YTsiz`, `XTOsiz`,
`YTOsiz`). The groups cover the default order, explicit precincts with small blocks under all
five progression orders, and three components at an origin that straddles 2^15 under RPCL, PCRL
and CPRL. `ojph_expand` decodes a stream whose tile-grid origin was patched from (0, 0) to
(4, 2) to the same image. findings.md has the list.

## Design

The image area is `[x0, x1) x [y0, y1) = [XOsiz, Xsiz) x [YOsiz, Ysiz)`. With one tile and no
subsampling it is also the tile and every tile-component, wherever the tile grid starts: the
tile is `[max(XTOsiz, XOsiz), min(XTOsiz + XTsiz, Xsiz))`, `SIZ` requires `XTOsiz <= XOsiz`, and
one tile means `XTOsiz + XTsiz >= Xsiz`. The tile-grid origin and the tile size therefore enter
no formula below. `N` is the `COD` level count.

| Object | Extent | T.800 |
| --- | --- | --- |
| Resolution `r`, `k = N - r` | `[ceil(x0/2^k), ceil(x1/2^k))`, same in y | B-14 |
| Bands split from a resolution region `[a, b)` | low `[ceil(a/2), ceil(b/2))` (even coordinates), high `[floor(a/2), floor(b/2))` (odd) | B-15 |
| Code-block columns of a band `[tbx0, tbx1)` | `floor(tbx0/cb) ..< ceil(tbx1/cb)`, column `k` = `[k*cb, (k+1)*cb)` clipped | B.7 |
| Precinct columns of a resolution `[trx0, trx1)` | `floor(trx0/2^PP) ..< ceil(trx1/2^PP)`; none if the resolution is empty | B-16 |
| Precinct `P` in a band | `[P*2^PP', (P+1)*2^PP')` clipped, `PP' = PP - 1` above resolution 0 | B.6 |
| Position where PCRL / CPRL visit precinct `P` | `max(P * 2^(PP + N - r), x0)`, same in y | B.12.1 |
| Sample at coordinate `i` of a line | low-pass iff `i` is even; mirror at both ends; a one-sample line at an odd coordinate is `Y >> 1` | F.3 |

The in-memory Mallat layout does not change: at each level the low part comes first. It now
holds as many samples as the region has even coordinates.

### What the issue's suggested change understates

1. **Band extents and lifting parity.** Not only the partitions move. Band sizes change
   (`[5, 42)` splits 18 + 19, not 19 + 18) and the transform starts on a high-pass sample
   wherever a level's start coordinate is odd. Phase 2 adds the transform at an origin, Phase 3
   the extents. Two cases have no zero-origin counterpart and get their own tests: a resolution
   can be **empty** (a 1-wide image at `x0 = 5`), and a one-sample line at an odd coordinate is
   halved.
2. **SIMD lane.** Parity is handled outside the kernels. The `core::arch` kernels compute
   `dst op= f(a, b)` on three rows and do not know which rows they get. Phase 2 adds safe
   functions beside the existing ones (`synthesize_row_odd`, `inverse_level_at`,
   `inverse_53_at`) and edits nothing inside `mod neon`, `mod avx2`, `mod portable`,
   `synthesize_row`, `inverse_level` or `forward_level`. No new `unsafe`, no new `allow`, no line
   for the unsafe audit to add.
3. **Precincts and packet order.** A band's first precinct is the *resolution's* first precinct,
   which may hold no sample of that band. "Maximal" precincts can split a small image whose
   origin straddles a multiple of 2^15. PCRL and CPRL visit a first, partial precinct at the
   tile origin. `packet.rs` needs no change (it only sees block counts). `range.rs` does:
   `RangeIndex::from_codestream` and `RangeIndex::region`.
4. **Encoder: not in this change.** No test needs it: decoding is checked against OpenJPH, CI
   gets committed OpenJPH streams, and the range paths are tested with our own streams moved by
   a `SIZ` patch (see Phase 4). It is not a few lines either: the writer would need a forward
   transform at an origin in the SIMD lane, a new public parameter on `encode_image` /
   `EncodeParams` that the Python, TypeScript and Zarr surfaces would have to carry or hide,
   and its own tests, for a feature nothing in this repository calls (the `htj2k` codec always
   encodes a chunk plane at the origin). The writer keeps calling the shared geometry with
   origin (0, 0) and its output stays byte-identical.

### Supported `SIZ`

One tile (`tile_grid() == (1, 1)`), any `XOsiz`, `YOsiz`, and any tile-grid origin
(`XTOsiz`, `YTOsiz`) and tile size that `SIZ` allows. The whole guard is
`tile_grid() != (1, 1)`.

| `SIZ` | Result | Where |
| --- | --- | --- |
| One tile, `0 <= XTOsiz <= XOsiz`, `0 <= YTOsiz <= YOsiz`, any tile size that keeps one tile | Decodes | `check_supported` lets it through |
| Several tiles, at any origin | `Error::Unsupported`, message `multi-tile codestreams (AxB tiles)` | `check_supported`; the word "tile" is what the corpus test reads |
| `XTOsiz > XOsiz` or `YTOsiz > YOsiz` | `Error::Codestream`, "SIZ tile origin past the canvas origin" | `Siz::parse`, already there and not changed |

"That `SIZ` allows" is read as the rules `Siz::parse` already enforces (it cites T.800 A.5.1)
and OpenJPH enforces too (`param_siz::check_validity`): the tile-grid origin is not past the
image origin, the tile size is not zero, the image is not empty. Rejecting a tile-grid origin
past the image origin does not narrow the scope the review asked for: such a stream is not a
valid codestream, both OpenJPH tools refuse it, and with it the tile would no longer be the
image area. The fourth rule, that the first tile holds an image sample
(`XTOsiz + XTsiz > XOsiz`), follows from the other three when there is one tile, so no check is
added.

Nothing in the reader may compute `XTOsiz + XTsiz` in `u32`: it wraps when the tile size is near
2^32, which its 32-bit field can hold. `tile_grid()` subtracts instead and is kept as it is.
OpenJPH's own check wraps there and refuses such a stream (measured), so that one shape is
tested against our decode of the unpatched stream and not against OpenJPH.

## Phases

### Phase 1: Discovery and plan

- [x] Read the issue, the reader, the geometry, both DWT lanes, the range planner, the tests
- [x] Build OpenJPH, measure its `SIZ` shape, reduced sizes and degenerate cases
- [x] Check the lifting rules against OpenJPH with a model
- [x] Write findings.md and this plan
- **Status:** complete

### Phase 2: 5/3 transform at an origin (`ndic-htj2k`)

- [x] `dwt/mod.rs`: `pub fn forward_53_at` and `pub fn inverse_53_at`
      `(plane, origin: (usize, usize), width, height, levels)`, the scalar reference for any
      origin. Level `l` works on `[ceil(x0/2^l), ceil(x1/2^l))` by `[ceil(y0/2^l), ..)`,
      obtained by halving with `div_ceil(2)` as `level_dims` does (no shift by a level count).
      Low samples are the even absolute coordinates and are stored first. A one-sample line at
      an odd coordinate is doubled on analysis and `>> 1` on synthesis. Empty level regions are
      skipped. Pass order as today. `forward_53` and `inverse_53` are not edited.
- [x] `dwt/simd.rs`: `pub fn inverse_53_at`, same signature. Origin (0, 0) returns
      `inverse_53(..)`. Otherwise, per level: both start coordinates even calls the existing
      `inverse_level`; any other parity calls the new `inverse_level_at`, which uses the same
      row kernels, `split_three`, `lift_band`, and a new `synthesize_row_odd`. The `high`
      scratch holds `height.div_ceil(2)` rows. findings.md has the odd-start equations.
- [x] Tests in `dwt/mod.rs`: at origin (0, 0) the `_at` pair equals `forward_53` /
      `inverse_53`; `inverse_53_at(forward_53_at(x)) == x` over sizes (1x1, 1xn, nx1, 2x2, odd,
      65x33) by origins (all four parities, (5, 3), (6, 10), (32767, 65535)) by levels 0..=5,
      plus a proptest; hand-computed lines (one sample at an odd coordinate, two samples at an
      odd start, a DC plane at an odd origin has zero details); a transform at an origin that
      is a multiple of `2^levels` equals the transform at (0, 0).
- [x] Tests in `dwt/simd.rs`: `simd::inverse_53_at` equals the scalar `inverse_53_at`
      bit-exactly over the same matrix, with rows on both sides of `LONG_BAND` (128);
      `inverse_level_at` with even parity equals `inverse_level`.
- [x] Module headers of `dwt/mod.rs` and `dwt/simd.rs` state the new scope (5/3 at any origin;
      9/7 and the forward SIMD lane at the origin only).
- [x] `cargo test -p ndic-htj2k` and `cargo clippy -p ndic-htj2k --all-targets` are clean
- **Status:** complete

### Phase 3: Geometry on the reference grid (`ndic-codestream::geometry`)

- [x] A small `Canvas { x0, y0, x1, y1 }` value with `at_origin(width, height)`, `width()`,
      `height()` and a method giving the area after `k` halvings. Coordinates up to
      `u32::MAX` must not overflow on `wasm32`: halve with `div_ceil(2)`, never
      `v + (1 << k) - 1`, and never shift by `k` in `usize`.
- [x] `bands_of_resolution(canvas, levels, res)`: extents from the Design table. `Band` keeps
      `x0`, `y0` (Mallat position) and `w`, `h`, and gains `tbx0`, `tby0` (origin on the band's
      own grid).
- [x] `Band::grid` and `Band::block_rect`: columns `floor(tbx0/cb) ..< ceil(tbx1/cb)`;
      `block_rect` still returns a band-local rectangle, clipped to the band on all four sides.
- [x] `precinct_grid(canvas, levels, res, ppx, ppy)` returns the first precinct index and the
      count per axis. `precinct_block_range` takes the band and the precinct's absolute index
      and returns an empty range when the precinct holds no sample of the band.
- [x] `packet_sequence`: PCRL and CPRL sort by the visit position of the Design table. The
      other three orders are unchanged.
- [x] `writer.rs`: call sites pass `Canvas::at_origin(width, height)`. No other writer change.
- [x] Module header of `geometry.rs`: T.800 B.5 to B.7 and B.12 on the reference grid, for one
      tile at any origin; the doc of `packet_sequence` loses "anchored at the origin".
- [x] Tests in `geometry.rs`, none needing OpenJPH (acceptance criterion A4): the existing four
      tests keep their expected numbers at origin (0, 0); a hand-checked case (`[5, 42) x
      [3, 24)`, 3 levels: resolutions 37x21, 18x10, 9x5, 5x2, the sizes OpenJPH gave); and
      property tests over random canvases, levels, block sizes and precinct exponents:
      bands equal a brute-force count of even and odd coordinates and tile the plane;
      block rectangles tile each band and no block crosses a multiple of the block size;
      every block of every band belongs to exactly one precinct of its resolution;
      `packet_sequence` equals a brute-force walk of the T.800 B.12.1 loops for all five
      orders; moving the canvas by a multiple of `2^(N + PP)` changes nothing.
- **Status:** complete

### Phase 4: Reader, range plans, CLI

- [x] `reader.rs` `check_supported`: the guard of "Supported `SIZ`" above. The four origin
      comparisons go; `tile_grid() != (1, 1)` stays, with the message
      `multi-tile codestreams (AxB tiles)`. `Siz::parse` is not edited.
- [x] `reader.rs`: a public `Codestream::canvas()`, built from `XOsiz`, `YOsiz`, `Xsiz` and
      `Ysiz` and from no tile-grid field; `decode_to_resolution` uses it for the
      plane size, the bands, the precinct grid (absolute index = first + position), the output
      region and its origin, and calls `dwt::simd::inverse_53_at`. An empty output resolution
      returns `Decoded` with its zero width or height and empty planes, as OpenJPH writes a
      0-wide image, without calling the transform. Module header updated.
- [x] `range.rs`: `RangeIndex` records the plane origin ((0, 0) for a chunk).
      `from_codestream` sets `dims` to the image size. `resolution_for` uses the `ceil` extents
      and never picks an empty resolution. `region`: `rect` is relative to the image's first
      sample; resolution extents and the precinct hit test use absolute coordinates. Plans for
      origin (0, 0) stay byte-identical.
- [x] `crates/ndic-cli/src/commands.rs`: `ndic inspect` prints the image origin and the
      tile-grid origin when either is not zero (they can now differ).
- [x] New `crates/ndic-codestream/tests/canvas_origin.rs`, no OpenJPH needed. Our writer's
      streams (all five progression orders; 190x121 with 4 levels; 140000x2, which has several
      precincts) get their `SIZ` patched to an image origin `(ox, oy)` that is a non-zero
      multiple of `2^(N + 15)` in each axis. Each moved stream is written with these tile
      grids, all of one tile:

      | Tile-grid origin | Tile size |
      | --- | --- |
      | (0, 0), OpenJPH's default | `Xsiz` x `Ysiz` |
      | `(ox, oy)`, as the construction of the issue writes | the image size |
      | (1, `oy` - 1), strictly between in both axes | `Xsiz - XTOsiz` x `Ysiz - YTOsiz`, the smallest single tile |
      | (`ox`, 0) and (0, `oy`), mixed per axis | the smallest single tile |
      | (1, `oy` - 1) | `u32::MAX` x `u32::MAX` |

      Every one must give the same decode, the same `packet_index`, the same thumbnail plans
      and prefix decodes, and the same `region` plan as the original stream.
- [x] Same file, the rejections. Several tiles: the smallest single tile made one sample
      narrower (2x1 tiles), then one sample shorter (1x2), at tile-grid origin (0, 0) and at
      (1, `oy` - 1), parse and then return `Error::Unsupported` from `decode` and from
      `packet_index`, with "tile" in the message. Invalid `SIZ`: `XTOsiz = ox + 1`, and
      `YTOsiz = oy + 1`, fail in `Codestream::parse` with `Error::Codestream`, not
      `Error::Unsupported`.
- [x] Unit tests in `range.rs`: decoded sizes of thumbnail plans at an odd origin; the region
      hit test at an odd origin against a brute-force list of precincts.
- [x] `tests/malformed.rs` passes unchanged (its byte mutations now reach the new geometry).
- **Status:** complete

### Phase 5: OpenJPH interop and committed fixtures

- [x] Build the tools if absent, as `scripts/ht-differential.sh` documents
      (`scripts/fetch-conformance.sh --with-tools` runs the same build without the block-coder
      oracle). They are already in this sandbox's `target/tools/`.
- [x] `tests/openjph_interop.rs`: a new test over `ojph_compress -image_offset {x,y}` streams.
      Each must parse, report the origin, and decode bit-exactly. The matrix:
      (0, 0) as control; odd in x only, in y only, in both ((1, 0), (0, 1), (5, 3)); even and
      not a power of two ((6, 10)); multiples of 2^N ((32, 96) with 5 levels); the issue's rows
      ((512, 64), (64, 0)); a large odd origin ((65535, 131071)); non-square images; 1, 2, 3
      and 5 levels; 8 and 16 bit; `-block_size {16,8}` with `-precincts {32,32},{64,32}`;
      LRCP, RLCP, RPCL, PCRL, CPRL; an origin that straddles 2^15 ((32760, 32765)) under RPCL,
      PCRL and CPRL, once with three components; the shapes 1x21 at (5, 0), 37x1 at (0, 7),
      1x1 at (1, 1), (3, 3) and (2, 2), 2x2 at (1, 1).
- [x] Same test, tile-grid origins, each of one tile and each decoding bit-exactly with the
      image origin and the tile-grid origin reported as written:

      | Image | `-image_offset` | `-tile_offset` | Other options |
      | --- | --- | --- | --- |
      | 37x21, 3 levels | `{5,3}` | `{2,1}` (the case of the review) | none |
      | 37x21, 3 levels | `{5,3}` | `{5,3}`, `{5,0}`, `{0,3}` | none |
      | 37x21, 3 levels | `{5,3}` | `{2,1}` | `-tile_size {40,23}`, the smallest single tile |
      | 200x150, 4 levels | `{13,6}` | `{7,6}` | `-block_size {16,8}`, `-precincts {32,32},{64,32}`, RPCL |
      | 40x24, 3 components, 2 levels | `{32760,32765}` | `{32759,1}` | CPRL, maximal precincts (two per axis at the top resolution) |

      Each is also compared with the stream the same command writes without `-tile_offset`
      and `-tile_size`: the two files must differ only inside the four tile-grid fields of
      `SIZ`. That is the measured fact the fixture check below stands on.
- [x] Same test: for a subset that includes the odd, the precinct, the straddling and the
      empty-resolution cases, and `-image_offset {5,3}` with `-tile_offset {2,1}`,
      `decode_to_resolution(r)` equals `ojph_expand -skip_res` in size and samples at every `r`.
- [x] Same test, several tiles stay rejected: `-image_offset {5,3}` with `-tile_size {16,16}`
      (3x2 tiles), and `-image_offset {5,3} -tile_offset {2,1} -tile_size {39,23}` (2x1 tiles,
      one sample short of a single tile), parse and then return `Error::Unsupported` from
      `decode`, with "tile" in the message.
- [x] The test prints how many streams it verified. Run it with `--nocapture` and keep the
      output: no `skipping:` line, the count, and the OpenJPH commit, for progress.md and the PR.
- [x] Commit three OpenJPH-made streams of about 1 KB under `fixtures/codestreams/`, each with a
      `.md` sibling giving the image formula, the exact `ojph_compress` command and the OpenJPH
      commit: an odd origin with 3 levels; an even origin with explicit precincts and small
      blocks; a straddling origin under PCRL. `tests/fixtures.rs` decodes them to the closed
      form and checks every reduced resolution against a pyramid built with the scalar
      `forward_53_at` / `inverse_53_at`. This is what CI runs, since CI has no OpenJPH.
      Amended while implementing (see progress.md): a fourth stream of 154 bytes, a 1x21
      image at (5, 0) whose two lower resolutions are empty, is committed as well; and the
      precinct stream is at `-image_offset {38,26}`, not `{6,10}`, so that its upper
      resolutions do not start in precinct 0.
- [x] `tests/fixtures.rs`, the tile-grid origin at an odd image origin, in CI: the odd-origin
      fixture is the 37x21 image at `-image_offset {5,3}`. Its four tile-grid fields are
      rewritten in memory to every tile-grid origin `SIZ` allows, `0..=5` by `0..=3`, with the
      smallest single tile. Each of the 24 streams must decode to the samples of the committed
      file at every resolution. (2, 1) is the case of the review. No fixture is committed
      for a tile-grid origin: the interop test above shows that such a rewrite is what
      OpenJPH itself writes.
- [x] Added while implementing: `tests/fixtures.rs` corrupts every byte of the four streams
      and truncates them at every length; nothing may panic. Streams that declare more than
      16 magnitude bits are left out (see the finding on 32-bit lifting in findings.md).
- **Status:** complete

### Phase 6: Benchmark, documentation, gates

- [x] `bench/rs/ndic-bench-cli/src/workloads/htj2k.rs`: register `transform/dwt53_inv_2048`
      (origin (0, 0)) and `transform/dwt53_inv_2048_origin` (origin (1, 1), odd at every
      level), following `dwt53_fwd`.
- [x] `scripts/bench-ab.sh --filter htj2k/` and `--filter transform/`: no regression on the
      existing rows. Quote only numbers from that one run.
- [x] Docs: `docs/architecture/codestream.md` (a section on the decoding scope and the canvas
      origin: one tile at any image origin and any tile-grid origin `SIZ` allows is accepted,
      several tiles are rejected, the writer emits origin 0 for both);
      `docs/architecture/range-access.md` (`rect` is image-relative; reduced sizes follow the
      `ceil` extents; chunk plans describe planes at the origin);
      `docs/architecture/wavelet-transform.md` (parity by absolute coordinate, the `_at` entry
      points, kernels unchanged); `docs/development/test-data.md` (the new fixtures and the
      wider interop matrix). No new page, so no `toc` change.
      Added while implementing: a paragraph in `docs/usage/cli.md` on what `--rect` counts
      from, and the `Unreleased` entries of `CHANGELOG.md` (the feature, and the breaking
      change to `ndic_codestream::geometry`, as the last breaking change was recorded).
- [x] Gates: `cargo fmt --all --check`; `cargo clippy --workspace --all-targets` with and
      without `--features ndic-zarr/zarrs,ndic-lift/serde`; `cargo test --workspace --features
      ndic-zarr/zarrs,ndic-lift/serde`; `cargo check -p ndic-zarr --target
      wasm32-unknown-unknown --features wasm`; `cargo doc --workspace --no-deps` without a new
      warning; `cd docs && NODE_OPTIONS=--dns-result-order=ipv4first npm run check`; the corpus
      test with the corpus fetched.
- [x] Unsafe check: `git diff` shows no hunk inside `mod neon` or `mod avx2`, and
      `grep -rnw unsafe --include='*.rs' crates bindings bench` finds no new code line
      (13 matching lines at the merge base).
      Amended in review pass 2 (Decisions Made, the overflow row): the scalar-tail argument
      of each lifting kernel in `mod portable`, `mod neon` and `mod avx2` now names the safe
      wrapping helpers `dwt::undo_update` / `dwt::undo_predict`. Those four hunks are the
      only ones inside the kernel modules; the `grep` count is unchanged.
- [x] Record results in progress.md and mark the acceptance criteria below.
- **Status:** complete

### Phase 7: Delivery

- [x] Commits in Conventional Commits form. The geometry signatures change, so the codestream
      commit is `feat(codestream)!: decode single-tile codestreams at a non-zero canvas origin`
      with a `BREAKING CHANGE:` footer naming `ndic_codestream::geometry`. The transform is
      `feat(htj2k): 5/3 transform at an arbitrary canvas origin`.
- [ ] The pull request says `Closes #36`, says that the OpenJPH interop test ran (commit of
      OpenJPH, number of streams, no skip), and lists what stays unsupported. It also says
      that a single tile is accepted at any tile-grid origin, which is wider than the task's
      first wording, and that this was decided at the plan review.
- **Status:** in_progress

The second item is not this stage's to finish: the workflow's pull-request stage opens the
pull request after the reviews. What it has to say is written out for it in progress.md, under
"For the pull request".

## Acceptance Criteria

- [x] A1. With the OpenJPH tools built, `cargo test -p ndic-codestream --test openjph_interop --
      --nocapture` prints no `skipping:` line and decodes every stream of the Phase 5 matrix
      bit-exactly at full resolution.
      **Met. Run of 2026-12-15 against OpenJPH `27f647d`: no `skipping:` line; "canvas origin: 49 ojph_compress streams decoded bit-exactly, 123 decodes compared" (`we_decode_ojph_compress_streams_at_a_canvas_origin`).**
- [x] A2. For the stated subset, `decode_to_resolution(r)` equals `ojph_expand -skip_res` in
      size and samples at every `r`, including a resolution of zero width.
      **Met. Same test: 74 of the 123 decodes are `-skip_res` ones, over 26 streams, the 1x21 image at (5, 0) with its 0x6 and 0x11 resolutions among them. In CI: `reduced_sizes_at_a_canvas_origin_are_those_openjph_writes` in `tests/fixtures.rs`.**
- [x] A3. Tile grid. (a) A single-tile stream decodes whatever its tile-grid origin:
      `ojph_compress -image_offset {5,3} -tile_offset {2,1}` decodes bit-exactly at full and at
      every reduced resolution, and the other rows of the Phase 5 tile-grid table (equal to
      the image origin, mixed per axis, the smallest single tile, with precincts, straddling
      2^15) decode bit-exactly at full resolution. (b) A stream with several tiles returns
      `Error::Unsupported` with "tile" in the message: `-tile_size {16,16}` and the 2x1 case in
      the interop test, the two-tile `SIZ` patches in `canvas_origin.rs`. (c) A tile-grid
      origin past the image origin is still `Error::Codestream`. (d) Without OpenJPH, in CI:
      the 24 rewritten tile-grid origins of the odd-origin fixture decode to the samples of the
      committed file.
      **Met. (a) `we_decode_a_single_tile_at_any_tile_grid_origin`: 7 streams, 17 decodes, each differing from its default-tile-grid twin only in bytes 24..40. (b) `several_tiles_stay_unsupported` in `openjph_interop.rs` (4 streams) and in `canvas_origin.rs`. (c) `a_tile_grid_past_the_image_origin_is_malformed`. (d) `the_tile_grid_origin_of_a_single_tile_changes_nothing` in `tests/fixtures.rs`, 24 origins.**
- [x] A4. The geometry tests of Phase 3 pass without OpenJPH: brute-force agreement for bands,
      code-blocks, precincts and all five packet orders at random origins.
      **Met. `geometry::tests`, 16 tests, 5 of them property tests against brute force (`prop_packet_order_is_the_walk_of_the_standard` for the five orders). Five wrong geometries each fail 2 to 6 of them.**
- [x] A5. The transform tests of Phase 2 pass without OpenJPH: the scalar pair round-trips at
      every parity, the SIMD lane equals the scalar one bit-exactly, and both equal the
      existing functions at origin (0, 0).
      **Met. `cargo test -p ndic-htj2k`, 35 + 3 + 1: `roundtrips_at_every_origin`, `prop_roundtrips_at_any_origin`, `inverse_at_an_origin_matches_scalar_bit_exactly`, `at_the_origin_the_transform_is_the_anchored_one`, `inverse_at_the_origin_is_the_anchored_inverse`.**
- [x] A6. A stream moved by a `SIZ` patch gives the same decode, packet index, thumbnail plans,
      prefix decodes and region plan as the original, for every row of the Phase 4 tile-grid
      table, the tile size of `u32::MAX` included.
      **Met. `tests/canvas_origin.rs`, 6 tests: `a_moved_stream_decodes_and_plans_as_the_original` (six single-tile grids, the `u32::MAX` tile included) and `a_moved_stream_with_several_precincts_keeps_its_packet_order`.**
- [x] A7. The three committed OpenJPH fixtures decode to their closed form at full resolution
      and to the reference pyramid at every reduced resolution, in CI, without OpenJPH.
      **Met, for four fixtures (the plan had three; see Phase 5). `openjph_streams_at_a_canvas_origin_decode_to_their_image` in `tests/fixtures.rs`; it fails under both reader mutations tried.**
- [x] A8. Zero-origin behaviour is unchanged: `tests/fixtures.rs` byte-stability and the
      round-trip, range-plan, malformed, Zarr and CLI suites pass with their expectations
      untouched; the corpus test still reports 7 bit-exact files and the same 3 skipped.
      **Met. `cargo test --workspace --features ndic-zarr/zarrs,ndic-lift/serde`: 320 passed, 0 failed, over 36 targets, with no expectation of an existing test edited. Corpus: 7 bit-exact, the same 3 skipped. The compression ratios of all 72 `htj2k/*` benchmark rows equal the base's.**
- [x] A9. `scripts/bench-ab.sh` reports no regression on the existing `htj2k/*` and
      `transform/*` rows, and the two new `transform/dwt53_inv_2048*` rows are registered.
      **Met as the gate defines it, with a reservation. `scripts/bench-ab.sh` exited 0 for `--filter transform/` (44 rows, 22 of them the new ones) and `--filter htj2k/` (72 rows): no row regressed. The machine was too loaded for the report to show more than that; the measured spread and a second comparison are in progress.md, Phase 6.**
- [x] A10. No new `unsafe`, no new `allow(unsafe_code)`, no `unsafe` scope widened, no edit
      to the vector code or the `unsafe` blocks of the two `core::arch` modules, workspace
      lints untouched. (First worded "no edit inside the two `core::arch` modules"; widened
      to this in review pass 2, when the overflow fix of Decisions Made had to reach the
      scalar tails.)
      **Met. `grep -rnw unsafe` finds 13 lines, as at the merge base. Inside the kernel modules `git diff` of `dwt/simd.rs` has four hunks (lines 67, 164, 176 and 262 of the new file), which replace the scalar tails of the two inverse kernels, `update_sub` and `predict_add`, with the safe `const fn` `dwt::undo_update` and `dwt::undo_predict`: one hunk for both loops of `mod portable`, one per kernel in `mod neon`, one for both kernels in `mod avx2`. The tail is the argument of an `unsafe` call that was already there; no vector intrinsic, `SAFETY` comment or `unsafe` block changed. The other hunks are the header, the import, `synthesize_row`, and additions after it, `inverse_level` and `inverse_53`. No `Cargo.toml` changed.**
- [x] A11. The gates of Phase 6 pass: format, clippy pedantic on all targets, the workspace
      tests with CI's features, the `wasm32` check, the docs check.
      **Met. `cargo fmt --all --check`; `cargo clippy --workspace --all-targets` with and without the features, and with `-D warnings`; the workspace tests; `cargo check -p ndic-zarr --target wasm32-unknown-unknown --features wasm`; `npm run check` in `docs/` (exit 0). `cargo doc` gives 6 warnings, all in lines this branch did not write.**
- [x] A12. The headers of `geometry.rs`, `reader.rs`, `dwt/mod.rs` and `dwt/simd.rs` and the
      four documentation pages state the new scope, and none still says the reader or the
      geometry needs a canvas at the origin (`grep -rni "anchored at\|offset-canvas" crates
      docs/architecture` lists only statements that are still true).
      **Met. The grep lists eight lines: six say that a partition is anchored at coordinate 0, and two describe the entry points that take a plane anchored at the origin. None says the reader or the geometry needs one.**
- [x] A13. No Part 2 marker is read or written, no error enum is added, every new fallible
      function returns `ndic_core::Result`.
      **Met. The diff adds no `enum` and no marker; `forward_53_at`, `inverse_53_at` and the reader's functions return `ndic_core::Result`.**
- [ ] A14. The pull request says `Closes #36`, reports that the interop test ran, and states
      the tile-grid scope: one tile at any tile-grid origin, several tiles unsupported.
      **Not yet: there is no pull request at this stage. The statements it must carry are in
      progress.md, "For the pull request".**

## Risks

| Risk | Mitigation |
| --- | --- |
| The zero-origin decode gets slower | The existing transform functions are not edited and origin (0, 0) returns into them at once. Geometry adds a few integer operations per packet and per block. The decode rows of `bench-ab.sh` gate it. |
| The odd-parity synthesis is wrong in a detail band | Only the low-pass path was checked while planning. The scalar reference is written from the T.800 equations and the SIMD lane is compared with it; the interop matrix is the judge. |
| Empty resolutions and one-sample lines | Named cases in the unit tests and in the interop matrix (1x21 at (5, 0), 1x1 at (1, 1), (2, 2), (3, 3)). |
| The interop test passes because it skipped | It prints a count; the run with `--nocapture` is recorded; the fixtures cover CI. |
| `wasm32`: 32-bit `usize` and coordinates near 2^32 | Halving with `div_ceil(2)`, positions in `u64` as `packet_sequence` already does, and the `wasm32` check in the gates. |
| A byte-mutated `XOsiz` now decodes with packets that do not fit | `tests/malformed.rs` already mutates those bytes; it must still pass. No index may be derived from packet data without a bound, as today. |
| API break in `ndic_codestream::geometry` | Declared in the commit footer. The module is used only by the reader and the writer in this repository. |
| The tile-grid origin leaks into a formula after all | Measured not to in OpenJPH (46 streams, byte-identical outside the tile-grid fields). The geometry is given the image area only, never `XTOsiz`, `YTOsiz`, `XTsiz` or `YTsiz`: `Canvas` is built from `XOsiz`, `YOsiz`, `Xsiz`, `Ysiz`. The Phase 4 table and the 24 rewrites of Phase 5 would catch a leak. |
| `XTOsiz + XTsiz` wraps in `u32` and panics in a debug build | No code computes it; `tile_grid()` subtracts. The `u32::MAX` tile-size row of Phase 4 runs in the debug test profile. |
| A wider guard lets a hostile `SIZ` further in | The reader reads the tile-grid fields in `tile_grid()` and nowhere else, and a single tile of any size at tile-grid origin (0, 0) is accepted today. `Siz::parse` still rejects a tile-grid origin past the image origin. `tests/malformed.rs` mutates every byte of `SIZ`, one at a time. |

Known limits that remain, to be written in the docs: several tiles (issue #37), component
subsampling, irreversible streams, PCRL / CPRL with explicit precincts, and chunk-level
`RangeIndex` plans, which describe planes at the origin (the `htj2k` chunk header carries no
origin, so the `decoded_size` of a chunk thumbnail is not adjusted for a plane that has one).

## Sizing

One focused session. About 250 lines in `ndic-htj2k`, 250 in `ndic-codestream`, and the tests.
If it had to be split, the cut is after Phase 2: the transform is self-contained and testable
alone, but that pull request would not close the issue.

## Key Questions

All four were answered at the plan gate on 2026-12-15.

1. Should a single-tile stream with any valid tile-grid origin be accepted, instead of only
   (0, 0) and the image origin? **Revised by the reviewer: yes, any.** With one tile it enters
   no formula, OpenJPH decodes such streams, and the restriction bought nothing. Several tiles
   stay `Error::Unsupported`.
2. Is the breaking signature change in `ndic_codestream::geometry` acceptable? **Approved as
   planned:** yes, declared with `!` and a footer.
3. May OpenJPH-made streams be committed as fixtures? **Approved as planned:** three of about
   1 KB with their provenance, because CI has no OpenJPH.
4. Should `region`'s `rect` be image-relative or on the reference grid? **Approved as
   planned:** image-relative, which leaves every existing plan unchanged.

## Open Questions

None. I agree with the revision: the measurement made for it (Context) confirms the reviewer's
reason. Two things in this revision go beyond the four items the review named. Both follow from
it and are stated here so they are not silent:

- **A tile-grid origin past the image origin stays an error**, `Error::Codestream` from
  `Siz::parse`. "Any tile-grid origin that `SIZ` allows" does not include it, OpenJPH refuses
  it too, and the code that rejects it is not touched. If it should instead be tolerated, that
  is a change to the parser and a separate decision.
- **One test was added for CI**: the 24 in-memory rewrites of the odd-origin fixture (Phase 5).
  The case the review names, `-image_offset {5,3}` with `-tile_offset {2,1}`, is otherwise
  checked only by the interop test, which CI skips. It needs no new fixture and can be dropped
  without touching anything else.

## Decisions Made

| Decision | Rationale |
| --- | --- |
| A single tile is accepted at any tile-grid origin `SIZ` allows; the guard is `tile_grid() != (1, 1)` alone | Plan gate, 2026-12-15. The tile-grid origin enters no formula for one tile (measured), so one message, for several tiles, is all that is left |
| No encoder support for a non-zero origin | No test needs it; it is not a few lines; nothing here would call it (Design, point 4) |
| New transform functions beside the old ones, not a generalisation of them | The untouched code is the proof that the zero-origin path did not move |
| Scalar `forward_53_at` is public although only tests call it | It is the reference for the reduced-resolution tests in `ndic-codestream`, as `forward_53` already is |
| Geometry takes a `Canvas`, old signatures removed | Extents depend on absolute coordinates; a width cannot carry them |
| Range paths tested with our own streams moved by a `SIZ` patch | OpenJPH writes no `PLT`, so its streams cannot reach `packet_index` |
| Interop uses 1 level or more | OpenJPH does not round-trip its own 0-level output on the test image, at any origin |
| A fourth committed stream, for an empty resolution | Without it CI never takes the reader's early return for a resolution of no sample, nor a one-sample line at an odd coordinate. 154 bytes |
| The precinct fixture sits at (38, 26), past the first 16x16 precinct | At (6, 10) every resolution started in precinct 0, and the fixture tests still passed with the reader's precinct index made relative. Measured by mutation; see progress.md |
| The overflow of the 32-bit inverse lifting on hostile magnitudes is fixed here, by wrapping every inverse lifting step | First deferred: the same at any origin, and a full fix edits the scalar tails inside `mod neon` and `mod avx2`. Reversed in review pass 2: the odd start this branch adds made one corrupt byte enough to panic a debug build, and wrapping only the odd path still panicked on the portable lane. The tails are safe code, no `unsafe` scope moved, and the release lifting loops compile to the same instructions |
| The benchmark gate is reported with the spread measured around it | On a host loaded by other work the report showed functions the branch does not edit up to 47 % faster. A pass that cannot see a 10 % change is said to be one |

## Errors Encountered

| Error | Attempt | Resolution |
| --- | --- | --- |
| `gh issue view 36` printed nothing in its default format | 1 | Used `--json title,body,comments` |
| Two expectations of my own transform tests were wrong (a `level_span` value, the details of a ramp at an odd start) | 1 | Fixed the tests after checking by hand; the code was right |
| The new corruption test panicked: "attempt to add with overflow" in `synthesize_row_odd`, on the odd fixture with the `QCD` exponent at byte 82 set to 31 | 1 | Not an origin defect: `dwt::inverse_53` and `dwt::simd::inverse_53` panic the same way on a plane of 2^30. Left as it is and reported; the test does not decode a stream that declares more than 16 magnitude bits. Review pass 2 made the lifting wrap and removed that bound |
| With the reader's precinct index made relative, the fixture tests still passed | 1 | The precinct fixture started in precinct 0 at every resolution. Regenerated at (38, 26); the mutation now fails `openjph_streams_at_a_canvas_origin_decode_to_their_image` |

## Notes

- Do not edit `fidfab/`, `.fabro/` or `.github/workflows/`. Nothing here needs them.
- `docs/plans/` pages need no frontmatter and no `toc` entry.
- The three-way mirror rule covers `codec_series` only. This task does not touch it. The
  Python and TypeScript bindings reach the reader through the Rust core; their suites run in CI.
- OpenJPH and the conformance corpus are under the git-ignored `target/tools/`.
