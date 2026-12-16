# Task Plan: Bump `zfp-rs` to 1.0.1 (issue #57)

## Goal

`ndic-zfp` builds against `zfp-rs` 1.0.1 and writes the same bytes as before, with the
smallest diff that does it. Addresses
[issue #57](https://github.com/fideus-labs/nd-image-codecs/issues/57).

## Next Step

None in this stage: every phase is complete. The work is uncommitted in the tree for the
next workflow stage; the proposed commit message is in progress.md.

## Current Phase

Complete. Phases 1 to 4 are done.

## Phases

### Phase 1: Bump and port

- [x] `zfp-rs = "1.0.1"` in the workspace `Cargo.toml`; `Cargo.lock` updated
- [x] `crates/ndic-zfp/src/lib.rs` ported to the 1.0 API
- [x] New `zfp-rs` errors map to `Error::InvalidArgument` (encode, configuration) or
      `Error::Codestream` (a stream that does not decode); no new panic
- **Status:** complete

### Phase 2: Behaviour checks

- [x] A fixed rate 1.0 rejects is an error, not a panic (test)
- [x] Truncated and corrupted streams still fail cleanly under the zero-padded decode
- [x] Streams are byte-identical: `fixtures/zfp/checksums.json` untouched and passing
- **Status:** complete

### Phase 3: 4D benchmark

- [x] A 4D Rust ZFP encode benchmark is registered in `bench/rs/ndic-bench-cli`
- **Status:** complete

### Phase 4: Full suite and docs

- [x] Rust tests, clippy (`-D warnings`), fmt
- [x] Python tests, including `imagecodecs` interop
- [x] TypeScript/WASM tests
- [x] The `zfp-rs` version in `AGENTS.md` and any page that names it
- **Status:** complete

The MSRV check on Rust 1.98 was not run: the sandbox has no 1.98 toolchain. See
progress.md, "Not run".

## Acceptance Criteria

| # | Criterion | Met |
| --- | --- | --- |
| A1 | The workspace depends on `zfp-rs` 1.0.1; `ndic-zfp` is its only dependant | Yes. `Cargo.toml`, `Cargo.lock`; `zfp_rs` is imported in `crates/ndic-zfp/src/lib.rs` alone |
| A2 | `ndic-zfp` compiles against 1.0 with no public API change of its own | No. Only private functions changed signature (`ZfpMode::config`, `field_of`, `field_mut_of`), but `ZfpElement`'s supertrait is `zfp_rs::ZfpScalar`, whose `scalar_type()` 1.0 replaced with `SCALAR_TYPE`: `T::scalar_type()` on a `T: ZfpElement` no longer compiles. Recorded as a breaking change in `CHANGELOG.md` and the proposed commit message |
| A3 | No `zfp-rs` error reaches a caller as a panic; a rate 1.0 rejects is `Error::InvalidArgument` | Yes. `shape_and_mode_violations_are_refused` pins both kinds of refused rate; 190 refused configurations in the old-versus-new comparison, none a panic |
| A4 | Truncated streams fail with an error, as before | Yes, as before, which is not always an error: 794 812 decodes of truncated, corrupted and padded streams have the same outcome in both builds. A variable-rate stream cut after its header still decodes, its missing tail read as zeros (findings.md, "Truncated streams") |
| A5 | Every committed ZFP stream checksum and the `zfp_zarrs` tests pass without a fixture change | Yes. No file under `fixtures/` changed |
| A6 | Rust, Python (with `imagecodecs` interop) and TypeScript/WASM suites pass; clippy is clean | Yes. progress.md, "Verification" |
| A7 | A 4D Rust ZFP benchmark is registered | Yes. `zfp/chunk_encode_f32_tzyx_4x16x64x64` |

## Out of scope

- The speed-up as a criterion. The issue quotes its own timings; here it was only
  checked that nothing got slower, with `scripts/bench-ab.sh --filter zfp/`
  (progress.md, "Benchmark, same machine").
- Anything `zfp-rs` 1.0 adds that the codec does not need (`rayon`, `ffi`).
- Using 1.0's `Truncated` error in place of the zero padding: a behaviour change, left
  as a follow-up (findings.md).

## Errors Encountered

| Error | Attempt | Resolution |
| --- | --- | --- |
| `cargo doc` failed in `ndic-htj2k` and `ndic-lift` | 1 | Mine: I had added `RUSTDOCFLAGS="-D warnings"`, which CI does not set. As CI runs it, it passes; the six warnings are not in files of this task |
| `cd docs && npm run check` exits 1, `ECONNREFUSED 127.0.0.1:3001` | 1 | The sandbox, not the change: an untouched copy of `HEAD` fails the same way. Passes with `HOST=127.0.0.1` (progress.md) |
