# Progress Log

Work on [issue #38](https://github.com/fideus-labs/nd-image-codecs/issues/38), configurable
precinct sizes in the `htj2k` encoder. The plan is [task_plan.md](./task_plan.md) and the
research behind it is [findings.md](./findings.md).

## Session: 2026-12-15 (planning)

### Current Status

- **Phase:** 1 - Discovery and planning (complete)
- **Next:** Phase 2 - Writer and reader
- **Started:** 2026-12-15

### Phase list

Revised at the plan gate: the builder option is the new Phase 5, and the later phases moved
down by one.

| Phase | Name | State |
| --- | --- | --- |
| 1 | Discovery and planning | complete |
| 2 | Writer and reader (`ndic-core`, `ndic-codestream`) | pending |
| 3 | Codec configuration and specification (`ndic-zarr`, `spec/`) | pending |
| 4 | Bindings and the shared fixture (Python, TypeScript) | pending |
| 5 | The `codec_series` builder option (Rust, Python, TypeScript, `ndic series`) | pending |
| 6 | Plane CLI and benchmarks (`ndic-cli`, `bench/`) | pending |
| 7 | Documentation | pending |
| 8 | Verification and handoff | pending |

### Actions Taken

- Read issue #38 (no comments) and the architecture pages for the codestream, range access
  and the Zarr codecs, plus `spec/codecs/htj2k/`.
- Mapped the writer, reader and geometry in `ndic-codestream`, `EncodeParams` in
  `ndic-core`, `Htj2kConfig` and the zarrs codec in `ndic-zarr`, the Python extension and
  codec classes, the TypeScript codec class, the CLI, the benchmark workloads, and the tests
  of each.
- Traced the reader's refusal of PCRL/CPRL with explicit precincts to commit `c6a8bb6` and
  the packet ordering that superseded its reason to commit `b028283`.
- Checked OpenJPH's `-precincts` and OpenJPEG's `-c` conventions against their sources.
- Checked the sandbox: `cmake`, `ninja`, `g++`, `maturin`, `wasm-pack`, `node` and a Python
  with `imagecodecs`, `zarr` and `jsonschema` are present. OpenJPH and the conformance
  corpus are not fetched yet.
- Wrote `findings.md` and `task_plan.md`.

### Files Created or Modified

- `docs/plans/task/task_plan.md`
- `docs/plans/task/findings.md`
- `docs/plans/task/progress.md`

No source file was changed in this stage.

### Test Results

No code test was run in this stage, only the two checks of the planning files below. Later
stages record each command of acceptance criterion A18, the OpenJPH and corpus runs of A8,
and the benchmark comparison of A17 here. (The criteria were renumbered by the plan-gate
revision below.)

| Test | Expected | Actual | Status |
| --- | --- | --- | --- |
| `check-complete.sh --validate docs/plans/task/task_plan.md` | the plan's phase structure is trackable | `Plan format valid (7 phases).`, exit 0 | pass |
| `python3 scripts/ci/check-docs-toc.py` | the new plan directory is not taken for site pages | `OK — 38 pages, each listed once in the toc.`, exit 0 | pass |

### Errors

| Error | Resolution |
| --- | --- |
| `gh issue view 38 --comments` printed nothing | `gh issue view 38 --json ...` returned the issue |

## Session: 2026-12-15 (plan-gate revision)

### Feedback

The reviewer read the plan and rejected one item of its "Out of scope" list: a `precincts`
option on the `codec_series` builder. Leaving it out "would make the API very awkward", and
the option "should be a first-class citizen". The plan was amended to adopt that in full.

### Actions Taken

- Read the three builders (`series.rs`, the Python `__init__.py`, the TypeScript
  `index.ts`), `ndic series`, `ndic zarr write`'s spec parser, the fixture generator, the
  three matrix tests, `check-series-equality.py`, `check-cross-validation.py` and its two
  I/O scripts, and the builder's architecture and usage pages.
- Found that the builder lowers `xy_levels` for small chunk planes, so a per-resolution list
  can be too long for the plane it is built for. The plan refuses that case and puts the
  alternatives to the reviewer as open question 3.
- Found six places that map builder options by name, each of which must learn `precincts`.
- Measured whether a noise plane from the cross-validation generator codes as a codestream:
  1,939 bytes against 2,048 raw for 32 x 32, 7,003 against 8,192 for 64 x 64. The new
  cross-validation case uses 64 x 64 chunks for that reason.
- Amended `task_plan.md`: the builder option in the goal and the interface, criteria A11 to
  A14, a new Phase 5, `precinct_exponents` moved to `ndic-core`, one validation helper per
  language in Python and TypeScript, and the risks, decisions and open questions that
  follow. The criteria after A10 were renumbered.
- Amended `findings.md`: the plan-gate requirement, a section on the builder and what pins
  it, and the decisions that changed.

### Files Created or Modified

- `docs/plans/task/task_plan.md`
- `docs/plans/task/findings.md`
- `docs/plans/task/progress.md`

No source file was changed in this stage.

### Test Results

| Test | Expected | Actual | Status |
| --- | --- | --- | --- |
| `check-complete.sh --validate docs/plans/task/task_plan.md` | the revised plan's phase structure is trackable | `Plan format valid (8 phases).`, exit 0 | pass |
| `python3 scripts/ci/check-docs-toc.py` | the plan directory is still not taken for site pages | `OK — 38 pages, each listed once in the toc.`, exit 0 | pass |

## Session: 2026-12-15 (implementation)

### Phase 2: Writer and reader

- **Status:** complete
- Actions taken:
  - `ndic-core`: `precinct_exponents(sizes, xy_levels)` and `MAX_PRECINCT_SIDE` in
    `params.rs`, exported from the crate root. The comment on `EncodeParams::precincts`
    now states units, pair order, resolution order, the repeat rule and the bounds.
  - `writer.rs`: the refusal of a non-empty `precincts` is gone. The writer validates the
    list, builds `Cod` before block coding with `Scod` bit 0 set when the list is not empty,
    and reads every exponent through `cod.precinct_exp(r)`. The x and y band-coordinate
    exponents go to `precinct_block_range` separately.
  - `reader.rs`: the PCRL/CPRL refusal is removed from `check_supported`, and the module
    comment's scope is corrected.
  - Comments corrected in `writer.rs`, `geometry.rs` (`effective_cb`) and `range.rs`
    (`RangeIndex::region`).
  - Tests added: `cod_with_explicit_precincts_roundtrips` (`markers.rs`);
    `position_major_orders_with_per_resolution_precincts` and
    `precinct_smaller_than_the_block_shrinks_the_block` (`geometry.rs`);
    `explicit_precincts_roundtrip_under_every_progression`,
    `explicit_maximal_precincts_change_only_cod`, `invalid_precincts_are_refused` and the
    property `roundtrips_random_precincts` (`codestream_roundtrip.rs`);
    `prefix_decode_with_precincts_equals_downsampled_full_decode` and
    `region_plan_with_explicit_precincts_selects_intersecting_packets` (`range_plans.rs`);
    `ojph_expand_decodes_our_precinct_streams` and
    `we_decode_ojph_compress_precinct_streams` (`openjph_interop.rs`), with PPM helpers for
    three components.
  - Built OpenJPH and fetched the corpus with `scripts/fetch-conformance.sh --with-tools`
    (under the git-ignored `target/tools/`), earlier than the plan's Phase 8, to test risk 1
    before building on it.
- Deviation from the plan: none in behaviour. `precinct_exponents` takes `&[[u32; 2]]`, the
  form the codec configuration and the builder hold, and the writer converts its
  `(u16, u16)` pairs. The plan left the argument type open.

| Test | Expected | Actual | Status |
| --- | --- | --- | --- |
| `cargo test -p ndic-core -p ndic-codestream` | all pass | 8 + 43 unit, 11 round-trip, 7 range-plan, 4 OpenJPH, 1 corpus, 2 fixture, 3 malformed: all pass | pass |
| `cargo test -p ndic-codestream --test openjph_interop -- --nocapture` (OpenJPH built) | both directions bit-exact for five progressions | `ojph_expand decoded 60 precinct-partitioned streams of ours`; `decoded 60 precinct-partitioned ojph_compress streams bit-exactly`; the two earlier tests pass | pass |
| `cargo test -p ndic-codestream --test corpus_conformance -- --nocapture` (corpus fetched) | no stream newly failing | 7 bit-exact, 3 skipped (2 subsampling, 1 tiles) | pass |
| `cargo test -p ndic-codestream --test fixtures` | committed `.j2c` and `.jph` fixtures unchanged | 2 passed | pass |
| `cargo clippy -p ndic-core -p ndic-codestream --all-targets` | no warnings | none | pass |

Two tests failed on first run, both through wrong expectations in the new tests and not
through the code under test: a thumbnail width computed with a shift where the resolution
width rounds up, and a full-resolution prefix expected to include the two-byte `EOC`.

### Phase 3: Codec configuration and specification

- **Status:** complete
- Actions taken:
  - `Htj2kConfig::precincts: Option<Vec<[u32; 2]>>`, omitted from serialized metadata when
    `None`. `validate` refuses an empty list and then calls `precinct_exponents`, prefixing
    its message with `htj2k: `. `encode_params` fills `EncodeParams::precincts`.
  - Tests in `htj2k.rs`: `precincts_are_omitted_from_metadata_unless_set`,
    `invalid_precincts_are_refused_when_the_configuration_is_validated`,
    `chunk_with_precincts_round_trips_and_its_prefixes_decode`. In `htj2k_zarrs.rs`:
    `configuration_round_trips_through_metadata` extended, and
    `invalid_precincts_are_refused_when_the_codec_is_created`.
  - `spec/codecs/htj2k/README.md`: the parameter row, a second example, a "Precincts"
    section with a table of other tools' conventions, "custom precincts" removed from the
    not-implemented list, a changelog entry. `schema.json`: the member, with `$defs` for the
    two kinds of pair.
  - `test_spec_schemas.py`: twelve rejected configurations and six accepted ones.
  - The native Python function (`src/lib.rs`) was given its `precincts` argument here and
    not in Phase 4, because the new struct field stops the workspace building without it.
- Deviation from the plan: a JSON `null` for the member is refused in Rust (a
  `deserialize_with` that requires a present value). The plan did not say. Without it
  `"precincts": null` would be a second spelling of "absent" that the schema rejects and
  serde accepts.

| Test | Expected | Actual | Status |
| --- | --- | --- | --- |
| `cargo test -p ndic-zarr --features zarrs` | all pass | 40 unit, 17 `htj2k_zarrs`, and the other suites: all pass | pass |
| `pytest tests/test_spec_schemas.py` | all pass | 40 passed | pass |

### Phase 4: Bindings and the shared fixture

- **Status:** complete
- Actions taken:
  - Python: `nd_image_codecs/_precincts.py` holds `check_precincts`, the one statement of
    the rules for Python, importing neither `zarr` nor the native module. `Htj2kCodec`
    (`zarr_codec.py`) has the `precincts` field, checked in `__post_init__` and held as a
    tuple of tuples; `to_dict` writes it only when set; `_encode_single` passes it.
    `Htj2k` (`__init__.py`) has the same member.
  - TypeScript: `checkPrecincts` in `index.ts`, called by the `Htj2k` constructor and
    `toDict`, and (written now, tested in Phase 5) by `codecSeries`.
  - `fixtures/codestreams/tiny-chunk-32x32-precincts.ndht` (551 bytes) and its `.md`,
    generated through the Python binding. The plane is a codestream (version 1), `COD`
    carries `33 44 44`, and `PLT` lists six packets, one of them empty.
  - The fixture is pinned by `precinct_chunk_fixture_is_byte_stable` (`htj2k_zarrs.rs`),
    `test_precinct_chunks_are_byte_identical_to_the_rust_codec_fixture`
    (`test_htj2k_roundtrip.py`, through the native function and through
    `Htj2kCodec._encode_single`) and "encodes the committed precinct micro-fixture
    byte-for-byte" (`htj2k.test.ts`).
  - `test_imagecodecs_interop.py`:
    `test_imagecodecs_decodes_planes_with_explicit_precincts`, five progressions over seven
    geometries, asserting `Scod` bit 0 and the `COD` precinct bytes before decoding.
  - Python and TypeScript tests for the metadata round trip, hashing, the refusals and
    the entries that are not pairs of integers.
- Deviations from the plan:
  - The fixture's `.md` documents six packets as planned, and adds that the third is an
    empty packet (one zero byte), because the ramp is linear over that precinct.
  - A `null` member is refused by `Htj2kCodec.from_dict`, `Htj2k.from_config` and the
    TypeScript constructor, to match the Rust parser (see Phase 3).
  - The empty-list message is the same words in all three languages: "precincts must not
    be empty; leave it unset for maximal precincts".

| Test | Expected | Actual | Status |
| --- | --- | --- | --- |
| `maturin develop --release` then `pytest` in `bindings/python/nd-image-codecs` | all pass | 368 passed | pass |
| `npm ci`, `npm run build:wasm`, `npm run build`, `npx vitest run` in `bindings/typescript` | all pass | 6 files, 210 tests passed | pass |
| `cargo test -p ndic-zarr --features zarrs --test htj2k_zarrs fixture` | three fixture tests pass | 3 passed | pass |
| OpenJPEG (`imagecodecs` 2026.11.11) on precinct planes, five progressions | bit-exact | 5 parametrized tests passed; an ad hoc run decoded 70 planes | pass |

### Phase 5: The `codec_series` builder option

- **Status:** complete
- Actions taken:
  - Rust: `SeriesSpec::precincts` and `SeriesError::InvalidPrecincts(String)` in
    `series.rs`. The nd-lift-ht arm computes the emitted `xy_levels`, checks the list
    against it and adds the member only when set. The variant's `Display` is the bare
    message, so the three builders print the same text.
  - Python: `codec_series(..., precincts=None)`, checked with `check_precincts` against the
    emitted levels. Lists or tuples in, lists out.
  - TypeScript: `precincts` on `CodecSeriesOptions`, checked with `checkPrecincts`.
  - `ndic series --precincts WxH[,WxH...]`; `precincts` in `CaseOptions` (`zarr_io.rs`), so
    `ndic zarr write` takes the option under the fixture's name.
  - The option mappers: `spec_from_case` (`series_matrix.rs`), `toOptions`
    (`codec-series.test.ts`), `series_args` and the inline `toOpts`
    (`check-series-equality.py`), `builderOptions` (`zarrita-io.mts`).
  - `scripts/gen-series-fixtures.py`: seven option cases and eight error cases.
    `fixtures/codec-series/matrix.json` regenerated: 163 cases, 14 of them error cases.
  - `fixtures/cross-validation/cases.json`: `lift-ht-precincts-uint16`.
  - End-to-end tests that author the pipeline with the option:
    `test_a_series_built_with_precincts_round_trips_through_zarr`
    (`test_htj2k_roundtrip.py`), "round-trips an nd-lift-ht store authored with the
    precincts option" (`zarrita.test.ts`) and
    `an_array_authored_with_the_builder_precincts_option_round_trips` (`htj2k_zarrs.rs`).
    Each writes a `4 x 128 x 128` array in `2 x 64 x 64` chunks, reads it back, reads the
    member from the stored `zarr.json`, and checks every chunk is container version 1 with
    `Scod` bit 0 and precinct bytes `44 55 55 55`.
  - Builder tests per language for what the matrix cannot express: the whole text of each
    refusal (ten cases, the same literals in `series.rs`' style, in
    `test_codec_series_matrix.py` and in `codec-series.test.ts`), entries that are not
    pairs of integers, tuples and `None` in Python, `null` in TypeScript, and that the
    other families do not read the option.
- Deviations from the plan:
  - One error case more than the plan lists: `precincts-size-1-above-r0`
    (`[[64, 64], [1, 64]]`), a side of 1 given directly for resolution 1. The planned
    `precincts-size-1-repeated` reaches the same rule only through the repeat rule.
  - `--precincts` is parsed by `commands::parse_precinct`, beside `parse_wxh` and not by
    it: a clap value parser yields one `[u32; 2]` per comma-separated value and reports a
    `String`, where `parse_wxh` returns `(usize, usize)` in an `anyhow::Result`.
  - The matrix records that an error case is refused, not its message, and that format is
    left alone so the 148 earlier cases stay byte-for-byte what they were. Message parity
    is held by the three per-language tests above, which assert the same literals.
- A1 evidence (matrix): compared with
  `git show $FIDFAB_MERGE_BASE:fixtures/codec-series/matrix.json` case by case. All 148
  earlier cases are present, unchanged and in their earlier order; 15 are new. The diff of
  the file is 640 insertions and no deletion.
- A14 evidence: `check-cross-validation.py --only precincts --keep`, then the kept stores
  read by hand. All three `zarr.json` files carry
  `{"xy_levels": 3, ..., "precincts": [[16, 16], [32, 32]]}`. Chunks `c/0/0` to `c/1/1` are
  7109, 7113, 7100 and 7116 bytes against 8192 raw, container version 1, `Scod` 1,
  precinct bytes `44 55 55 55`, seven packets each, and byte-identical across zarrs,
  zarr-python and zarrita.

| Test | Expected | Actual | Status |
| --- | --- | --- | --- |
| `cargo test -p ndic-zarr --features zarrs` | all pass | 43 unit, 19 `htj2k_zarrs`, 1 `series_matrix`, and the other suites: all pass | pass |
| `cargo test -p ndic-cli` | all pass | 19 unit, 6 `plans_cli` | pass |
| `pytest` in `bindings/python/nd-image-codecs` | all pass | 409 passed | pass |
| `npx vitest run` in `bindings/typescript` | all pass | 6 files, 251 tests passed | pass |
| `scripts/ci/check-series-equality.py` | all cases identical | `all 163 cases identical across rust/python/typescript` | pass |
| `scripts/ci/check-cross-validation.py` (all cases) | all green | `17/17 cases green (3 writers x 3 readers each)`, `lift-ht-precincts-uint16` among them | pass |

### Phase 6: Plane CLI and benchmarks

- **Status:** complete
- Actions taken:
  - `ndic compress --precincts WxH[,WxH...]` (`commands.rs`), with the help text of
    `ndic series --precincts`. The list is checked with `precinct_exponents` against
    `--levels` before the input is read.
  - `ndic inspect` prints `precincts 64x64,128x128,...` in place of the exponent pairs:
    one size per resolution, coarsest first, which is what `COD` holds and a list
    `--precincts` takes.
  - `validate_codec` (`main.rs`) calls `Htj2kConfig::validate` for an `htj2k` object.
  - Tests in `commands.rs`: `precincts_roundtrip_and_are_reported_as_wxh` (a 200 x 150
    plane, `32x16,64x64`: `COD` exponents, 19 packets counted by hand, exact expand, and
    the reported list reproduces the stream), `invalid_precincts_are_refused_before_the_image_is_read`,
    `parses_precinct_entries`. In `main.rs`: `validate_codec_checks_htj2k_precincts`. In
    `tests/plans_cli.rs`: `precincts_make_region_plans_tighter` (A15), through the binary.
  - `bench/rs/ndic-bench-cli/src/workloads/htj2k.rs`: `encode_lane_with` and
    `decode_lane_with` take the `EncodeParams`; `htj2k/precinct_encode_1024` and
    `htj2k/precinct_decode_1024` are registered.
- Deviations from the plan:
  - `ndic inspect` prints one size per resolution, so a one-entry `--precincts 256x256`
    reads back as `256x256` repeated. That is what the stream's `COD` holds, and the
    printed list given back to `--precincts` produces the same bytes (asserted).
  - `encode_lane` and `decode_lane` keep their signatures and call new `_with` variants,
    so the eight existing registrations are untouched.
  - `--validate-codec` now also refuses what `Htj2kConfig::validate` refuses besides
    precincts: `xy_levels` above 32 and an unknown progression name. Both were accepted
    by `--validate-codec` before and refused when an array was opened.

| Test | Expected | Actual | Status |
| --- | --- | --- | --- |
| `cargo test -p ndic-cli` | all pass | 23 unit, 7 `plans_cli` | pass |
| `cargo test -p ndic-cli --features zarr` | all pass | 23 unit, 7 `plans_cli`, 4 `zarr_cli` | pass |
| `cargo run -p ndic-bench-cli --release -- run --filter htj2k/p` | both new entries run in every lane | both ran; compression ratio 0.6154 against 0.6153 for the maximal-precinct plane | pass |
| `cargo clippy -p ndic-cli -p ndic-bench-cli --all-targets` | no warnings | none | pass |

### Phase 7: Documentation

- **Status:** complete
- Actions taken:
  - `docs/architecture/range-access.md`, "Precincts": rewritten. It no longer says writer
    support is pending. Every figure was measured with `ndic compress` and
    `ndic index --target region` on a generated plane whose script and commands are on
    the page (see findings.md, "Measured precinct trade-off").
  - `docs/architecture/codec-series.md`: the `precincts` input, the nd-lift-ht tail, what
    the builder checks and copies, the lowered-levels refusal, an example, the new matrix
    cases and the cross-validation case.
  - `docs/architecture/codestream.md`: a paragraph on precincts in "Anatomy" and the `COD`
    row.
  - `docs/usage/zarr.md` ("Precincts, for stores read by region": a builder call, the
    order, the repeat rule, the lowered-levels rule, older readers, the metadata-only edit,
    and an example configuration), `python.md`, `typescript.md`, `rust.md` (builder option,
    refusal, and the member on the codec configuration), `cli.md` (`ndic series
    --precincts`, `--validate-codec`, `ndic compress --precincts`, `ndic inspect`, a region
    plan comparison, the `ndic zarr write` spec), `thumbnails-and-streaming.md` (the
    `region` row).
  - `spec/codecs/htj2k/README.md`, changelog: releases up to 0.3 reject metadata carrying
    the member and refuse explicit precincts under PCRL or CPRL.
- Deviations from the plan:
  - The page's earlier guidance, "stay with maximal precincts for chunked Zarr data", and
    its estimate of 1 to 2 % size overhead are gone: the measurements do not support
    them. The new guidance is to leave the option unset unless a client reads by region,
    and then to start with `256x256`.
  - The page says plainly that a region plan is a fetch list and that nothing in the
    repository decodes a sparse set of packets, which the plan lists as out of scope.
  - The CLI page's region comparison asserts only "fewer bytes" and gives the two figures
    (1,139 and 1,997 bytes). Its sample plane is a ramp that codes to 2 KB, so a stronger
    claim would be false there. The first draft asserted "under half" and the usage check
    failed on it.
  - No same-page anchor in `cli.md`: MyST warns on a link to an implicit heading in the
    same page (it does not on the cross-page ones).

| Test | Expected | Actual | Status |
| --- | --- | --- | --- |
| `python3 scripts/ci/check-docs-toc.py` | OK | `OK — 38 pages, each listed once in the toc` | pass |
| `cd docs && NODE_OPTIONS=--dns-result-order=ipv4first npm run check` | exit 0 | exit 0; the one "implicit heading reference" warning left is `development/benchmarking.md:156`, which this work does not touch | pass |
| `python scripts/ci/check-usage-docs.py` | every page green | `7/7 usage pages green` | pass |

### Phase 8: Verification and handoff

- **Status:** complete
- Actions taken:
  - Ran every command of A18 on the final tree, and the other commands CI runs that this
    work can reach (table below).
  - `scripts/bench-ab.sh --filter htj2k/` against the merge base `0319cd1`, 5 rounds.
  - `CHANGELOG.md`, Unreleased, 💥 Breaking Changes: one entry for the feature, naming the
    three additions to public Rust types with their migrations, the stricter
    `ndic series --validate-codec`, and what releases up to 0.3 do with the member.
  - Ticked A1 to A19 in task_plan.md, each with its evidence.
- A1 evidence: `git diff $FIDFAB_MERGE_BASE -- fixtures/codestreams` is empty; the
  directory gains `tiny-chunk-32x32-precincts.ndht` and its `.md`. Compared with the
  merge base case by case: `fixtures/cross-validation/cases.json` 16 cases, none missing,
  none changed, order kept, 1 added; `fixtures/codec-series/matrix.json` 148 cases, none
  missing, none changed, order kept, 15 added. The diff removes no line from
  `htj2k_zarrs.rs`, `test_htj2k_roundtrip.py`, `htj2k.test.ts` or `range_plans.rs`.
- A19 evidence: the diff of `crates`, `bench`, `bindings` and `scripts` adds no `unsafe`,
  no `enum`, and nothing matching `0xFF7[0-9A-F]`. `series.rs` names neither
  `ndic_codestream` nor `ndic_htj2k`.
- Not run, and why:
  - CI's `msrv` job uses Rust 1.98.0, which is not installed here and which no repository
    instruction asks to install. Its three `cargo check --locked` commands pass on the
    pinned 1.100.1, and the diff calls nothing newer than 1.98 (the newest are
    `is_some_and`, `div_ceil` and `split_once`).
  - `scripts/fetch-conformance.sh --with-tools` was run once, in Phase 2 of this session,
    and not again: the OpenJPH tools and the corpus it fetched are still under
    `target/tools/`, and the two suites below ran against them.
- Pre-existing, not from this work: `cargo doc --workspace --no-deps` prints six rustdoc
  warnings, all in `ndic-htj2k` and `ndic-lift` files this work does not touch; and
  `cargo check -p ndic-core --no-default-features` fails at the merge base too (findings.md).

| Test | Expected | Actual | Status |
| --- | --- | --- | --- |
| `cargo fmt --all --check` | exit 0 | exit 0 | pass |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 | exit 0, no warning | pass |
| `cargo clippy --workspace --all-targets --features ndic-zarr/zarrs,ndic-lift/serde -- -D warnings` | exit 0 | exit 0, no warning | pass |
| `cargo test --workspace --features ndic-zarr/zarrs,ndic-lift/serde` | all pass | exit 0; 35 test binaries, 313 tests, none failed or ignored | pass |
| `cargo test -p ndic-cli --features zarr` | all pass | 23 unit, 7 `plans_cli`, 4 `zarr_cli` | pass |
| `cargo check -p ndic-zarr -p ndic-core --target wasm32-unknown-unknown` | exit 0 | exit 0 | pass |
| `cargo check --locked --workspace --all-targets --features ndic-zarr/zarrs,ndic-lift/serde,ndic-cli/zarr` and `cargo check --locked -p ndic-zarr --target wasm32-unknown-unknown --features wasm` (on 1.100.1) | exit 0 | exit 0; `Cargo.lock` unchanged | pass |
| `cargo doc --workspace --no-deps` | exit 0, no new warning | exit 0; the six warnings are in untouched files | pass |
| `cargo test -p ndic-codestream --test openjph_interop --test corpus_conformance -- --nocapture` | OpenJPH agrees both ways; corpus unchanged | `ojph_expand decoded 60 precinct-partitioned streams of ours`; `decoded 60 precinct-partitioned ojph_compress streams bit-exactly`; corpus 7 bit-exact, 3 skipped (two YUV 4:2:0, one multi-tile) | pass |
| `maturin develop --release`, then `pytest` in `bindings/python/nd-image-codecs` | all pass | 409 passed | pass |
| `npm run build:wasm`, `npm run build`, `npm test` in `bindings/typescript` | all pass | 6 files, 251 tests passed | pass |
| `python3 scripts/ci/check-docs-toc.py` | OK | `OK — 38 pages, each listed once in the toc` | pass |
| `cd docs && npm ci && NODE_OPTIONS=--dns-result-order=ipv4first npm run check` | exit 0 | exit 0 | pass |
| `python scripts/ci/check-usage-docs.py` | every page green | `7/7 usage pages green` | pass |
| `python scripts/ci/check-series-equality.py` | all cases identical | `all 163 cases identical across rust/python/typescript` | pass |
| `python scripts/ci/check-cross-validation.py` | all green | `17/17 cases green (3 writers x 3 readers each)` | pass |
| `python3 scripts/ci/check-package-versions.py` | agree | `all 23 locations read 0.3.0` | pass |
| `scripts/bench-ab.sh --filter htj2k/` | no regression on the existing `htj2k/` rows | exit 0; 72 existing rows `ok`, each with its ratio unchanged (0.6153, 0.3904, 0.2851, 0.7999); 18 rows `new` (the two precinct benchmarks in nine lanes, ratio 0.6154) | pass |

The benchmark report shows each row in the round where the checkout did best against the
base, and says so, so the negative changes it prints are not a measured speed-up. What it
establishes is that no row was slower in every round and that no ratio moved.

#### Proposed commit message

```text
feat(zarr)!: accept precinct sizes in the htj2k configuration and the codec_series builder

The htj2k codec takes an optional `precincts` member: [width, height] pairs
in samples, one per resolution, coarsest first, the last entry repeated for
every finer resolution. The writer puts them in COD (Scod bit 0, one PPx/PPy
byte per resolution) and emits one packet per precinct, so RangeIndex::region
plans only the precincts a rectangle touches. Unset, the default, no member
is written and every encoded byte is unchanged.

The codec_series builder takes the same list as a first-class option in all
three implementations (SeriesSpec::precincts, precincts=, { precincts }),
copies it unchanged into the htj2k configuration, and checks it with the
codec's rules against the xy_levels it emits, which may be lower than the
value asked for. `ndic series` and `ndic compress` take --precincts
WxH[,WxH...], `ndic inspect` prints the sizes in that form, and
`ndic series --validate-codec` validates an htj2k object as the codec does.

One function, ndic_core::precinct_exponents, states the rules for Rust; the
Python and TypeScript bindings each have one checker with the same wording.
The reader's refusal of PCRL and CPRL with explicit precincts is removed:
OpenJPH and OpenJPEG agree with it on all five progressions.

Tests: round trips over 13 geometries and five progressions, a property
test, prefix and region plans, a committed precinct fixture reproduced
byte-for-byte by Rust, Python and WASM, 15 new builder matrix cases, a
cross-validation case through zarrs, zarr-python and zarrita, and two
benchmarks (htj2k/precinct_encode_1024, htj2k/precinct_decode_1024).

Docs: the htj2k specification and schema, the codec-series, codestream and
byte-range pages (the last with figures measured on a described plane), and
the usage pages.

BREAKING CHANGE: precinct support changes one public Rust field type, adds
two fields and an enum variant, and refuses two inputs that were accepted
before. `ndic_core::EncodeParams::precincts` is now
`Vec<[u32; 2]>`, was `Vec<(u16, u16)>`; the writer refused every non-empty
list until now, so `vec![]` still compiles. Migration: write each size as
`[width, height]`. `ndic_zarr::htj2k::Htj2kConfig` and
`ndic_zarr::series::SeriesSpec` each have a new field, `precincts`.
Migration: end a struct literal of `Htj2kConfig` in `..Default::default()`,
build a `SeriesSpec` with `SeriesSpec::new`, or add `precincts: None` to
either. `ndic_zarr::series::SeriesError` has a new variant,
`InvalidPrecincts`. Migration: add an arm for it, or a wildcard arm, to an
exhaustive `match`. `ndic_codestream::encode_image` and
`ndic compress --levels` refuse more than 32 decomposition levels with
`Error::InvalidArgument`, where they used to write a `COD` no reader
accepts; `ndic series --validate-codec` validates an `htj2k` object as the
codec does, so it also refuses an `xy_levels` above 32 and an unknown
`progression`. Array metadata that carries `precincts` is refused by the
Rust and Python codecs of 0.3 and earlier; removing the member from
`zarr.json` is a metadata-only edit that makes the array readable to them.

Address: https://github.com/fideus-labs/nd-image-codecs/issues/38
```

## 5-Question Reboot Check

| Question | Answer |
| --- | --- |
| Where am I? | Phase 8, the last: verification and handoff |
| Where am I going? | Nothing after it; the acceptance criteria in task_plan.md are ticked with their evidence |
| What's the goal? | An optional `precincts` member on the `htj2k` codec, written to `COD`, in all three ecosystems, set through a first-class `codec_series` builder option, with unchanged output when it is absent |
| What have I learned? | See findings.md, "Results from implementation" and "Measured precinct trade-off" |
| What have I done? | Phases 2 to 7: the writer and reader, the codec configuration and the builder option in Rust, Python and TypeScript, the CLI, two benchmarks, the specification and the documentation. See the session entries above |
