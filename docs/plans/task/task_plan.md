# Task Plan: Configurable precinct sizes in the `htj2k` encoder (issue #38)

## Goal

The `htj2k` codec accepts an optional `precincts` list in its configuration and writes those
sizes to each plane's `COD` marker segment, in Rust, Python and TypeScript alike, so a
region of a plane can be fetched as a few contiguous byte ranges. Output without the member
stays byte-identical. Addresses
[issue #38](https://github.com/fideus-labs/nd-image-codecs/issues/38).

## Next Step

Start Phase 2: add `precinct_exponents` to `crates/ndic-codestream/src/writer.rs` with its
refusal tests, then replace the writer's hard-coded exponent 15.

## Current Phase

Phase 2 (pending). Phase 1, discovery and planning, is complete. Nothing is implemented.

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

### The interface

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

### Out of scope

- Changing the default. Maximal precincts stay the default.
- A `precincts` option on the `codec_series` builder. A user adds the member to the
  builder's output. A builder option means three implementations and a regenerated fixture
  matrix, and is a follow-up.
- Decoding a region from a sparse set of packets. `RangeIndex::region` plans the byte
  ranges; nothing in the repository decodes them, before or after this change.
- Lossy coding, multiple quality layers, tiles.

## Acceptance Criteria

- [ ] A1. With no `precincts`, encoder output does not change. The committed fixtures
  `tiny-chunk-2x16x16-mixed.ndht`, `tiny-chunk-4x8x8.ndht`, `tiny-gradient-8x8.j2c` and
  `tiny-gradient-8x8.jph` are untouched, and the Rust, Python and TypeScript tests that
  re-encode the first pass unmodified.
- [ ] A2. A stream encoded with `EncodeParams::precincts` set parses to a `COD` with `Scod`
  bit 0 set and exactly `xy_levels + 1` exponent pairs: entry `i` for resolution `i`, the
  last entry repeated. `packet_index()` returns one packet per precinct per component.
- [ ] A3. Precinct-partitioned streams decode losslessly through this reader for all five
  progression orders, with one and with several components, covering: one entry repeated, a
  full per-resolution list, non-square precincts, a precinct smaller than the code-block,
  size 1 at resolution 0, `xy_levels = 0`, and plane sizes that are not multiples of the
  precinct. A property test with random geometry, precincts and progression passes.
- [ ] A4. For a precinct-partitioned RPCL stream, each resolution's planned prefix decodes
  to the same samples as the full stream decoded at that resolution.
- [ ] A5. For a plane with explicit precincts, `RangeIndex::region` over a sub-rectangle at
  the finest level selects exactly the packets whose precinct intersects the rectangle, and
  fetches fewer bytes than the resolution prefix. The existing maximal-precinct test passes
  unchanged.
- [ ] A6. Invalid sizes are refused with `Error::InvalidArgument` and a message naming the
  entry: a side of 0, a side that is not a power of two, a side above 32768, a side of 1
  above resolution 0 (directly or through the repeat rule), and more entries than
  resolutions. The codec configuration also refuses an empty list. The zarrs codec, the
  Python codec and the TypeScript codec each refuse these when the codec is created, and
  the JSON schema rejects the ones it can express.
- [ ] A7. OpenJPEG decodes precinct-partitioned planes bit-exactly for each of the five
  progression orders, in a test that runs in CI's `python` job
  (`imagecodecs.jpeg2k_decode`). The test checks that `Scod` bit 0 is set in the stream it
  hands over.
- [ ] A8. OpenJPH agrees in both directions for each of the five progression orders with
  explicit precincts, including a three-component case under PCRL and CPRL: `ojph_expand`
  decodes our streams, and we decode `ojph_compress -precincts` streams. These suites skip
  when OpenJPH is not built, so the result of one local run is recorded in progress.md, as
  is a run of the corpus conformance suite.
- [ ] A9. `precincts` round-trips through codec metadata in zarrs (`configuration()`),
  zarr-python (`to_dict` and `from_dict`) and TypeScript (`toDict`), and is absent from all
  three when unset. An array written through zarr-python with `precincts` in its `htj2k`
  codec reads back equal, and its `zarr.json` carries the member.
- [ ] A10. A new committed fixture, a chunk encoded with `precincts`, is reproduced
  byte-for-byte by the Rust, Python and TypeScript encoders.
- [ ] A11. `ndic compress --precincts` writes a stream that `ndic expand` restores exactly
  and `ndic inspect` reports with the sizes given. `ndic index --target region` on it
  plans fewer bytes than on the same image compressed without the flag.
- [ ] A12. The specification defines the member: pair order, resolution order, the repeat
  rule, units, bounds, that it is encoder-side, and how the convention differs from
  OpenJPEG's `-c`. `schema.json` has it. `docs/architecture/range-access.md` no longer says
  writer support is pending, and every figure it gives for explicit precincts was measured
  with this implementation on an input the page describes. The usage pages show how to set
  the member, and `scripts/ci/check-usage-docs.py` passes.
- [ ] A13. Two benchmarks for an explicit-precinct plane (encode and decode) are
  registered, and `scripts/bench-ab.sh --filter htj2k/` reports no regression on the
  existing `htj2k/` benchmarks.
- [ ] A14. These pass: `cargo fmt --all --check`; `cargo clippy --workspace --all-targets`
  with and without `--features ndic-zarr/zarrs,ndic-lift/serde`;
  `cargo test --workspace --features ndic-zarr/zarrs,ndic-lift/serde`;
  `cargo check -p ndic-zarr -p ndic-core --target wasm32-unknown-unknown`; the Python
  tests; the TypeScript tests; `python3 scripts/ci/check-docs-toc.py`;
  `cd docs && npm run check`; `python3 scripts/ci/check-series-equality.py`;
  `python3 scripts/ci/check-cross-validation.py`.
- [ ] A15. No JPEG 2000 Part 2 marker is emitted or parsed, no `unsafe` is added, and no
  new error enum is added.

## Phases

### Phase 1: Discovery and planning

- [x] Read the issue and the architecture pages for the codestream, range access and the
  Zarr codecs
- [x] Map the writer, reader, geometry, codec configuration, bindings, CLI, spec and tests
- [x] Check OpenJPH's and OpenJPEG's precinct conventions against their sources
- [x] Check what the sandbox can build and run
- [x] Write findings.md and this plan
- **Status:** complete

### Phase 2: Writer and reader (`ndic-core`, `ndic-codestream`)

- [ ] `crates/ndic-core/src/params.rs`: rewrite the comment on `EncodeParams::precincts`
  to state the units, `(width, height)`, the resolution order, the repeat rule and the
  bounds. The type does not change.
- [ ] `crates/ndic-codestream/src/writer.rs`: add
  `pub fn precinct_exponents(sizes: &[(u16, u16)], levels: u8) -> Result<Vec<(u8, u8)>>`.
  It returns an empty list for an empty input and otherwise `levels + 1` exponent pairs
  with the repeat rule applied. It refuses, with `Error::InvalidArgument` naming the entry
  index and its value, each case in A6.
- [ ] In `encode_image_with_depth`: replace the refusal of non-empty `precincts` with that
  call; build the `Cod` before block coding, with `scod` bit 0 set and the exponent list
  filled when precincts are explicit; read every exponent through `cod.precinct_exp(r)` in
  place of the five hard-coded uses of 15 (two `effective_cb` calls, `precinct_grid`, the
  `packet_sequence` closure, and the band-coordinate `pp`); pass the x and y
  band-coordinate exponents separately to `precinct_block_range`.
- [ ] `crates/ndic-codestream/src/reader.rs`: remove the PCRL/CPRL refusal from
  `check_supported`. Correct the module comment's supported scope.
- [ ] Correct the comments that say the writer is maximal-only: the module comment of
  `writer.rs`, `encode_image`'s error list, `effective_cb` in `geometry.rs`, and
  `RangeIndex::region` in `range.rs`.
- [ ] Unit tests: `Cod` with `scod = 1` round-trips through `to_bytes` and `parse` with
  `PPx` in the low nibble (`markers.rs`); `packet_sequence` gives a hand-computed PCRL and
  CPRL order when the exponents differ per resolution (`geometry.rs`).
- [ ] `tests/codestream_roundtrip.rs`: a table test over the geometries of A3, five
  progressions, one and two components, asserting decode identity and A2; a refusal test
  for A6; random precincts and progression in the existing property test.
- [ ] `tests/range_plans.rs`: the prefix invariant of A4 with precincts; the region plan of
  A5, compared packet by packet against `packet_index()`.
- [ ] `tests/openjph_interop.rs`: precinct cases in both directions for five progressions,
  and helpers for a three-component PPM case (A8). These still skip without OpenJPH.
- [ ] Run `cargo test -p ndic-core -p ndic-codestream`.
- **Status:** pending

### Phase 3: Codec configuration and specification (`ndic-zarr`, `spec/`)

- [ ] `crates/ndic-zarr/src/htj2k.rs`: add
  `precincts: Option<Vec<[u32; 2]>>` to `Htj2kConfig` with
  `#[serde(default, skip_serializing_if = "Option::is_none")]`, and `None` in `Default`.
- [ ] `Htj2kConfig::validate`: refuse an empty list and a side above 32768, then call
  `precinct_exponents` with `xy_levels`. Messages start `htj2k: precincts`.
- [ ] `Htj2kConfig::encode_params`: fill `EncodeParams::precincts`.
- [ ] Tests in `htj2k.rs`: a chunk with precincts round-trips with and without the index;
  each `prefix[r]` of its index decodes resolution `r`; the default configuration
  serializes to the same four members as before; `[[256, 256]]` round-trips through serde;
  the refusals of A6.
- [ ] `crates/ndic-zarr/tests/htj2k_zarrs.rs`: `precincts` in
  `configuration_round_trips_through_metadata`; refusal at codec creation; an array round
  trip through the zarrs pipeline with `precincts`.
- [ ] `spec/codecs/htj2k/README.md`: a `precincts` row in the parameter table; a
  "Precincts" section stating everything in A12; a second example; remove "custom
  precincts" from the not-implemented list; a changelog entry saying the member needs no
  new container version and that a reader that predates the member rejects metadata that
  carries it, as the unknown-member rule requires.
- [ ] `spec/codecs/htj2k/schema.json`: `precincts` as an array of 1 to 33 pairs of powers
  of two, the first pair from 1 and later pairs from 2 (`prefixItems` and `items`).
- [ ] `bindings/python/nd-image-codecs/tests/test_spec_schemas.py`: configurations with
  `precincts` that the schema must accept, and additions to `REJECTED` (empty list, a
  three-element entry, a side of 3, a side of 65536, a side of 1 in a later entry).
- [ ] Run `cargo test -p ndic-zarr --features zarrs`.
- **Status:** pending

### Phase 4: Bindings and the shared fixture (Python, TypeScript)

- [ ] `bindings/python/nd-image-codecs/src/lib.rs`: `htj2k_encode` takes
  `precincts: Option<Vec<[u32; 2]>>`, default `None`, and passes it to `Htj2kConfig`.
- [ ] `zarr_codec.py`, `Htj2kCodec`: a `precincts` field, `None` by default, normalized to
  a tuple of tuples in `__post_init__` so the codec stays hashable; the checks of A6;
  `to_dict` writes the member only when set; `_encode_single` passes it.
- [ ] `__init__.py`, `Htj2k`: the same member in the constructor, `to_dict` and
  `from_config`.
- [ ] `bindings/typescript/src/index.ts`: `precincts?: [number, number][]` on the
  `Htj2kConfig` interface; the checks of A6 in the `Htj2k` constructor; `toDict` writes the
  member only when set.
- [ ] Create `fixtures/codestreams/tiny-chunk-32x32-precincts.ndht` from `encode_chunk`
  (the Python binding is the shortest route), once Phase 2's tests pass: shape `(32, 32)`,
  `uint16`, sample `i` holding `(i * 7) mod 4096`, `xy_levels: 2`,
  `precincts: [[8, 8], [16, 16]]` (six packets). Write its `.md` sibling in the form of the
  existing ones. Check the plane is a codestream, not a stored plane.
- [ ] Pin the fixture three times: `precinct_chunk_fixture_is_byte_stable` in
  `htj2k_zarrs.rs`, and the matching tests in `test_htj2k_roundtrip.py` and
  `htj2k.test.ts` (A10).
- [ ] `test_htj2k_roundtrip.py`: the zarr-python array of A9; metadata round trip with and
  without the member; `hash()` of a codec with precincts; the refusals of A6.
- [ ] `test_imagecodecs_interop.py`: the OpenJPEG test of A7, parametrized over the five
  progressions.
- [ ] `htj2k.test.ts`: `toDict` with and without the member; the refusals of A6; a WASM
  round trip with precincts.
- [ ] Run `maturin develop --release` then the Python tests; `npm ci`,
  `npm run build:wasm`, `npm run build`, `npm test` in `bindings/typescript`.
- **Status:** pending

### Phase 5: CLI and benchmarks (`ndic-cli`, `bench/`)

- [ ] `crates/ndic-cli/src/commands.rs`: `ndic compress --precincts WxH[,WxH...]`, parsed
  with `parse_wxh`. The help text states the order (coarsest resolution first) and the
  repeat rule.
- [ ] `ndic inspect`: print precinct sizes as `WxH`, the form `--precincts` takes, in place
  of the exponent pairs.
- [ ] `crates/ndic-cli/src/main.rs`, `validate_codec`: call `Htj2kConfig::validate`, so a
  documented `precincts` is checked beyond its JSON shape.
- [ ] Tests: compress, inspect and expand with `--precincts` in `commands.rs`; the region
  comparison of A11 in `tests/plans_cli.rs`.
- [ ] `bench/rs/ndic-bench-cli/src/workloads/htj2k.rs`: let `encode_lane` and `decode_lane`
  take the `EncodeParams`, and register `htj2k/precinct_encode_1024` and
  `htj2k/precinct_decode_1024` (the 1024 x 1024 synthetic plane, 256 x 256 precincts).
- [ ] Run `cargo test -p ndic-cli` and
  `cargo run -p ndic-bench-cli --release -- run --filter htj2k/precinct`.
- **Status:** pending

### Phase 6: Documentation

- [ ] `docs/architecture/range-access.md`, "Precincts": rewrite for a writer that supports
  them. Measure a maximal and a precinct-partitioned encoding of one generated plane with
  `ndic compress` and `ndic index --target region`. State the plane's formula and the
  commands on the page. Replace the estimated figures with the measured ones. Say when
  precincts are worth setting and that the default is unchanged.
- [ ] `docs/architecture/codestream.md`: the `COD` row and the anatomy text mention the
  precinct sizes.
- [ ] `docs/usage/zarr.md`: an example configuration with `precincts`, how to add the
  member to a `codec_series` pipeline, and the order and repeat rule in one paragraph.
- [ ] `docs/usage/cli.md`: `--precincts`. `docs/usage/thumbnails-and-streaming.md`: the
  `region` row says what makes the plan tight. `docs/usage/python.md` and
  `docs/usage/typescript.md`: the member on the codec classes.
- [ ] Follow the page rules in AGENTS.md: fence languages, link forms, no new page.
- [ ] Run `python3 scripts/ci/check-docs-toc.py`,
  `cd docs && NODE_OPTIONS=--dns-result-order=ipv4first npm run check` and
  `python3 scripts/ci/check-usage-docs.py`.
- **Status:** pending

### Phase 7: Verification and handoff

- [ ] Run `scripts/fetch-conformance.sh --with-tools`, then
  `cargo test -p ndic-codestream --test openjph_interop --test corpus_conformance -- --nocapture`.
  Record what passed and what was skipped (A8).
- [ ] Run every command in A14 and record each result in progress.md.
- [ ] Run `scripts/bench-ab.sh --filter htj2k/` and record the comparison (A13).
- [ ] Add the `Htj2kConfig` field to `CHANGELOG.md` under Unreleased, 💥 Breaking Changes,
  with the migration (`..Default::default()`).
- [ ] Tick each acceptance criterion with its evidence, as the earlier plans in
  `docs/plans/` do. Leave unticked any that is not met, with the reason.
- [ ] Propose the commit message: `feat(zarr)!: accept precinct sizes in the htj2k
  configuration`, with a `BREAKING CHANGE:` footer for the new public field.
- **Status:** pending

## Size and split

This fits one focused session, at the upper end. The core change is small because the
writer's multi-precinct path exists. Most of the work is carrying one member through three
ecosystems, the spec and the docs.

If it has to be split, cut after Phase 4. Phases 2 to 4 with the gates of Phase 7 are the
issue's request and stand alone, provided the two sentences in `range-access.md` that say
writer support is pending are corrected in the same change. Phase 5 and the measured
guidance of Phase 6 follow as a second change.

## Risks and Open Questions

### Risks

1. **PCRL and CPRL with explicit precincts are unverified.** The plan removes the reader's
   refusal on the strength of reading the code against T.800 B.12. A7 and A8 are the test.
   If OpenJPEG or OpenJPH disagrees with our packet order and the cause is not found
   quickly, do not ship the combination: restore the reader's refusal, have the writer and
   the three codec validators refuse `precincts` together with PCRL or CPRL, list the
   combination under "not currently implemented" in the spec, and leave A3, A7 and A8
   unticked for those two orders with the evidence. That narrows the feature and needs the
   reviewer's agreement.
2. **Removing the refusal changes what the corpus suite decodes.** Any corpus stream that
   was skipped for this reason must now decode bit-exactly. Phase 7 runs the suite for that
   reason.
3. **A binding that drops the member still round-trips.** Only the shared fixture (A10) and
   the `Scod` check in A7 catch it. Do not replace either with a round-trip test.
4. **A new public field on `Htj2kConfig` breaks Rust callers that use a full struct
   literal.** It cannot be avoided. It goes in the changelog and the commit footer.
5. **Older readers reject metadata carrying `precincts`.** The Rust and Python parsers of
   nd-image-codecs 0.3 and earlier refuse unknown members, as the spec requires. (The
   TypeScript class of those versions ignores them.) All three can decode the chunks
   themselves, except under PCRL or CPRL, which those readers refuse with explicit
   precincts. The spec and the usage page say so, and say that removing the member from
   `zarr.json` is a metadata-only edit.
6. **Very small precincts cost bytes.** Each packet costs at least one header byte and one
   `PLT` byte, and a precinct smaller than the code-block shrinks the code-block. The
   documentation says so. The plan does not add a lower bound beyond T.800's.
7. **pyo3 does not extract a Rust tuple from a Python list.** Use `[u32; 2]` in the native
   signature.
8. **The fixture plane might come out stored.** If the codestream is not smaller than the
   raw plane, the fixture pins nothing about precincts. The fixture test asserts container
   version 1.

### Open questions for the reviewer

1. Pair order. The plan uses `[width, height]`, as OpenJPH, OpenJPEG, `COD` and this
   project's `--block` and `--rect` do. Zarr shapes are `(y, x)`, so `[height, width]` is
   defensible. Recommendation: keep `[width, height]` and state it in every place the
   member is documented.
2. Extra entries. The plan refuses a list longer than `xy_levels + 1`. OpenJPH ignores the
   extras. Recommendation: refuse.
3. Whether the next release should make a precinct partition the default for large planes.
   The plan does not, and the measurements of Phase 6 are what such a decision would need.

## Decisions Made

| Decision | Rationale |
| --- | --- |
| `precincts` is a list of `[width, height]` sizes, coarsest resolution first, last entry repeated | The order of `COD` and of OpenJPH, which the issue prefers. One entry then covers every resolution |
| Empty lists and lists longer than `xy_levels + 1` are refused | An empty list would be a second spelling of "absent". Extra entries usually mean a list written finest first |
| The member is omitted from metadata when unset | Existing metadata, the builder output and every committed fixture stay byte-identical |
| The default stays maximal | The issue does not ask for a change, and a change would move every encoded byte |
| One Rust function validates sizes and yields `COD` exponents | The writer and the codec configuration cannot then disagree |
| The writer reads exponents through `Cod::precinct_exp` | The reader uses the same call |
| The reader's PCRL/CPRL refusal is removed, subject to A7 and A8 | Otherwise the spec needs a cross-member rule that exists only because of this implementation |
| No builder option | Not asked for, and three implementations plus a fixture matrix |
| A second committed fixture | The only check that a binding passes the member to the encoder |

## Errors Encountered

| Error | Attempt | Resolution |
| --- | --- | --- |
| `gh issue view 38 --comments` printed nothing | 1 | `gh issue view 38 --json ...` returned the issue |

## Notes

- The implementing session should read [findings.md](./findings.md), "Things the
  implementing session needs to know", before Phase 4. It covers the sandbox's Python
  package, `node_modules`, and the docs build.
- Update each phase's status and the Next Step section as work advances, and log test
  results in [progress.md](./progress.md).
