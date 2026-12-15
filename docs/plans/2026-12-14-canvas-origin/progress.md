# Progress Log

Chronological record for [issue #36](https://github.com/fideus-labs/nd-image-codecs/issues/36).
The plan is in `task_plan.md`, the evidence in `findings.md`.

## Session: 2026-12-14

### Phase 1: Discovery and plan

- **Status:** complete
- **Started:** 2026-12-14
- Actions taken:
  - Read the issue and the code it names: `reader.rs`, `geometry.rs`, `packet.rs`, `range.rs`,
    `writer.rs`, `markers.rs`, `container.rs`, both lanes of `ndic-htj2k::dwt`, the tests of
    `ndic-codestream`, the benchmark workloads, the architecture pages.
  - Built OpenJPH 0.33 (commit `27f647d`) under `target/tools/openjph` with the commands of
    `scripts/ht-differential.sh`, and fetched the conformance corpus with
    `scripts/fetch-conformance.sh`. Both directories are git-ignored.
  - Measured what `ojph_compress -image_offset` writes, the reduced sizes `ojph_expand
    -skip_res` returns, the degenerate shapes, the options of the planned interop matrix, and
    that packet bytes do not change when the origin moves by a multiple of `2^(N + 15)`.
  - Checked the lifting rules at an origin against OpenJPH with a Python model (12 cases,
    bit-exact on the low-pass path). The scripts are scratch files outside the repository.
  - Read OpenJPH's sources for the band extents, the precinct grid, the per-precinct block
    ranges, the visit position of a precinct and the one-sample rule.
  - Read refkv pull request 267 for the `SIZ` the motivating construction writes.
  - Wrote `findings.md` and `task_plan.md`.
- Files created/modified:
  - `docs/plans/2026-12-14-canvas-origin/task_plan.md`
  - `docs/plans/2026-12-14-canvas-origin/findings.md`
  - `docs/plans/2026-12-14-canvas-origin/progress.md`
  - No source file was changed.

## Session: 2026-12-15

### Plan review and revision

- **Status:** complete
- The plan gate approved decisions 2, 3 and 4 as planned and revised decision 1: a single tile
  is accepted at any tile-grid origin `SIZ` allows, not only (0, 0) and the image origin.
  Several tiles stay `Error::Unsupported`.
- Actions taken:
  - Read `Siz::parse` and `Siz::tile_grid()`: a tile-grid origin past the image origin is
    already `Error::Codestream`, so the guard becomes `tile_grid() != (1, 1)` alone.
  - Measured with OpenJPH that the tile-grid origin of a single tile changes four `SIZ` fields
    and nothing else (46 streams in 9 groups), that 24 header rewrites of one stream decode to
    the same image, and which shapes OpenJPH refuses. Results are in the table below and in
    findings.md.
  - Read the `SIZ` of every corpus file: the wider guard changes nothing in the corpus test.
  - Corrected one planned interop case while writing it: the reader rejects PCRL and CPRL with
    explicit precincts, so the tile-grid case with `-precincts` uses RPCL.
  - Revised `task_plan.md` (see its "Plan Review" section for the list) and `findings.md`.
- Files created/modified:
  - `docs/plans/2026-12-14-canvas-origin/task_plan.md`
  - `docs/plans/2026-12-14-canvas-origin/findings.md`
  - `docs/plans/2026-12-14-canvas-origin/progress.md`
  - No source file was changed.

### Phase 2: 5/3 transform at an origin (`ndic-htj2k`)

- **Status:** complete
- Actions taken:
  - `dwt/mod.rs`: `level_span` (one axis after `l` halvings, by `div_ceil(2)`), the odd-start
    lines `ana_53_odd` / `syn_53_odd`, and the public scalar pair `forward_53_at` /
    `inverse_53_at`. `forward_53`, `inverse_53`, `ana_53`, `syn_53` are not edited.
  - `dwt/simd.rs`: `synthesize_row_odd`, `inverse_level_at` and the public `inverse_53_at`.
    Origin (0, 0) returns into `inverse_53`; a level whose two start coordinates are even
    calls the existing `inverse_level`. Nothing inside `mod neon`, `mod avx2`, `mod portable`,
    `synthesize_row`, `inverse_level` or `forward_level` changed, and there is no new `unsafe`.
  - `inverse_level_at` is written for any parity (the plan asked for the odd ones only): one
    formula with `p = y_odd`, where low row `j` is output row `2j + p`. With both parities
    even it is tested equal to `inverse_level`, which is the check the plan asked for.
  - Both origin-plus-size sums are `checked_add` and return `Error::InvalidArgument`.
  - Module headers of both files state the scope.
  - Two expectations of my own tests were wrong and were corrected, not the code: the halving
    of `usize::MAX - 1`, and a ramp at an odd start, whose first and last details have one
    neighbor and are not zero.
- Files created/modified:
  - `crates/ndic-htj2k/src/dwt/mod.rs`
  - `crates/ndic-htj2k/src/dwt/simd.rs`

### Phase 3: Geometry on the reference grid (`ndic-codestream::geometry`)

- **Status:** complete
- Actions taken:
  - `Canvas { x0, y0, x1, y1 }` with `at_origin`, `width`, `height`, `is_empty`, `reduced(k)`
    and `resolution(levels, res)`; it halves with `ndic_htj2k::dwt::level_span`.
  - `bands_of_resolution(canvas, levels, res)`: the low part is the even coordinates. `Band`
    gains `tbx0`, `tby0`.
  - `Band::grid` and `Band::block_rect` on the band's grid. `block_rect` no longer panics on a
    block outside the grid: it returns an empty rectangle.
  - `precinct_grid` returns a `PrecinctGrid { px0, py0, nx, ny }`. `precinct_block_range` takes
    the band and the precinct's absolute index.
  - `packet_sequence(progression, ncomps, levels, canvas, exp)`. Deviation from the plan,
    which kept a `grid` closure: the function now computes the grids itself from `canvas` and
    `exp`, because it needs the first precinct index and the image origin for the visit
    position, and a caller could pass a grid that disagrees with them.
  - Products of a cell index and a cell size are taken in `u64` (`clip_cell`): at the far end
    of the grid `(k + 1) * size` passes `u32::MAX`, which is `usize` on `wasm32`.
  - `writer.rs` passes `Canvas::at_origin(width, height)`. Nothing else in the writer changed.
  - Tests: the four old ones with their numbers; hand-checked cases (extents at (5, 3), block
    anchoring, an empty resolution, a first precinct with nothing of LH, straddling 2^15, the
    visit position at the image origin, the end of the grid); five property tests against
    brute force (bands, blocks and precinct membership, precinct counts, the packet order by
    the T.800 B.12.1 loops for the five orders, moving by whole cells).
  - Mutation check, then reverted: five wrong geometries (no clamp to the image origin, HL
    anchored like a low band, block grid anchored at the first sample, precinct count from the
    width, low band by `floor`) each fail 2 to 6 tests.
- Files created/modified:
  - `crates/ndic-codestream/src/geometry.rs`
  - `crates/ndic-codestream/src/writer.rs`

### Phase 4: Reader, range plans, CLI

- **Status:** complete
- Actions taken:
  - `reader.rs`: `check_supported` keeps `tile_grid() != (1, 1)` alone, message
    `multi-tile codestreams (AxB tiles)`. `Siz::parse` is not edited. New public
    `Codestream::canvas()` and `Codestream::precinct_grid(r)` (it was private and returned a
    pair). `decode_to_resolution` sizes the plane and the output from the canvas, takes each
    packet's precinct by its absolute index, returns empty planes for an empty resolution and
    calls `dwt::simd::inverse_53_at`.
  - `range.rs`: `RangeIndex` records the plane origin and has `origin()`. `from_codestream`
    sets `dims` to the image size. `resolution_for` uses the `ceil` extents and skips empty
    resolutions. `region` puts `rect` on the reference grid; the hit test is a private
    `precinct_hit`, so it can be tested without a stream.
  - Not in the plan, found while writing `region`: a rectangle on the first column of an image
    at an odd origin halves to one before the resolution's first sample. Both ends are now
    kept inside the resolution, so its first precinct is still fetched. At origin (0, 0) the
    lower clamp is 0 and the plans are what they were.
  - `ndic inspect` prints `image origin (x, y), image WxH; tile-grid origin (x, y)` under the
    `SIZ` line when any of the four is not zero. `--rect` help says image-relative.
  - `tests/canvas_origin.rs`: streams of our writer moved by `SIZ` rewrite, under the six tile
    grids of the plan's table (the plan's "mixed per axis" row is two), compared with the
    original through decodes at every resolution, the packet index, five thumbnail plans with
    their prefix decodes, the plane plan and 5 rectangles by every level. Several tiles are
    `Error::Unsupported` from `decode`, `decode_to_resolution`, `packet_index`,
    `RangeIndex::from_codestream` and `RangeIndex::region`. A tile-grid origin past the image
    origin is `Error::Codestream` from `parse`. One control: moved by one sample off a cell
    boundary, the same packets do not give the same image.
  - `tests/malformed.rs` is unchanged and passes.
- Files created/modified:
  - `crates/ndic-codestream/src/reader.rs`
  - `crates/ndic-codestream/src/range.rs`
  - `crates/ndic-codestream/tests/canvas_origin.rs` (new)
  - `crates/ndic-cli/src/commands.rs`, `crates/ndic-cli/src/plans.rs`

### Phase 5: OpenJPH interop and committed fixtures

- **Status:** complete
- Actions taken:
  - The tools were already built in `target/tools/openjph` (OpenJPH 0.33, commit `27f647d`).
  - `tests/openjph_interop.rs`: three new tests. They passed on their first run, so the
    reader was broken on purpose twice to see them fail, then restored: with the transform
    given origin (0, 0) both decode tests fail; with the precinct index taken relative to the
    grid the canvas-origin test fails (the streams whose resolutions do not start in
    precinct 0).
  - Deviation from the plan's matrix, all additions: an origin of (1, 1) on the 37x21 image,
    (33, 97) and (31, 17) with 5 levels, three larger images for the vectorized loops
    (600x300, 517x6, 300x9), explicit precincts under LRCP and RLCP as well as RPCL, block
    sizes {8,4} and {128,32}, a three-component image under each of the five orders, and
    3x1 at (7, 0). The tile-count cases also cover `-tile_size {40,22}` (1x2 tiles).
  - Four OpenJPH-made streams committed under `fixtures/codestreams/`, each written twice to
    check that `ojph_compress` is deterministic and expanded with `ojph_expand` to check the
    round trip: 37x21 at (5, 3), 876 bytes; 44x26 at (38, 26) with 8x4 blocks and 8x8 then
    16x16 precincts, 1588 bytes, 20 packets; 40x24 at (32760, 32765) under PCRL, 1098
    bytes; 1x21 at (5, 0), 154 bytes. The byte offsets their `.md` siblings state were read
    back from the files by a script.
  - `tests/fixtures.rs`: four new tests. Full decodes against the closed form and every
    reduced resolution against a pyramid built with the scalar `forward_53_at` and
    `inverse_53_at`; the reduced sizes `ojph_expand -skip_res` writes; the 24 tile-grid
    origins of the (5, 3) stream by header rewrite, each also made two tiles wide by one
    sample less of tile width and then refused; every single-byte corruption (four values
    per byte) and every truncation of the four streams without a panic.
  - Deviation, a fourth fixture. The plan had three. The 1x21 stream at (5, 0) is the only
    one in CI with a resolution of no sample (0x6 and 0x11) and with one-sample lines at an
    odd coordinate, which the reader's early return and the halving rule exist for.
  - Deviation, the precinct fixture's origin. It was first written at `-image_offset {6,10}`
    as the interop matrix has it. A mutation check then showed a hole: with the reader's
    precinct index taken relative to the resolution's first precinct, all six fixture tests
    still passed, because (6, 10) lies inside the first 16x16 precinct at every resolution.
    `tests/canvas_origin.rs` did fail under that mutation (two tests), so CI was not blind,
    but only through maximal precincts. The fixture is now at `{38,26}`: its resolutions
    start at precinct (2, 1), (1, 0), (0, 0) and (0, 0), and the mutation fails
    `openjph_streams_at_a_canvas_origin_decode_to_their_image`. The other mutation, the
    transform told that the region starts at (0, 0), fails the same test.
  - Finding, not fixed here: the corruption test panicked once, with "attempt to add with
    overflow" in `synthesize_row_odd`, on the (5, 3) stream with the `QCD` exponent of one
    band (byte 82) raised to 31. The cause is not the origin. An exponent of 31 lets a block
    carry magnitudes up to 2^31, and the inverse transform lifts in plain 32-bit arithmetic,
    which panics where overflow is checked (debug and test builds) and wraps where it is not
    (the release profile). `dwt::inverse_53` and `dwt::simd::inverse_53`, which this branch
    does not edit, panic the same way on a plane filled with 2^30, `i32::MAX` or
    `i32::MIN`, at 8x8, 7x5 and 300x3. The at-origin OpenJPH streams tried (37x21, 38x22,
    40x24, 36x20, every value at every `QCD` byte) did not panic, by the luck of their
    data. A complete fix makes the decode direction wrap on purpose, which means the scalar
    tails inside `mod neon` and `mod avx2`, the portable kernels, `synthesize_row`, the
    scalar `syn_53`, and the reader's inverse RCT and level shift: existing kernel code that
    this task is to leave alone, for a defect of any origin. So it is reported for a
    follow-up issue and the new odd-origin functions keep the arithmetic of the functions
    beside them. The corruption test does not decode a stream that declares more than 16
    magnitude bits (the fixtures declare 10), which keeps its claim true: under that bound
    the few levels of these images cannot overflow.
- Files created/modified:
  - `crates/ndic-codestream/tests/openjph_interop.rs`
  - `crates/ndic-codestream/tests/fixtures.rs`
  - `fixtures/codestreams/ojph-origin-odd-37x21.j2c` and `.j2c.md`
  - `fixtures/codestreams/ojph-origin-even-precincts-44x26.j2c` and `.j2c.md`
  - `fixtures/codestreams/ojph-origin-straddle-pcrl-40x24.j2c` and `.j2c.md`
  - `fixtures/codestreams/ojph-origin-empty-resolution-1x21.j2c` and `.j2c.md`

### Phase 6: Benchmark, documentation, gates

- **Status:** complete
- Actions taken:
  - Registered `transform/dwt53_inv_2048` (origin (0, 0)) and
    `transform/dwt53_inv_2048_origin` (origin (1, 1), odd at all five levels), both through
    `inverse_53_at`, scalar or SIMD lane by `config.simd` as `dwt53_fwd` does.
  - `scripts/bench-ab.sh 0319cd17d58a --filter transform/` and `--filter htj2k/`, the merge
    base against `53f582f`, 5 rounds each. Both exited 0: no row regressed, of 44 and of 72.
    The compression ratio of every `htj2k/*` row equals the base's.
  - The gate passed, but the run could not have seen a small regression, and its
    "changes" are not speed-ups. The host was loaded by work outside this sandbox (load
    average 23 to 32 on 24 cores while the only process here was the benchmark), and the
    report shows each row in the round where the checkout did best. It gives
    `transform/dwt53_fwd_2048` as 20 % to 47 % faster and `transform/dwt97_fwd_2048` as up to
    37 % faster, two functions this branch does not edit, and every `htj2k/*` row as 3 % to
    55 % faster, the encode rows (where the branch changes only how the writer asks for
    its geometry) as much as the decode rows. From the records of rounds 1 to 4 of
    the `htj2k/` run (round 5's were removed before they could be copied): the 288 pair
    ratios of head to base run from 0.45 to 2.29 with a median of 0.97; inside one row the
    ratio varies between rounds by a factor of 1.6 at the median and 3.3 at most; three
    rows were slower in each of the four rounds, one of them an encode row.
  - A second comparison, since the first resolves so little: the two binaries
    `bench-ab.sh` had built, run in turn 24 times (the order swapped each time) on the four
    `htj2k/*_decode_*` rows under `simd-53-ht`, 240 samples a side, the fastest sample
    kept, which load from other work can only raise. Head over base: `plane_decode_1024`
    5.946 ms over 5.943 ms (1.000), `labels_decode_1024` 6.592 over 6.517 (1.011),
    `mask_decode_1024` 6.555 over 6.473 (1.013), `narrow_decode_16x32768` 4.509 over 4.572
    (0.986). No slowdown of the decode beyond about 1 %, on this machine in this session.
    This is not the gate's own figure and is not to be quoted as one.
  - The new rows have no base. In that same run, SIMD lanes: 7.2 to 8.2 ms at the origin
    and 7.5 to 7.9 ms at (1, 1); scalar lanes: 58 to 68 ms and 49 to 65 ms. Under this load
    the two origins cannot be told apart, which is all these numbers say.
  - Documentation: the four pages of the plan, plus a paragraph in `docs/usage/cli.md`
    (what `--rect` counts from, and that `ndic inspect` prints a non-zero origin) and the
    `Unreleased` section of `CHANGELOG.md` (the two features, and the breaking change to
    `ndic_codestream::geometry`, recorded by hand as the previous breaking change was).
    `codestream.md` still says "Malformed input never panics"; the finding of Phase 5 is an
    exception to it in debug builds, at any origin, and the sentence is left for the fix.
  - Gates, all run after the last source change: see the table below.
  - Not run: the Python and TypeScript binding suites (they reach the reader through the
    Rust core and CI runs them) and `scripts/ci/check-usage-docs.py` (no code block of a
    usage page changed).
  - The sandbox's volume reports no space for unprivileged users (305 GiB of 320 GiB
    used, 15.5 GiB left to root, which this sandbox runs as). This sandbox holds about
    5 GiB of it, all build cache. Nothing was deleted. The harness warned on several
    commands; none failed.
- Files created/modified:
  - `bench/rs/ndic-bench-cli/src/workloads/htj2k.rs`
  - `docs/architecture/codestream.md`, `range-access.md`, `wavelet-transform.md`
  - `docs/development/test-data.md`, `docs/usage/cli.md`
  - `CHANGELOG.md`

### Phase 7: Delivery

- **Status:** in_progress (the pull request is opened by the workflow's pull-request stage)
- Actions taken:
  - Six commits on the branch, none pushed by this stage:
    `feat(htj2k): 5/3 transform at an arbitrary canvas origin`,
    `feat(codestream)!: decode single-tile codestreams at a non-zero canvas origin` (with the
    `BREAKING CHANGE:` footer), `test(codestream): commit OpenJPH streams at a canvas
    origin`, `bench(htj2k): time the 5/3 synthesis at the origin and at an odd origin`,
    `docs: describe decoding at a canvas origin`, and the plan record.
  - Every acceptance criterion but A14 is marked in task_plan.md with its evidence.

### For the pull request

What the description has to carry, from the task and from the plan review:

- `Closes #36`.
- The OpenJPH interop test **ran** here and did not skip: OpenJPH 0.33, commit `27f647d`,
  built under `target/tools/openjph`. `cargo test -p ndic-codestream --test openjph_interop
  -- --nocapture` printed no `skipping:` line and: "canvas origin: 49 ojph_compress streams
  decoded bit-exactly, 123 decodes compared with OpenJPH 27f647d (full and -skip_res)",
  "tile grid: 7 single-tile ojph_compress streams decoded bit-exactly, 17 decodes compared
  with OpenJPH 27f647d", "several tiles: 4 ojph_compress streams refused as unsupported".
  CI does not build OpenJPH, so there the test skips; CI decodes the four committed
  OpenJPH streams instead (`tests/fixtures.rs`).
- Tile-grid scope: a single tile is accepted at **any** tile-grid origin `SIZ` allows, which
  is wider than the task's first wording ("tile-grid origin (0, 0) or equal to the image
  origin"). That was decided at the plan review of 2026-12-15. `-image_offset {5,3}
  -tile_offset {2,1}` decodes bit-exactly; `-tile_size {16,16}` is `Error::Unsupported`.
- Still unsupported: several tiles (issue #37), component subsampling, irreversible (9/7)
  streams, the J2K-1 block coder, more than one layer, PCRL or CPRL with explicit precinct
  sizes. The writer encodes at the origin only. An index read from a chunk describes
  planes at the origin.
- Breaking for Rust callers of `ndic_codestream::geometry` (see the commit's footer and
  `CHANGELOG.md`).
- No `unsafe` added and no `unsafe` scope widened. Inside `mod neon` and `mod avx2` only
  the safe scalar tails changed, to wrapping arithmetic (review pass 2, below); their
  vector bodies and `unsafe` blocks are as they were.
- Benchmarks: `bench-ab.sh` reported no regression, on a machine too loaded to resolve a
  small one (Phase 6 above). Quote no percentage from it.
- A defect found and fixed here: a `QCD` exponent of 31 overflowed the 32-bit lifting of
  the inverse transform, which panicked in a debug build and wrapped in a release one, at
  any origin (Phase 5 above, and findings.md). First deferred, then fixed in review pass 2
  because the odd start made one corrupt byte enough to panic: every inverse lifting step
  now wraps, in the scalar code and all three lanes, and the corruption test no longer
  bounds the declared magnitude. The reader's inverse RCT and DC level shift, which no
  corrupted stream had reached, wrap too since review pass 4: an RGB stream with 31
  magnitude bits and a `SIZ` depth past 31 bits both reach them.
- A second one noted at the plan stage, also not from this change: a hostile single-tile
  `SIZ` with a huge extent reaches `vec![0; width * height]`.

## Test Results

Baseline, before any source change (rustc 1.100.1, debug build):

| Test | Input | Expected | Actual | Status |
|------|-------|----------|--------|--------|
| `cargo test -p ndic-codestream -p ndic-htj2k` | merge base `0319cd1` | all pass | 40 + 7 + 1 + 2 + 3 + 2 + 5 and 22 + 3 + 1 passed, 0 failed | pass |
| `cargo test -p ndic-codestream --test openjph_interop -- --nocapture` | OpenJPH tools built | runs, does not skip | "ojph_compress streams decoded bit-exactly", "ojph_expand round-trips verified", no `skipping:` line | pass |
| `cargo test -p ndic-codestream --test corpus_conformance -- --nocapture` | corpus fetched | 7 bit-exact, 3 skipped | 7 bit-exact; skipped: two for subsampling, `simple_dec_rev53_64x64_gray_tiles.jph` for tiles | pass |
| `ojph_compress -image_offset {5,3}` then `ojph_expand` | 37x21, 3 levels | round trip | identical; `SIZ` 42x24, origin (5, 3), tile 47x27 at (0, 0) | pass |
| `ojph_expand -skip_res k,k`, k = 1, 2, 3 | same stream | `ceil` extents | 18x10, 9x5, 5x2 | pass |
| Python model of the forward 5/3 at an origin vs `-skip_res` | 12 origin and size cases | bit-exact | bit-exact in all 12, vertical pass first | pass |
| Packet bytes at origin (0, 0) vs `(2^(N+15), 2 * 2^(N+15))` | OpenJPH, 200x150, N = 2 and 3 | identical | identical; differ at one sample further | pass |

Measured for the plan revision of 2026-12-15 (OpenJPH 0.33, commit `27f647d`; no source change):

| Test | Input | Expected | Actual | Status |
|------|-------|----------|--------|--------|
| `ojph_compress -tile_offset`, several values per group, one tile | 46 streams in 9 groups: 37x21 at (5, 3); 200x150 at (13, 6) with precincts and small blocks under the five orders; three components at (32760, 32765) under RPCL, PCRL, CPRL | round trip; bytes identical within a group outside the tile-grid fields of `SIZ` | all 46 round-trip; one distinct header remainder and one distinct tile-part body per group | pass |
| Header rewrite vs `ojph_compress -tile_offset {2,1}` | the (5, 3) stream with `XTOsiz`, `YTOsiz` set to (2, 1) | same file | byte-identical | pass |
| `ojph_expand` on 24 header rewrites | tile-grid origin `0..=5` by `0..=3`, smallest single tile | the input image | 24 of 24 | pass |
| `ojph_expand -skip_res k,k`, k = 1, 2, 3 | the (5, 3) stream, its rewrite to (2, 1), the `-tile_offset {2,1}` stream | same size and samples | 18x10, 9x5, 5x2, identical in all three | pass |
| Several tiles | `-tile_size {16,16}`; `-tile_offset {2,1} -tile_size {39,23}` | more than one tile | 3x2 and 2x1 tiles | pass |
| Tile-grid origin past the image origin | `-tile_offset {6,3}`, `{5,4}` at `-image_offset {5,3}`; the same by header rewrite | refused | `ojph_compress` and `ojph_expand` both refuse | pass |
| Tile size 2^32 - 1 at tile-grid origin (4, 2) | header rewrite | one tile | `ojph_expand` refuses (its 32-bit sum wraps); `tile_grid()` gives (1, 1) by reading its code, not yet run | noted |

Results of the implementation go below this line.

| Test | Input | Expected | Actual | Status |
|------|-------|----------|--------|--------|
| `cargo test -p ndic-htj2k` | Phase 2 | all pass | 35 + 3 + 1 passed (22 + 3 + 1 before), 0 failed | pass |
| `cargo clippy -p ndic-htj2k --all-targets` | Phase 2 | no warning | no warning | pass |
| `cargo test -p ndic-codestream --lib` | Phases 3 and 4 | all pass | 56 passed (40 before): 16 in `geometry`, 4 new in `range` | pass |
| Geometry mutation check | 5 wrong geometries, one at a time | each fails a test | 2, 5, 2, 5 and 6 tests fail; file restored | pass |
| `cargo test -p ndic-codestream --test canvas_origin` | Phase 4 | all pass | 6 passed | pass |
| `cargo test -p ndic-codestream` (roundtrip, fixtures, malformed, range_plans, corpus) | zero-origin suites, files untouched | all pass | 7 + 2 + 3 + 5 + 1 passed | pass |
| `cargo test -p ndic-codestream --test openjph_interop -- --nocapture` | OpenJPH `27f647d` | no `skipping:` line, bit-exact | 5 passed. "canvas origin: 49 ojph_compress streams decoded bit-exactly, 123 decodes compared with OpenJPH 27f647d (full and -skip_res)"; "tile grid: 7 single-tile ojph_compress streams decoded bit-exactly, 17 decodes compared"; "several tiles: 4 ojph_compress streams refused as unsupported"; no `skipping:` line | pass |
| Interop mutation check | transform at origin (0, 0); precinct index relative to the grid | the interop tests fail | 2 tests fail; 1 test fails; file restored | pass |
| `cargo clippy --workspace --all-targets`, `cargo fmt --all --check` | after Phase 4 | clean | clean | pass |
| `cargo test -p ndic-codestream --test fixtures` | the four committed OpenJPH streams | all pass | 6 passed (2 before) | pass |
| Fixture mutation check | transform at origin (0, 0); precinct index relative to the grid | a fixture test fails | 1 test fails; 0 fail with the first precinct fixture, 1 fails with the one at (38, 26); file restored | pass after the fixture was regenerated |
| `cargo test -p ndic-codestream --test canvas_origin` under the relative-precinct mutation | our own streams moved by whole maximal precincts | fails | 2 tests fail; file restored | pass |
| `dwt::inverse_53`, `dwt::simd::inverse_53` on a plane of 2^30, `i32::MAX`, `i32::MIN` | 8x8, 7x5, 300x3, one level, debug build | no panic | "attempt to add with overflow" in all 18 calls | fail, not from this branch, reported |
| `cargo test -p ndic-codestream` | after Phase 5 | all pass | 56 lib, 6 canvas_origin, 7 roundtrip, 1 corpus, 6 fixtures, 3 malformed, 5 interop, 5 range_plans | pass |
| `cargo test -p ndic-codestream --test openjph_interop -- --nocapture` | rerun after Phase 5 | no `skipping:` line | same three lines as above, 5 passed | pass |
| `scripts/bench-ab.sh 0319cd17d58a --filter transform/` | merge base against `53f582f`, 5 rounds | exit 0 | exit 0; 44 rows, none regressed, 22 new | pass, on a loaded machine (Phase 6) |
| `scripts/bench-ab.sh 0319cd17d58a --filter htj2k/` | same | exit 0 | exit 0; 72 rows, none regressed, ratios equal | pass, on a loaded machine (Phase 6) |
| Base and head `ndic-bench` in turn, 24 times, fastest sample | the four `htj2k/*_decode_*` rows, `simd-53-ht` | head not slower | head over base 0.986 to 1.013 | pass |
| `cargo fmt --all --check` | after Phase 6 | clean | clean | pass |
| `cargo clippy --workspace --all-targets`, plain, with `--features ndic-zarr/zarrs,ndic-lift/serde`, and with `-- -D warnings` | after Phase 6 | no warning | no warning | pass |
| `cargo test --workspace --features ndic-zarr/zarrs,ndic-lift/serde` | after Phase 6 | all pass | 320 passed, 0 failed, 36 targets | pass |
| `cargo test -p ndic-codestream --test corpus_conformance -- --nocapture` | the fetched corpus | 7 bit-exact, the same 3 skipped | 7 bit-exact; skipped: 2 for YUV 4:2:0, 1 for "multi-tile codestreams (3x16 tiles)" | pass |
| `cargo check -p ndic-zarr --target wasm32-unknown-unknown --features wasm` | after Phase 6 | builds | builds | pass |
| `cargo check --no-default-features` for `ndic-htj2k` and `ndic-codestream` | after Phase 6 | builds | builds | pass |
| `cargo doc --workspace --no-deps` | after Phase 6 | no new warning | 6 warnings, in `block/streams.rs`, `block/tables.rs`, `ndic-lift` and the `lift_97` line of `dwt/mod.rs`, all present at the merge base | pass |
| `scripts/ci/check-docs-toc.py` | after the docs | OK | "OK — 38 pages, each listed once in the toc" | pass |
| `scripts/ci/check-docs-links.py` | after the docs | no dead link | "no dead links; 4 of 122 link(s) unverified", the four on hosts that block or fail TLS here | pass |
| `cd docs && npm ci && npm run check` | after the docs | exit 0 | exit 0; its 8 notices are about `rust-198` frontmatter keys and one implicit heading in `benchmarking.md` | pass |
| `grep -rnw unsafe --include='*.rs' crates bindings bench` | head and merge base | same count | 13 and 13 | pass |

## Error Log

| Timestamp | Error | Attempt | Resolution |
|-----------|-------|---------|------------|
| 2026-12-14 | `gh issue view 36` printed nothing in its default format | 1 | `gh issue view 36 --json title,body,comments` |
| 2026-12-14 | `ojph_compress -num_decomps 0` does not round-trip in OpenJPH itself, at any origin | 1 | Not ours; the interop matrix uses 1 level or more |
| 2026-12-15 | Two expectations in the new transform tests were wrong | 1 | Checked by hand, fixed the tests |
| 2026-12-15 | A shell `cd` into `target/tools/openjph` stayed in effect for later commands | 1 | Every command now starts from `/workspace` |
| 2026-12-15 | Commit message said "34" reduced cases where there are 26 | 1 | Amended before anything was pushed |
| 2026-12-15 | "attempt to add with overflow" in `synthesize_row_odd` from the corruption test | 1 | Traced to 32-bit lifting on a `QCD` exponent of 31, at any origin; reported, test scoped (Phase 5 above) |
| 2026-12-15 | The same overflow, raised again by the pass 2 Claude review | 2 | Every inverse lifting step wraps, in every lane; the test's magnitude bound is gone |
| 2026-12-15 | The fixture tests passed with the precinct index made relative | 1 | Regenerated the precinct fixture at (38, 26) |
| 2026-12-15 | "attempt to add with overflow" in the reader's inverse RCT, raised by the pass 4 Claude review | 1 | The RCT and the DC level shift wrap; `malformed.rs` takes 31 magnitude bits through them and declares depths of 32 to 38 bits |

## 5-Question Reboot Check

| Question | Answer |
|----------|--------|
| Where am I? | Phases 1 to 6 are complete and committed. Phase 7 waits for the pull request, which a later stage opens. |
| Where am I going? | The workflow's review stages, then the pull request with the statements under "For the pull request" |
| What's the goal? | Decode single-tile HT codestreams at a non-zero canvas origin bit-exactly as OpenJPH does, and close issue #36 |
| What have I learned? | See findings.md |
| What have I done? | The transform at an origin, the geometry on the reference grid, the reader, the range plans, the CLI line, the interop matrix, the committed fixtures, the benchmark rows, the documentation and the gates. See the phases above. |

---

*Update this file after completing a phase, running validation, or encountering an error.*
