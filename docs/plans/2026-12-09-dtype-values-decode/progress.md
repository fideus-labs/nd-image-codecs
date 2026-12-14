# Progress Log

## Session: 2026-12-09

### Phase 1: Discovery

- **Status:** complete
- Read issue #35. Found the refusal in `crates/ndic-zarr/src/lift.rs` and in `_lift.py`.
- Read the tests that match on the old text: `lift.rs` unit test, `tests/lift_zarrs.rs`,
  `bindings/typescript/test/nd-lift.test.ts`. No Python test matched on it.
- Wrote `task_plan.md` and `findings.md`.

### Phase 2: Error message

- **Status:** complete
- `crates/ndic-zarr/src/lift.rs`: `narrow_error` reworded, `holding_dtype` added, the two
  `narrow_le` macros pass the Zarr name. Five new or changed unit tests.
- `crates/ndic-zarr/tests/lift_zarrs.rs`: the zarrs test asserts the new text.
- `bindings/python/nd-image-codecs/python/nd_image_codecs/_lift.py`: the same text,
  `_holding_dtype`, and the `inverse` docstring.
- `bindings/python/nd-image-codecs/tests/test_nd_lift.py`: three new tests.
- `bindings/python/nd-image-codecs/tests/test_htj2k_roundtrip.py`: one new test through
  zarr-python on the full nd-lift-ht series.
- `bindings/typescript/test/nd-lift.test.ts`: one test changed, one added.

### Phase 3: Documentation

- **Status:** complete
- `docs/usage/zarr.md`: new subsection "Derived resolution levels" under "OME-Zarr".
- `docs/architecture/nd-transform.md`: new bullet under "Overflow and precision".
- `spec/codecs/nd_lift/README.md`: new paragraph under "Overflow". No new requirement.

### Phase 4: Verification

- **Status:** complete
- Ran every command in the table below after the last edit to the file it covers.

### Review: Codex, pass 1

- **Status:** complete. Record: `.fidfab/reviews/codex-review-response.md` (not committed).
- `crates/ndic-zarr/src/htj2k.rs`, `htj2k_codec.rs`: the `htj2k` refusal names a type for the
  whole chunk, in a whole-chunk and a sub-chunk read. Two tests.
- `docs/usage/zarr.md`: the type must hold the `fill_value`; a consolidated hierarchy needs
  `zarr.consolidate_metadata` after the edit. The zarr-python test now does both.
- `CHANGELOG.md`: the `htj2k` refusal's move to `Error::InvalidArgument`, under 💥 Breaking
  Changes.

### Review: Claude, pass 1

- **Status:** complete. Record: `.fidfab/reviews/claude-review-response.md` (not committed).
- `crates/ndic-zarr/src/htj2k.rs`: a refused chunk whose later plane does not decode reports
  that plane's decode error, not a data type. One test.
- `crates/ndic-zarr/src/htj2k_codec.rs`: the partial decoder falls back to the whole chunk only
  on `Error::InvalidArgument`; any other error passes through.

### Review: Codex, pass 2

- **Status:** complete. Record: `.fidfab/reviews/codex-review-response.md` (not committed).
- `crates/ndic-zarr/src/htj2k_codec.rs`, `htj2k.rs`: a refused sub-chunk read builds the
  chunk-wide range one indexed plane at a time instead of reading the whole chunk.
  `chunk_refusal` takes the planes as an iterator and serves both paths. The zarrs test checks
  the reads through a store usage log.
- `docs/usage/zarr.md`: the signed-type rule is scoped to levels whose codecs include
  `nd_lift`. Readers check the codec list first. An unsigned `htj2k`-only level keeps its type;
  a signed one takes the wider type the refusal names. One test pins the unsigned clamp.

### Review: Claude, pass 2

- **Status:** complete. Record: `.fidfab/reviews/claude-review-response.md` (not committed).
- `crates/ndic-zarr/src/lift.rs`, `htj2k.rs`, `_lift.py`: the data type a refusal names is no
  narrower than the declared one and signed if it is, so two refusals can no longer name each
  other (`uint16` → `int8` → `uint16`). The `uint64` special case follows from the rule and is
  gone. One new test in each port, and three rows changed.
- `crates/ndic-zarr/src/htj2k_codec.rs`: a refused sub-chunk read fetches the chunk's planes
  in one request instead of one each. `chunk_refusal` returns the error directly.
- `crates/ndic-zarr/tests/htj2k_zarrs.rs`: the usage-log test counts the requests; two new tests
  cover a plane that does not decode and a chunk deleted between the reads.
- `docs/usage/zarr.md`, `docs/architecture/nd-transform.md`, `CHANGELOG.md`: the rule's
  wording.

### Review: Codex, pass 3

- **Status:** complete. Record: `.fidfab/reviews/codex-review-response.md` (not committed).
- `spec/codecs/nd_lift/README.md`: the range in a refusal no longer claims to tell a corrupt
  chunk from a data type too narrow; it picks the type, and corruption takes outside evidence.
- `crates/ndic-zarr/src/htj2k_codec.rs`, `htj2k.rs`: a refused read starts the chunk's range
  from the plane it refused and fetches the other planes in requests of at most 16 MiB of
  coded bytes. A one-plane chunk needs no second read. `chunk_refusal` takes the span; both
  paths fold it with `widen_span`. One unit test (the batches) and one zarrs test (a one-plane
  chunk); the request count of the four-plane test is now `[1, 1, 1, 3]`.
- `docs/usage/zarr.md`: the check of a repaired level reads one chunk at a time through the
  group (a runnable block), and says a level that reads can still hold a damaged chunk.

### Review: Claude, pass 3

- **Status:** complete. Record: `.fidfab/reviews/claude-review-response.md` (not committed).
- `crates/ndic-zarr/src/htj2k.rs`: new table test `the_refusal_names_every_narrowing_data_type`,
  one row per refusing `SampleType`. Before it, no test covered the `uint8`, `int8` or `uint32`
  names in `narrow_samples`, and `holding_dtype` takes a name it does not know as 64 bits.

### Review: Codex, pass 4

- **Status:** complete. Record: `.fidfab/reviews/codex-review-response.md` (not committed).
- `docs/usage/zarr.md`: the check of a repaired level is a read-only function,
  `check_level(store, path)`. The example pyramid is built separately, with `zarr.create_group`,
  which refuses a store that already holds a group. Before, the block opened its store with
  `mode="w"`, which erases a pyramid a reader substitutes for the example's.
- `crates/ndic-zarr/src/htj2k.rs`: on a refusal, `decode_chunk` reads the planes before the
  refused one back from its output, one plane at a time, instead of decoding them again, and
  decodes only the planes after it. New test
  `the_refusal_spans_the_planes_before_and_after_the_refused_one`.

### Review: Claude, pass 4

- **Status:** complete, no findings. Record: `.fidfab/reviews/claude-review-response.md` (not
  committed). No code changed. The review's open notes were checked: a multi-batch partial read
  and big-endian need no change, and the strict docs build passes here with the IPv4 option.

### Review: Codex, pass 5

- **Status:** complete. Record: `.fidfab/reviews/codex-review-response.md` (not committed).
- `docs/usage/zarr.md`: `check_level` reads each chunk by its slices, from `np.ndindex(level.cdata_shape)`
  and `level.chunks`, instead of `level.blocks`. On a sharded level `level.blocks` indexes whole
  shards while `cdata_shape` counts inner chunks, so the old loop read the first shard whole and
  then raised `BoundsCheckError`. The page's stand-in level is now one shard of eight chunks, so
  the usage-docs gate covers the sharded case. With the old loop put back, the gate fails.

### Review: Claude, pass 5

- **Status:** complete. Record: `.fidfab/reviews/claude-review-response.md` (not committed).
- `crates/ndic-zarr/src/htj2k.rs`: in `decode_chunk`'s refusal path, an earlier plane that does
  not read back from the output (a stored `uint32` plane copied unchecked, holding a sample
  above `i32::MAX`) is decoded instead, so the read returns that plane's `Error::Codestream`, as
  an `int32` read and the partial decoder do. Before, it returned the encoder's
  `InvalidArgument` advice. Pass 4's read-back is kept for every plane that does read back. New
  test `a_refused_chunk_with_an_earlier_stored_plane_that_does_not_decode_reports_the_plane`.

### Review: CodeRabbit, pass 5

- **Status:** complete. Record: `.fidfab/reviews/coderabbit-response.md` (not committed).
  There were two minor findings, both in planning records that earlier fixes in this pass had
  left stale. `findings.md` now describes `check_level`'s chunk-slice loop. `task_plan.md` A1
  now states the holding type's width and sign constraints. No code changed. A confirming
  re-run reported 0 findings.

## Test Results

| Test | Expected | Actual | Status |
|------|----------|--------|--------|
| `cargo fmt --all --check` | exit 0 | exit 0 | pass |
| `cargo clippy --workspace --all-targets` | no warnings | no warnings | pass |
| `cargo clippy --workspace --all-targets --features ndic-zarr/zarrs,ndic-lift/serde` | no warnings | no warnings | pass |
| `cargo test --workspace --features ndic-zarr/zarrs,ndic-lift/serde` | all pass | exit 0, no failures | pass |
| `cargo check -p ndic-zarr -p ndic-core --target wasm32-unknown-unknown` | builds | builds | pass |
| `cargo doc --workspace --no-deps` | no warning in `ndic-zarr` | none in `ndic-zarr`; 6 older ones in `ndic-htj2k` and `ndic-lift` | pass |
| `python -m pytest bindings/python/nd-image-codecs/tests -q` (after `maturin develop --release`) | all pass | 323 passed | pass |
| `cd bindings/typescript && npm run build:wasm && npm run build && npm test` | all pass | 205 passed | pass |
| `python3 scripts/ci/check-docs-toc.py` | OK | OK, 38 pages | pass |
| `cd docs && NODE_OPTIONS=--dns-result-order=ipv4first npm run check` | exit 0 | exit 0; the new anchor and its link are in the built pages | pass |
| `python3 scripts/ci/check-usage-docs.py --only zarr` | green | 1/1 green | pass |

Not run: `scripts/bench-ab.sh`. The change touches no hot path (the refusal is the error
branch), and the workflow has its own benchmark stage.
