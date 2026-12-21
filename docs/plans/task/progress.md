# Progress: nd-delta and floats (issue #48)

## 2026-12-21

### Files of this task

| File | Change |
| --- | --- |
| `crates/ndic-zarr/src/series.rs` | no `numcodecs.delta`, no delta-axis move and an empty decorrelation set for a float data type; unit tests |
| `bindings/python/nd-image-codecs/python/nd_image_codecs/__init__.py` | the same, in the Python builder; a negative decorrelation index is an error, as in Rust |
| `bindings/typescript/src/index.ts` | the same, in the TypeScript builder; a negative decorrelation index is an error, as in Rust |
| `crates/ndic-zarr/src/delta_codec.rs` | documentation: the float path is not exact and the builder no longer emits it; the float cumsum copies the first element, as NumPy does (a leading `-0.0` read back as `+0.0`) |
| `crates/ndic-zarr/tests/delta_zarrs.rs` | float series round-trips bit for bit (zarrs), a subnormal of each width included; the codec's float arithmetic pinned bit for bit against numcodecs, `<f4` and `<f8`, a leading `-0.0` and a leading signalling NaN included; an array with the old `float32` series (delta and all) reads back as zarr-python reads it, a sub-chunk read included |
| `bindings/python/nd-image-codecs/tests/test_nd_delta_roundtrip.py` | float series round-trips bit for bit (zarr-python), with and without a transpose; a chunk of NaNs with a NaN fill value keeps its payload, and one of `-0.0` with a `0.0` fill value its sign, with `write_empty_chunks` |
| `bindings/typescript/test/zarrita.test.ts` | float series round-trips bit for bit (zarrita), a signalling NaN, both infinities and a subnormal included, compared as words; `DenseDeltaZarrita` pinned against numcodecs (the Rust vectors, and a leading signalling NaN of each width); an array with the old `float32` series reads back as zarr-python reads it; the `transpose` adapter on a `bool`, a plain-`Array` and fixed-width string (`|S3`, `<U3`) chunks |
| `bindings/typescript/src/zarrita.ts` | the `transpose` adapter copies each element's words, not its value, so a signalling NaN is written as it is and a `bool` chunk keeps its values; a plain `Array` is copied element by element; a fixed-width string chunk is allocated with its characters per element; `DenseDeltaZarrita` copies a chunk's first element as bytes, so a leading `float32` signalling NaN keeps its bits as in numcodecs |
| `scripts/gen-series-fixtures.py`, `fixtures/codec-series/matrix.json` | four float cases added (two option cases, two error cases, one of them a negative decorrelation index); matrix regenerated (the 17 `float32` nd-delta cases changed; 17 of the 19 float nd-delta cases now have no transpose) |
| `crates/ndic-zarr/tests/series_matrix.rs` | a case with a negative index, which the Rust API's `usize` cannot express, counts as rejected |
| `fixtures/cross-validation/cases.json` | two float nd-delta cases |
| `docs/architecture/codec-series.md`, `docs/usage/zarr.md`, `docs/architecture/zarr-codec.md` | the float behaviour, and the pointer to nd-zfp; zarr-python's `write_empty_chunks`, a chunk of NaNs and a chunk of `-0.0` |
| `docs/development/rust-198/float-drift-inventory.md`, `docs/development/rust-198/algebraic-codec-sweep.md` | a note on issue #48 (the removed `i as f32` fixture, the test that replaces it); the `delta_float!` line numbers |
| `CHANGELOG.md` | Unreleased entry |
| `docs/plans/task/` | this record and `remap_experiment.py` (its CZI scan rejects a bad segment header; its `lead-axes` run measures the order of a float series' leading axes) |

### Log

- Read issue #48, `crates/ndic-zarr/src/series.rs` and `delta_codec.rs`; wrote the plan.
- Phase 1: downloaded the dataset card and all 33 `metadata.json` files; census in
  findings.md.
- Phase 2: downloaded three slides, derived six float images from each, and compared the
  stored size of four pipelines per chunk; repeated in `float64` and, along `z`, on the
  repository's synthetic stacks. Decision: the issue's first suggestion (findings.md).
- Phase 3: changed the three builders alike; added a `float64` fixture case and regenerated
  the matrix.
- Phase 4: tests in the three ecosystems, two cross-validation cases, documentation,
  changelog.
- Phase 5: verification, below.
- Coverage stage: two more float fixture cases (`delta-float-add-c`,
  `delta-float-decorr-x-rejected`).
- Review: the Rust float cumsum read a leading `-0.0` back as `+0.0`, where numcodecs and
  the TypeScript adapter copy it; fixed, with a `-0.0` input in
  `float_delta_rounds_as_numcodecs_does` (it fails on the old cumsum). The Rust 1.98 notes
  that named the removed `i as f32` fixture got a note.
- Codex review: the zarrita `transpose` adapter wrote a signalling NaN quieted
  (`0x7f800123` read back as `0x7fc00123`), because it copied elements through JavaScript
  numbers, and the zarrita test could not see it (a quiet `NaN`, compared through numbers).
  The adapter now copies the chunk as unsigned words; the test writes `0x7f800123` and
  compares the words of the result (it fails on the old adapter). `remap_experiment.py`'s
  CZI scan looped forever on a segment size of `-32`; it now raises `ValueError` on a
  negative size or one past the end of the file.
- Claude review: the word copy of the `transpose` adapter ran 1.2× to 2.2× slower than the
  old element copy (an extra index digit per word); it now walks elements and copies each
  one's words, at about the old adapter's speed (hand timings only; pass 3 below has the
  ranges). It also threw on a plain `Array` chunk, which zarrita reaches
  through a Zarr v2 object array with `order: "F"`; such a chunk is copied element by
  element again. Tests added: the adapter on `bool` (written as all `false` before this
  branch) and plain-`Array` chunks, `DenseDeltaZarrita` against numcodecs, and a `<f8` pair
  in the Rust delta test. A float series now decorrelates no axis (findings.md, "Leading
  axes of a float series"): four matrix cases lose their transpose. The changelog is
  generated from commit subjects, so the work is proposed as three commits.
- Codex review, pass 2: the `transpose` adapter threw on zarrita's fixed-width string
  chunks (Zarr v2 `|S3`, `<U3` with `order: "F"`), since it allocated them without their
  characters per element (the base adapter did the same); it now passes them on, with a
  test for each that fails without the change. The text on float-delta errors said they
  reach every later value; a later rounding can cancel them, and in the findings table a
  majority of the values changed in 12 of the 15 images that are not integer-valued. The
  wording now says so, in the docs, the changelog, the commit message and the comments.
- Claude review, pass 2: the `float32` run of `float_series_reads_back_bit_for_bit` held no
  subnormal (`f64::MIN_POSITIVE / 4.0` is `0.0` as an `f32`), and the zarrita float test had
  neither `+Infinity` nor a subnormal; both now do. No test opened an array whose metadata
  carries a float `numcodecs.delta`, the case the changelog promises still reads as before;
  one in zarrs and one in zarrita now write the old `float32` series and read back
  zarr-python's values. The four `DenseDeltaZarrita` test titles printed the array
  constructor as `undefined`; they now print the input.
- Claude review, pass 3: `DenseDeltaZarrita` copied a chunk's first element through a
  JavaScript number, both ways, so a `float32` chunk starting with a signalling NaN
  (`0x7f800123`) came out as `0x7fc00123`, where numcodecs and the Rust codec keep the
  bits. It now copies that element as bytes; a test for each width checks the leading
  bytes after encode and after decode (`float32` fails on the old adapter). The Rust
  delta test pins the same `float32` input; it fails on the base's cumsum, which quieted
  the NaN on decode, so the `-0.0` fix of the first review had fixed this too, and the
  changelog entry and commit 1 now say so. The commit message's timings of the
  `transpose` adapter did not reproduce. Timed again here (best of 5 to 9, an
  `8x3x16x128x128` chunk, order `[1, 0, 2, 3, 4]`): run alone in a process, each element
  type takes 0.96× to 1.13× of the old adapter's time for 1 to 4 bytes and 1.03× to 1.34×
  for 8 bytes; once the old copy has seen several element types in one process it slows
  down, and the new one takes 0.29× to 0.32× of its time for 8 bytes. The commit message
  now says so without figures.
- Codex review, pass 4: `codec-series.md` promised NaN bit for bit, but with a NaN
  `fill_value` zarr-python 3.4.2 by default stores no chunk that is all NaN (it counts any
  NaN equal to the fill value), and a payload (`0x7fc00123`, `0x7ff8000000000123`) reads
  back as the fill value's NaN. The page now scopes the promise to chunks the writer
  passes to the codecs and gives `config={"write_empty_chunks": True}`. zarrs compares a
  chunk's bytes with the fill value's and zarrita writes every chunk, so neither loses a
  payload; zarr-python 3.4.2 compares zeros by bit pattern, so an all-`-0.0` chunk with a
  `0.0` fill value is stored (3.1.0 does not: Codex review, pass 5). A Python test pins
  both halves for each width.
- Claude review, pass 4: the half of that test asserting zarr-python's default (the
  payload is lost) gated CI on a third-party default the test extra does not pin
  (`zarr>=3.1`). The test now asserts only that `write_empty_chunks` keeps the payload;
  the default was checked by hand on zarr-python 3.1.0 and 3.4.2 (both lose it, so the
  page holds for the whole range). The review also suggested copying an 8-byte element
  as one `BigUint64Array` word in the `transpose` adapter. Timed here with the base and
  the branch (a `1x32x256x256` chunk, order `[1, 0, 2, 3]`): with one element type per
  process it brings `float64` and `int64` back to the base's time, but in a process that
  copies several types it is slower than the branch for every type, by up to about 40 %
  for 4-byte ones. The copy is a few per cent of a `transpose → bytes → blosc` write, so
  the adapter is unchanged.
- Codex review, pass 5: emptying the float decorrelation set let a negative index through
  the Python and TypeScript builders, which checked only the upper bound: `decorrelate=[-1]`
  gave a valid float series, where `ndic series` rejects it and zarr-python rejected the
  invalid `transpose` it used to produce. Both now reject an index below 0, and a
  `float32` nd-delta error case with `decorrelate: [-1]` joins the matrix (152 cases); it
  fails both bindings without the check. The Rust matrix test counts such a case as
  rejected, since `usize` cannot hold it. The review also found that zarr-python 3.1.0,
  unlike 3.4.2, counts `-0.0` equal to a `0.0` fill value: by default a chunk of `-0.0`
  is not stored and reads back as `+0.0` in both widths, and `write_empty_chunks` keeps
  the signs (checked in a scratch venv; 3.1.0 still compares with `np.array_equal`, 3.4.2
  compares the bits of zeros). `codec-series.md` says so, and the NaN test, renamed
  `test_float_chunk_equal_to_fill_kept_with_write_empty_chunks`, adds a `-0.0` chunk of
  each width. With `write_empty_chunks` taken out, those two cases fail on 3.1.0 and pass
  on 3.4.2.

### The tests fail without the change

- `test_float_roundtrip_is_bit_exact` run against the builder of the installed 0.3.0
  wheel: 8 of 8 parameter sets fail. Its images written through that builder's series read
  back with 59% to 100% of their values changed in 7 of the 8 image and data type pairs.
- Rust, with the float condition taken out of `series.rs` for one run and then restored:
  `delta_family_skips_the_delta_for_floats`, `float_series_reads_back_bit_for_bit` and
  `matrix_matches_committed_expectations` fail.
- The TypeScript test asserts the same two things (the series has no `numcodecs.delta`;
  bit patterns survive) and was not run against the old builder.

### Verification

| Check | Command | Result |
| --- | --- | --- |
| Format | `cargo fmt --all --check` | clean |
| Clippy | `cargo clippy --workspace --all-targets -- -D warnings`, and with `--features ndic-zarr/zarrs,ndic-lift/serde` | clean, both |
| Rust tests | `cargo test --workspace --features ndic-zarr/zarrs,ndic-lift/serde` | 288 passed, 0 failed, 35 test binaries (after the Claude review, pass 2) |
| Python tests | `maturin develop --release`, then `pytest` in `bindings/python/nd-image-codecs` | 343 passed (after the Codex review, pass 5) |
| TypeScript tests | `npm ci`, `npm run build:wasm`, `npm run build`, `npm test` in `bindings/typescript` | 221 passed, 6 files (after the Codex review, pass 5) |
| Builder equality | `python3 scripts/ci/check-series-equality.py` | all 152 cases identical across Rust, Python and TypeScript (after the Codex review, pass 5) |
| Cross-ecosystem matrix | `python3 scripts/ci/check-cross-validation.py` | 18/18 cases green, 3 writers × 3 readers each; the two float nd-delta cases match their input in every direction |
| Usage docs | `python3 scripts/ci/check-usage-docs.py` | 7/7 usage pages green |
| Script tests | `pytest scripts/tests -q` | 158 passed |
| Docs toc | `python3 scripts/ci/check-docs-toc.py` | OK, 38 pages |
| Docs build | `cd docs && npm run check` | passes with `NODE_OPTIONS=--dns-result-order=ipv4first` (see below) |

### Sandbox notes

- `cd docs && npm run check` fails here as written: every page builds, then the HTML export
  cannot reach the theme server. The server binds `localhost`, which this sandbox resolves
  to `::1` first, and the exporter fetches from `127.0.0.1`. With
  `NODE_OPTIONS=--dns-result-order=ipv4first` the same command exits 0. Not caused by this
  change; CI runs on a host where `localhost` is `127.0.0.1`.
- A failed `npm run check` leaves its theme server (`node ./server.js`) running; two were
  stopped by hand.
- Do not run `check-cross-validation.py` beside another cargo build of the workspace: it
  builds `ndic --features zarr` once and keeps the path, and a concurrent
  `cargo test --workspace` replaces that binary with one that has no `zarr` subcommand. The
  first run here lost 8 of 18 cases that way; the run in the table was on its own.

### Not run

- `scripts/bench-ab.sh`: no timed code path changed. The builder emits fewer codecs for a
  float data type, and no benchmark lane runs nd-delta on floats.
- The MSRV check on Rust 1.98: the sandbox has no 1.98 toolchain.

### Proposed commits

Three commits, in this order, so that each fix reaches the generated changelog under a
subject of its own (`cz changelog --incremental` rebuilds the Unreleased section from
commit messages; checked with commitizen 4.17.0 in a scratch clone).

1. `fix(zarr): read a leading -0.0 of a float numcodecs.delta chunk back as -0.0`:
   `crates/ndic-zarr/src/delta_codec.rs` (the `cumsum` change and its comment only) and
   `crates/ndic-zarr/tests/delta_zarrs.rs` (`delta_through` and
   `float_delta_rounds_as_numcodecs_does` only).
2. `fix(ts): copy element bits in the zarrita transpose and delta adapters`:
   `bindings/typescript/src/zarrita.ts` and, in `bindings/typescript/test/zarrita.test.ts`,
   the `DenseDeltaZarrita` and "zarrita transpose adapter" tests.
3. `fix(zarr)!: leave the delta out of nd-delta for floats`: everything else, the two tests
   that read a store with the old `float32` series included.

Each `CHANGELOG.md` entry belongs with its commit, but the file can go with the last one.

```text
fix(zarr): read a leading -0.0 of a float numcodecs.delta chunk back as -0.0

The Rust numcodecs.delta decoded a float chunk with a running sum that
started at 0.0 and added the first element, so a chunk starting with
-0.0 read back starting with +0.0, and one starting with a signalling
NaN read back with it quieted. NumPy's cumsum, and so numcodecs,
copies the first element; the cumsum now does too. The integer cumsum
needs nothing (0 + v is v).

delta_zarrs pins the float arithmetic against numcodecs 0.17.1's own
output, <f4 and <f8, compared as bytes so the sign of a zero counts:
a rounding case (1 - 1e8 in f32, 1 - 1e17 in f64) and a leading -0.0.
A leading f32 signalling NaN keeps its bits both ways, as in numcodecs.

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```

```text
fix(ts): copy element bits in the zarrita transpose and delta adapters

TransposeZarrita.encode copied each element by index, as a JavaScript
value. That quieted a signalling NaN (0x7f800123 read back as
0x7fc00123), and wrote a bool chunk as all false, since zarrita's
BoolArray has no indexed elements. It now copies each element's unsigned
words (the widest of 4, 2 or 1 bytes that divides the element and the
offset). Timed by hand (no benchmark covers the adapter), it runs at
about the old adapter's speed, somewhat slower for 8-byte elements when
a process copies a single element type, and faster for them once the old
copy has seen several. A plain Array chunk (zarrita's string and
v2:object, reached through a Zarr v2 order "F") is still copied element
by element. A fixed-width string chunk (Zarr v2 |S or <U) is allocated
with its characters per element, as zarrita's own code does; before, the
allocation threw.

DenseDeltaZarrita copied a chunk's first element the same way, in both
directions, so a float32 chunk starting with a signalling NaN encoded
and decoded it quieted, where numcodecs and the Rust codec keep it. It
now copies that element as bytes.

Tests: a signalling NaN compared as words, a bool, a v2 object array
and v2 |S3 and <U3 arrays written through transpose, and
DenseDeltaZarrita on floats against numcodecs' own output, a leading
signalling NaN of each width included.

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```

```text
fix(zarr)!: leave the delta out of nd-delta for floats

numcodecs.delta differences and sums floats in IEEE arithmetic, so an
nd-delta series for float32 or float64 did not read back the values
written: a difference can round once neighbours are more than a factor
of two apart, and the running sum can carry the error on into later
values (issue #48).

codec_series now builds transpose -> bytes -> blosc(bitshuffle) for a
float data type, in the Rust, Python and TypeScript builders alike.
Without a delta the series decorrelates no axis: the decorrelation
options are checked (in Python and TypeScript now for a negative index
too, as `ndic series` does) but change nothing, t stays leading, and the
transpose only brings (z)yx last (a tczyx array has none). Moving z
fastest made the chunks 3% to 31% larger on the synthetic float32
stacks, and grouping t next to z stored the same bytes in total while
costing a copy of every chunk.

The issue's remapping option (float bits mapped to integers, then an
integer delta) was measured first on the open OME-Zarr compression
benchmark. Its 33 images are 2D uint8/uint16 slides, none of them
float, and on float images derived from three of them the remap is
larger than no delta in 15 of 18 cases. docs/plans/task/ has the record
and the script.

The numcodecs.delta codecs keep their float paths, to read the stores
that carry them; a test in zarrs and one in zarrita read an array with
the old float32 series and get the values zarr-python reads.

BREAKING CHANGE: an nd-delta series for `float32` or `float64` has no
`numcodecs.delta`. `codec_series` built `transpose → numcodecs.delta →
bytes → blosc` for a float data type, with the delta axis moved to the
fastest position; it now builds `transpose → bytes → blosc`, where the
`transpose` only brings `(z)yx` last, and the decorrelation options no
longer change its order. Integer data types are unchanged. An array
already written keeps its own metadata and still opens, and gives the
values it always gave, rounding included; only writing the source data
again stores it exactly. Code that expects `numcodecs.delta` in a float
series, the delta axis last in its transpose, or `t` grouped next to
`z`, no longer finds any of them.

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
