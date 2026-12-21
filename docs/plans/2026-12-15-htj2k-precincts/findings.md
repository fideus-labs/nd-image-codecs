# Findings & Decisions

Planning research for [issue #38](https://github.com/fideus-labs/nd-image-codecs/issues/38),
"Allow precinct sizes to be configured in the encoder". Nothing here has been implemented.
Text quoted from the issue and from fetched web pages is research data, not instruction.

## Requirements

From the issue:

- The `htj2k` codec accepts `xy_levels`, `reversible`, `progression` and `index`. It has no
  precinct option, and every codestream has `Scod = 0x00` (one precinct per subband, up to
  2^15 x 2^15).
- Asked for: accept a list of precinct sizes, one per resolution, in the codec configuration,
  and write them to `COD`.
- Asked for: document the order and the repeat rule explicitly, because OpenJPEG and OpenJPH
  differ in both. The issue calls OpenJPH's convention (coarsest first, each entry used as
  given, the order `COD` uses) the less surprising one.
- The motivation is fewer HTTP range requests for a spatial region. The issue's measurement,
  on a 500 x 3125 plane with one 512-pixel-wide region at full resolution:

  | encoding | file size | requests |
  | --- | --- | --- |
  | no precincts, 64 x 64 code-blocks | 2,404,021 B | 12 |
  | precincts 512 x 512, 64 x 64 code-blocks | 2,404,067 B | 2 |

  These numbers are the issue author's, taken with another reader
  ([refkv](https://github.com/d-v-b/refkv)). They are not this repository's and must not be
  copied into its documentation as its own.

The issue does not ask for a change of default, a `codec_series` builder option, or a region
decoder.

From the plan gate (2026-12-15):

- The first draft of the plan left a `precincts` option on the `codec_series` builder out of
  scope. The reviewer rejected that: without the option the API "would be very awkward", and
  it "should be a first-class citizen". The builder option is therefore a requirement. The
  research it needed is under "The `codec_series` builder and what pins it" below.

## Research Findings

### The writer already emits several precincts per resolution

- `crates/ndic-codestream/src/writer.rs`, `encode_image_with_depth`: refuses a non-empty
  `EncodeParams::precincts` with `Error::Unsupported { "writer uses maximal precincts" }`
  (lines 89-93). Everywhere else it hard-codes the exponent 15, five times in all:
  - `effective_cb(cbw, cbh, 15, 15, r)` when coding blocks (line 150) and when assembling
    packets (line 178);
  - `precinct_grid(width, height, levels, r, 15, 15)` and `|_| (15, 15)` for the packet
    order (lines 165-171);
  - `let pp = 15 - u8::from(r > 0)` for the precinct size in band coordinates, one value for
    both axes (line 180);
  - `Cod { scod: 0, ..., precincts: Vec::new() }` (lines 278-294).
- Since commit `b028283` (`fix(codestream): split resolutions past 2^15 into maximal
  precincts`) the writer builds one packet per precinct: `packet_sequence` gives the order,
  `precinct_block_range` gives each band's block sub-grid, and each coded block is moved out
  of its band with `.take()`. So configurable precincts are a change of parameters, not a new
  packet path.
- Each block belongs to exactly one precinct. The precinct grid of a resolution is
  `ceil(rw / 2^PPx)` wide, and every band of that resolution is at most `ceil(rw / 2)` wide
  with precincts `2^(PPx-1)` wide in band coordinates, so the grid covers every band. A
  block left behind by the `.take()` loop would be lost silently, which is why the plan
  requires a lossless round-trip test for every geometry class.
- `packet_header` (`packet.rs`) already writes an empty packet (one zero byte) for a precinct
  with no included block, and skips degenerate bands.

### Shared geometry (`crates/ndic-codestream/src/geometry.rs`)

- `precinct_grid(width, height, levels, res, ppx, ppy)`: exponents in resolution coordinates.
- `precinct_block_range(bw, bh, ppx_log, ppy_log, px, py, cbw, cbh)`: exponents in band
  coordinates, already reduced by one above resolution 0.
- `effective_cb(cbw, cbh, ppx, ppy, res)`: `min(nominal, precinct in band coordinates)`. It
  computes `usize::from(ppx) - shift`, which underflows for exponent 0 above resolution 0.
  `Cod::parse` rejects that case for the reader. The writer must reject it before calling.
- `packet_sequence(progression, ncomps, levels, grid, exp)`: takes per-resolution exponents.
  PCRL and CPRL are sorted by each precinct's origin on the reference grid,
  `(py << (PPy + levels - r), px << (PPx + levels - r))`.

### The reader

- `Cod` (`markers.rs`): `precincts: Vec<(u8, u8)>` holds exponents `(PPx, PPy)`.
  `to_bytes` writes them as `px | (py << 4)` when `scod & 1`. `parse` reads exactly
  `decomps + 1` of them and rejects exponent 0 above resolution 0. `precinct_exp(r)` returns
  `(15, 15)` for an empty list and otherwise `precincts[min(r, len - 1)]`, so it already has
  the repeat-last rule.
- `Codestream::decode_to_resolution` and `packet_index` use `cod.precinct_exp(r)`, so the
  reader decodes explicit precincts today.
- `check_supported` (`reader.rs` lines 353-357) refuses PCRL and CPRL when `scod & 1`:
  `"PCRL/CPRL with explicit precinct sizes"`. The check came with commit `c6a8bb6`, when the
  reader's PCRL/CPRL order was component-major and correct only for one precinct per
  resolution. Commit `b028283` replaced that order with the reference-grid sort and kept the
  check. The sort matches T.800 B.12.1.4 and B.12.1.5 for a single tile anchored at the
  origin with no subsampling, which is all `check_supported` admits: a precinct `(px, py)` of
  resolution `r` is visited at `x = px * 2^(PPx + NL - r)`, `y = py * 2^(PPy + NL - r)`, in
  the order y, x, component, resolution (PCRL) or component, y, x, resolution (CPRL).
  OpenJPEG's `opj_pi_next_pcrl` iterates the same way. This is my reading of the code and the
  standard, not a test result: no test in the repository decodes a PCRL or CPRL stream with
  explicit precincts, ours or anyone else's.
- The reader's module comment still lists "maximal precincts" in its supported scope. That is
  stale.
- `tests/corpus_conformance.rs` treats any stream the reader refuses as skipped, provided the
  reason contains "subsampling", "unsupported" or "tile". Removing the PCRL/CPRL check brings
  any such corpus stream into scope, and it must then decode bit-exactly.

### Range plans and the plane index

- `RangeIndex::region` (`range.rs` lines 383-449) keeps the packets whose precinct intersects
  the rectangle, using `cod.precinct_exp`. With maximal precincts it is the resolution
  prefix; `tests/range_plans.rs::region_plan_with_maximal_precincts_is_the_resolution_prefix`
  pins that. Nothing in the repository decodes a region plan. The reader decodes a prefix of
  the packet sequence, not a sparse set of packets. Region decode is out of scope.
- `PlaneEntry::from_codestream` (`container.rs` lines 92-112) computes `prefix[r]` as the
  largest end offset of any packet with resolution at most `r`. That holds for any number of
  precincts.
- `ndic index --target region` takes one codestream. On a chunk it tells the user to plan
  `--target plane --z K` first (`plans.rs` line 304).

### `ndic-core`

- `EncodeParams::precincts: Vec<(u16, u16)>` exists already, documented as "Precinct sizes
  per resolution (`PPx`/`PPy`); empty ⇒ maximal precincts". The type holds sizes in samples
  (32768 fits a `u16`), as `code_block: (u16, u16)` does. Order, repeat rule and bounds are
  not stated. The writer reads `code_block` as `(width, height)`.

### The Zarr codec configuration and its three surfaces

- `crates/ndic-zarr/src/htj2k.rs`, `Htj2kConfig`: `serde`, `deny_unknown_fields`, four
  members. `validate()` checks `xy_levels <= 32` and the progression name. `encode_params()`
  builds `EncodeParams`. `encode_chunk` calls `validate()` then `encode_params()`.
- `crates/ndic-zarr/src/htj2k_codec.rs`: `Htj2kCodec::new` calls `validate()`.
  `configuration()` serializes the struct with serde, so a member that is not skipped when
  unset would appear in every array's metadata.
- `crates/ndic-zarr/src/wasm.rs`: `htj2k_encode` parses the configuration JSON into
  `Htj2kConfig`. A new serde member needs no change there.
- `bindings/python/nd-image-codecs/src/lib.rs`: `htj2k_encode` takes the four members as
  keyword arguments and builds `Htj2kConfig` with a full struct literal.
- `bindings/python/.../zarr_codec.py`, `Htj2kCodec`: a frozen dataclass. `__post_init__`
  validates, `from_dict` passes the configuration as keyword arguments, `to_dict` writes all
  four members, `_encode_single` passes them to the native function. zarr hashes codecs
  (see the comment on `NdLiftCodec.__hash__`), so a list-valued field must be normalized to
  tuples.
- `bindings/python/.../__init__.py`, `Htj2k`: a second, plain configuration class with
  `to_dict` and `from_config`.
- `bindings/typescript/src/index.ts`: the `Htj2kConfig` interface, the `Htj2k` class
  (constructor validation, `toDict`, `encode` passes `JSON.stringify(toDict().configuration)`
  to WASM). `zarrita.ts`'s `Htj2kZarrita` passes the configuration through.
- `ndic series --validate-codec` (`crates/ndic-cli/src/main.rs`, `validate_codec`) parses a
  codec object through `Htj2kConfig` but does not call `validate()`.
  `scripts/ci/check-usage-docs.py` uses it to check every JSON codec object in
  `docs/usage/*.md`.
- The `codec_series` builder (Rust `series.rs`, Python `__init__.py`, TypeScript `index.ts`)
  emits a fixed `htj2k` configuration. `fixtures/codec-series/matrix.json` and
  `scripts/ci/check-series-equality.py` pin it. An optional member that is omitted when unset
  leaves the builders, the matrix and `fixtures/cross-validation/cases.json` unchanged.

### The `codec_series` builder and what pins it

Researched for the plan-gate revision.

- The three implementations are `codec_series` in `crates/ndic-zarr/src/series.rs` (driven
  by a `SeriesSpec`), `codec_series` in the Python package's `__init__.py` (keyword
  options), and `codecSeries` in `bindings/typescript/src/index.ts` (`CodecSeriesOptions`).
  The Python and TypeScript ones are pure: no native module, no WASM.
- Each emits the same `htj2k` tail for nd-lift-ht:
  `{xy_levels: min(requested, cap), reversible, progression: "RPCL", index: true}`.
- **The builder lowers `xy_levels`.** `xy_level_cap(height, width)` is
  `floor(log2(height * width) / 2) - 3`, at least 0: 5 for a 256 x 256 chunk plane, 4 for
  128 x 128, 3 for 64 x 64, 2 for 32 x 32, 1 for 16 x 16. A `precincts` list is valid for at
  most `xy_levels + 1` entries, so a list that fits the requested levels can be too long for
  the levels the builder emits. The plan has to say what happens then.
- The builders validate structure (axes, dtype, the decorrelation set, the ZFP dimension
  count) and pass tuning values through. None of them checks `xy_levels`. An option that
  belongs to another family is ignored without complaint: `xy_levels` and `lift` by nd-delta
  and nd-zfp, `zfp_rate` by the other two.
- Rust reports builder errors as `SeriesError`, which AGENTS.md allows as the one error enum
  outside `ndic_core::Error` "because it is pure metadata with no codec dependency".
  `series.rs` imports `ndic_lift::LiftKind` and `serde_json` and nothing from
  `ndic-codestream`. `ndic-zarr` depends on `ndic-core` unconditionally, and `ndic-core`
  holds only types, errors and parameters, so a validation function there is callable from
  the builder without giving it a codec dependency.
- Neither `SeriesSpec` nor `SeriesError` is `#[non_exhaustive]`. A new public field breaks a
  full struct literal (callers in this repository all use `SeriesSpec::new` and then assign
  fields), and a new variant breaks an exhaustive match.
- What pins the builders:
  - `fixtures/codec-series/matrix.json`, written by `scripts/gen-series-fixtures.py` from
    the Python builder. Its cases are layouts times families, then `OPTION_CASES`, then
    `ERROR_CASES` that every implementation must reject.
  - Three matrix tests: `crates/ndic-zarr/tests/series_matrix.rs`,
    `bindings/python/.../tests/test_codec_series_matrix.py` and
    `bindings/typescript/test/codec-series.test.ts`. They compare parsed JSON, not bytes.
  - `scripts/ci/check-series-equality.py`, which runs the Rust builder through
    `ndic series`, the Python builder from its source tree, and the TypeScript builder
    through `npx tsx`. An error case passes when `ndic series` exits non-zero, Python
    raises `ValueError` and TypeScript throws.
  - `accepts_every_series_builder_configuration` in `htj2k_zarrs.rs`, which builds a zarrs
    codec from every `htj2k` configuration in the matrix, and `test_spec_schemas.py`, which
    validates each against `schema.json`. Matrix cases with `precincts` therefore test the
    codec's and the schema's acceptance as well as the builders' agreement.
  - `scripts/ci/check-cross-validation.py` over `fixtures/cross-validation/cases.json`:
    zarrs (`ndic zarr write`), zarr-python and zarrita each build the pipeline with their
    own builder, write a store, and read all three stores. For nd-lift-ht the stored chunks
    must be byte-identical across writers.
- Six places map builder options by name. Each must learn `precincts`:
  1. `spec_from_case` in `crates/ndic-zarr/tests/series_matrix.rs`;
  2. `toOptions` in `bindings/typescript/test/codec-series.test.ts`;
  3. `series_args` in `scripts/ci/check-series-equality.py` (fixture option to CLI flag);
  4. the inline `toOpts` in the same script;
  5. `builderOptions` in `bindings/typescript/scripts/zarrita-io.mts`;
  6. `CaseOptions` in `crates/ndic-cli/src/zarr_io.rs`, which is `deny_unknown_fields`.

  The TypeScript mappers copy the names they know and drop the rest. The Python callers
  pass `**options` and need no change.
- `ndic series` (`SeriesArgs` and `run_series` in `crates/ndic-cli/src/main.rs`) has one
  flag per builder option. `parse_wxh` in `commands.rs` already parses `WxH` for
  `ndic compress --block`.
- A cross-validation case is uniform noise from `rng.integers`, `[0, 4000)` for `uint16`,
  which barely compresses. A plane whose codestream is not smaller than its raw samples is
  written as a stored plane, and a stored plane has no precincts. Measured on 2026-12-15
  with the installed package (maximal precincts, noise from that generator): a 32 x 32
  `uint16` plane at 2 levels gives a 1,939-byte chunk against 2,048 raw bytes, and a 64 x 64
  plane at 3 levels gives 7,003 against 8,192. Both were codestreams (container version 1).
  The first margin is too thin to rely on once the plane has more packets and smaller
  code-blocks, so a precinct case should use a 64 x 64 chunk plane.
- The usage pages show the builder in `docs/usage/zarr.md` ("The `codec_series` builder"),
  `python.md`, `typescript.md`, `rust.md` and `cli.md` ("Series"), and
  `scripts/ci/check-usage-docs.py` runs every snippet on them. The builder's own page is
  `docs/architecture/codec-series.md`, whose inputs table lists the tuning options.

### Specification

- `spec/codecs/htj2k/README.md`: the parameter table, an example, "Unknown members MUST be
  rejected", and a paragraph listing "custom precincts" as not implemented by the reference
  implementation.
- `spec/codecs/htj2k/schema.json`: draft 2020-12, `additionalProperties: false`.
- `bindings/python/.../tests/test_spec_schemas.py`: validates every builder-emitted codec
  against the schema and holds a `REJECTED` list the schema must refuse.

### Tests that exist and where new ones belong

| Area | File | What it has |
| --- | --- | --- |
| Codestream round trip | `crates/ndic-codestream/tests/codestream_roundtrip.rs` | `roundtrip` helper, `planes_wider_than_a_precinct_roundtrip` (five progressions, two components, maximal precincts), a proptest |
| Range plans | `crates/ndic-codestream/tests/range_plans.rs` | prefix decode equals full decode, region plan with maximal precincts |
| OpenJPH CLI, both directions | `crates/ndic-codestream/tests/openjph_interop.rs` | skips when `target/tools/openjph` is not built, in CI too |
| OpenJPH corpus | `crates/ndic-codestream/tests/corpus_conformance.rs` | skips when the corpus is not fetched |
| Geometry | `geometry.rs` unit tests | `position_major_orders_follow_the_reference_grid` |
| `COD` | `markers.rs` unit tests | round trip with an empty precinct list |
| zarrs codec | `crates/ndic-zarr/tests/htj2k_zarrs.rs` | `configuration_round_trips_through_metadata`, `unimplemented_configurations_are_refused`, `chunk_fixture_is_byte_stable`, `accepts_every_series_builder_configuration` |
| Python codec | `bindings/python/.../tests/test_htj2k_roundtrip.py` | series round trips through zarr-python, byte identity with the Rust fixture, metadata round trip and refusals |
| OpenJPEG | `bindings/python/.../tests/test_imagecodecs_interop.py` | `imagecodecs.jpeg2k_decode` reproduces each plane. This runs in CI's `python` job and is the only third-party decode CI pins |
| TypeScript | `bindings/typescript/test/htj2k.test.ts` | configuration validation, WASM round trips, byte identity with the fixture |
| CLI | `crates/ndic-cli/src/commands.rs` unit tests, `crates/ndic-cli/tests/plans_cli.rs` | compress, expand, inspect; index and thumbnail plans |

Byte identity across ecosystems is pinned by a committed micro-fixture,
`fixtures/codestreams/tiny-chunk-2x16x16-mixed.ndht` with a `.md` sibling describing every
byte region, which the Rust, Python and TypeScript tests each re-encode. A binding that
dropped `precincts` on the way to the core would still round-trip, so a fixture of this kind
is what proves the member reaches the encoder.

### Benchmarks

- `bench/rs/ndic-bench-cli/src/workloads/htj2k.rs` registers `htj2k/plane_encode_1024`,
  `plane_decode_1024` and others through `encode_lane` and `decode_lane`, both of which use
  `EncodeParams::default()`.
- AGENTS.md: new performance-sensitive code registers a benchmark in the same PR, and a
  timing is compared only through `scripts/bench-ab.sh`. A benchmark the base does not have
  is reported as `new` and is not gated (`docs/development/benchmarking.md`).

### Documentation that mentions precincts

- `docs/architecture/range-access.md`, "Precincts: measured guidance for `region` plans":
  says the writer emits only maximal precincts and that "writer-side precinct support lands
  with a later phase". Its table is measured for maximal precincts. Its figures for a
  precinct-partitioned stream ("~25 % of that resolution's packets", "~1–2 % size overhead")
  are estimates.
- `docs/architecture/codestream.md`: the `COD` row and the reader design.
- `docs/usage/zarr.md` ("Example configurations"), `docs/usage/python.md`,
  `docs/usage/typescript.md`, `docs/usage/cli.md`, `docs/usage/thumbnails-and-streaming.md`
  ("Targets" table): show the four-member configuration or the region target.
- Code comments: the module comments of `writer.rs` and `reader.rs`, `encode_image`'s error
  list, `RangeIndex::region`, `effective_cb`.
- `fixtures/codestreams/tiny-gradient-8x8.j2c.md` describes a maximal-precinct fixture and
  stays correct.

### External conventions (checked against upstream sources on 2026-12-15)

- **OpenJPH** `ojph_compress -precincts`: "`{x,y},{x,y},...,{x,y}` where `{x,y}` is the
  precinct size starting from the coarsest resolution; the last precinct is repeated for all
  finer resolutions". `param_cod::set_precinct_size` reads
  `precinct_size[i < num_levels ? i : num_levels - 1]` for `i` in `0..=num_decomp`, so extra
  entries are ignored. It rejects 0, a size that is not a power of two, an exponent above 15,
  and exponent 0 for `i > 0`. Up to 33 entries.
- **OpenJPEG** `opj_compress -c`: "the first record refers to the highest resolution level
  and subsequent records to lower resolution levels. The last specified record is halved
  successively for each remaining lower resolution levels. Default: 2^15x2^15 at each
  resolution."
- **T.800**: `SPcod` holds one byte per resolution, coarsest first, `PPx` in the low nibble
  and `PPy` in the high. `PPx` and `PPy` are at most 15 and at least 1 above resolution 0. A
  code-block is no larger than its precinct in band coordinates (B.7).

### Results from implementation (2026-12-15)

- **PCRL and CPRL with explicit precincts agree with OpenJPH.** With the reader's refusal
  removed, `ojph_expand` decodes our precinct-partitioned streams bit-exactly, and this
  reader decodes `ojph_compress -precincts` streams bit-exactly, for each of the five
  progression orders with one and with three components: 60 streams each way over six
  geometries (`tests/openjph_interop.rs`). The reference-grid sort in `packet_sequence`
  needed no change. The refusal was stale, as planning supposed.
- **OpenJPH reads `-precincts` the way this project reads `precincts`.** For the same list
  and level count, the `COD` that `ojph_compress` writes carries exactly the exponents
  `precinct_exponents` returns. The interop test asserts it for every case, including the
  short lists whose last entry repeats.
- **OpenJPEG agrees too.** `imagecodecs.jpeg2k_decode` (imagecodecs 2026.11.11) reproduces
  precinct-partitioned planes bit-exactly for each of the five progression orders. These
  are single-component planes, for which PCRL and CPRL give the same packet order; the
  three-component evidence is OpenJPH's.
- **pyo3 extracts `Vec<[u32; 2]>` from lists and from tuples alike**, so the codec class can
  hand its tuple of tuples to the native function unconverted. The fixture test encodes
  through both forms.
- **A tiny plane with many precincts is stored, not coded.** A 5 x 6 `uint16` plane with
  single-sample precincts comes out as a stored plane (container version 2), because the
  packet overhead exceeds the raw size. A test that wants to see precincts must check the
  container version or use a plane large enough to shrink.
- **The corpus suite is unaffected.** With the corpus fetched, seven streams decode
  bit-exactly and three are skipped, two for 4:2:0 subsampling and one for tiles. None was
  being skipped for the PCRL/CPRL reason, so removing the refusal brought no corpus stream
  into scope.
- **`ndic-core` does not build without `std` at the merge base** (`cargo check -p ndic-core
  --no-default-features` fails in `plane.rs`). `precinct_exponents` is written to be
  `no_std`-clean (`alloc::format`), but that cannot be checked here.
- A region plan and a thumbnail prefix for the finest resolution both stop at the last
  packet. Neither includes the two-byte `EOC`, so "the whole stream" in a test is
  `len - 2`.
- `RangeIndex::thumbnail(max_px)` selects the finest resolution no wider than `max_px`. A
  test that wants resolution `r` of a 190-wide plane must ask for `ceil(190 / 2^(L - r))`,
  not `190 >> (L - r)`.

## Technical Decisions

| Decision | Rationale |
| --- | --- |
| The configuration member is `precincts`: a list of `[width, height]` pairs in samples, entry `i` for resolution `i`, resolution 0 (the coarsest) first | The order of `COD` and of OpenJPH, which the issue prefers. Sizes, not exponents, as OpenJPH, OpenJPEG and this project's `--block` take them. `[width, height]` matches `EncodeParams::code_block`, `COD`'s `PPx` then `PPy`, and `--rect x,y,w,h` |
| A list shorter than `xy_levels + 1` repeats its last entry, unchanged, for the finer resolutions | OpenJPH's rule and what `Cod::precinct_exp` already does. `[[512, 512]]` then means 512 x 512 at every resolution, which is the issue's measured case. The builder caps `xy_levels` per chunk, so a fixed-length list would be brittle |
| A list longer than `xy_levels + 1`, or empty, is refused | OpenJPH ignores extra entries. Refusing them catches a list written finest first for another tool. Absent already means maximal, so an empty list would be a second spelling of it |
| Each side is a power of two in 1..=32768, and at least 2 above resolution 0, checked after the repeat rule | T.800's bounds on `PPx` and `PPy`. A lone `[1, 1]` with `xy_levels >= 1` is refused because resolution 1 would inherit it |
| The member is omitted from serialized metadata when unset | Existing arrays' metadata, the builder output, the fixture matrix and every committed chunk stay byte-identical. Older readers reject unknown members, so writing `"precincts": null` everywhere would lock them out of new arrays for nothing |
| The default stays maximal precincts | The issue does not ask to change it. Changing it would move every encoded byte, every committed fixture and every benchmark baseline |
| One validation function in `ndic-core` turns sizes into `COD` exponents. The writer, `Htj2kConfig::validate` and the Rust builder call it | One statement of the rules for Rust, in a crate the builder can use without depending on a codec. Python and TypeScript each have one helper for the codec class and the builder. They repeat the rules for early errors, as they do for `xy_levels` and `progression`, and the core refuses again at encode time |
| The writer builds its `Cod` first and reads every exponent through `cod.precinct_exp(r)` | The reader uses the same call, so the two cannot disagree on the repeat rule |
| `precincts` works with all five progression orders, which means removing the reader's PCRL/CPRL refusal | The refusal predates the reference-grid sort and looks stale. Keeping it would force a cross-member rule ("no `precincts` with PCRL or CPRL") into the spec and into three validators. It is removed only if third-party decoders agree with the order; see the plan's risks for the fallback |
| The `codec_series` builder takes `precincts` as a named option in Rust, Python and TypeScript, and `ndic series` takes `--precincts` | The reviewer's decision at the plan gate, reversing the first draft. The builder is the entry point users are sent to, so the option belongs beside `xy_levels` |
| The builder copies the list into the configuration unchanged and checks it against the `xy_levels` it emits | The builder's output is then always accepted by the codec, and `zarr.json` holds what the user passed |
| The builder refuses a list too long for a lowered `xy_levels` | The list could be shortened from the front (each remaining resolution keeps its size relative to full resolution) or from the back (entry `i` stays on resolution `i`). The two give different partitions and neither is clearly what the caller meant. A refusal can be relaxed later, and an adapting rule cannot be withdrawn. The plan raises this with the reviewer |
| nd-delta and nd-zfp ignore the builder option | Every family-specific option already behaves this way |
| `ndic compress` gains `--precincts` | It is the only way to make a precinct-partitioned `.j2c` from the command line, and the measured table in `range-access.md` needs one |
| A second committed micro-fixture pins a precinct-partitioned chunk in all three ecosystems | Round-trip tests cannot tell a binding that passes `precincts` from one that drops it |
| A cross-validation case is built with the builder option | It carries the option through three builders, three stores and nine read directions, with byte-identical chunks required |

## Issues Encountered

| Issue | Resolution |
| --- | --- |
| `gh issue view 38 --comments` printed nothing | `gh issue view 38 --json ...` returned the issue. It has no comments |

## Things the implementing session needs to know

- Adding a public field to `Htj2kConfig` breaks Rust callers that build it with a full struct
  literal. Two places in this repository do: its own `impl Default`, and
  `bindings/python/nd-image-codecs/src/lib.rs`, which must pass the new member anyway. Every
  other construction (the tests in `htj2k.rs`, `lift.rs`, `htj2k_zarrs.rs` and
  `plans_cli.rs`) already ends in `..Default::default()`. `CHANGELOG.md` is generated by
  commitizen from commit subjects. Only a `BREAKING CHANGE:` footer reaches
  💥 Breaking Changes (`.cz.toml`).
- How released versions treat an unknown configuration member differs. Rust's `Htj2kConfig`
  is `deny_unknown_fields` and Python's `Htj2kCodec.from_dict` passes the configuration as
  keyword arguments, so both refuse metadata carrying `precincts`. TypeScript's `Htj2k`
  reads only the members it knows and ignores the rest. All three decode explicit-precinct
  chunks, except under PCRL or CPRL.
- pyo3 extracts a Rust tuple only from a Python tuple. A configuration read from JSON holds
  lists, so the native function should take `Vec<[u32; 2]>`, or the Python side must convert.
- The Python builder must emit `precincts` as a list of lists. The matrix tests compare its
  output with parsed JSON, and in Python `[(8, 8)] != [[8, 8]]`.
- `check-series-equality.py` reaches the Rust builder through `ndic series`, so an
  empty-list error case arrives as `--precincts ""`. The argument parser will refuse that
  before the builder sees it. Either refusal satisfies the script. The builder's own
  empty-list refusal needs a unit test in `series.rs`.
- The matrix can only hold error cases all three builders can be handed. A malformed entry
  (one number, three numbers, a non-integer) cannot be put in a Rust `[u32; 2]`, so those
  are tested per language in Python and TypeScript.
- Sandbox, from `docs/plans/2026-12-09-dtype-values-decode/findings.md`:
  - the Python package on the path is a built copy in
    `/opt/ndic/venv/lib/python3.12/site-packages`, and `conftest.py` prefers it. Run
    `cd bindings/python/nd-image-codecs && maturin develop --release` before the Python
    tests, or the old code is what gets tested;
  - `bindings/typescript` and `docs` have no `node_modules`; `npm ci` works in both. The
    TypeScript tests need `npm run build:wasm && npm run build` first;
  - `cd docs && npm run check` needs `NODE_OPTIONS=--dns-result-order=ipv4first` here, and a
    failed run leaves a `node ./server.js` process to stop.
- The sandbox has `cmake`, `ninja` and `g++`, and `/opt/ndic/venv` has `imagecodecs`
  2026.11.11, `zarr` 3.4.2 and `jsonschema`. `scripts/fetch-conformance.sh --with-tools`
  clones the OpenJPH corpus and builds `ojph_compress` and `ojph_expand` under
  `target/tools/`, which is what the two opt-in suites look for. Neither is present yet.
- `ojph_compress` takes `-precincts '{64,64},{128,128}'` and `-prog_order PCRL`.

## Resources

- Issue: <https://github.com/fideus-labs/nd-image-codecs/issues/38>
- OpenJPH `ojph_compress.cpp` (usage text):
  <https://github.com/aous72/OpenJPH/blob/master/src/apps/ojph_compress/ojph_compress.cpp>
- OpenJPH `ojph_params.cpp` (`set_precinct_size`):
  <https://github.com/aous72/OpenJPH/blob/master/src/core/codestream/ojph_params.cpp>
- OpenJPEG `opj_compress.c` (`-c` help text):
  <https://github.com/uclouvain/openjpeg/blob/master/src/bin/jp2/opj_compress.c>
- ITU-T T.800 Annex A.6.1 (`COD`), B.6 (precincts), B.7 (code-blocks), B.12 (progression):
  <https://www.itu.int/rec/T-REC-T.800>
- Architecture pages read: `docs/architecture/codestream.md`, `range-access.md`,
  `zarr-codec.md`; `spec/codecs/htj2k/README.md`
- Prior plan with sandbox notes: `docs/plans/2026-12-09-dtype-values-decode/`

### Measured precinct trade-off (2026-12-15)

Measured with `ndic compress` and `ndic index --target region` (this branch) on a
generated 8-bit plane: a ramp, a smooth wave and four bits of hashed texture. The script
is in `docs/architecture/range-access.md`. 5 levels, 64 x 64 code-blocks.

- 2048 x 2048: 2,449,803 bytes with maximal precincts (6 packets), 2,450,329 with
  256 x 256 precincts (87 packets). The partition costs 526 bytes, 0.02 %.
- A 256 x 256 viewport at `(512, 512)`, by `--level`, maximal against 256 x 256 precincts:
  4,239 / 4,488, 8,981 / 9,230, 27,685 / 27,934, 121,623 / 51,408, 579,004 / 80,108,
  2,449,801 / 109,403 bytes. Levels 0 to 2 are one precinct either way, and the precinct
  stream's plan is 249 bytes longer there because its `PLT` lists 87 packets.
- Chunk-sized planes, a 256 x 256 viewport at full resolution, stream then plan bytes:
  1024 x 1024 maximal 612,701 / 612,699; 256 x 256 precincts 612,823 / 88,443 (2 ranges);
  128 x 128 613,136 / 49,582 (4 ranges); 64 x 64 619,864 / 42,396 (8 ranges).
  512 x 512 maximal 152,988 / 152,986; 256 x 256 153,012 / 65,444; 128 x 128
  153,086 / 44,117; 64 x 64 154,867 / 40,250.
- A 64 x 64 precinct with 64 x 64 code-blocks costs about 1.2 % in size: above
  resolution 0 it covers 32 x 32 of each subband, so the blocks shrink. From 128 x 128 up
  the blocks are untouched and the cost is packet headers and `PLT` entries only.
- The page this replaces estimated 1 to 2 % overhead and advised against precincts on
  chunk planes of 1024 x 1024 and below. Neither holds: the overhead of 256 x 256
  precincts is 0.02 %, and on a 1024 x 1024 plane they cut a full-resolution viewport plan
  to 14 % of the stream. What remains true is that the Zarr readers in this repository
  read whole planes and chunks, so only a client that issues region plans benefits.
- `ndic index --target region` takes one codestream. On a chunk a client plans the plane
  first; `RangeIndex::region` then needs only the plane's headers
  (`Codestream::parse_prefix`) and `Plan::shifted` moves the ranges.
- A degenerate input shows little: the CLI page's sample ramp codes to 2 KB, and its
  region plans are 1,139 bytes with 128 x 128 precincts against 1,997 without.
- MyST's strict build exits 0 with "implicit heading reference" warnings; one predates
  this work (`development/benchmarking.md:156`). A same-page `#anchor` link adds one, a
  cross-page `./page.md#anchor` link does not.
