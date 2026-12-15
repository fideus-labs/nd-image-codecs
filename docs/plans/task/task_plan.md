# Task Plan: Configurable precinct sizes in the `htj2k` encoder (issue #38)

## Goal

The `htj2k` codec accepts an optional `precincts` list in its configuration and writes those
sizes to each plane's `COD` marker segment, in Rust, Python and TypeScript alike, so a
region of a plane can be fetched as a few contiguous byte ranges. The `codec_series` builder
takes the same list as a named option in all three of its implementations and in
`ndic series`, so a user sets precincts where they set every other option. Output without
the option stays byte-identical. Addresses
[issue #38](https://github.com/fideus-labs/nd-image-codecs/issues/38).

## Next Step

None in this stage: all eight phases are complete and every acceptance criterion is ticked
with its evidence. The work is uncommitted in the tree for the next workflow stage; the
proposed commit message is in progress.md, Phase 8.

## Current Phase

Complete. Phases 1 to 8 are done.

## Plan-gate revision (2026-12-15)

The first draft left a `precincts` option on the `codec_series` builder out of scope and
had users add the member to the builder's output by hand. The reviewer rejected that: the
option is to be a first-class part of the builder. This revision adopts the feedback in
full and contests none of it. What changed:

- The builder option is in scope: see "The builder option", criteria A11 to A14, and the
  new Phase 5.
- `precinct_exponents` moves from the codestream writer to `ndic-core`, because the builder
  is now its third caller and the builder must stay free of codec crates.
- The Python and TypeScript validation each become one helper shared by the codec class and
  the builder.
- The usage pages set precincts through the builder, not by editing its output.
- The builder lowers `xy_levels` for small chunk planes, so a list can be too long for the
  plane it is built for. The plan refuses that case. Open question 3 gives the
  alternatives.

## Context

A JPEG 2000 precinct groups the code-blocks of one resolution into a rectangle, and one
packet carries one precinct. The writer always uses the default partition (2^15 x 2^15), so
each resolution of a chunk-sized plane is one packet, and a reader that wants a region must
fetch the whole resolution.

What planning found (details and file references are in [findings.md](./findings.md)):

- The reader already decodes explicit precincts, and `RangeIndex::region` already selects
  packets by precinct.
- The writer already emits one packet per precinct, because a plane wider than 2^15 splits
  into several maximal precincts. It hard-codes the exponent 15 at each of its five uses and
  refuses a non-empty `EncodeParams::precincts`. That field exists but its meaning is not
  documented.
- The reader refuses PCRL and CPRL streams with explicit precincts. The refusal predates the
  packet ordering the reader uses now and appears to be stale, but no test shows that.
- The configuration is parsed in three places (Rust serde, a Python dataclass, a TypeScript
  class) and specified in `spec/codecs/htj2k/`.
- The `codec_series` builder is written three times (Rust, pure Python, pure TypeScript)
  and emits a fixed four-member `htj2k` configuration. It lowers `xy_levels` for a small
  chunk plane. A fixture matrix, three matrix tests, `check-series-equality.py` and the
  cross-validation suite pin it. Six places map the builder's options by name, and each
  must learn the new one.

### The codec member

```json
{ "name": "htj2k",
  "configuration": { "xy_levels": 5, "precincts": [[128, 128], [256, 256]] } }
```

- `precincts` is optional. Absent means maximal precincts, `Scod` bit 0 clear, and the same
  bytes as today. It is omitted from serialized metadata when unset.
- Each entry is `[width, height]` in samples of that resolution's own grid.
- Entry `i` applies to resolution `i`. Resolution 0 is the coarsest (the LL band). This is
  the order of `COD` and of OpenJPH's `-precincts`.
- A list shorter than `xy_levels + 1` repeats its last entry, unchanged, for every finer
  resolution. In the example, resolutions 1 to 5 all use 256 x 256.
- Each side is a power of two from 1 to 32768, and at least 2 above resolution 0 (the
  bounds T.800 puts on `PPx` and `PPy`). This is checked after the repeat rule.
- An empty list, or one with more than `xy_levels + 1` entries, is refused.
- The member affects encoding only. A decoder takes the partition from each codestream.

### The builder option

| Where | How it is set |
| --- | --- |
| Rust | `spec.precincts = Some(vec![[256, 256]])` on `SeriesSpec` |
| Python | `codec_series(axes, chunk_shape, dtype, "nd-lift-ht", precincts=[[256, 256]])` |
| TypeScript | `codecSeries(axes, chunkShape, dtype, "nd-lift-ht", { precincts: [[256, 256]] })` |
| CLI | `ndic series --chunks 1,1,32,1024,1024 --precincts 256x256` |
| `ndic zarr write` spec file | `"options": { "precincts": [[256, 256]] }` |

- The option is unset by default. Unset, the builder emits what it emits today, with no
  `precincts` member.
- It means what the codec member means. The builder copies the list into the `htj2k`
  configuration unchanged.
- It applies to the nd-lift-ht family. nd-delta and nd-zfp ignore it, as they ignore
  `xy_levels`.
- The builder checks the list when it builds the series, with the codec's rules, against
  the `xy_levels` it emits. That is the requested value, lowered for a small chunk plane.
  A builder therefore never emits a configuration the codec refuses.
- So a list with more entries than the emitted levels allow is refused, even when the
  requested `xy_levels` would have allowed it. The message gives the emitted level count,
  the chunk plane and the most entries allowed. A list of one entry never becomes too
  long.

### Out of scope

- Changing a default. The codec keeps maximal precincts, and the builder emits `precincts`
  only when asked. It does not pick sizes from the chunk shape.
- Decoding a region from a sparse set of packets. `RangeIndex::region` plans the byte
  ranges; nothing in the repository decodes them, before or after this change.
- Lossy coding, multiple quality layers, tiles.

## Acceptance Criteria

- [x] A1. With no `precincts`, nothing changes. The committed fixtures
  `tiny-chunk-2x16x16-mixed.ndht`, `tiny-chunk-4x8x8.ndht`, `tiny-gradient-8x8.j2c` and
  `tiny-gradient-8x8.jph` are untouched, and the Rust, Python and TypeScript tests that
  re-encode the first pass unmodified. Every case that
  `fixtures/codec-series/matrix.json` and `fixtures/cross-validation/cases.json` hold at
  the merge base is still there with the same content.

  **Evidence.** Met. `git diff $FIDFAB_MERGE_BASE -- fixtures/codestreams` is empty and
  the directory gains only the two new precinct files. The tests that re-encode
  `tiny-chunk-2x16x16-mixed.ndht` (`chunk_fixture_is_byte_stable`,
  `test_chunks_are_byte_identical_to_the_rust_codec_fixture`, the `htj2k.test.ts`
  fixture test) pass, and the diff removes no line from their three files. All 148
  matrix cases and all 16 cross-validation cases of the merge base are present,
  unchanged and in order (compared case by case; progress.md, Phases 5 and 8).
  `scripts/bench-ab.sh` shows every existing `htj2k/` compression ratio unchanged.
- [x] A2. A stream encoded with `EncodeParams::precincts` set parses to a `COD` with `Scod`
  bit 0 set and exactly `xy_levels + 1` exponent pairs: entry `i` for resolution `i`, the
  last entry repeated. `packet_index()` returns one packet per precinct per component.

  **Evidence.** Met. `explicit_precincts_roundtrip_under_every_progression`
  (`codestream_roundtrip.rs`) asserts `Scod` bit 0, the `xy_levels + 1` exponent pairs
  with the last entry repeated, and hand-counted packet totals per component;
  `cod_with_explicit_precincts_roundtrips` (`markers.rs`);
  `precinct_chunk_fixture_is_byte_stable` pins the six packets of the fixture.
- [x] A3. Precinct-partitioned streams decode losslessly through this reader for all five
  progression orders, with one and with several components, covering: one entry repeated, a
  full per-resolution list, non-square precincts, a precinct smaller than the code-block,
  size 1 at resolution 0, `xy_levels = 0`, and plane sizes that are not multiples of the
  precinct. A property test with random geometry, precincts and progression passes.

  **Evidence.** Met. `explicit_precincts_roundtrip_under_every_progression`: 13
  geometries, each under the five orders with one and two components, covering every
  listed case. The property test `roundtrips_random_precincts` passes.
- [x] A4. For a precinct-partitioned RPCL stream, each resolution's planned prefix decodes
  to the same samples as the full stream decoded at that resolution.

  **Evidence.** Met. `prefix_decode_with_precincts_equals_downsampled_full_decode`
  (`range_plans.rs`).
- [x] A5. For a plane with explicit precincts, `RangeIndex::region` over a sub-rectangle at
  the finest level selects exactly the packets whose precinct intersects the rectangle, and
  fetches fewer bytes than the resolution prefix. The existing maximal-precinct test passes
  unchanged.

  **Evidence.** Met. `region_plan_with_explicit_precincts_selects_intersecting_packets`
  (`range_plans.rs`). The maximal-precinct region test is untouched: the diff removes no
  line from that file.
- [x] A6. The codec refuses invalid sizes with `Error::InvalidArgument` and a message naming
  the entry: a side of 0, a side that is not a power of two, a side above 32768, a side of 1
  above resolution 0 (directly or through the repeat rule), and more entries than
  resolutions. The codec configuration also refuses an empty list. The zarrs codec, the
  Python codec and the TypeScript codec each refuse these when the codec is created, and
  the JSON schema rejects the ones it can express. Python and TypeScript, whose types do
  not enforce it, also refuse an entry that is not a pair of integers.

  **Evidence.** Met. `ndic-core` unit tests of `precinct_exponents`;
  `invalid_precincts_are_refused` (`codestream_roundtrip.rs`);
  `invalid_precincts_are_refused_when_the_configuration_is_validated` (`htj2k.rs`);
  `invalid_precincts_are_refused_when_the_codec_is_created` (`htj2k_zarrs.rs`);
  `test_invalid_precincts_are_refused_when_the_codec_is_created`,
  `test_a_null_precincts_member_is_refused` and
  `test_the_native_encoder_refuses_invalid_precincts_too` (`test_htj2k_roundtrip.py`);
  the refusal tests of `htj2k.test.ts`; twelve `REJECTED` entries in
  `test_spec_schemas.py`.
- [x] A7. OpenJPEG decodes precinct-partitioned planes bit-exactly for each of the five
  progression orders, in a test that runs in CI's `python` job
  (`imagecodecs.jpeg2k_decode`). The test checks that `Scod` bit 0 is set in the stream it
  hands over.

  **Evidence.** Met. `test_imagecodecs_decodes_planes_with_explicit_precincts`
  (`test_imagecodecs_interop.py`), one test per progression over seven geometries,
  asserting `Scod` bit 0 and the `COD` precinct bytes before decoding. It is part of
  `pytest bindings/python/nd-image-codecs/tests`, which CI's `python` job runs with
  `imagecodecs` installed.
- [x] A8. OpenJPH agrees in both directions for each of the five progression orders with
  explicit precincts, including a three-component case under PCRL and CPRL: `ojph_expand`
  decodes our streams, and we decode `ojph_compress -precincts` streams. These suites skip
  when OpenJPH is not built, so the result of one local run is recorded in progress.md, as
  is a run of the corpus conformance suite.

  **Evidence.** Met. With OpenJPH built by `scripts/fetch-conformance.sh --with-tools`:
  `ojph_expand decoded 60 precinct-partitioned streams of ours` and `decoded 60
  precinct-partitioned ojph_compress streams bit-exactly` (five orders, one and three
  components, six geometries). Corpus: 7 bit-exact, 3 skipped (two for YUV 4:2:0
  subsampling, one multi-tile), none for a precinct reason. Recorded in progress.md,
  Phases 2 and 8.
- [x] A9. `precincts` round-trips through codec metadata in zarrs (`configuration()`),
  zarr-python (`to_dict` and `from_dict`) and TypeScript (`toDict`), and is absent from all
  three when unset. An array written through zarr-python with a pipeline from
  `codec_series(..., precincts=...)` reads back equal, and its `zarr.json` carries the
  member.

  **Evidence.** Met. `configuration_round_trips_through_metadata` (`htj2k_zarrs.rs`),
  `test_precincts_round_trip_through_metadata` (`test_htj2k_roundtrip.py`) and the
  metadata tests of `htj2k.test.ts`, each with and without the member.
  `test_a_series_built_with_precincts_round_trips_through_zarr` writes the array through
  zarr-python from `codec_series(..., precincts=...)`, reads it back equal and reads the
  member from `zarr.json`.
- [x] A10. A new committed fixture, a chunk encoded with `precincts`, is reproduced
  byte-for-byte by the Rust, Python and TypeScript encoders.

  **Evidence.** Met. `fixtures/codestreams/tiny-chunk-32x32-precincts.ndht`, reproduced
  by `precinct_chunk_fixture_is_byte_stable` (Rust),
  `test_precinct_chunks_are_byte_identical_to_the_rust_codec_fixture` (Python, through
  the native function and through `Htj2kCodec`) and the precinct fixture test of
  `htj2k.test.ts` (WASM).
- [x] A11. The builder takes `precincts` in Rust (`SeriesSpec::precincts`), Python (the
  `precincts` keyword) and TypeScript (`precincts` in the options), and `ndic series` takes
  `--precincts`. Set, with the nd-lift-ht family, the emitted `htj2k` configuration carries
  the list unchanged, including when the builder lowers `xy_levels`. Unset, or with another
  family, the output has no `precincts` member.

  **Evidence.** Met. `SeriesSpec::precincts`, `codec_series(precincts=)`, `codecSeries({
  precincts })` and `ndic series --precincts`.
  `precincts_are_copied_into_the_htj2k_configuration_unchanged`,
  `precincts_are_unchanged_when_xy_levels_is_lowered`,
  `no_precincts_member_unless_the_option_is_set` and `other_families_ignore_precincts`
  in `series.rs`, with the same tests in `test_codec_series_matrix.py` and
  `codec-series.test.ts`; `precincts_reach_the_htj2k_configuration` (`main.rs`).
- [x] A12. The builder refuses, in all three implementations and through `ndic series`:
  the invalid sizes of A6, an empty list, and a list with more entries than the levels the
  builder emits allow, including one the requested `xy_levels` would have allowed. Rust
  returns `SeriesError::InvalidPrecincts`, Python raises `ValueError`, TypeScript throws
  `Error`, and `ndic series` exits non-zero. The message for the last case states the
  emitted level count.

  **Evidence.** Met. `invalid_precincts_are_refused` and
  `a_list_too_long_for_lowered_levels_is_refused_with_the_emitted_count` (`series.rs`,
  `SeriesError::InvalidPrecincts`);
  `test_invalid_precincts_are_refused_with_the_shared_message` (Python, `ValueError`)
  and the same ten literal messages in `codec-series.test.ts` (`Error`);
  `invalid_precincts_exit_with_the_builders_message` (`main.rs`). The lowered-levels
  message reads "the builder lowers xy_levels from 5 to 3 ... a list for xy_levels = 3
  has at most 4".
- [x] A13. The fixture matrix holds the builder cases and error cases Phase 5 lists. The
  Rust, Python and TypeScript matrix tests and `scripts/ci/check-series-equality.py` pass
  on it. The zarrs codec and `spec/codecs/htj2k/schema.json` accept every `htj2k`
  configuration in it (`accepts_every_series_builder_configuration` and
  `test_spec_schemas.py`).

  **Evidence.** Met. Seven option cases and eight error cases, one more than Phase 5
  lists (`precincts-size-1-above-r0`). `series_matrix.rs`, `test_codec_series_matrix.py`
  and `codec-series.test.ts` pass on the 163 cases; `check-series-equality.py` prints
  `all 163 cases identical across rust/python/typescript`;
  `accepts_every_series_builder_configuration` and `test_spec_schemas.py` pass.
- [x] A14. A cross-validation case built with the option passes
  `scripts/ci/check-cross-validation.py`: zarrs, zarr-python and zarrita each write the
  array, each reads all three stores, and the stored chunks are byte-identical. One recorded
  check shows the case's chunk holds codestreams, not stored planes, with `Scod` bit 0 set.

  **Evidence.** Met. `check-cross-validation.py`: `17/17 cases green (3 writers x 3
  readers each)`, `lift-ht-precincts-uint16` among them, its chunks byte-identical
  across the three writers. The recorded check (progress.md, Phase 5): container version
  1, `Scod` 1, precinct bytes `44 55 55 55`, seven packets a chunk.
- [x] A15. `ndic compress --precincts` writes a stream that `ndic expand` restores exactly
  and `ndic inspect` reports with the sizes given. `ndic index --target region` on it
  plans fewer bytes than on the same image compressed without the flag.

  **Evidence.** Met. `precincts_roundtrip_and_are_reported_as_wxh` (`commands.rs`) and
  `precincts_make_region_plans_tighter` (`tests/plans_cli.rs`, through the binary):
  exact expand, `inspect` prints `precincts 64x64,128x128,128x128,128x128`, and the
  region plan is under a third of the maximal-precinct plan. `inspect` prints one size
  per resolution, so a short list reads back with its last entry repeated.
- [x] A16. The specification defines the member: pair order, resolution order, the repeat
  rule, units, bounds, that it is encoder-side, and how the convention differs from
  OpenJPEG's `-c`. `schema.json` has it. `docs/architecture/codec-series.md` lists the
  builder option and states what happens when the builder lowers `xy_levels`.
  `docs/architecture/range-access.md` no longer says writer support is pending, and every
  figure it gives for explicit precincts was measured with this implementation on an input
  the page describes. The usage pages set precincts through the builder, and
  `scripts/ci/check-usage-docs.py`, which runs their snippets, passes.

  **Evidence.** Met. `spec/codecs/htj2k/README.md` ("Precincts", "Other tools'
  conventions") and `schema.json`; `docs/architecture/codec-series.md`;
  `docs/architecture/range-access.md`, whose figures are in findings.md, "Measured
  precinct trade-off", with the generating script and commands on the page; the usage
  pages. `check-usage-docs.py`: `7/7 usage pages green`.
- [x] A17. Two benchmarks for an explicit-precinct plane (encode and decode) are
  registered, and `scripts/bench-ab.sh --filter htj2k/` reports no regression on the
  existing `htj2k/` benchmarks.

  **Evidence.** Met. `htj2k/precinct_encode_1024` and `htj2k/precinct_decode_1024` are
  registered. `scripts/bench-ab.sh --filter htj2k/` (merge base `0319cd1`, 5 rounds)
  exits 0: all 72 existing rows `ok` with unchanged ratios, the 18 new rows `new`. The
  report shows each row in the checkout's best round, so its changes are not a speed-up
  claim.
- [x] A18. These pass: `cargo fmt --all --check`; `cargo clippy --workspace --all-targets`
  with and without `--features ndic-zarr/zarrs,ndic-lift/serde`;
  `cargo test --workspace --features ndic-zarr/zarrs,ndic-lift/serde`;
  `cargo check -p ndic-zarr -p ndic-core --target wasm32-unknown-unknown`; the Python
  tests; the TypeScript tests; `python3 scripts/ci/check-docs-toc.py`;
  `cd docs && npm run check`; `python3 scripts/ci/check-series-equality.py`;
  `python3 scripts/ci/check-cross-validation.py`.

  **Evidence.** Met. Each command and its result is in progress.md, Phase 8.
- [x] A19. No JPEG 2000 Part 2 marker is emitted or parsed, no `unsafe` is added, and no
  new error enum is added. The builder stays pure metadata: `series.rs` names nothing from
  `ndic-codestream` or `ndic-htj2k`, and `check-series-equality.py` still runs the Python
  and TypeScript builders from their source trees, with no native module and no WASM core.

  **Evidence.** Met. The diff adds no `unsafe`, no `enum`, and no marker in the Part 2
  range (`0xFF74` to `0xFF79`); `SeriesError` gains a variant and `ndic_core::Error` is
  reused. `series.rs` names `ndic_core::precinct_exponents` and nothing from
  `ndic-codestream` or `ndic-htj2k`. `check-series-equality.py` is unchanged in how it
  runs the Python and TypeScript builders.

## Phases

### Phase 1: Discovery and planning

- [x] Read the issue and the architecture pages for the codestream, range access and the
  Zarr codecs
- [x] Map the writer, reader, geometry, codec configuration, bindings, CLI, spec and tests
- [x] Check OpenJPH's and OpenJPEG's precinct conventions against their sources
- [x] Check what the sandbox can build and run
- [x] Write findings.md and this plan
- [x] Plan-gate revision: map the `codec_series` builder and what pins it, and bring the
  builder option into scope
- **Status:** complete

### Phase 2: Writer and reader (`ndic-core`, `ndic-codestream`)

- [x] `crates/ndic-core/src/params.rs`: rewrite the comment on `EncodeParams::precincts`
  to state the units, `(width, height)`, the resolution order, the repeat rule and the
  bounds. The type does not change.
- [x] Same file: add `precinct_exponents(sizes, xy_levels) -> Result<Vec<(u8, u8)>>`,
  exported from the crate root. Sizes are `u32` pairs, so the upper bound is checked here
  and not by each caller. It returns an empty list for an empty input and otherwise
  `xy_levels + 1` exponent pairs with the repeat rule applied. It refuses, with
  `Error::InvalidArgument` naming the entry index and its value, each case in A6. Unit
  tests cover each refusal and the repeat rule.
- [x] `crates/ndic-codestream/src/writer.rs`, `encode_image_with_depth`: replace the
  refusal of non-empty `precincts` with that call; build the `Cod` before block coding,
  with `scod` bit 0 set and the exponent list filled when precincts are explicit; read
  every exponent through `cod.precinct_exp(r)` in place of the five hard-coded uses of 15
  (two `effective_cb` calls, `precinct_grid`, the `packet_sequence` closure, and the
  band-coordinate `pp`); pass the x and y band-coordinate exponents separately to
  `precinct_block_range`.
- [x] `crates/ndic-codestream/src/reader.rs`: remove the PCRL/CPRL refusal from
  `check_supported`. Correct the module comment's supported scope.
- [x] Correct the comments that say the writer is maximal-only: the module comment of
  `writer.rs`, `encode_image`'s error list, `effective_cb` in `geometry.rs`, and
  `RangeIndex::region` in `range.rs`.
- [x] Unit tests: `Cod` with `scod = 1` round-trips through `to_bytes` and `parse` with
  `PPx` in the low nibble (`markers.rs`); `packet_sequence` gives a hand-computed PCRL and
  CPRL order when the exponents differ per resolution (`geometry.rs`).
- [x] `tests/codestream_roundtrip.rs`: a table test over the geometries of A3, five
  progressions, one and two components, asserting decode identity and A2; a refusal test
  for A6; random precincts and progression in the existing property test.
- [x] `tests/range_plans.rs`: the prefix invariant of A4 with precincts; the region plan of
  A5, compared packet by packet against `packet_index()`.
- [x] `tests/openjph_interop.rs`: precinct cases in both directions for five progressions,
  and helpers for a three-component PPM case (A8). These still skip without OpenJPH.
- [x] Run `cargo test -p ndic-core -p ndic-codestream`.
- **Status:** complete

### Phase 3: Codec configuration and specification (`ndic-zarr`, `spec/`)

- [x] `crates/ndic-zarr/src/htj2k.rs`: add
  `precincts: Option<Vec<[u32; 2]>>` to `Htj2kConfig` with
  `#[serde(default, skip_serializing_if = "Option::is_none")]`, and `None` in `Default`.
- [x] `Htj2kConfig::validate`: refuse an empty list, then call `precinct_exponents` with
  `xy_levels`. Messages start `htj2k: precincts`.
- [x] `Htj2kConfig::encode_params`: fill `EncodeParams::precincts`.
- [x] Tests in `htj2k.rs`: a chunk with precincts round-trips with and without the index;
  each `prefix[r]` of its index decodes resolution `r`; the default configuration
  serializes to the same four members as before; `[[256, 256]]` round-trips through serde;
  the refusals of A6.
- [x] `crates/ndic-zarr/tests/htj2k_zarrs.rs`: `precincts` in
  `configuration_round_trips_through_metadata`; refusal at codec creation.
- [x] `spec/codecs/htj2k/README.md`: a `precincts` row in the parameter table; a
  "Precincts" section stating everything in A16; a second example; remove "custom
  precincts" from the not-implemented list; a changelog entry saying the member needs no
  new container version and that a reader that predates the member rejects metadata that
  carries it, as the unknown-member rule requires.
- [x] `spec/codecs/htj2k/schema.json`: `precincts` as an array of 1 to 33 pairs of powers
  of two, the first pair from 1 and later pairs from 2 (`prefixItems` and `items`).
- [x] `bindings/python/nd-image-codecs/tests/test_spec_schemas.py`: configurations with
  `precincts` that the schema must accept, and additions to `REJECTED` (empty list, a
  three-element entry, a side of 3, a side of 65536, a side of 1 in a later entry).
- [x] Run `cargo test -p ndic-zarr --features zarrs`.
- **Status:** complete

### Phase 4: Bindings and the shared fixture (Python, TypeScript)

- [x] `bindings/python/nd-image-codecs/src/lib.rs`: `htj2k_encode` takes
  `precincts: Option<Vec<[u32; 2]>>`, default `None`, and passes it to `Htj2kConfig`.
- [x] Python: one private helper in the pure-Python package that checks a `precincts`
  list against a level count (the rules of A6, plus the empty list) and returns it as a
  list of two-element lists. It imports neither `zarr` nor the native module, because
  Phase 5's builder calls it too.
- [x] `zarr_codec.py`, `Htj2kCodec`: a `precincts` field, `None` by default, checked by
  that helper and stored as a tuple of tuples in `__post_init__` so the codec stays
  hashable; `to_dict` writes the member only when set; `_encode_single` passes it.
- [x] `__init__.py`, `Htj2k`: the same member in the constructor, `to_dict` and
  `from_config`.
- [x] `bindings/typescript/src/index.ts`: `precincts?: [number, number][]` on the
  `Htj2kConfig` interface; one check function with the same rules, called by the `Htj2k`
  constructor and, in Phase 5, by `codecSeries`; `toDict` writes the member only when set.
- [x] Create `fixtures/codestreams/tiny-chunk-32x32-precincts.ndht` from `encode_chunk`
  (the Python binding is the shortest route), once Phase 2's tests pass: shape `(32, 32)`,
  `uint16`, sample `i` holding `(i * 7) mod 4096`, `xy_levels: 2`,
  `precincts: [[8, 8], [16, 16]]` (six packets). Write its `.md` sibling in the form of the
  existing ones. Check the plane is a codestream, not a stored plane.
- [x] Pin the fixture three times: `precinct_chunk_fixture_is_byte_stable` in
  `htj2k_zarrs.rs`, and the matching tests in `test_htj2k_roundtrip.py` and
  `htj2k.test.ts` (A10).
- [x] `test_htj2k_roundtrip.py`: metadata round trip with and without the member; `hash()`
  of a codec with precincts; the refusals of A6.
- [x] `test_imagecodecs_interop.py`: the OpenJPEG test of A7, parametrized over the five
  progressions.
- [x] `htj2k.test.ts`: `toDict` with and without the member; the refusals of A6; a WASM
  round trip with precincts.
- [x] Run `maturin develop --release` then the Python tests; `npm ci`,
  `npm run build:wasm`, `npm run build`, `npm test` in `bindings/typescript`.
- **Status:** complete

### Phase 5: The `codec_series` builder option (Rust, Python, TypeScript, `ndic series`)

- [x] `crates/ndic-zarr/src/series.rs`: `SeriesSpec::precincts: Option<Vec<[u32; 2]>>`,
  `None` in `SeriesSpec::new`; a `SeriesError::InvalidPrecincts(String)` variant. In the
  nd-lift-ht arm, compute the emitted `xy_levels` first, refuse an empty list, check the
  list with `ndic_core::precinct_exponents` against the emitted levels, and add
  `precincts` to the configuration only when set. When the list is too long because the
  levels were lowered, the message states the emitted level count, the chunk plane and the
  most entries allowed. The other families do not read the field. Update the module
  comment and `SeriesSpec`'s field comments.
- [x] Unit tests in `series.rs`: the list is emitted unchanged; it is emitted unchanged
  when the levels are lowered; unset emits no member; nd-delta and nd-zfp ignore it; each
  refusal of A12, with the too-long-after-lowering message checked.
- [x] `bindings/python/.../__init__.py`, `codec_series`: a `precincts` keyword, `None` by
  default, checked with Phase 4's helper against the emitted levels. It accepts lists or
  tuples and emits lists, so the output equals its own JSON form. Document it in the
  docstring.
- [x] `bindings/typescript/src/index.ts`: `precincts?: [number, number][]` on
  `CodecSeriesOptions`, checked with Phase 4's function against the emitted levels.
- [x] `crates/ndic-cli/src/main.rs`: `ndic series --precincts WxH[,WxH...]`, parsed with
  `parse_wxh`. The help text states the order (coarsest resolution first) and the repeat
  rule. Tests beside the existing `series` tests: the flag reaches the configuration, and
  a bad list exits with the builder's message.
- [x] `crates/ndic-cli/src/zarr_io.rs`: `precincts` in `CaseOptions`, passed to the spec,
  so `ndic zarr write` accepts the option under the name the fixtures use.
- [x] Teach the other option mappers the name: `spec_from_case` in
  `crates/ndic-zarr/tests/series_matrix.rs`, `toOptions` in
  `bindings/typescript/test/codec-series.test.ts`, `series_args` and the inline `toOpts`
  in `scripts/ci/check-series-equality.py`, and `builderOptions` in
  `bindings/typescript/scripts/zarrita-io.mts`.
- [x] `scripts/gen-series-fixtures.py`, option cases, each nd-lift-ht `uint16` on `zyx`
  chunks `32x256x256` unless noted: one entry (`[[128, 128]]`); a short per-resolution
  list (`[[32, 32], [64, 64], [128, 128]]`); a full six-entry list (`yx`, `512x512`); a
  non-square entry (`[[64, 128]]`); lowered levels (`16x64x64`, `[[16, 16], [32, 32]]`,
  emitted with `xy_levels: 3`); size 1 at resolution 0 (`xy_levels: 0`, `[[1, 1]]`); and
  nd-zfp `float32` with the option, which emits no member.
- [x] Same file, error cases: an empty list; `[[0, 64]]`; `[[100, 128]]`;
  `[[65536, 65536]]`; `[[1, 1]]` with five levels; seven entries on `32x256x256`; and five
  entries on `16x64x64`, which the requested five levels allow and the emitted three do
  not.
- [x] Run `python3 scripts/gen-series-fixtures.py`. Compare the result with
  `git show $FIDFAB_MERGE_BASE:fixtures/codec-series/matrix.json` case by case and record
  that every earlier case is unchanged (A1).
- [x] `fixtures/cross-validation/cases.json`: add `lift-ht-precincts-uint16`: shape
  `[128, 128]`, axes `y, x`, chunks `[64, 64]`, `uint16`, options
  `{"precincts": [[16, 16], [32, 32]]}`. The builder lowers its levels to 3, so the case
  also runs that path through three real stores. Read one chunk it writes, confirm the
  container version is 1 and `Scod` bit 0 is set, and record it (A14).
- [x] End-to-end tests that author the pipeline with the builder option: the zarr-python
  array of A9 in `test_htj2k_roundtrip.py`; a zarrita round trip in `zarrita.test.ts`; an
  array round trip through the zarrs pipeline in `htj2k_zarrs.rs`.
- [x] Run `cargo test -p ndic-zarr --features zarrs`, `cargo test -p ndic-cli`, the Python
  and TypeScript matrix tests, `python3 scripts/ci/check-series-equality.py` and
  `python3 scripts/ci/check-cross-validation.py --only precincts`.
- **Status:** complete

### Phase 6: Plane CLI and benchmarks (`ndic-cli`, `bench/`)

- [x] `crates/ndic-cli/src/commands.rs`: `ndic compress --precincts WxH[,WxH...]`, the
  syntax and help text of `ndic series --precincts`.
- [x] `ndic inspect`: print precinct sizes as `WxH`, the form `--precincts` takes, in place
  of the exponent pairs.
- [x] `crates/ndic-cli/src/main.rs`, `validate_codec`: call `Htj2kConfig::validate`, so a
  documented `precincts` is checked beyond its JSON shape.
- [x] Tests: compress, inspect and expand with `--precincts` in `commands.rs`; the region
  comparison of A15 in `tests/plans_cli.rs`.
- [x] `bench/rs/ndic-bench-cli/src/workloads/htj2k.rs`: let `encode_lane` and `decode_lane`
  take the `EncodeParams`, and register `htj2k/precinct_encode_1024` and
  `htj2k/precinct_decode_1024` (the 1024 x 1024 synthetic plane, 256 x 256 precincts).
- [x] Run `cargo test -p ndic-cli` and
  `cargo run -p ndic-bench-cli --release -- run --filter htj2k/precinct`.
- **Status:** complete

### Phase 7: Documentation

- [x] `docs/architecture/codec-series.md`: `precincts` in the inputs table and in the
  nd-lift-ht tail; a paragraph on what the builder checks, that it copies the list
  unchanged, and that a list too long for a lowered `xy_levels` is refused; the new matrix
  cases under "Testing".
- [x] `docs/architecture/range-access.md`, "Precincts": rewrite for a writer that supports
  them. Measure a maximal and a precinct-partitioned encoding of one generated plane with
  `ndic compress` and `ndic index --target region`. State the plane's formula and the
  commands on the page. Replace the estimated figures with the measured ones. Say when
  precincts are worth setting and that the default is unchanged.
- [x] `docs/architecture/codestream.md`: the `COD` row and the anatomy text mention the
  precinct sizes.
- [x] `docs/usage/zarr.md`: `precincts` in "The `codec_series` builder" with a builder
  call; an example configuration carrying the member; the order, the repeat rule and the
  lowered-levels rule in one paragraph.
- [x] `docs/usage/python.md`, `docs/usage/typescript.md`, `docs/usage/rust.md`: the builder
  call with the option, and the member on the codec configuration.
- [x] `docs/usage/cli.md`: `ndic series --precincts`, `ndic compress --precincts`, and the
  option in the `ndic zarr write` spec. `docs/usage/thumbnails-and-streaming.md`: the
  `region` row says what makes the plan tight.
- [x] Follow the page rules in AGENTS.md: fence languages, link forms, no new page.
- [x] Run `python3 scripts/ci/check-docs-toc.py`,
  `cd docs && NODE_OPTIONS=--dns-result-order=ipv4first npm run check` and
  `python3 scripts/ci/check-usage-docs.py`.
- **Status:** complete

### Phase 8: Verification and handoff

- [x] Run `scripts/fetch-conformance.sh --with-tools`, then
  `cargo test -p ndic-codestream --test openjph_interop --test corpus_conformance -- --nocapture`.
  Record what passed and what was skipped (A8).
- [x] Run every command in A18 and record each result in progress.md.
- [x] Run `scripts/bench-ab.sh --filter htj2k/` and record the comparison (A17).
- [x] Add the public API changes to `CHANGELOG.md` under Unreleased,
  💥 Breaking Changes, each with its migration: the `EncodeParams::precincts` type
  (`[width, height]`), the `Htj2kConfig` field and the `SeriesSpec` field
  (`..Default::default()`, `SeriesSpec::new`), and the `SeriesError` variant (a wildcard
  arm).
- [x] Tick each acceptance criterion with its evidence, as the earlier plans in
  `docs/plans/` do. Leave unticked any that is not met, with the reason.
- [x] Propose the commit message: `feat(zarr)!: accept precinct sizes in the htj2k
  configuration and the codec_series builder`, with a `BREAKING CHANGE:` footer naming the
  changed field type, the three additions with their migrations, and the new refusals
  (the footer is what commitizen puts in the release body).
- **Status:** complete

## Size and split

The builder option adds a phase. Most of it is mechanical: one option carried through
three builders, one CLI flag, six option mappers and a regenerated matrix. The whole is now
more than one comfortable session. It still belongs in one pull request, because the
member without the builder option is the awkward API the reviewer turned down.

If it has to be split, cut after Phase 5. Phases 2 to 5 with the gates of Phase 8 are the
issue's request with a first-class builder option, and they stand alone under three
conditions. `docs/architecture/codec-series.md` and the builder sections of the usage pages
are updated in the same change. The two sentences in `range-access.md` that say writer
support is pending are corrected in it. The two benchmarks are registered in it, as
AGENTS.md requires of the change that adds the code. `ndic compress --precincts`,
`ndic inspect` and the measured guidance follow as a second change.

## Risks and Open Questions

### Risks

1. **PCRL and CPRL with explicit precincts are unverified.** The plan removes the reader's
   refusal on the strength of reading the code against T.800 B.12. A7 and A8 are the test.
   If OpenJPEG or OpenJPH disagrees with our packet order and the cause is not found
   quickly, do not ship the combination: restore the reader's refusal, have the writer and
   the three codec validators refuse `precincts` together with PCRL or CPRL, list the
   combination under "not currently implemented" in the spec, and leave A3, A7 and A8
   unticked for those two orders with the evidence. That narrows the feature and needs the
   reviewer's agreement. The builder is unaffected, because it always emits RPCL.
2. **Removing the refusal changes what the corpus suite decodes.** Any corpus stream that
   was skipped for this reason must now decode bit-exactly. Phase 8 runs the suite for that
   reason.
3. **A binding that drops the member still round-trips.** The shared fixture (A10), the
   `Scod` check in A7 and the byte-identical chunks of A14 catch it. Do not replace any of
   them with a round-trip test.
4. **The three builders, or a builder and its codec, could disagree on a rule.** The
   matrix's error cases run through all three builders. Its accepted cases run through the
   zarrs codec and the schema. Python and TypeScript each have one helper for both the
   builder and the codec class, and Rust has one function. A rule the matrix does not
   exercise is unprotected, so every rule in A12 has a matrix case.
5. **An option mapper that forgets `precincts` drops it silently.** The TypeScript mappers
   copy known names and ignore the rest. A forgotten mapper fails its matrix cases, and a
   forgotten `zarrita-io.mts` mapper fails A14's byte comparison, so each is caught, but
   only if the matrix and the cross-validation case are in place before the mappers are
   called done.
6. **The cross-validation case might come out as stored planes.** Its input is uniform
   noise, which barely compresses. Measured with today's encoder and maximal precincts, the
   chunk for a 32 x 32 `uint16` noise plane is 1,939 bytes against 2,048 raw, a margin more
   packets could use up. For a 64 x 64 plane it is 7,003 against 8,192. The case therefore
   uses 64 x 64 chunks, and Phase 5 checks the result. If the planes are stored after all,
   enlarge the chunk plane.
7. **Three public API additions break some Rust callers.** A full struct literal of
   `Htj2kConfig` or `SeriesSpec`, and an exhaustive match on `SeriesError`. They cannot be
   avoided. They go in the changelog and the commit footer.
8. **Older readers reject metadata carrying `precincts`.** The Rust and Python parsers of
   nd-image-codecs 0.3 and earlier refuse unknown members, as the spec requires. (The
   TypeScript class of those versions ignores them.) All three can decode the chunks
   themselves, except under PCRL or CPRL, which those readers refuse with explicit
   precincts. The spec and the usage page say so, and say that removing the member from
   `zarr.json` is a metadata-only edit.
9. **Very small precincts cost bytes.** Each packet costs at least one header byte and one
   `PLT` byte, and a precinct smaller than the code-block shrinks the code-block. The
   documentation says so. The plan does not add a lower bound beyond T.800's.
10. **pyo3 does not extract a Rust tuple from a Python list.** Use `[u32; 2]` in the native
    signature.
11. **The fixture plane might come out stored.** If the codestream is not smaller than the
    raw plane, the fixture pins nothing about precincts. The fixture test asserts container
    version 1.

### Open questions for the reviewer

The plan-gate feedback is adopted in full. None of these questions reopens it.

1. Pair order. The plan uses `[width, height]`, as OpenJPH, OpenJPEG, `COD` and this
   project's `--block` and `--rect` do. Zarr shapes are `(y, x)`, so `[height, width]` is
   defensible. Recommendation: keep `[width, height]` and state it in every place the
   member is documented.
2. Extra entries in the codec member. The plan refuses a list longer than `xy_levels + 1`.
   OpenJPH ignores the extras. Recommendation: refuse.
3. A list too long for a lowered `xy_levels`, which only the builder can produce. With the
   default five levels, a six-entry list is valid for a 256 x 256 chunk plane and too long
   for a 64 x 64 one, where the builder emits three levels. The plan refuses it and says
   why in the message. Two alternatives adapt the list instead. Dropping entries from the
   front keeps each remaining resolution at the size it was given relative to full
   resolution. Dropping them from the back keeps entry `i` on resolution `i`. They give
   different partitions and neither is obviously what a caller meant, which is the argument
   for refusing. Refusing can also be relaxed later without breaking anyone, and an
   adapting rule cannot be withdrawn. Recommendation: refuse. A list of one entry, the
   issue's measured case, is never too long.
4. Whether the next release should make a precinct partition the default for large planes.
   The plan does not, and the measurements of Phase 7 are what such a decision would need.

## Decisions Made

| Decision | Rationale |
| --- | --- |
| `precincts` is a list of `[width, height]` sizes, coarsest resolution first, last entry repeated | The order of `COD` and of OpenJPH, which the issue prefers. One entry then covers every resolution |
| Empty lists and lists longer than `xy_levels + 1` are refused | An empty list would be a second spelling of "absent". Extra entries usually mean a list written finest first |
| The member is omitted from metadata when unset | Existing metadata, the builder output and every committed fixture stay byte-identical |
| The default stays maximal | The issue does not ask for a change, and a change would move every encoded byte |
| The `codec_series` builder takes `precincts` as a named option in all three implementations and in `ndic series` | The reviewer's decision at the plan gate. The builder is the entry point users are sent to, and editing its output by hand is awkward |
| The builder copies the list unchanged and checks it against the levels it emits | Its output is then always a configuration the codec accepts, and what the user passed is what `zarr.json` holds |
| The builder refuses a list too long for a lowered `xy_levels` | Either way of shortening it guesses at the caller's intent. See open question 3 |
| nd-delta and nd-zfp ignore the builder option | Every family-specific option already behaves this way, `xy_levels` included |
| One Rust function in `ndic-core` validates sizes and yields `COD` exponents | The writer, the codec configuration and the builder cannot then disagree, and the builder needs no codec crate for it |
| One helper per language serves the codec class and the builder in Python and TypeScript | The rules are stated once per language, not twice |
| The writer reads exponents through `Cod::precinct_exp` | The reader uses the same call |
| The reader's PCRL/CPRL refusal is removed, subject to A7 and A8 | Otherwise the spec needs a cross-member rule that exists only because of this implementation |
| A second committed fixture, and a cross-validation case built with the option | The fixture shows each binding passes the member to the encoder. The case shows the option reaches stored chunks in three real stores |

## Errors Encountered

| Error | Attempt | Resolution |
| --- | --- | --- |
| `gh issue view 38 --comments` printed nothing | 1 | `gh issue view 38 --json ...` returned the issue |
| New prefix test failed: `plan.max_res` 0, expected 1 | 1 | The test's own expectation was wrong: `RangeIndex::thumbnail` selects by the `ceil` width of a resolution, so the test uses `div_ceil` |
| Same test: last prefix did not equal the stream length | 1 | The prefix ends before the two-byte `EOC`; the test asserts `prefix + 2 == len` |
| Adding the `Htj2kConfig` field stopped `bindings/python/.../src/lib.rs` building | 1 | Gave the native function its `precincts` argument in Phase 3 rather than Phase 4 |
| An ad hoc OpenJPEG check on a 5 x 6 plane with one-sample precincts found a stored plane, not a codestream | 1 | Tiny planes with many precincts are stored (version 2); the interop cases use planes of 64 x 64 and up |
| `ndic series --precincts -8x8` reached clap as an unknown flag, not the parser | 1 | The malformed example in the test is `8x-8` |
| The background TypeScript setup task reported exit 1 | 1 | Its own exit file said 0, and `npm ci`, `build:wasm` and `build` had all succeeded; the suite ran |
| `check-usage-docs.py` failed on `cli.md`: a region plan with precincts was not under half the plain one | 1 | The page's sample is a ramp that codes to 2 KB; the snippet asserts "fewer bytes" and the text gives both figures |
| `docs` strict build warned about a same-page `#anchor` link in `cli.md` | 1 | Replaced the link with plain text; cross-page anchors do not warn |

## Notes

- The implementing session should read [findings.md](./findings.md), "Things the
  implementing session needs to know", before Phase 4. It covers the sandbox's Python
  package, `node_modules`, and the docs build.
- Update each phase's status and the Next Step section as work advances, and log test
  results in [progress.md](./progress.md).
