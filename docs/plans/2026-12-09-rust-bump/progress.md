# Progress Log

## Session: 2026-12-09

### Current Status
- **Phase:** 5 - Delivery (complete)
- **Started:** 2026-12-09

### Actions Taken
- Phase 1: confirmed 1.100.1 as the latest stable against the upstream manifest; listed
  every reader of the pin and every mention of 1.98 (findings.md).
- Phase 2: wrote the plan; scope is the pin, not the MSRV.
- Phase 3:
  - `rust-toolchain.toml`: `channel = "1.100.1"`; `rustup toolchain install` in the
    checkout fetched it with both components and both wasm targets.
  - Clippy 1.100's 17 findings fixed: `cargo clippy --fix` applied 7 of its 10
    mechanical suggestions, the other 3 and the 7 without one by hand (findings.md has
    the table). One `#[allow]`, on the `#[pymodule]` function, with its reason.
  - Cargo 1.100's manifest warnings fixed by removing what they name: unused
    dependencies in four crates and in `[workspace.dependencies]`, and `homepage`.
    `Cargo.lock` only loses lines.
  - Stale statements corrected in `CHANGELOG.md`, `AGENTS.md` (the `rayon` and `wide`
    rows), `docs/development/style/rust.md` and three pages of
    `docs/development/rust-198/`; `ci-toolchain-comment.patch` written beside this file.
- Phase 4: the table below. Left in the sandbox, outside the repository: the toolchain
  `1.100.1` with an added `aarch64-unknown-linux-gnu` target, and OpenJPH, its vectors and
  the conformance corpus under the ignored `target/tools/`.
- Phase 5: acceptance criteria marked in `task_plan.md`; branch diff read
  (`fidfab-diff`): 25 files besides this directory, nothing under `.github/workflows/`.

- Review (ponytail): an `msrv` job added to the CI patch, which became `ci.patch` (the
  comment fix and the job edit the same comment); `docs/development/style/rust.md` names
  the job. The `parallel` feature row (`docs/usage/rust.md`), the `rayon` bullet
  (`ht-block-coder.md`) and the `rayon`/`wide` sentence (`overview.md`) removed or
  reworded. The "No test added" decision now names the coverage stage's six tests.
- Review (Claude, pass 2): `README.md`'s prerequisite cites `rust-version` for the 1.98
  floor and `rust-toolchain.toml` for the release a checkout builds with. The release
  targets were compared across the two compilers (rows below); nothing moved.
- Review (Claude, pass 5): `docs/development/style/rust.md`, the `msrv` job's comment in
  `ci.patch` and `findings.md` now say that `incompatible_msrv` skips test code (row
  below). The `msrv` job, which checks every target on 1.98.0, covers it.

### Test Results
All on rustc 1.100.1 unless a row says otherwise; CI's `RUSTFLAGS`
(`-Dwarnings -Cllvm-args=-enable-machine-outliner=never`) where CI sets it.

| Test | Expected | Actual | Status |
|------|----------|--------|--------|
| `rustc --version` in the checkout, no override | 1.100.1 | `rustc 1.100.1 (20ddd0171 2026-11-25)`; `rustfmt`, `clippy`, `wasm32-unknown-unknown`, `wasm32-wasip2` installed | pass |
| `cargo fmt --all --check` | clean | exit 0 | pass |
| `cargo clippy --workspace --all-targets`, and with `--features ndic-zarr/zarrs,ndic-lift/serde` | no warning | exit 0, 0 warnings, both | pass |
| `cargo test --workspace --features ndic-zarr/zarrs,ndic-lift/serde` | all pass | 225 passed, 0 failed, 35 suites | pass |
| `cargo check -p ndic-zarr -p ndic-core --target wasm32-unknown-unknown`; `cargo build -p ndic-zarr --target wasm32-unknown-unknown --features wasm` | no warning | exit 0, 0 warnings | pass |
| `cargo doc --workspace --no-deps` | no new warning | exit 0; 8 rustdoc warnings (private or broken intra-doc links), the same 8 the merge base gives on 1.98.0 | pass |
| Every cargo command of CI and `commands.md`, each from an empty target directory (20 runs, per-crate `cargo test -p` included) | no cargo warning | 0 in all after the last removal (`js-sys`) | pass |
| `cargo check` and `cargo clippy` of the library crates for `aarch64-unknown-linux-gnu` (the NEON lane, which x86-64 does not compile) | no warning | exit 0 | pass |
| `maturin build --release`, the wheel installed aside, `pytest bindings/python/nd-image-codecs/tests` | all pass, none skipped | 286 passed; native module has `htj2k_encode`, `nd_zfp_encode` | pass |
| `npm run build:wasm`, `npm run build`, `npm test` in `bindings/typescript` | all pass | 204 passed, 6 files; `ndic_zarr_bg.wasm` present | pass |
| `scripts/ci/check-series-equality.py` | identical | 148 cases identical across Rust, Python, TypeScript | pass |
| `scripts/ci/check-cross-validation.py` | green | 16/16 cases, 3 writers by 3 readers each | pass |
| `scripts/ci/check-usage-docs.py` | green | 7/7 usage pages | pass |
| `scripts/ci/check-package-versions.py`; `pytest scripts/tests` | pass | 23 locations read 0.2.5; 100 passed | pass |
| `cargo publish --workspace --locked --dry-run` (what the release's dry run executes) | 7 crates verify | all 7 build from their packages; the lockfile needed no change | pass |
| `scripts/rust198-remeasure.sh` after `scripts/fetch-conformance.sh --with-tools` and `scripts/ht-differential.sh 2000` | release tests and 5 exactness suites pass, none skipped | 225 passed; `nd_lift` vectors, ZFP checksum matrix, 2000 OpenJPH block-coder vectors, both OpenJPH interop directions, 7 corpus streams bit-exact | pass |
| The same script on 1.98.0 (`RUSTUP_TOOLCHAIN=1.98.0`): the MSRV | as above | 225 passed; the same 5 suites, none skipped | pass |
| `cargo +1.98.0 check --workspace --all-targets --features …`, `cargo +1.98.0 test …`, wasm check with `--features wasm`, all with `-Dwarnings` | pass | exit 0, 225 passed, 0 warnings | pass |
| `ndic-bench run`, then `compare main` (ratios against the committed snapshot) | no `RATIO-REGRESSED` | 113 rows ok, 0 regressed | pass |
| `scripts/bench-ab.sh "$FIDFAB_MERGE_BASE"`: base on 1.98.0, checkout on 1.100.1, five rounds | no regression | 131 rows; all 101 ratios equal; 130 `ok`, 1 `TIME-REGRESSED` (`zfp/brick_bytes_f32_zyx_32x64x64`, +11.5 % of 1.4 µs); exit 1 | see next row |
| That row again, `--filter zfp/brick_bytes`, three runs of five rounds | `ok` if it was noise | `ok` three times (-18.2 %, -9.3 %, -7.1 %); exit 0 | pass |
| `python3 scripts/ci/check-docs-toc.py` | OK | OK, 38 pages | pass |
| `HOST=127.0.0.1 npm run check` in `docs/` | exit 0, no new warning | exit 0; the six frontmatter warnings of the rust-198 pages, which `main` has | pass |
| `git apply --check ci-toolchain-comment.patch` | applies | applies | pass |
| Review: the `msrv` job's three `cargo check --locked` commands on 1.98.0, CI's `RUSTFLAGS` | pass | exit 0, all three | pass |
| Review: `str::trim_prefix` (1.100) put in the NEON module and in `wasm.rs`, then reverted | CI's clippy misses it, the `msrv` job does not | clippy 1.100.1 exit 0; the aarch64 and wasm checks on 1.98.0 fail with E0658 | pass |
| Review: `git apply --check ci.patch` | applies | applies | pass |
| Codex review: release `ndic --features zarr` built from the merge base on 1.98.0, the checkout on 1.100.1 and the checkout on 1.98.0; each writes the 16 cross-validation cases (`ndic zarr write`), 286 `ndic compress` codestreams (11 synthetic images: u8, i8, u16 at 12 and 16 bits, i16, RGB; levels 0/1/3/5 × blocks 64x64, 32x32, 16x16, 128x32; the five progressions × `.j2c`/`.jph`), and `ndic expand` then `ndic compress` of every OpenJPH corpus stream; SHA-256 of every output file compared | identical | 16 stores (235 files, Zarr metadata included), 286 codestreams (85 MB), 15 decodes and 15 re-encodes identical in all three; the other 55 corpus streams are refused as `unsupported` with the same message in all three (29 irreversible 9/7, 21 multi-tile or offset canvas, 4 subsampled, 1 per-component COC/QCC); 0 mismatches | pass |
| Codex review: `wasm-pack build crates/ndic-zarr --target web -- --features wasm` from the merge base on 1.98.0 and the checkout on 1.100.1; `zarrita-io.mts write` of the 16 cases with each | identical | 16 stores, 235 files each, identical; the two `.wasm` files differ (571 655 and 562 320 bytes) | pass |
| Codex review: the `msrv` job's first command with `ndic-cli/zarr` added, on 1.98.0, CI's `RUSTFLAGS` | pass | exit 0 | pass |
| Codex review: `str::trim_prefix` (1.100) put in `ndic-cli/src/zarr_io.rs`, then reverted | the old command misses it, the new one does not | old command exit 0; with `ndic-cli/zarr` E0658 at `zarr_io.rs` | pass |
| Claude review: `#[allow(aligned_fields_in_packed)]` (1.100) put in `ndic-zarr/src/wasm.rs`, then reverted; the wasm check on 1.98.0 with the workflow's `RUSTFLAGS` and with the `msrv` job's own | fails with `-Dwarnings`, passes without | `error: unknown lint`, exit 101; without `-Dwarnings` a warning, exit 0 | pass |
| Claude review: `str::trim_prefix` (1.100) in the same place, the `msrv` job's `RUSTFLAGS` | still fails | E0658, exit 101 | pass |
| Claude review: the `msrv` job's three `cargo check --locked` commands on 1.98.0, the job's own `RUSTFLAGS` | pass | exit 0, all three | pass |
| Claude review: `git apply --check ci.patch`, the patched `ci.yml` parsed as YAML | applies, parses | applies; the `msrv` job has `RUSTUP_TOOLCHAIN` and `RUSTFLAGS` in `env` | pass |
| Claude review, pass 2: `--print target-spec-json` (`RUSTC_BOOTSTRAP=1`) on 1.98.0 and 1.100.1 for the eight wheel targets and `wasm32-unknown-unknown` | equal | equal but for `static-position-independent-executables: true` on `aarch64-unknown-linux-gnu` (static executables only) | pass |
| Claude review, pass 2: `rustc --print deployment-target` for `x86_64-apple-darwin` and `aarch64-apple-darwin`, both compilers | unchanged | 10.12 and 11.0 on both | pass |
| Claude review, pass 2: `maturin build --release --locked` of the Python binding for `x86_64-unknown-linux-gnu` on each compiler; versioned glibc imports of the extension (`objdump -T`) | equal | the same 38 symbols; with `--compatibility manylinux_2_28` both fail the sandbox's audit on the same symbols (2.30, 2.33, 2.34, from the sandbox's newer glibc; the release builds in the manylinux container) | pass |
| Claude review, pass 2: a scratch workspace with `rust-version = "1.99"`, checked on 1.98.0 with `--locked` | the `msrv` job cannot drift silently when `rust-version` rises | `rustc 1.98.0 is not supported … requires rustc 1.99`, exit 101 | pass |
| Claude review, pass 5: a scratch crate with `rust-version = "1.98"`, `str::trim_prefix` (1.100) in library code, in a `#[cfg(test)]` module and in `tests/it.rs`; `cargo clippy --all-targets` without and with a `clippy.toml` setting `check-incompatible-msrv-in-tests = true` | the lint misses test code by default | without: `incompatible_msrv` at the library site only; with: at all three | pass |

### Errors
| Error | Resolution |
|-------|------------|
| `cargo clippy --fix`: "errors present after applying fixes" (`ndic_codestream` lib tests, `ndic-lift` `vectors`) | Clippy rolled both back; those three `assert_is_empty` sites were written by hand. |
| First inventory of cargo's warnings was incomplete: `cargo test` named a dependency `cargo clippy --all-targets` had not | Ran every CI and documented cargo command from an empty target directory and took the union. |
| Three of the five exactness suites printed `ok` and tested nothing: no OpenJPH oracle, tools or corpus under `target/tools/` in the sandbox | Fetched and built them with the repository's two scripts, ran the suites again and counted the `skipping:` lines (0). |
| `npm run check` in `docs/`: `ECONNREFUSED 127.0.0.1:3000` after "Server started" | The sandbox resolves `localhost` to `::1` first, so the theme server listens on IPv6 only and mystmd fetches over IPv4. `HOST=127.0.0.1 npm run check` passes; the two servers the failed attempts left were stopped. |
| `cargo package --workspace` fails on `ndic-bench-cli` (a path dependency without a version) | Not how the release packages: `cargo publish --workspace --dry-run` skips `publish = false` members, and is what was run. |
