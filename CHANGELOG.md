<!-- Hand-written ahead of the generator. CHANGELOG.md is produced by
     `uvx --from commitizen==4.17.0 cz changelog --incremental` (see .cz.toml), which
     inserts the next `## vX.Y.Z` section below this point from the Conventional
     Commits themselves.

     Merge this Unreleased block into that section by hand at release time —
     do NOT just delete it. Two things the generator does not reproduce, both
     confirmed by running
     `uvx --from commitizen==4.17.0 cz changelog --unreleased-version=v0.3.0 --dry-run`
     on this branch:

     1. Every commit of the Rust 1.98 migration except the MSRV bump itself
        carries a `MAESTRO: ` subject prefix. `.cz.toml`'s `commit_parser` is
        applied with `re.match`, so it anchors on the type and none of them
        parse — each is dropped silently, and the MSRV bump is all of this
        branch's work that survives into the generated section. Stripping the
        prefix from those subjects before tagging is the other way out.
     2. `!` alone does not reach 💥 Breaking Changes here: the MSRV commit is
        `build!:` and renders under 📦 Build. `change_type_map` can only rename
        a `change_type` the parser captured, and the parser's breaking
        alternative (`\w+!`) captures none — so no commit shape reaches that
        section without a `.cz.toml` change. -->

## v0.3.0 (2026-12-08)

### ✨ Features

- **htj2k**: store planes that HT coding would not shrink
- **zarr**: cap htj2k levels by chunk plane size in codec_series

### 🐛 Bug Fixes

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

### ♻️ Refactoring

- **codestream**: share plane depth sizing and the datapath check
- **zarr**: derive the htj2k chunk depth from leading_zeros
- **codestream**: derive marker and packet offsets from their slices
- **htj2k**: make the DWT row splitter safe and deny unsafe_code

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
