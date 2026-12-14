# Task Plan: Decode codestreams whose canvas origin is not (0, 0) (issue #36)

## Goal

`ndic-codestream` decodes single-tile Part 1 / Part 15 HT codestreams whose image origin
(`XOsiz`, `YOsiz`) is not zero, at full and reduced resolution and through the range and region
plans, with exactly the samples OpenJPH gives, for origins of every parity. Closes
[issue #36](https://github.com/fideus-labs/nd-image-codecs/issues/36).

## Next Step

Phase 2, first item: add the scalar `forward_53_at` and `inverse_53_at` to
`crates/ndic-htj2k/src/dwt/mod.rs`, with their tests.

## Current Phase

Phase 2 (Phase 1, discovery and this plan, is complete)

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

## Design

The image area is `[x0, x1) x [y0, y1) = [XOsiz, Xsiz) x [YOsiz, Ysiz)`. With one tile and no
subsampling it is also the tile and every tile-component. `N` is the `COD` level count.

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

One tile (`tile_grid() == (1, 1)`), any `XOsiz`, `YOsiz`, and a tile-grid origin
(`XTOsiz`, `YTOsiz`) that is (0, 0), as OpenJPH writes, or equal to the image origin, as the
construction of the issue writes. Anything else stays `Error::Unsupported`, with one message for
multiple tiles and one for the tile-grid origin, both containing the word "tile" (the corpus
test reads it).

## Phases

### Phase 1: Discovery and plan

- [x] Read the issue, the reader, the geometry, both DWT lanes, the range planner, the tests
- [x] Build OpenJPH, measure its `SIZ` shape, reduced sizes and degenerate cases
- [x] Check the lifting rules against OpenJPH with a model
- [x] Write findings.md and this plan
- **Status:** complete

### Phase 2: 5/3 transform at an origin (`ndic-htj2k`)

- [ ] `dwt/mod.rs`: `pub fn forward_53_at` and `pub fn inverse_53_at`
      `(plane, origin: (usize, usize), width, height, levels)`, the scalar reference for any
      origin. Level `l` works on `[ceil(x0/2^l), ceil(x1/2^l))` by `[ceil(y0/2^l), ..)`,
      obtained by halving with `div_ceil(2)` as `level_dims` does (no shift by a level count).
      Low samples are the even absolute coordinates and are stored first. A one-sample line at
      an odd coordinate is doubled on analysis and `>> 1` on synthesis. Empty level regions are
      skipped. Pass order as today. `forward_53` and `inverse_53` are not edited.
- [ ] `dwt/simd.rs`: `pub fn inverse_53_at`, same signature. Origin (0, 0) returns
      `inverse_53(..)`. Otherwise, per level: both start coordinates even calls the existing
      `inverse_level`; any other parity calls the new `inverse_level_at`, which uses the same
      row kernels, `split_three`, `lift_band`, and a new `synthesize_row_odd`. The `high`
      scratch holds `height.div_ceil(2)` rows. findings.md has the odd-start equations.
- [ ] Tests in `dwt/mod.rs`: at origin (0, 0) the `_at` pair equals `forward_53` /
      `inverse_53`; `inverse_53_at(forward_53_at(x)) == x` over sizes (1x1, 1xn, nx1, 2x2, odd,
      65x33) by origins (all four parities, (5, 3), (6, 10), (32767, 65535)) by levels 0..=5,
      plus a proptest; hand-computed lines (one sample at an odd coordinate, two samples at an
      odd start, a DC plane at an odd origin has zero details); a transform at an origin that
      is a multiple of `2^levels` equals the transform at (0, 0).
- [ ] Tests in `dwt/simd.rs`: `simd::inverse_53_at` equals the scalar `inverse_53_at`
      bit-exactly over the same matrix, with rows on both sides of `LONG_BAND` (128);
      `inverse_level_at` with even parity equals `inverse_level`.
- [ ] Module headers of `dwt/mod.rs` and `dwt/simd.rs` state the new scope (5/3 at any origin;
      9/7 and the forward SIMD lane at the origin only).
- [ ] `cargo test -p ndic-htj2k` and `cargo clippy -p ndic-htj2k --all-targets` are clean
- **Status:** pending

### Phase 3: Geometry on the reference grid (`ndic-codestream::geometry`)

- [ ] A small `Canvas { x0, y0, x1, y1 }` value with `at_origin(width, height)`, `width()`,
      `height()` and a method giving the area after `k` halvings. Coordinates up to
      `u32::MAX` must not overflow on `wasm32`: halve with `div_ceil(2)`, never
      `v + (1 << k) - 1`, and never shift by `k` in `usize`.
- [ ] `bands_of_resolution(canvas, levels, res)`: extents from the Design table. `Band` keeps
      `x0`, `y0` (Mallat position) and `w`, `h`, and gains `tbx0`, `tby0` (origin on the band's
      own grid).
- [ ] `Band::grid` and `Band::block_rect`: columns `floor(tbx0/cb) ..< ceil(tbx1/cb)`;
      `block_rect` still returns a band-local rectangle, clipped to the band on all four sides.
- [ ] `precinct_grid(canvas, levels, res, ppx, ppy)` returns the first precinct index and the
      count per axis. `precinct_block_range` takes the band and the precinct's absolute index
      and returns an empty range when the precinct holds no sample of the band.
- [ ] `packet_sequence`: PCRL and CPRL sort by the visit position of the Design table. The
      other three orders are unchanged.
- [ ] `writer.rs`: call sites pass `Canvas::at_origin(width, height)`. No other writer change.
- [ ] Module header of `geometry.rs`: T.800 B.5 to B.7 and B.12 on the reference grid, for one
      tile at any origin; the doc of `packet_sequence` loses "anchored at the origin".
- [ ] Tests in `geometry.rs`, none needing OpenJPH (acceptance criterion A4): the existing four
      tests keep their expected numbers at origin (0, 0); a hand-checked case (`[5, 42) x
      [3, 24)`, 3 levels: resolutions 37x21, 18x10, 9x5, 5x2, the sizes OpenJPH gave); and
      property tests over random canvases, levels, block sizes and precinct exponents:
      bands equal a brute-force count of even and odd coordinates and tile the plane;
      block rectangles tile each band and no block crosses a multiple of the block size;
      every block of every band belongs to exactly one precinct of its resolution;
      `packet_sequence` equals a brute-force walk of the T.800 B.12.1 loops for all five
      orders; moving the canvas by a multiple of `2^(N + PP)` changes nothing.
- **Status:** pending

### Phase 4: Reader, range plans, CLI

- [ ] `reader.rs` `check_supported`: the guard of "Supported `SIZ`" above, two messages.
- [ ] `reader.rs`: a public `Codestream::canvas()`; `decode_to_resolution` uses it for the
      plane size, the bands, the precinct grid (absolute index = first + position), the output
      region and its origin, and calls `dwt::simd::inverse_53_at`. An empty output resolution
      returns `Decoded` with its zero width or height and empty planes, as OpenJPH writes a
      0-wide image, without calling the transform. Module header updated.
- [ ] `range.rs`: `RangeIndex` records the plane origin ((0, 0) for a chunk).
      `from_codestream` sets `dims` to the image size. `resolution_for` uses the `ceil` extents
      and never picks an empty resolution. `region`: `rect` is relative to the image's first
      sample; resolution extents and the precinct hit test use absolute coordinates. Plans for
      origin (0, 0) stay byte-identical.
- [ ] `crates/ndic-cli/src/commands.rs`: `ndic inspect` prints the origin when it is not zero.
- [ ] New `crates/ndic-codestream/tests/canvas_origin.rs`, no OpenJPH needed. Our writer's
      streams (all five progression orders; 190x121 with 4 levels; 140000x2, which has several
      precincts) get their `SIZ` patched to an origin that is a multiple of `2^(N + 15)`, in
      both accepted tile-grid shapes. The moved stream must give the same decode, the same
      `packet_index`, the same thumbnail plans and prefix decodes, and the same `region` plan
      as the original. Also: a tile-grid origin strictly between 0 and the image origin and a
      two-tile `SIZ` are `Error::Unsupported`.
- [ ] Unit tests in `range.rs`: decoded sizes of thumbnail plans at an odd origin; the region
      hit test at an odd origin against a brute-force list of precincts.
- [ ] `tests/malformed.rs` passes unchanged (its byte mutations now reach the new geometry).
- **Status:** pending

### Phase 5: OpenJPH interop and committed fixtures

- [ ] Build the tools if absent, as `scripts/ht-differential.sh` documents
      (`scripts/fetch-conformance.sh --with-tools` runs the same build without the block-coder
      oracle). They are already in this sandbox's `target/tools/`.
- [ ] `tests/openjph_interop.rs`: a new test over `ojph_compress -image_offset {x,y}` streams.
      Each must parse, report the origin, and decode bit-exactly. The matrix:
      (0, 0) as control; odd in x only, in y only, in both ((1, 0), (0, 1), (5, 3)); even and
      not a power of two ((6, 10)); multiples of 2^N ((32, 96) with 5 levels); the issue's rows
      ((512, 64), (64, 0)); a large odd origin ((65535, 131071)); non-square images; 1, 2, 3
      and 5 levels; 8 and 16 bit; `-block_size {16,8}` with `-precincts {32,32},{64,32}`;
      LRCP, RLCP, RPCL, PCRL, CPRL; an origin that straddles 2^15 ((32760, 32765)) under RPCL,
      PCRL and CPRL, once with three components; the shapes 1x21 at (5, 0), 37x1 at (0, 7),
      1x1 at (1, 1), (3, 3) and (2, 2), 2x2 at (1, 1); and `-tile_offset` equal to the image
      offset.
- [ ] Same test: for a subset that includes the odd, the precinct, the straddling and the
      empty-resolution cases, `decode_to_resolution(r)` equals `ojph_expand -skip_res` in size
      and samples at every `r`.
- [ ] Same test: `-tile_offset {2,1}` with `-image_offset {5,3}`, and `-tile_size {16,16}`,
      are `Error::Unsupported`.
- [ ] The test prints how many streams it verified. Run it with `--nocapture` and keep the
      output: no `skipping:` line, the count, and the OpenJPH commit, for progress.md and the PR.
- [ ] Commit three OpenJPH-made streams of about 1 KB under `fixtures/codestreams/`, each with a
      `.md` sibling giving the image formula, the exact `ojph_compress` command and the OpenJPH
      commit: an odd origin with 3 levels; an even origin with explicit precincts and small
      blocks; a straddling origin under PCRL. `tests/fixtures.rs` decodes them to the closed
      form and checks every reduced resolution against a pyramid built with the scalar
      `forward_53_at` / `inverse_53_at`. This is what CI runs, since CI has no OpenJPH.
- **Status:** pending

### Phase 6: Benchmark, documentation, gates

- [ ] `bench/rs/ndic-bench-cli/src/workloads/htj2k.rs`: register `transform/dwt53_inv_2048`
      (origin (0, 0)) and `transform/dwt53_inv_2048_origin` (origin (1, 1), odd at every
      level), following `dwt53_fwd`.
- [ ] `scripts/bench-ab.sh --filter htj2k/` and `--filter transform/`: no regression on the
      existing rows. Quote only numbers from that one run.
- [ ] Docs: `docs/architecture/codestream.md` (a section on the decoding scope and the canvas
      origin: what is accepted, what is rejected, that the writer emits origin 0);
      `docs/architecture/range-access.md` (`rect` is image-relative; reduced sizes follow the
      `ceil` extents; chunk plans describe planes at the origin);
      `docs/architecture/wavelet-transform.md` (parity by absolute coordinate, the `_at` entry
      points, kernels unchanged); `docs/development/test-data.md` (the new fixtures and the
      wider interop matrix). No new page, so no `toc` change.
- [ ] Gates: `cargo fmt --all --check`; `cargo clippy --workspace --all-targets` with and
      without `--features ndic-zarr/zarrs,ndic-lift/serde`; `cargo test --workspace --features
      ndic-zarr/zarrs,ndic-lift/serde`; `cargo check -p ndic-zarr --target
      wasm32-unknown-unknown --features wasm`; `cargo doc --workspace --no-deps` without a new
      warning; `cd docs && NODE_OPTIONS=--dns-result-order=ipv4first npm run check`; the corpus
      test with the corpus fetched.
- [ ] Unsafe check: `git diff` shows no hunk inside `mod neon` or `mod avx2`, and
      `grep -rnw unsafe --include='*.rs' crates bindings bench` finds no new code line
      (13 matching lines at the merge base).
- [ ] Record results in progress.md and mark the acceptance criteria below.
- **Status:** pending

### Phase 7: Delivery

- [ ] Commits in Conventional Commits form. The geometry signatures change, so the codestream
      commit is `feat(codestream)!: decode single-tile codestreams at a non-zero canvas origin`
      with a `BREAKING CHANGE:` footer naming `ndic_codestream::geometry`. The transform is
      `feat(htj2k): 5/3 transform at an arbitrary canvas origin`.
- [ ] The pull request says `Closes #36`, says that the OpenJPH interop test ran (commit of
      OpenJPH, number of streams, no skip), and lists what stays unsupported.
- **Status:** pending

## Acceptance Criteria

- [ ] A1. With the OpenJPH tools built, `cargo test -p ndic-codestream --test openjph_interop --
      --nocapture` prints no `skipping:` line and decodes every stream of the Phase 5 matrix
      bit-exactly at full resolution.
- [ ] A2. For the stated subset, `decode_to_resolution(r)` equals `ojph_expand -skip_res` in
      size and samples at every `r`, including a resolution of zero width.
- [ ] A3. A stream with several tiles, and a stream whose tile-grid origin is neither (0, 0)
      nor the image origin, return `Error::Unsupported` with a message that names tiles. A
      stream whose tile-grid origin equals its image origin decodes.
- [ ] A4. The geometry tests of Phase 3 pass without OpenJPH: brute-force agreement for bands,
      code-blocks, precincts and all five packet orders at random origins.
- [ ] A5. The transform tests of Phase 2 pass without OpenJPH: the scalar pair round-trips at
      every parity, the SIMD lane equals the scalar one bit-exactly, and both equal the
      existing functions at origin (0, 0).
- [ ] A6. A stream moved by a `SIZ` patch gives the same decode, packet index, thumbnail plans,
      prefix decodes and region plan as the original (Phase 4).
- [ ] A7. The three committed OpenJPH fixtures decode to their closed form at full resolution
      and to the reference pyramid at every reduced resolution, in CI, without OpenJPH.
- [ ] A8. Zero-origin behaviour is unchanged: `tests/fixtures.rs` byte-stability and the
      round-trip, range-plan, malformed, Zarr and CLI suites pass with their expectations
      untouched; the corpus test still reports 7 bit-exact files and the same 3 skipped.
- [ ] A9. `scripts/bench-ab.sh` reports no regression on the existing `htj2k/*` and
      `transform/*` rows, and the two new `transform/dwt53_inv_2048*` rows are registered.
- [ ] A10. No new `unsafe`, no new `allow(unsafe_code)`, no edit inside the two `core::arch`
      modules, workspace lints untouched.
- [ ] A11. The gates of Phase 6 pass: format, clippy pedantic on all targets, the workspace
      tests with CI's features, the `wasm32` check, the docs check.
- [ ] A12. The headers of `geometry.rs`, `reader.rs`, `dwt/mod.rs` and `dwt/simd.rs` and the
      four documentation pages state the new scope, and none still says the reader or the
      geometry needs a canvas at the origin (`grep -rni "anchored at\|offset-canvas" crates
      docs/architecture` lists only statements that are still true).
- [ ] A13. No Part 2 marker is read or written, no error enum is added, every new fallible
      function returns `ndic_core::Result`.
- [ ] A14. The pull request says `Closes #36` and reports that the interop test ran.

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

Known limits that remain, to be written in the docs: several tiles (issue #37), component
subsampling, irreversible streams, PCRL / CPRL with explicit precincts, and chunk-level
`RangeIndex` plans, which describe planes at the origin (the `htj2k` chunk header carries no
origin, so the `decoded_size` of a chunk thumbnail is not adjusted for a plane that has one).

## Sizing

One focused session. About 250 lines in `ndic-htj2k`, 250 in `ndic-codestream`, and the tests.
If it had to be split, the cut is after Phase 2: the transform is self-contained and testable
alone, but that pull request would not close the issue.

## Key Questions

1. Should a single-tile stream with any valid tile-grid origin be accepted, instead of only
   (0, 0) and the image origin? Planned: only those two, as the task asks. For one tile the
   tile-grid origin enters no formula, so widening it later is a change of the guard alone.
2. Is the breaking signature change in `ndic_codestream::geometry` acceptable? Planned: yes,
   declared with `!` and a footer. The alternative, keeping `(width, height)` wrappers, keeps
   alive the exact misuse the issue reports.
3. May OpenJPH-made streams be committed as fixtures? They are the first fixtures our own
   writer cannot regenerate. Planned: yes, three of about 1 KB with their provenance, because
   CI has no OpenJPH.
4. Should `region`'s `rect` be image-relative or on the reference grid? Planned:
   image-relative, which leaves every existing plan unchanged.

## Decisions Made

| Decision | Rationale |
| --- | --- |
| No encoder support for a non-zero origin | No test needs it; it is not a few lines; nothing here would call it (Design, point 4) |
| New transform functions beside the old ones, not a generalisation of them | The untouched code is the proof that the zero-origin path did not move |
| Scalar `forward_53_at` is public although only tests call it | It is the reference for the reduced-resolution tests in `ndic-codestream`, as `forward_53` already is |
| Geometry takes a `Canvas`, old signatures removed | Extents depend on absolute coordinates; a width cannot carry them |
| Range paths tested with our own streams moved by a `SIZ` patch | OpenJPH writes no `PLT`, so its streams cannot reach `packet_index` |
| Interop uses 1 level or more | OpenJPH does not round-trip its own 0-level output on the test image, at any origin |

## Errors Encountered

| Error | Attempt | Resolution |
| --- | --- | --- |
| `gh issue view 36` printed nothing in its default format | 1 | Used `--json title,body,comments` |

## Notes

- Do not edit `fidfab/`, `.fabro/` or `.github/workflows/`. Nothing here needs them.
- `docs/plans/` pages need no frontmatter and no `toc` entry.
- The three-way mirror rule covers `codec_series` only. This task does not touch it. The
  Python and TypeScript bindings reach the reader through the Rust core; their suites run in CI.
- OpenJPH and the conformance corpus are under the git-ignored `target/tools/`.
