# Task Plan: Bump the Rust toolchain to the latest stable

## Merge condition
Apply `ci.patch` from this directory to this pull request before it merges
(`git apply docs/plans/2026-12-09-rust-bump/ci.patch`, then commit). A Fabro run cannot
push a change under `.github/workflows/`, so the patch is not in the branch. Until it is,
no CI job compiles on the MSRV (1.98.0): every job builds with the 1.100.1 pin, and
`docs/development/style/rust.md` names an `msrv` job that does not exist yet. The Claude
review asked for this condition to open the pull request description, not to sit only in
this record.

## Goal
`rust-toolchain.toml` pins the latest stable Rust (1.100.1, up from 1.98.0), the workspace
is clean under it (fmt, clippy, tests, wasm, docs, bindings), no encoded byte moves, and
every statement of "the pin is 1.98.0" that claims to be current is corrected.

## Next Step
None in this stage. For a person, after the run:
1. Apply `ci.patch` from this directory (`git apply`) in this pull request; see Merge
   condition. It corrects the `wasm` job's comment and adds the `msrv` job, which
   `docs/development/style/rust.md` already names.
2. Rebuild the sandbox image once this is merged (`docker/build.sh`), or every run
   downloads the toolchain first.

## Current Phase
Phase 5 (complete)

## Scope

In: the pin; whatever the new compiler, clippy, rustfmt and cargo object to; the sentences
that state the pin as a current fact (`CHANGELOG.md` Unreleased,
`docs/development/style/rust.md`, `docs/development/rust-198/index.md` and
`adoption-notes.md`, a comment in `.github/workflows/ci.yml`).

Out: the MSRV. `rust-version = "1.98"` stays: raising it is a consumer-visible breaking
change this repository records as one, and nothing here needs a newer standard library.
The `docs/development/rust-198/` pages are the record of that migration and keep their
numbers, as do `bench/baselines/`, `fidfab/` and `.fabro/`.

Grew in review: with the pin past the MSRV no CI job compiled on 1.98, and clippy's
`incompatible_msrv` misses the NEON lane and the `wasm` feature, so `ci.patch` adds an
`msrv` job (findings.md). Three pages that still described `rayon` and `wide` as in use
were corrected.

Grew during the work: cargo 1.100 has manifest lints that 1.98 did not (unused
dependencies, a `homepage` equal to `repository`). They are warnings on every command, so
what they name was removed. See findings.md for the list and for what was left.

## Acceptance Criteria

- [x] AC1: `rust-toolchain.toml` names the latest stable release, checked against the
      upstream channel manifest, with the same components and targets as before.
      Met: `channel = "1.100.1"`; the manifest of 2026-12-09 says 1.100.1.
- [x] AC2: with no override, `rustc --version` in the checkout reports that release.
      Met: `rustc 1.100.1 (20ddd0171 2026-11-25)`.
- [x] AC3: what CI runs passes on it: `cargo fmt --all --check`; `cargo clippy --workspace
      --all-targets` with and without `--features ndic-zarr/zarrs,ndic-lift/serde`, under
      CI's `RUSTFLAGS` (`-Dwarnings`); `cargo test --workspace --features …`; `cargo check`
      for `wasm32-unknown-unknown`; `cargo doc --workspace --no-deps`.
      Met: all exit 0 with no warning, 225 tests; `cargo doc` prints the 8 rustdoc
      warnings the merge base prints on 1.98.0. The aarch64 lane, which CI tests and this
      machine does not compile, was checked for that target.
- [x] AC4: the bindings build and pass on it: the Python wheel and its tests, the WASM
      bundle and the TypeScript tests, the cross-language `codec_series` equality check.
      Met: 286 Python tests, 204 TypeScript tests, 148 series cases identical in three
      languages, 16/16 cross-validation cases, 7/7 usage pages.
- [x] AC5: no encoded byte moves: the exactness suites pass in release, and the
      compression ratios equal the committed reference snapshot's.
      Met, and more than asked: the five suites ran against a freshly built OpenJPH with
      none skipped (2000 block-coder vectors, both interop directions, 7 corpus streams,
      the ZFP checksum matrix, the `nd_lift` vectors); no ratio regressed against the
      snapshot; and all 101 ratio-carrying rows of `scripts/bench-ab.sh` are equal between
      the base on 1.98.0 and the checkout on 1.100.1. Whole outputs were compared at
      review: release `ndic` from the base on 1.98.0, from the checkout on 1.100.1 and
      from the checkout on 1.98.0 write the same bytes for the 16 cross-validation
      stores, 286 HTJ2K codestreams and 15 corpus re-encodes; the WASM bundle built each
      way writes the same 16 stores.
- [x] AC6: the workspace still builds on its MSRV, 1.98.0.
      Met: `cargo +1.98.0 check --workspace --all-targets` and `test` with CI's features
      and `-Dwarnings` (225 passed), the wasm feature build, and the five exactness suites.
- [x] AC7: no page, comment or changelog line still says the pin is 1.98.0 as a current
      fact; `cd docs && npm run check` and `scripts/ci/check-docs-toc.py` pass.
      Met, but for the `ci.yml` comment, which is AC8. `npm run check` needed
      `HOST=127.0.0.1` in the sandbox (progress.md, Errors).
- [x] AC8: the `ci.yml` comment is handed over as a patch that applies.
      Met: `ci.patch` (first written as `ci-toolchain-comment.patch`, the comment alone;
      the review added the `msrv` job, which edits the same comment, so the two are one
      patch), `git apply --check` passes. Not applied here.

Not a criterion, and reported: the one `TIME-REGRESSED` row of the A/B run did not regress
in three further runs (findings.md). The benchmark stage measures again.

## Phases

### Phase 1: Requirements & Discovery
- [x] Find the latest stable and what the sandbox has
- [x] Find every place that states or depends on the pin
- [x] Document in findings.md
- **Status:** complete

### Phase 2: Planning & Structure
- [x] Settle the scope (pin, not MSRV) and the acceptance criteria
- **Status:** complete

### Phase 3: Implementation
- [x] Bump `rust-toolchain.toml` and install the toolchain it names
- [x] Fix what fmt, clippy, rustc and cargo of the new release report
- [x] Correct the stale statements; write the `ci.yml` patch
- **Status:** complete

### Phase 4: Testing & Verification
- [x] Run AC2 to AC8 and record the results in progress.md
- **Status:** complete

### Phase 5: Delivery
- [x] Mark every acceptance criterion; review the branch diff
- **Status:** complete

## Decisions Made
| Decision | Rationale |
|----------|-----------|
| Pin `1.100.1` exactly, not `stable` | The file pinned an exact release before; a moving channel would make CI, the sandbox image and a contributor's machine disagree from one day to the next. |
| The MSRV stays 1.98 | See Scope. Verified by building and testing on 1.98.0 (AC6). |
| No test added for the pin itself; the coverage stage added six for the rewritten code | A toolchain pin has no behaviour of its own to test; the evidence is the existing suites passing under it. The eight edited assertions assert what they did. The coverage stage added five tests in `ndic-cli/src/image_io.rs` for the two rewritten component loops (PNM and PNG output) and one in `ndic-htj2k/src/block/streams.rs` for the simplified stuffing test, against `OpenJPH`'s expression for every interface byte. The 225 counts in this record were measured before them; the suite is 231 since. |
| New clippy findings are fixed at their sites, with one `#[allow]` and its reason | What the previous bump did (`c42bc57`). A workspace-wide allow of the new pedantic lint would have been a smaller diff and a change of lint policy. |
| Cargo's new manifest warnings are fixed by removing what they name, not silenced | The build is kept free of warnings (`docs/development/commands.md`), and two of the entries were already on the 1.98 migration's "wire up or drop" list. Each removal is of something no source mentions; `cargo publish --workspace --locked --dry-run` builds all seven crates from their packages without them. |
| `ndic-core`'s unused optional `serde` stays | Only `--all-features` reports it, and it is a public feature of a published crate. |
| The docs pages get no new version number | `style/rust.md` and the two migration pages now say "the release `rust-toolchain.toml` pins", so the next bump has one file to edit. The changelog entry names 1.100.1: it is about this change. |
| Timings are the benchmark stage's to report | `scripts/bench-ab.sh` was run here once to see whether the compiler moves anything (it does not, findings.md); the stage runs it again for the pull request. |

## Errors Encountered
| Error | Resolution |
|-------|------------|
| See progress.md, Errors | Five entries: two from clippy and cargo, three from the sandbox. |
