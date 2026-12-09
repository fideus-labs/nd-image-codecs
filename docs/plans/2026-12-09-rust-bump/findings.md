# Findings & Decisions

## Requirements
- "Bump the rust toolchain to the latest stable version." The toolchain is what
  `rust-toolchain.toml` pins (was `1.98.0`, with `rustfmt`, `clippy` and the targets
  `wasm32-unknown-unknown` and `wasm32-wasip2`).

## Research Findings

### The latest stable is 1.100.1
- `https://static.rust-lang.org/dist/channel-rust-stable.toml` on 2026-12-09:
  `[pkg.rust] version = "1.100.1 (20ddd0171 2026-11-25)"`. `rustup check` agrees.
- The sandbox has that release as the toolchain `stable`, but a pin of `1.100.1` is a
  toolchain of its own name to rustup, and `stable` there lacks `wasm32-wasip2`. So the
  pinned toolchain had to be downloaded (`rustup toolchain install` in the checkout, which
  is what `docker/Dockerfile` runs). The image needs a rebuild after the merge, or every
  run starts with that download; `docs/development/fidfab.md` already says so.

### Who reads the pin
- Every CI job uses `dtolnay/rust-toolchain@stable` and no job pins a version: rustup
  honours `rust-toolchain.toml` inside the checkout. `release.yml` likewise, so the
  published wheels and the WASM bundle are compiled by the pinned release.
- CI's `test` job runs on Linux, macOS and Windows, x86-64 and arm64 each, all under the
  pin, so those targets meet 1.100.1 in CI. Only the musl legs and the wheel builds
  themselves (maturin, wheel tags) meet it first in `release.yml`. Nothing there moved:
  `--print target-spec-json` for the eight wheel targets and `wasm32-unknown-unknown` is
  equal on 1.98.0 and 1.100.1, but for `static-position-independent-executables` on
  `aarch64-unknown-linux-gnu` (static executables only, not the extension module). The macOS
  deployment targets stay 10.12 (x86-64) and 11.0 (arm64), the 1.99 and 1.100 release notes
  raise no platform minimum for any of these targets, and an x86-64 wheel built with each
  compiler imports the same 38 versioned glibc symbols.
- `docker/Dockerfile` installs whatever the file names: no edit needed.
- `scripts/bench-ab.sh` lists `rust-toolchain.toml` among the paths that can move a
  benchmark, and builds the base in a worktree outside the checkout, so the base side
  gets its own pin. The comparison on this branch is therefore 1.98.0 against 1.100.1.

### The pin and the MSRV are now two numbers
- Until this change the pin equalled `rust-version` (1.98), so every CI job also proved
  the MSRV. No job does now.
- What still guards it: clippy's `incompatible_msrv` (in `clippy::all`, which the
  workspace warns on and CI denies) reads `rust-version` and flags a standard-library API
  stabilised after it. Probed in a scratch crate with `rust-version = "1.98"`:
  `str::trim_prefix` (stable since 1.100.0) gets "current MSRV is `1.98.0` but this item
  is stable since `1.100.0`" from clippy 1.100.1, and E0658 from rustc 1.98.0. The lint
  does not see language features or a dependency's own MSRV. Nor does it see test code:
  the same call in a `#[cfg(test)]` module or in `tests/` draws no warning, because
  clippy's `check-incompatible-msrv-in-tests` is off by default (a `clippy.toml` setting
  it to `true` flags both).
- It also sees only what the `clippy` job compiles: x86-64, without `--features wasm`.
  The same probe in the NEON module (`ndic-htj2k/src/dwt/simd.rs`, aarch64 only) and in
  `ndic-zarr/src/wasm.rs` passes CI's clippy under `-Dwarnings` and fails on 1.98.0 with
  E0658. So `ci.patch` adds an `msrv` job: `RUSTUP_TOOLCHAIN=1.98.0`, then `cargo check
  --locked` of the workspace with all targets and CI's features, of `ndic-htj2k` (the one
  crate with aarch64-only code) for `aarch64-unknown-linux-gnu`, and of `ndic-zarr` with
  `--features wasm` for `wasm32-unknown-unknown`. All three pass today.
- The `msrv` job sets its own `RUSTFLAGS`, the outliner guard without `-Dwarnings`. Under
  the workflow's `-Dwarnings` it would fail on a lint difference, not only on an
  incompatibility: `#[allow(aligned_fields_in_packed)]` (a rustc lint new in 1.100) is
  clean on 1.100.1 and `error: unknown lint` on 1.98.0. Without `-Dwarnings` that is a
  warning, as it would be for anyone building on 1.98, while a 1.100 API still fails
  with E0658. The `clippy` job keeps denying warnings on the pinned release.

### What 1.100.1 reports that 1.98.0 did not
Clippy, 17 findings, all fatal in CI (`-Dwarnings`):

| Lint | Sites | What was done |
| --- | --- | --- |
| `assert_is_empty` (new, pedantic) | 8, all in tests | `assert_eq!`/`assert_ne!` against an empty array, as the lint asks. Its own suggestion does not compile at 3 of the 8 (a path that is wrong inside `mod tests`; `[]` with no element type against `serde_json::Value`), so those are written by hand. |
| `needless_range_loop` | 4, two loops in `ndic-cli/src/image_io.rs` | The inner loop iterates `&image.comps`. The suggestion for the outer loop names a variable that is not in scope there; with the inner loop rewritten the outer one is no longer flagged. |
| `ineffective_bit_mask` | 2, `ndic-htj2k/src/block/streams.rs` | `(d \| 0xF) > 0x8F` is `d > 0x8F` for every `u8`: `0x8F` ends in four ones, so the low nibble cannot decide. OpenJPH writes the mask; a comment says so. |
| `map_unwrap_or` | 2, one test | `map_or_default`, stable since 1.98.0 (checked in the standard library source). |
| `used_underscore_items` | 1, the `#[pymodule]` function | `#[allow]` on that function with the reason: its name is the Python module's (`_nd_image_codecs`), and its only use is in the code the macro generates. |

Cargo, new manifest lints (`cargo::…`, warn by default, not fatal: `RUSTFLAGS` does not
reach them). They print on every cargo command, and the build is meant to be free of
warnings, so they were fixed and not silenced:

| Lint | What it named | What was done |
| --- | --- | --- |
| `unused_workspace_dependencies` | `rayon`, `wide` | Removed. Both were on the 1.98 migration's "wire up or drop" list; that item is marked closed. |
| `unused_dependencies` | `bytemuck` in `ndic-core` and `ndic-htj2k`, `tracing-subscriber` then `tracing` in `ndic-cli`, `js-sys` in `ndic-zarr`'s `wasm` feature | Removed, with the workspace entries nothing lists any more (`tracing`, `tracing-subscriber`, `js-sys`). `Cargo.lock` loses ten packages (the tracing stack) and no version moves. |
| `redundant_homepage` | `homepage` equal to `repository` in the seven published crates | Removed, with the workspace key. |

- **What `unused_dependencies` reports depends on what the command builds.**
  `cargo clippy --all-targets` did not name `ndic-htj2k`'s `bytemuck`; `cargo test` did.
  `tracing` was named only once `tracing-subscriber` was gone, and `js-sys` only in a
  build with `--features wasm`. So the list above comes from running each command CI and
  `docs/development/commands.md` name from an empty target directory, not from one run.
- Left alone on purpose: `--all-features` also names the optional `serde` of `ndic-core`.
  No CI or documented command enables that feature on its own, and it is a public feature
  of a published crate: removing it is a breaking change for a release note, not for a
  toolchain bump. A text search finds three more dependencies no source mentions
  (`approx` in `ndic-core`'s dev-dependencies, `thiserror` in `ndic-codestream`,
  `ndic-htj2k` in `ndic-zarr`); cargo reports none of them, so they stay.

### What the two compilers do to the benchmarks
`scripts/bench-ab.sh "$FIDFAB_MERGE_BASE"` in this sandbox, five rounds: the merge base
built by its own pin (1.98.0) against this checkout (1.100.1). The workflow's benchmark
stage measures again, and its report is the one the pull request carries.

- Ratio, the deterministic half: 131 rows, 101 of them with a compression ratio, and every
  one equal on both sides.
- Time: 130 rows `ok`, the median change -0.2 %. One row `TIME-REGRESSED`,
  `zfp/brick_bytes_f32_zyx_32x64x64` (1.40 µs to 1.55 µs, +11.5 %). Measured again three
  times with `--filter zfp/brick_bytes`, five rounds each, it came out `ok` every time
  (-18.2 %, -9.3 %, -7.1 %), with the base itself between 1.40 µs and 1.70 µs: a row of
  1.5 µs whose spread is wider than the gate, not a slower compiler.

### Traps in verifying it
- **Three of the five exactness suites pass without testing anything** when
  `target/tools/` has no OpenJPH oracle, tools or corpus: `openjph_differential`,
  `openjph_interop` and `corpus_conformance` print `skipping: …` and report `ok`. The
  sandbox image has none of the three, and CI never fetches them either.
  `scripts/rust198-remeasure.sh` counts tests per suite, which does not catch it (the test
  function runs and returns). Run `scripts/fetch-conformance.sh --with-tools` and
  `scripts/ht-differential.sh 2000` first, and grep the output for `skipping`.
- `cargo doc --workspace --no-deps` prints 8 rustdoc warnings (intra-doc links to private
  items, one broken link). The merge base prints the same 8 on 1.98.0: not this change's.
- **The exactness suites and the ratios do not show that whole streams are unchanged.**
  The ZFP checksums, the `nd_lift` vectors and the OpenJPH block-coder vectors pin bytes,
  but the OpenJPH interop tests compare decoded samples and the benchmarks compare
  compressed sizes. Two different codestreams can pass both. What shows it: build `ndic`
  (`--features zarr`, release) from the merge base on its pin and from the checkout on
  the new one, encode the same inputs with each, and compare the files (see `progress.md`).
- **No cargo command in CI's feature lists enables `ndic-cli/zarr`**, so `zarr_io.rs` (the
  `ndic zarr` subcommand) is compiled only by the cross-validation job, on the pinned
  toolchain. An MSRV check has to name that feature, or the file is not compiled on 1.98.
- In the sandbox `npm run check` under `docs/` needs `HOST=127.0.0.1` (progress.md, Errors).

### Where the old number is a current claim, and where it is history
- Current, corrected: `CHANGELOG.md` (Unreleased), `docs/development/style/rust.md`,
  `docs/development/rust-198/index.md` and `adoption-notes.md` (one sentence each),
  `.github/workflows/ci.yml` (a comment in the `wasm` job, as a patch).
- History, left alone: the rest of `docs/development/rust-198/` (measured on 1.98.0 and
  says so), `scripts/rust198-remeasure.sh`, `bench/baselines/main/manifest.json`, comments
  that name the release an API or lint arrived in.
- `README.md` said "Rust 1.98+ (see `rust-toolchain.toml`…)": the number is the floor, but
  the file it cited now says 1.100.1. It now cites `rust-version` for the floor and the
  toml for the release a checkout builds with.

## Technical Decisions
| Decision | Rationale |
|----------|-----------|
| See `task_plan.md`, Decisions Made | One list. |

## Issues Encountered
| Issue | Resolution |
|-------|------------|
| `cargo clippy --fix` reported "errors present after applying fixes" for two crates | It rolls those back itself; the three sites were edited by hand. |

## Resources
- `https://static.rust-lang.org/dist/channel-rust-stable.toml`
- `docs/development/rust-198/index.md`: how the previous bump (1.91 to 1.98) was measured.
- The previous bump's commit, `c42bc57`: new clippy lints fixed at their sites, one
  `#[allow]` with a written reason where the suggestion could not compile. Followed here.
