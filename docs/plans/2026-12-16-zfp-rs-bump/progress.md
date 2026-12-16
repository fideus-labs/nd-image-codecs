# Progress: `zfp-rs` 1.0.1 bump (issue #57)

## 2026-12-16

### Files of this task

The branch also carries pull request #53; these are the only files this task changed.

| File | Change |
| --- | --- |
| `Cargo.toml`, `Cargo.lock` | `zfp-rs` 0.1.1 → 1.0.1 (adds `inherent`) |
| `crates/ndic-zfp/src/lib.rs` | the port; one test extended |
| `bench/rs/ndic-bench-cli/src/workloads/zfp.rs` | `zfp/chunk_encode_f32_tzyx_4x16x64x64` |
| `AGENTS.md` | `zfp-rs` version in the dependency table |
| `docs/architecture/zfp.md` | the fixed-rate limits |
| `docs/development/benchmarking.md` | names the 4D workload |
| `CHANGELOG.md` | Unreleased entry |
| `docs/plans/2026-12-16-zfp-rs-bump/` | this record |

### Log

- Read issue #57 and the `zfp_rs` call sites; wrote the plan.
- Phase 1: bumped the dependency and ported `lib.rs` from the compiler's errors and the
  1.0 changelog. `ndic-zfp`: 23 tests pass, checksum matrix included, no fixture touched.
- Phase 2: compared the old and new builds in a scratch crate (findings.md): 602 streams
  byte-identical, 794 812 decodes alike, 190 fixed-rate configurations newly refused.
  Extended `shape_and_mode_violations_are_refused` with the two kinds of refused rate.
- Phase 3: added the 4D encode benchmark; it lists and runs on both nd-zfp lanes.
- Phase 4: full suite and docs, below.

### Verification

| Check | Command | Result |
| --- | --- | --- |
| Format | `cargo fmt --all --check` | clean |
| Clippy | `cargo clippy --workspace --all-targets -- -D warnings`, and with `--features ndic-zarr/zarrs,ndic-lift/serde` | clean, both |
| Rust tests | `cargo test --workspace --features ndic-zarr/zarrs,ndic-lift/serde` | 343 passed, 0 failed, 35 test binaries; rerun after the last edit |
| Lockfile | `cargo check --locked --workspace --all-targets --features ndic-zarr/zarrs,ndic-lift/serde,ndic-cli/zarr` | pass |
| WASM | `cargo check --locked -p ndic-zarr -p ndic-core --target wasm32-unknown-unknown`, and `-p ndic-zarr --features wasm` | pass, both |
| API docs | `cargo doc --workspace --no-deps` | pass; no warning from `ndic-zfp` |
| Versions | `python3 scripts/ci/check-package-versions.py` | 23 locations agree |
| Python | `maturin develop --release`, `python -m pytest bindings/python/nd-image-codecs/tests -q` | 458 passed, none skipped (`imagecodecs` 2026.11.11 installed, so the interop tests ran) |
| TypeScript | `npm ci && npm run build:wasm && npm run build && npm test` | 259 passed, on the WASM bundle built over 1.0.1 |
| Cross-language | `python3 scripts/ci/check-cross-validation.py` | 17/17 cases, 3 writers × 3 readers, the 4D ZFP case among them |
| Usage pages | `python3 scripts/ci/check-usage-docs.py` | 7/7 |
| Builder equality | `python3 scripts/ci/check-series-equality.py` | 163 cases identical |
| Docs toc | `python3 scripts/ci/check-docs-toc.py` | 38 pages |
| Docs site | `cd docs && HOST=127.0.0.1 npm run check` | pass (see the note) |

### Benchmark, same machine

`scripts/bench-ab.sh --filter zfp/`: the merge base with `main` (`0319cd1`) against this
tree, five rounds, exit 0. Each row is the round in which this tree did best against the
base, so the changes lean in its favour; and the base is `main`, so this side also
carries pull request #53, which does not touch ZFP.

| Lane | Benchmark | This tree | Base | Change | Ratio (both) |
| --- | --- | --- | --- | --- | --- |
| `zfp-rate8` | `zfp/chunk_encode_f32_zyx_32x64x64` | 598.21 µs | 1.72 ms | -65.3 % | 0.2500 |
| `zfp-rate8` | `zfp/chunk_decode_f32_zyx_32x64x64` | 585.13 µs | 1.92 ms | -69.5 % | 0.2500 |
| `zfp-rate8` | `zfp/brick_bytes_f32_zyx_32x64x64` | 2.47 µs | 2.94 µs | -16.0 % | 0.0005 |
| `zfp-reversible` | `zfp/chunk_encode_f32_zyx_32x64x64` | 533.46 µs | 1.94 ms | -72.5 % | 0.6627 |
| `zfp-reversible` | `zfp/chunk_decode_f32_zyx_32x64x64` | 439.94 µs | 2.24 ms | -80.4 % | 0.6627 |
| `zfp-rate8` | `zfp/chunk_encode_f32_tzyx_4x16x64x64` | 965.20 µs | new | | 0.2500 |
| `zfp-reversible` | `zfp/chunk_encode_f32_tzyx_4x16x64x64` | 979.29 µs | new | | 0.7387 |

The Python lanes, among them the `nd_zfp/encode_tczyx_corrf32_32mib` row the issue is
about, were not measured: `--filter` skips them. The workflow's benchmark stage runs
the whole suite.

Not run:

- **The MSRV job** (`cargo check` on Rust 1.98). The sandbox has only the pinned 1.100.1
  and `stable`, and installing a toolchain is not something this stage does. What speaks
  for it: `zfp-rs` 1.0.1 declares `rust-version = 1.89` and `inherent` 1.71, and the port
  uses nothing the crate did not already use. CI's `msrv` job is the check.

Note on the docs site: plain `npm run check` fails in this sandbox, on this task's tree
and on an untouched copy of `HEAD` alike. The theme server binds `localhost`, which is
`::1` here, and the build fetches from `127.0.0.1`. `HOST=127.0.0.1` makes the server
listen where the build looks; nothing in the repository changes. A failed build also
leaves its `node ./server.js` running: the three this stage left were stopped.

### Proposed commit message

```text
perf(zfp)!: bump zfp-rs to 1.0.1

zfp-rs 1.0 no longer writes each bit through an indirect call
(`&mut dyn ZfpBitStreamMutOps`), as 0.1 did. Port `ndic-zfp` to its API:
renamed variants, constructors that return a `Result`, `maximum_size`
returning an `Option`, `from_words` and `into_bytes`. Every error zfp-rs
can now return for an argument becomes `Error::InvalidArgument`.

It writes the bytes 0.1 wrote, except for a lossy float block whose largest
magnitude is below 2^-98 (f32) or 2^-962 (f64): 0.1, like C, lost its values
(zfp issue #119), and 1.0 keeps them down to 2^-120 (f32) or 2^-1013 (f64);
below that, a lossy decode still gives zeros, here and in C. The decoder is
unchanged, so existing chunks decode to the same samples; truncated and
corrupted streams fail or decode exactly as before. Fixed rates 1.0 refuses, a block budget
(`rate × 4^d` bits, rounded) of zero for an integer type or above 16658 bits
(`ZFP_MAX_BITS`, more bits per value than any sample type holds), are now
`Error::InvalidArgument`, so a chunk 0.1 wrote at a budget of 16659 to 32768
bits no longer reads back.

Add a 4D encode benchmark, `zfp/chunk_encode_f32_tzyx_4x16x64x64`: the Rust
bench covered only 3D fields, and ZFP codes 4D blocks on a path of its own.

Closes #57

BREAKING CHANGE: `ndic_zfp::ZfpElement`'s supertrait is now zfp-rs 1.0's
`ZfpScalar`, which replaced `scalar_type()` with the constant
`SCALAR_TYPE`, so generic code calling `T::scalar_type()` on a
`T: ZfpElement` no longer compiles. Migration: `T::kind()` for this
crate's `ZfpScalarKind`, or `T::SCALAR_TYPE` for zfp-rs's `ZfpScalarType`,
whose variants 1.0 renamed. A chunk 0.1 wrote at a block budget of 16659
to 32768 bits no longer reads back.
```

The `!` and the footer are there because `ZfpElement` has `zfp_rs::ZfpScalar` as its
supertrait, so 1.0's change to that trait changes `ndic-zfp`'s public API. Review pass 2
checked it: a generic caller of `T::scalar_type()` compiles against `7805d80` and fails
with E0599 here, and `T::kind()` and `T::SCALAR_TYPE` compile here.
