## Unreleased

### 💥 Breaking Changes

- **zarr**: accept precinct sizes in the `htj2k` configuration and the `codec_series` builder

  The `htj2k` codec takes an optional `precincts` member: a list of
  `[width, height]` pairs in samples, one per resolution, coarsest first, the
  last entry repeated for every finer resolution. The encoder writes them to
  `COD`, so each resolution of a plane becomes one packet per precinct and a
  `RangeIndex::region` plan fetches only the precincts under a viewport. The
  `codec_series` builder takes the same list as its `precincts` option, in
  Rust (`SeriesSpec::precincts`), Python (`precincts=`) and TypeScript
  (`precincts`); `ndic series` and `ndic compress` take
  `--precincts WxH[,WxH...]`, and `ndic inspect` prints the sizes in that form.
  Unset, which is the default, nothing changes: no member is written and every
  encoded byte is what it was. The reader also decodes explicit precincts under
  the `PCRL` and `CPRL` progressions, which it refused before.
  Before it enumerates the packet order, `Codestream::packet_index` compares
  the packet count the header declares with the `PLT` entries. Before it
  allocates, `Codestream::decode_to_resolution` checks, at one byte at least
  a packet, every packet against the body the tile-parts declare (once `EOC`
  or a complete `TNsot` set shows they are all on hand, so a prefix of the
  first tile-parts still decodes the resolutions they hold) and the
  packets of the resolutions it decodes against the bytes on hand. It then
  allocates only those resolutions and generates the packet order as it reads
  (`geometry::packet_visits`), stopping after the last packet it needs. So a
  short stream that declares a billion tiny precincts is refused, not
  allocated, whichever resolution is asked for. `packet_index` pairs the `PLT`
  entries with that same order as it generates it, without collecting it
  first, and refuses a `PLT` entry of zero bytes, which no inline packet has:
  a region plan would otherwise skip that packet even though the entry count
  and the total length still match. Packet headers packed into `PPM` or `PPT`
  segments, where an empty packet is zero bytes in the body, are refused as
  `Error::Unsupported` by the index, the plans and the decoder alike. The
  reader never read such headers: decoding such a stream failed before with a
  misleading truncation error, and its index listed spans the reader could not
  decode. A progression order change (`POC`), in the main header or a
  tile-part header, is refused the same way: the reader visits packets only in
  the order `COD` names, so it mapped a reordered stream's packets to the wrong
  precincts and decoded wrong samples without an error. The planes, and the scratch of the
  inverse wavelet (`ndic_htj2k::dwt::simd::inverse_53`, which allocates none
  at 0 levels), are reserved fallibly, so a valid plane larger than the target
  can allocate is an `Error::Unsupported`, not an abort: a 32768 × 32768 plane
  is one example on wasm32, whose allocations stop at 2 GiB. Decoding refuses
  an unsigned component deeper than 31 bits with `Error::Unsupported`, since
  its samples do not fit the decoded `i32`; restoring its DC level overflowed
  before. Its packet index and range plans, which restore no sample, are still
  served. The `htj2k` codec compares a plane's `SIZ` with the chunk header
  before it decodes the plane, not after, so a plane of a few bytes cannot
  make it allocate more than the chunk holds. See
  [Byte-Range Access](docs/architecture/range-access.md#precincts-measured-guidance-for-region-plans)
  for what the partition costs and saves, and the
  [`htj2k` specification](spec/codecs/htj2k/README.md) for the rules.

  Three additions to public Rust types, and one changed field type, break a
  caller that spells the type out:

  - `ndic_core::EncodeParams::precincts` is now `Vec<[u32; 2]>`, the type the
    codec configuration and the builder use; it was `Vec<(u16, u16)>`. The
    writer refused every non-empty list until now, so an empty `vec![]` or
    `Vec::new()` is all a caller could pass, and that still compiles.
    Migration: write each size as `[width, height]`.
  - `ndic_zarr::htj2k::Htj2kConfig` has a new field, `precincts`. Migration: end
    a struct literal in `..Default::default()`, or add `precincts: None`.
  - `ndic_zarr::series::SeriesSpec` has a new field, `precincts`. Migration:
    build the value with `SeriesSpec::new` and assign its fields, or add
    `precincts: None` to a struct literal.
  - `ndic_zarr::series::SeriesError` has a new variant, `InvalidPrecincts`.
    Migration: add an arm for it, or a wildcard arm, to an exhaustive `match`.

  The Python and TypeScript additions are keyword-only or optional and break
  nothing. In Python, `Htj2k`, `Htj2kCodec` and `codec_series` write an
  `xy_levels` given as a NumPy integer as a plain `int`, so their metadata
  serializes to JSON. `ndic series --validate-codec` now validates an `htj2k` object as
  the codec does when an array is opened, so it also refuses an `xy_levels`
  above 32 and an unknown `progression`, which it used to echo back. Likewise
  `ndic_codestream::encode_image` and `ndic compress --levels` refuse more than
  32 decomposition levels with `Error::InvalidArgument`, with or without
  precincts; they used to write a `COD` that every reader, `ndic inspect`
  included, rejects.

  Precincts of a few samples a side make a packet every few samples. One
  tile-part's `PLT` indexes at most 16,639,744 packets, so `encode_image`
  refuses a stream with more before coding it when `emit_tlm_plt` is set, and
  after coding it a stream of fewer packets whose two-byte entries outgrow the
  `PLT` segments. The new `ndic_codestream::encode_image_if_indexable` returns
  `None` for either case instead. With it, the `htj2k` codec stores such a
  chunk plane instead of failing the write. It also stores, without coding, a
  plane whose packets alone, at one byte each and two with the index, reach
  the plane's sample bytes, as coding would have, and refuses such a plane
  past the HT datapath, as coding would have. The specification now lets an
  encoder store any plane, not only one whose codestream would be no shorter;
  readers are unaffected, since the stored plane's magic already decides.
  `ndic_codestream::packet_count` and `MAX_INDEXED_PACKETS` expose the count
  and the bound, and `writer::check_datapath`, now public, the sample-depth
  check.

  Array metadata that carries `precincts` is refused by the Rust and Python
  codecs of 0.3 and earlier, which reject unknown members as the specification
  requires. They decode the chunks themselves (except under `PCRL` or `CPRL`),
  and the member only steers the encoder, so removing it from `zarr.json` is a
  metadata-only edit that makes such an array readable to them.

- **zarr**: report `htj2k` samples that do not fit the data type as `Error::InvalidArgument`

  `ndic_zarr::htj2k::decode_chunk` and `narrow_samples` returned
  `Error::Codestream` ("malformed codestream at byte 0: …") when the decoded
  samples left the requested `SampleType`'s range. They now return
  `Error::InvalidArgument`, as `nd_lift`'s refusal of the same kind always has,
  with a message naming the range the samples span and a data type to declare
  instead: the smallest that holds them, is no narrower than the requested one,
  and is signed if it is. `decode_chunk` reports the range of every plane of the
  chunk; `narrow_samples` sees only the samples it is given, so the type it
  names holds those and may not hold the chunk's other planes. The chunk is
  usually intact and the array's data type too narrow for it (see
  [Derived resolution levels](docs/usage/zarr.md#derived-resolution-levels)),
  which a "malformed codestream" prefix contradicted. A malformed chunk or a
  shape mismatch is still `Error::Codestream`. Migration: a caller that matched
  `Error::Codestream` to catch a data-type mismatch matches
  `Error::InvalidArgument` instead. The zarrs codec and the Python and
  TypeScript bindings only stringify the error, so for them the message is all
  that changes.

- **zfp**: `ZfpElement`'s supertrait is now `zfp-rs` 1.0's `ZfpScalar`

  1.0 replaced that trait's `scalar_type()` with the constant `SCALAR_TYPE`, so
  generic code calling `T::scalar_type()` on a `T: ndic_zfp::ZfpElement` no
  longer compiles. Migration: `T::kind()` gives this crate's `ZfpScalarKind`,
  and `T::SCALAR_TYPE` gives `zfp-rs`'s `ZfpScalarType`, whose variants 1.0
  renamed (`Float` is now `F32`). A chunk 0.1 wrote at a fixed rate whose
  block budget is 16659 to 32768 bits no longer reads back (see below).

### ⚡ Performance

- **zfp**: bump zfp-rs to 1.0.1

  `zfp-rs` 1.0 no longer writes each bit through an indirect call
  (`&mut dyn ZfpBitStreamMutOps`), as 0.1 did. It writes the bytes 0.1 wrote,
  except for a lossy float block whose largest magnitude is below 2^-98
  (`f32`) or 2^-962 (`f64`): 0.1, like the C library, lost its values (zfp
  issue #119), and 1.0 keeps them down to 2^-120 (`f32`) or 2^-1013 (`f64`).
  Below that, a lossy decode still gives zeros, here and in C. The decoder is
  unchanged, so existing chunks decode to the same samples. Fixed rates 1.0 refuses, a block budget
  (`rate × 4^d` bits, rounded) of zero for an integer type or above 16658 bits
  (`ZFP_MAX_BITS`, more bits per value than any sample type holds), are now
  `Error::InvalidArgument`, so a chunk 0.1 wrote at a budget of 16659 to 32768
  bits no longer reads back.

### 📦 Build

- pin the Rust toolchain to 1.100.1

  `rust-toolchain.toml` moves from 1.98.0 to 1.100.1, the current stable
  release, so that is what contributors, CI, and the release builds of the
  wheels and the WASM bundle compile with. **The minimum supported Rust version
  stays 1.98**: nothing here needs a newer standard library, and the workspace
  was built and tested on 1.98.0 after the change. No encoded byte moved under
  the new compiler either, which was checked by comparing whole outputs: `ndic`
  built in release from before the change with 1.98.0 and from after it with
  1.100.1 writes identical files for all 16 cases of the cross-validation
  matrix (`nd-delta`, `nd-lift-ht`, and `nd-zfp`, lossy ZFP included, Zarr
  metadata included), identical HTJ2K codestreams for each of 11 synthetic
  images under 26 encoder settings (286 codestreams), and identical re-encodes
  of the 15 OpenJPH corpus streams it decodes; the WASM bundle built each way
  writes the same 16 stores.
  The exactness suites named under v0.3.0's ⚡ Performance below also pass on
  the new compiler unchanged, against a freshly built OpenJPH.

  Cargo 1.100 reports dependencies that nothing uses, and the published
  manifests lose them: `bytemuck` in `ndic-core` and `ndic-htj2k`, `tracing` and
  `tracing-subscriber` in `ndic-cli` (ten packages fewer in its tree), and
  `js-sys` in the `wasm` feature of `ndic-zarr`. The seven crates also drop
  `homepage`, which repeated `repository`.

## v0.3.0 (2026-12-08)

### 💥 Breaking Changes

- **build**: raise the minimum supported Rust version from 1.91 to 1.98

  The workspace targets the Rust 1.98 standard library, so the MSRV is set by
  this project rather than tracked from the `zarrs` dependency. This is
  consumer-visible across all three distributions:

  - **crates.io** — depending on `ndic-core`, `ndic-htj2k`, `ndic-codestream`,
    `ndic-lift`, `ndic-zfp`, `ndic-zarr`, or `ndic-cli` now requires a 1.98 or
    newer toolchain; `cargo` will refuse the version rather than fail to build.
  - **PyPI** and **npm** — the published wheels and the prebuilt WASM bundle are
    unaffected, since they ship compiled. Building either binding from source
    requires 1.98.

  `rust-toolchain.toml` pins a stable release at or above that floor, so
  contributors are moved automatically.
  See [Rust 1.98 Adoption](docs/development/rust-198/index.md) for the whole
  migration in one page, and
  [Adoption Notes](docs/development/rust-198/adoption-notes.md) for the
  phase-by-phase record.

- **codestream**: replace `bitio::HeaderBitReader::new_at` with `new_in`

  `new_at(sub, base)` took a sub-slice and a byte offset the caller had already
  added `sub`'s own start into. `new_in(parent, sub, base)` takes the two slices
  and derives that start with `subslice_range`, so the pair can no longer
  disagree; `terminate()` correspondingly returns the header length measured in
  `parent` rather than in `sub`. Migration: `new_at(&buf[n..], base + n)` becomes
  `new_in(&buf, &buf[n..], base)`, and callers drop the matching `n +` from what
  `terminate()` returns. `HeaderBitReader::new` is unchanged.

### ✨ Features

- **htj2k**: store planes that HT coding would not shrink
- **zarr**: cap htj2k levels by chunk plane size in codec_series

### 🐛 Bug Fixes

- **ci**: skip footer lines only on the way to a breaking-change footer
- **ci**: keep a paragraph's first entry when skipping footer lines
- **ci**: find a breaking-change footer below other footers
- **ci**: put breaking-change footers in the changelog's breaking section
- **codestream**: refuse tile-parts too long for a 32-bit Psot
- **codestream**: split resolutions past 2^15 into maximal precincts
- **py**: write the OME-Zarr lane's arrays with zarr-python
- address the CodeRabbit review on the 1.98 adoption PR
- **scripts**: stop --help truncating the re-measure script's header

### ⚡ Performance

- **htj2k**: inline the MagSgn writer's flush
- **htj2k**: load each quad's rows with one bounds check apiece
- **codestream**: borrow a single tile-part's body when decoding
- **zarr**: range-check decoded htj2k samples in 32-bit lanes
- **codestream**: write packet data straight into the codestream
- **htj2k**: lift short DWT rows through the 4-wide row kernels
- **htj2k**: flush MagSgn twice per quad for 15 to 28-bit words
- **htj2k**: stream each inverse DWT level in one pass
- **htj2k**: stream each forward DWT level in one pass
- **htj2k**: mask the EMB pattern instead of branching on u
- **htj2k**: merge codewords and flush the stream writers per quad
- **htj2k**: overlap VLC and MagSgn decoding across quad rows
- **codestream**: clamp decoded samples in 32-bit lanes
- **htj2k**: load both quads of a pair before coding the first
- **htj2k**: inline the VLC and MagSgn stream writers
- **htj2k**: read past unstuffed streams as constant padding
- **htj2k**: read VLC codewords from registers with a branchless refill
- **htj2k**: reuse block encoder buffers across code-blocks
- **htj2k**: reuse block decoder buffers across code-blocks
- **codestream**: store each tag tree in a single allocation
- **htj2k**: unstuff MagSgn segments eight bytes at a time
- **htj2k**: decode MagSgn samples at known offsets in an unstuffed buffer
- **cli**: write raw samples and 3D volumes with whole-sample stores
- **cli**: load raw and PNG samples with one unaligned read each
- **htj2k**: store VLC bytes four at a time
- **htj2k**: store MagSgn bytes four at a time
- **htj2k**: load bit-reader words with one unaligned read
- **htj2k**: drop the redundant significance test from the EMB pattern
- **htj2k**: load quad samples without branching on significance
- **htj2k**: walk MagRef samples with trailing_zeros
- **htj2k**: walk SigProp candidates with trailing_zeros
- **htj2k**: pack VLC codewords through a 64-bit accumulator
- **htj2k**: pack MagSgn codewords through a 64-bit accumulator
- **htj2k**: pass unstuffed MagSgn words through without the byte chain
- **htj2k**: decode MagSgn samples without branching on significance
- **codestream**: take the plane in place for a full-width inverse DWT
- **codestream**: range-check encoder input with a min/max reduction
- **htj2k**: undo the 5/3 lifting in place on contiguous bands
- **zarr**: narrow htj2k samples through a TrustedLen extend
- **zarr**: emit nd_lift planes through a TrustedLen collect
- **zfp**: fill the padded stream with a single extend
- **codestream**: reuse one code-block buffer across the decode
- **codestream**: reuse one code-block buffer per band when encoding
- **codestream**: hoist row slices out of the decoder's block scatter
- **codestream**: hoist row slices out of the encoder's block gather
- **htj2k**: peel the 9/7 boundary samples out of the lifting loops
- **htj2k**: peel the 5/3 boundary samples out of the lifting loops
- **htj2k**: emit a quad pair's UVLC codewords in one run
- **htj2k**: emit a quad's MagSgn codewords in one run
- **htj2k**: hoist the quad row slices out of the cleanup encoder
- **htj2k**: keep the VLC and MagSgn encoder state in locals
- **htj2k**: measure and reject algebraic float in the 9/7 DWT

  Rust 1.98's `f32::algebraic_add` / `algebraic_mul` let the backend reassociate
  and contract float arithmetic. They were applied to the irreversible CDF 9/7
  lifting kernel, measured, and **reverted**: this workspace builds for the
  baseline `x86-64` target, which has no FMA to contract into, so both forms
  compiled to identical instructions and produced bit-identical output over 1 M
  samples. **No `algebraic_*` call ships anywhere in the workspace.** What lands
  is the written evidence and a `transform/dwt97_fwd_2048` benchmark, so the
  experiment is not repeated.

### ♻️ Refactoring

- **codestream**: share plane depth sizing and the datapath check
- **zarr**: derive the htj2k chunk depth from leading_zeros
- **codestream**: derive marker and packet offsets from their slices

  The main-header and tile-part marker loops recomputed `pos + 2 + len` in a
  bounds check and again in the cursor advance, with the payload slice built
  between them; the packet-header reader threaded a `SOP` skip through four
  expressions. Both now take the offset from the slice with `subslice_range`.
  Byte-identical output and input handling — 65 captured plan, packet-dump, and
  decoded-image artifacts are unchanged across the conversion, and three tests
  were added, including for the previously uncovered `Scod` bit 1 `SOP` path.
  See [Ergonomic Sweep](docs/development/rust-198/ergonomic-sweep.md).

- **htj2k**: make the DWT row splitter safe and deny unsafe_code

  `ndic-htj2k` is the only published crate with an `unsafe` surface, and it is
  now smaller. `dwt::simd::split_three` built three row slices out of one raw
  pointer, with disjointness argued in a comment; it uses `split_at_mut` on the
  destination row instead, and the block is gone. Output is bit-identical — the
  differential test against the scalar oracle covers 9 geometries × 6 level
  counts, and the byte-exact conformance suites are unchanged.

  **It is also faster, which was not the goal.** That splitter sits in the
  vertical pass of the 5/3 wavelet, which every `htj2k` encode and decode with
  at least one in-plane level runs — not a plane coded with `xy_levels = 0`,
  which `codec_series` picks for planes under 256 samples — so removing the raw
  pointer moved the shipped path: `transform/dwt53_fwd_2048`
  is **10–17 % faster** on its SIMD lanes. `htj2k/plane_encode_1024` — the whole
  plane encode, of which that transform is one component — improved **1.5–3.8 %**
  over the same range of commits, not separately attributed. Plane decode is
  unchanged (−0.9 % to 0.0 %, inside the noise), and no other workload moved
  with a consistent sign. The splitter figure was measured on x86-64/AVX2 by
  interleaving two binaries built from one tree differing only in that
  function's body; the code is not target-specific, so aarch64 and the WASM
  bundle run the same change, unmeasured. Compressed output is identical either
  way — this is throughput only.

  What remains is the NEON and AVX2 kernel code, which cannot be written without
  `unsafe` while `core::simd` is unstable. Its `allow(unsafe_code)` moved from
  the whole file (507 lines) to the two `#[cfg]`-selected kernel modules (81
  lines for AVX2, 97 for NEON), so exactly one is live per target and **none on
  either wasm target** —
  the published WASM bundle is built from `unsafe`-free first-party code. Across
  the crate that is 10 `unsafe` keywords down to 9, and the one block resting on
  a hand-written aliasing argument down to none.

  For contributors: `[workspace.lints.rust]` now sets `unsafe_code = "deny"` and
  `unsafe_op_in_unsafe_fn = "deny"`. Full inventory and the reasoning behind every
  kept block: [Unsafe Audit](docs/development/rust-198/unsafe-audit.md).

### 📚 Documentation

- add the planning record for adopting fidfab
- warn that fabro validate pushes the current branch
- drop what still described the nightly run and the baseline gate
- document the benchmark comparison and the fidfab workflows
- recolor the logo to the fidfab palette
- **publishing**: narrow the pin claim, and check the scan by form
- correct four record claims the final verification pass could not back
- correct the publishing runbook where the packaging sweep contradicted it
- write the consumer-facing changelog entry for the 1.98 migration
- **bench**: record the baseline-refresh decision and its evidence
- **rust-198**: write the authoritative adoption summary
- correct the split_three cost to a 10-17 % gain
- **rust-198**: keep the SIMD lane and convert no further float sites
- **rust-198**: freeze the 1.98 benchmark and golden-vector baseline

### 📊 Benchmarks

- add scripts/bench-ab.sh, a same-machine comparison with main
- **htj2k**: add label map, binary mask, and narrow plane lanes
- refresh the main baseline
- refresh the main baseline
- refresh the main baseline

### 🧪 Tests

- **ci**: check the commitizen scan by form rather than by count

### 📦 Build

- add the fidfab:nd-image-codecs sandbox image
- keep LLVM's machine outliner off in every build
- **ci**: pin every documented commitizen command to 4.17.0
- ship a README with every published crate

  `ndic-lift`, `ndic-zfp`, and `ndic-zarr` inherited `homepage` from the
  workspace but not `readme`, so cargo found no README in their own directories
  and published none — their crates.io pages have rendered empty since 0.1.0.
  All seven published crates now inherit `readme`. This is packaging metadata
  only; no code, no dependency, and no version changed.

- keep `__pycache__` out of the Python wheel

  maturin copies `python-source` verbatim, so a wheel built from a working tree
  that had run the test suite carried that tree's `__pycache__` — bytecode for
  interpreter versions the wheel was not built against. The release workflow
  never produced one (every job builds from a fresh checkout); the hand-publish
  path in [Publishing](docs/development/publishing.md) did.

- raise the minimum supported Rust version from 1.91 to 1.98

### 🤖 Continuous Integration

- hold .fabro/workflows to what the sync generates
- skip fidfab's planning records in the docs toc and link checks
- **bench**: gate on main and the pull request measured on one runner

### 🧹 Chores

- adopt the fidfab workflows, with a benchmark stage
- add fidfab as a subtree at fidfab/

## v0.2.5 (2026-08-21)

### 🐛 Bug Fixes

- **ci**: pin wasmtime below 48 so ngff-zarr can still be imported
- **ci**: stop a release once for approval instead of twice

### 📚 Documentation

- **release**: correct the npm unpublish rules and where the run pauses

## v0.2.4 (2026-08-18)

### 🐛 Bug Fixes

- **ci**: ship the WASM core in the npm tarball, and fix the check that missed it

## v0.2.3 (2026-08-11)

### 🐛 Bug Fixes

- **python**: drop the numcodecs dependency to restore three wheel platforms

### 📚 Documentation

- sign and use nd-image-codecs message prefix for tags

## v0.2.2 (2026-08-10)

### 🐛 Bug Fixes

- **ci**: repin documented pins written as TOML literal strings
- **ci**: stamp the release version into the usage docs too

### 📚 Documentation

- Change tag command for release

## v0.2.1 (2026-08-04)

### ✨ Features

- **ci**: publish releases from a tag push with Trusted Publishing

### 🐛 Bug Fixes

- **ci**: close the moved-tag gaps and stop guessing on registry errors

### 📚 Documentation

- require two reviewers where self-review is prevented
- fix codec identifiers, a stale page count, and an unlinked test
- correct the ZFP provenance and unimplemented reference lanes
- retire the implementation roadmap and gate the myst toc in CI

## v0.1.0 (2026-08-04)

### ✨ Features

- **zfp**: adopt the registered zfp codec, with reshape collapsing singletons
- **ci**: cross-ecosystem validation matrix (zarrs × zarr-python × zarrita.js)
- **zarr**: numcodecs.delta codec + ndic zarr store I/O
- **zarr**: nd_lift WASM core + TypeScript encode/decode
- **ts**: nd_zfp WASM path — chunk-meta codec class + tests
- **py**: nd_zfp pyo3 chunk functions and the zarr-python NdZfpCodec
- **zarr**: register nd_zfp as a zarrs codec with brick-selective reads
- **zfp**: nd_zfp core over zfp-rs — modes, chunk codec, brick index
- **bindings**: wire htj2k to Python (pyo3) and TypeScript (WASM) cores
- **cli**: ndic index and thumbnail with HTTP Range execution; expand --partial
- **htj2k**: the htj2k Zarr codec, coefficient-plane index, and RangeIndex plans
- **codestream**: tiny committed fixtures, conformance fetch script, roadmap tick
- **cli**: ndic compress/expand/inspect on 2D PGM/PPM/PNG/raw images
- **htj2k**: SIMD DWT lane (NEON/AVX2/portable) and bench registrations
- **codestream**: .jph box format and multi-precinct decode; corpus conformance
- **codestream**: Part 1/15 codestream writer and reader with TLM/PLT
- **htj2k**: 2D DWT — reversible 5/3 and irreversible 9/7 lifting
- **htj2k**: scalar HT (FBCOT) block coder ported from OpenJPH
- **lift**: implement the nd_lift transform, zarrs codec, and validation lanes (Phase 2)
- **bench**: live harness — record IO, baselines, regression gates, nd-delta lanes
- **cli**: full option set for ndic series
- scaffold nd-image-codecs workspace

### 🐛 Bug Fixes

- **scripts**: drop unsatisfiable range members before the union span
- address PR #9 round-3 review findings
- **py**: export Zfp in __all__; clarify the schema-vs-parser invariant
- address PR #9 review findings
- address PR #8 review findings (CodeRabbit)
- address PR #8 review findings (Copilot)
- address PR #7 review findings (CodeRabbit + Copilot)
- **codestream**: bound adjusted missing MSBs after placeholder passes (PR #6 review)
- **scripts**: executable check and generator handling for ojph builds
- **codestream,cli**: harden parsers against malformed input (PR #6 review)
- **bindings**: reject a non-string axis in the Python validator
- **zarr**: own the partial decoder; pin fill values and the blosc typesize
- **lift**: wrapping arithmetic in the inverse kernels
- **lift**: guard zero-extent chunks and align the three config validators
- **bench**: report statuses honor the active gate
- **bench**: fail fast on unknown --config labels; strict zip in equality check
- **bench**: gate on compression ratio, not absolute bytes_out
- **ci**: grant bench-pr-gate pull-requests:write for the sticky comment

### ⚡ Performance

- **bench**: derive the PR gate from the baseline manifest's machine class
- **bench**: Tier 3 macro lanes, nightly + baseline-refresh workflows, profiling
- **zarr**: bulk widen/narrow in the nd_lift codec instead of per-element try_from
- **lift**: row-wise lifting — stream contiguous rows instead of gathering strided lines

### ♻️ Refactoring

- **bench**: move the Rust workloads into the bench driver

### 📚 Documentation

- fix codec identifiers, a stale page count, and an unlinked test
- correct the ZFP provenance and unimplemented reference lanes
- retire the implementation roadmap and gate the myst toc in CI
- check off the Phase 6 acceptance criteria
- **spec**: stage zarr-extensions codec specifications
- execute every usage-doc code block in CI
- import and register NdZfp in the zarrita example (CodeRabbit)
- Phase 5 status — nd_zfp over zfp-rs, architecture + usage updates
- address review feedback on the bench and publishing docs
- state the frontmatter/H1 rule as it actually behaves
- enable the zarrs feature in the Rust dependency example
- pin the site theme to a commit archive
- give every intra-docs link explicit text
- correct the ADR link-check paragraph, fix ts fences, record the canonical-URL limit
- polish the MyST site and record the toolchain decision
- deploy the MyST site to Read the Docs
- add page frontmatter, fix escaping links, gate on strict build
- scaffold the MyST documentation site
- remove JPEG 2000 submention in intro
- tick Phase 1 acceptance criteria; refresh commands, test-data, series docs
- add publishing a release docs

### 📊 Benchmarks

- **zfp**: dev-box baselines for the new nd-zfp lanes
- **zfp**: family lanes zfp-rate8/zfp-reversible + brick economy
- **lift-ht**: family-lane workloads + refreshed dev-box baselines

### 🧪 Tests

- **py**: OME-Zarr 0.5 multiscales lane via ngff-zarr and ome-zarr-py
- **py**: imagecodecs third-party lanes for JPEG 2000 and delta
- **py**: nd-delta end-to-end round-trip via zarr-python
- **zarr**: shared codec-series fixture matrix, tri-language tests, CI equality gate

### 🤖 Continuous Integration

- drop the removed bench feature from the clippy step
- block non-public destinations in the docs link check
- schedule the docs link check and document the docs gate
- build and publish the MyST site from the docs job
- cover ARM64 on Linux, Windows, and macOS in the test matrix

### 🎨 Style

- **htj2k,codestream**: rename single-char bindings for clippy pedantic
- **codestream**: clear remaining clippy pedantic warnings
