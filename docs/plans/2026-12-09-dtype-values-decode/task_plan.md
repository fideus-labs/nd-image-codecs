# Task Plan: Say what a derived level's values need (issue #35)

## Goal

When `nd_lift` refuses to narrow a chunk, the error states the range the values span and the
data type that would hold it, and the documentation says a derived resolution level needs a
signed data type. Addresses
[issue #35](https://github.com/fideus-labs/nd-image-codecs/issues/35).

## Next Step

None in this stage. All phases are complete and the changes are uncommitted in the working
tree. The commit subject becomes the changelog entry; suggested:
`fix(zarr): name the data type an nd_lift chunk needs when it does not narrow`.

## Current Phase

Phase 4 (complete)

## Acceptance Criteria

All seven are met. The evidence follows each one.

- [x] A1. The `nd_lift` decode refusal reports the minimum and maximum of the values and, by
  Zarr name, the smallest data type that holds them, is no narrower than the declared type,
  and is signed when the declared type is or the minimum is negative (so `[-5, 10]` under
  `uint16` names `int16`, not `int8`), for example
  `coefficients span [-279, 2907], which int16 holds but uint16 does not`.
  **Met.** `narrow_error` and `holding_dtype` in `lift.rs`; `inverse` and `_holding_dtype` in
  `_lift.py`. A 20-row table of ranges is tested in both, and the width and sign constraints
  by `holding_dtype_is_no_narrower_than_the_declared_type` (`lift.rs`) and
  `test_holding_dtype_is_no_narrower_than_the_declared_type` (`test_nd_lift.py`), which have
  the same rows.
- [x] A2. The message no longer gives "corrupt or mismatched chunk" as the only cause.
  **Met.** It ends "the array's data_type is too narrow for this chunk, or the chunk is
  corrupt".
- [x] A3. The Rust core (zarrs and WASM/TypeScript) and the NumPy port produce the same text
  for the same input, and a test in each ecosystem pins it.
  **Met.** The whole string is asserted in `lift.rs`
  (`the_refusal_names_the_span_and_the_data_type_that_holds_it`), in `test_nd_lift.py`
  (`test_decode_refusal_names_the_span_and_the_holding_dtype`) and in `nd-lift.test.ts`.
  `tests/lift_zarrs.rs` asserts it through the zarrs codec.
- [x] A4. A test shows the remedy: the same stored chunk that `uint16` refuses decodes under a
  signed data type, with no change to the stored bytes.
  **Met.** `a_derived_level_needs_a_signed_data_type` in `lift.rs` derives a level from a real
  `nd_lift -> htj2k` chunk. `test_a_derived_level_reads_once_its_data_type_is_signed` in
  `test_htj2k_roundtrip.py` edits only the level's `zarr.json` in a group with consolidated
  metadata, reconsolidates, and reads the level through the group with zarr-python.
- [x] A5. The documentation says a derived resolution level needs a signed data type, why, and
  that changing `data_type` is a metadata-only edit (usage page, architecture page, codec spec).
  **Met.** `docs/usage/zarr.md` ("Derived resolution levels"),
  `docs/architecture/nd-transform.md` ("Overflow and precision"),
  `spec/codecs/nd_lift/README.md` ("Overflow"), and the `inverse` docstring.
- [x] A6. The saturating mode the issue asks to be considered has a recorded decision.
  **Met.** Not built. The reasons are in findings.md, "The saturating mode". This needs a
  maintainer's decision before anyone builds it.
- [x] A7. `cargo fmt --check`, `cargo clippy --workspace --all-targets`, the Rust tests with
  CI's features, the Python tests, the TypeScript tests and `cd docs && npm run check` pass.
  **Met.** Results are in progress.md. The docs build needs one environment variable in this
  sandbox; see findings.md.

## Phases

### Phase 1: Discovery

- [x] Read the issue and find every place the refusal is raised
- [x] Read the tests and documentation that mention it
- [x] Record findings in findings.md
- **Status:** complete

### Phase 2: Error message

- [x] Rust core: span, holding data type, Zarr names (`lift.rs`)
- [x] NumPy port: the same text (`_lift.py`)
- [x] Tests: Rust unit and zarrs, Python, TypeScript
- **Status:** complete

### Phase 3: Documentation

- [x] `docs/usage/zarr.md`: derived levels need a signed data type
- [x] `docs/architecture/nd-transform.md`: what the narrowing check reports
- [x] `spec/codecs/nd_lift/README.md`: the check is against the declared data type
- **Status:** complete

### Phase 4: Verification

- [x] Format, clippy, Rust tests, Python tests, TypeScript tests, docs strict build
- [x] Mark each acceptance criterion
- **Status:** complete

## Decisions Made

| Decision | Rationale |
|----------|-----------|
| One message text, written twice (Rust, NumPy) | The refusal has two implementations; TypeScript and zarrs share the Rust one. Tests in each ecosystem pin the shared wording. |
| Name the smallest data type that holds the range, no narrower than the declared one, signed when the declared one is or the minimum is negative | One rule both implementations can state in a few lines. The range's own smallest type could be narrower than the declared one or of the other sign, and two refusals then named each other. A coefficient plane is `int32` or `int64`, so a holding type always exists, and it reads the same plane. |
| Keep "or the chunk is corrupt" as the second of two causes | The check is still what catches corruption that leaves the range. Naming the data type first puts the likely cause first. |
| No saturating mode in this change | See findings.md, "The saturating mode". |
| `htj2k`'s narrowing check gets the same wording, as `Error::InvalidArgument`, over the range of the whole chunk | A signed `htj2k`-only derived level reaches it. A plane's own range can name a type that another plane of the chunk leaves. See findings.md, "The `htj2k` narrowing check". |
| `CHANGELOG.md` gets one hand-written entry, under Unreleased → 💥 Breaking Changes | The `htj2k` refusal moved from `Error::Codestream` to `Error::InvalidArgument`, which a Rust caller matching the variant sees. No commit shape reaches that section through `.cz.toml` (see the file's header). The rest of the change is a commit subject, as before. |

## Errors Encountered

| Error | Attempt | Resolution |
|-------|---------|------------|
| `cd docs && npm run check` exits 1: "Fetch of http://localhost:3000 ... ECONNREFUSED 127.0.0.1:3000" | 1 | Not caused by the change. All 38 pages built. In this sandbox the theme server listens on `::1` and the exporter fetches `127.0.0.1`. |
| The same, and the theme server moved to port 3001 | 2 | Two theme servers from the failed runs were still alive. Stopped them by PID. |
| `pkill -f "node ./server.js"` killed its own shell (exit 144) | 1 | The pattern matched the command line that ran it. Selected the PIDs with `ps` and `awk` instead. |
| Strict docs build | 3 | `NODE_OPTIONS=--dns-result-order=ipv4first npm run check` exits 0. |
