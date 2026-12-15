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

- **Status:** pending
- Actions taken:
  -
- Files created/modified:
  -

### Phase 4: Reader, range plans, CLI

- **Status:** pending
- Actions taken:
  -
- Files created/modified:
  -

### Phase 5: OpenJPH interop and committed fixtures

- **Status:** pending
- Actions taken:
  -
- Files created/modified:
  -

### Phase 6: Benchmark, documentation, gates

- **Status:** pending
- Actions taken:
  -
- Files created/modified:
  -

### Phase 7: Delivery

- **Status:** pending
- Actions taken:
  -
- Files created/modified:
  -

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

## Error Log

| Timestamp | Error | Attempt | Resolution |
|-----------|-------|---------|------------|
| 2026-12-14 | `gh issue view 36` printed nothing in its default format | 1 | `gh issue view 36 --json title,body,comments` |
| 2026-12-14 | `ojph_compress -num_decomps 0` does not round-trip in OpenJPH itself, at any origin | 1 | Not ours; the interop matrix uses 1 level or more |

## 5-Question Reboot Check

| Question | Answer |
|----------|--------|
| Where am I? | Phase 1 is complete and the plan is approved with one revision (any tile-grid origin for a single tile). Phase 2 has not started. |
| Where am I going? | Phases 2 to 7: transform, geometry, reader and range, interop and fixtures, benchmark and docs, delivery |
| What's the goal? | Decode single-tile HT codestreams at a non-zero canvas origin bit-exactly as OpenJPH does, and close issue #36 |
| What have I learned? | See findings.md |
| What have I done? | Research and the plan. No source change. |

---

*Update this file after completing a phase, running validation, or encountering an error.*
