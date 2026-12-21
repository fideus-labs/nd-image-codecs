# Task Plan: nd-delta is not bit-exact for floats (issue #48)

## Goal

An nd-delta codec series written for a `float32` or `float64` array reads back bit for bit,
in all three `codec_series` builders. Addresses
[issue #48](https://github.com/fideus-labs/nd-image-codecs/issues/48).

The request sets the order of work: first explore a remapping step that lets delta run over
integer residuals instead of floats, and check its relevance on the
[open OME-Zarr compression benchmark](https://huggingface.co/datasets/fideus-labs/open-ome-zarr-compression-benchmark);
if it is not relevant there, implement the issue's first suggestion (no delta for floats).

## Next Step

None in this stage: every phase is complete. The work is uncommitted in the tree for the
next workflow stage; the proposed commits, three of them, are in progress.md.

## Current Phase

Complete. Phases 1 to 5 are done.

## Phases

### Phase 1: Discovery

- [x] Read issue #48, the builder (`series.rs` and its Python and TypeScript mirrors) and
      `delta_codec.rs`
- [x] Census of the dataset: pixel types and axes of all 33 entries
- **Status:** complete

### Phase 2: Explore the remapping step

- [x] Compare, on real slides from the dataset converted to float, the compressed size of:
      no delta, bit-reinterpreting integer delta, order-preserving remap + integer delta,
      and today's float delta (with its error)
- [x] Decide remap or first suggestion; record the evidence in findings.md
- **Status:** complete

### Phase 3: Implement the decision

- [x] Rust, Python and TypeScript builders changed alike
- [x] `fixtures/codec-series/matrix.json` regenerated; three-way equality check passes
- **Status:** complete

### Phase 4: Tests and documentation

- [x] Float round-trip test with non-integer values, zeros and sign changes: zarrs,
      zarr-python and zarrita, plus two cases in the cross-ecosystem matrix
- [x] `docs/architecture/codec-series.md` documents the float behaviour and points to nd-zfp
- [x] `CHANGELOG.md` entry
- **Status:** complete

### Phase 5: Verification

- [x] Rust tests, clippy (`-D warnings`), fmt
- [x] Python tests; TypeScript tests
- [x] `cd docs && npm run check`
- **Status:** complete

The strict docs build needs `NODE_OPTIONS=--dns-result-order=ipv4first` in this sandbox, and
the MSRV check on Rust 1.98 was not run. See progress.md, "Sandbox notes" and "Not run".

## Acceptance Criteria

| # | Criterion | Met |
| --- | --- | --- |
| A1 | The remapping option is explored on the benchmark dataset, and the decision and its evidence are in findings.md | Yes. The dataset has no float image and no `z`/`t` axis; on float images derived from three of its slides the remap is larger than no delta in 15 of 18 cases. findings.md, and `remap_experiment.py` to rerun it |
| A2 | An nd-delta series for `float32`/`float64` round-trips bit for bit (non-integer values, zeros, sign changes), tested | Yes. `float_series_reads_back_bit_for_bit` (zarrs), `test_float_roundtrip_is_bit_exact` (zarr-python), "round-trips floats bit for bit" (zarrita); signed zeros, NaN, infinities and a subnormal included (Rust: one of each width; zarrita: a signalling NaN too). The Python and Rust tests fail on the old builder. A store with the old float series still reads as zarr-python reads it: `reads_a_float_delta_store_as_numcodecs_does` (zarrs) and its zarrita twin |
| A3 | The Rust, Python and TypeScript builders emit identical series; the fixture matrix is regenerated and the equality check passes | Yes. `check-series-equality.py`: all 152 cases identical; `check-cross-validation.py`: 18/18 |
| A4 | `docs/architecture/codec-series.md` states what nd-delta does for floats and points to nd-zfp; the changelog records the change | Yes. Also one bullet in `docs/usage/zarr.md`; `CHANGELOG.md` has an Unreleased entry, marked breaking |
| A5 | Rust, Python and TypeScript suites pass; clippy and fmt are clean; the strict docs build passes | Yes, the docs build with the sandbox workaround above. progress.md, "Verification" |

## Decisions Made

| Decision | Rationale |
| --- | --- |
| Record lives in `docs/plans/task/` | The run's plan slug is `task` and no such directory exists on this branch |
| First suggestion: no `numcodecs.delta` for floats | The dataset has no float image; on float images made from its slides the remap is larger than no delta in 15 of 18 cases (findings.md) |
| A float series also skips the delta-axis move | The move exists for the delta; without it the plain `zyx` order is 2.5% to 24% smaller on the synthetic `float32` stacks |
| A float series decorrelates no axis: empty decorrelation set, overrides checked but without effect | Grouping `t` next to `z` serves the cross-axis codec, which a float series lacks; on 128 synthetic chunks the two orders store the same bytes in total, and the grouping costs a copy of every chunk (findings.md, "Leading axes of a float series"). This release changes the float series anyway, so doing it now avoids a second break |
| Three commits, not one | The changelog is generated from commit subjects (`cz changelog --incremental` replaces the Unreleased section), so the `-0.0` fix and the zarrita adapter fix each need a subject of their own to reach the release notes |
| `DeltaCodec` keeps its float path | It implements `numcodecs.delta`, and existing stores carry it |

## Errors Encountered

| Error | Attempt | Resolution |
| --- | --- | --- |
