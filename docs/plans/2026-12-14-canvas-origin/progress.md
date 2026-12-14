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

### Phase 2: 5/3 transform at an origin (`ndic-htj2k`)

- **Status:** pending
- Actions taken:
  -
- Files created/modified:
  -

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

Results of the implementation go below this line.

| Test | Input | Expected | Actual | Status |
|------|-------|----------|--------|--------|
|      |       |          |        |        |

## Error Log

| Timestamp | Error | Attempt | Resolution |
|-----------|-------|---------|------------|
| 2026-12-14 | `gh issue view 36` printed nothing in its default format | 1 | `gh issue view 36 --json title,body,comments` |
| 2026-12-14 | `ojph_compress -num_decomps 0` does not round-trip in OpenJPH itself, at any origin | 1 | Not ours; the interop matrix uses 1 level or more |

## 5-Question Reboot Check

| Question | Answer |
|----------|--------|
| Where am I? | Phase 1 is complete. Phase 2 has not started. |
| Where am I going? | Phases 2 to 7: transform, geometry, reader and range, interop and fixtures, benchmark and docs, delivery |
| What's the goal? | Decode single-tile HT codestreams at a non-zero canvas origin bit-exactly as OpenJPH does, and close issue #36 |
| What have I learned? | See findings.md |
| What have I done? | Research and the plan. No source change. |

---

*Update this file after completing a phase, running validation, or encountering an error.*
