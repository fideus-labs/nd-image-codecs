# Progress Log

## Session: 2026-12-08

### Current Status
- **Phase:** 9 - Delivery (everything committed; nine commits are on the remote by accident, three are local; the pull request waits for the human)
- **Started:** 2026-12-08

### Actions Taken
- Created `task_plan.md`, `findings.md`, `progress.md` at the repository root with the
  planning-with-files `init-session.sh` (no earlier plan existed; `git status` was clean).
- Read fidfab at `~/src/fidfab` (`main` @ af64e5c): README, AGENTS.md, docs/setup.md,
  docs/workflows.md, the four workflow graphs and `workflow.toml`, `components/` (bootstrap,
  coverage, security-review, pr-steward), the prompts a benchmark stage has to fit
  (pull-request, commit, address-security and its partials), `scripts/sync-components.sh`,
  `scripts/setup.sh` (environment step), `scripts/fabro-version.sh`,
  `tests/validate-workflows.sh`, `docker/build.sh`, `docker/Dockerfile`, `fidfab-bootstrap`,
  `fidfab-diff`, `fidfab-warm-cache`.
- Read this repository: the three `bench-*.yml` workflows, `ci.yml` (jobs, tools, versions),
  `bench/README.md`, `bench/benchmarks.toml`, `bench/baselines/`, `baseline-diff.md`,
  `bench/rs/ndic-bench-cli/src/main.rs`, `bench/py/lanes.py`, `bench/py/run_nd_zfp.py`,
  `docs/development/benchmarking.md`, `scripts/ci/check-docs-toc.py`, `rust-toolchain.toml`,
  `.gitignore`, `.cz.toml`, and every reference to the benchmark CI outside `bench/`.
- Checked the workstation: `fabro 0.423.0-nightly.0`, `fidfab:latest` present, `git subtree`
  available, `fabro validate` runs offline on upstream `small`.
- Wrote findings.md (facts, twelve decisions, open risks) and task_plan.md (design, nine
  phases, four open decisions).
- The human settled the four open decisions in `task_plan.md`: squashed subtree; plan records
  stay in `docs/plans` with the check taught to ignore it; no nightly grid or baseline
  refresh; time gates the pull request.
- Followed decision 2 through the tree: `scripts/ci/check-docs-links.py` walks `docs/` as
  well (monthly `docs-link-check.yml`), `large` writes to `docs/roadmap/`, and `AGENTS.md`
  states two rules for every page under `docs/`. Revised task_plan.md (new design section
  "Plan records stay under `docs/`", Phases 2, 3, 7, 9, the decisions table) and findings.md
  (the docs section, D1, D2, D3, D6, D11, one more open risk).

- The human said "start". Phase 3: subtree added (`git-subtree-split` af64e5c, commits
  4900046 and 3c163fc); `.fabro/project.toml`; `scripts/fabro/{sync.sh,benchmark.fabro,
  benchmark-address.md,workflows.patch}`; `.fabro/workflows/` generated; the two docs checks
  skip `docs/plans/` and `docs/roadmap/`; `.gitignore` has `.fidfab/`.
- Phase 4 so far: `scripts/bench-ab.sh`. Two things changed from the plan while writing it:
  the base worktree is outside the checkout (cargo config is read from parent directories),
  and each side has its own target dir (the cdylib collision). A smoke run on identical
  code, `--force --filter lift/`: 53 s, both sides built in 26 s each, four rows, all `ok`,
  worktree and temp dir gone afterwards. The full A/A is running.

- Full A/A (identical code, `--force`): exit 1 in 82 s, 3 of 132 rows `TIME-REGRESSED`
  (Python lanes, +16 to +58 %). Binaries byte-identical; five runs of one binary spread 7 to
  20 %. The noise is between processes, so one pass per side cannot gate. Gathering 20 free
  runs and 10 pinned to one core, to choose the number of rounds and how to combine them.

- Phase 4 finished: the script measures in five alternating rounds and hands
  `ndic-bench compare` the round in which the checkout did best, per benchmark. Sized from
  20 runs on identical code (findings.md has the table). Phase 5 finished: the three
  workflows and `baseline-diff.md` deleted, `bench.yml` and the `fabro-workflows` job
  added, actionlint and shellcheck clean.
- Phase 6 started: `docker/Dockerfile`, `docker/build.sh`; the build is running.
- Phase 7 mostly written: `docs/development/fidfab.md` (new, in the toc),
  `benchmarking.md`, `commands.md`, `index.md`, `AGENTS.md`, `README.md`, `bench/README.md`,
  `bench/baselines/README.md`, `bench/benchmarks.toml`, `bench/docs/architecture.md`,
  `scripts/README.md`, `.gitignore`. The strict build has not run yet.

- Phase 6 finished: the image built (157 s, base from cache), the environment registered,
  the stage run inside the image on this branch (285 s, `ok`, 0 of 132 flagged).
- Phase 7 finished: the strict docs build is clean, with and without a broken record under
  `docs/plans/`; two heading labels added. A last `git grep` found the Rust 1.98 report,
  the test-data page, the viewer README, two docstrings and a Rust comment still describing
  the nightly run or the old gate; corrected in a commit of their own.
- Phase 8 finished: a probe run under the Fabro server, in the new environment, with the
  real components and a stubbed script (`main`, which the image bakes, has no script yet).
  It succeeded and was removed. The structural checks pass on the committed tree.
- Phase 9: the plan files moved to `docs/plans/2026-12-08-fidfab/`; nine commits besides
  the subtree's two. Not pushed.

- Before delivery, read the remote: `fidfab` was there at aabbc65. Nobody had run
  `git push`. The reflog of the remote-tracking ref shows three pushes, each right after a
  `fabro validate`. Reproduced in a throwaway repository: `validate`, `graph` and
  `preflight` push the branch. Stopped running them in this checkout, pushed nothing more,
  wrote it into `docs/development/fidfab.md` and `AGENTS.md`, and left the remote as it is
  for the human to decide.

### Files Created or Modified
- `docs/plans/2026-12-08-fidfab/{task_plan,findings,progress}.md` (written at the repository root, moved here at the end).
- New: `fidfab/**` (subtree, committed), `.fabro/**`, `scripts/fabro/**`, `scripts/bench-ab.sh`,
  `.github/workflows/bench.yml`, `docker/Dockerfile`, `docker/build.sh`,
  `docs/development/fidfab.md`.
- Changed: `scripts/ci/check-docs-toc.py`, `scripts/ci/check-docs-links.py`, `.gitignore`,
  `.github/workflows/ci.yml`, `AGENTS.md`, `README.md`, `docs/myst.yml`,
  `docs/development/{benchmarking,commands,index}.md`, `bench/README.md`,
  `bench/baselines/README.md`, `bench/benchmarks.toml`, `bench/docs/architecture.md`,
  `scripts/README.md`.
- Also changed, found late: `docs/development/rust-198/index.md`, `docs/development/test-data.md`,
  `bench/viewer/README.md`, `bench/py/run_macro.py`, `bench/py/tier3.py` (docstrings),
  `bench/rs/ndic-bench-cli/src/report.rs` (two comments).
- Deleted: `.github/workflows/bench-{pr-gate,nightly,baseline-refresh}.yml`, `baseline-diff.md`.
- Outside the repository, **unintended**: the branch `fidfab` on
  `github.com/fideus-labs/nd-image-codecs` (public), at aabbc65, pushed by `fabro validate`.
  No pull request, no workflow run.
- Outside the repository: the images `fidfab:nd-image-codecs-base` and
  `fidfab:nd-image-codecs`; the environment `nd-image-codecs` in the Fabro server's catalog
  (`docker/build.sh` appended it to `~/.fabro/settings.toml` and restarted the server).

### Test Results
| Test | Expected | Actual | Status |
|------|----------|--------|--------|
| `scripts/fabro/sync.sh` from scratch, compared with the hand-edited tree | identical | identical (`diff -r`) | pass |
| `scripts/fabro/sync.sh --remake-patch`, compared with the patch | identical | identical (`cmp`) | pass |
| `fidfab/scripts/sync-components.sh --check .fabro/workflows/*/` | in sync | exit 0 | pass |
| `fabro validate --no-upgrade-check .fabro/workflows/{small,medium,large,verify}/workflow.toml` | Validation: OK | OK: 86, 90, 52, 85 nodes (small was 82 upstream; the stage adds bench, address, rebench, done) | pass |
| `fabro validate` on a copy whose prompt file is missing, and one whose include is missing | fails | "Failed to read …/no-such-prompt.md"; "missing template dependency" | pass |
| `check-docs-toc.py` with records under `docs/plans/probe/`, `docs/roadmap/probe/` | OK, 37 pages | OK, 37 pages | pass |
| `check-docs-toc.py` with unlisted `docs/development/probe.md`, `docs/development/roadmap/x.md` | fails on both | exit 1, both named | pass |
| `check-docs-links.py` `collect_urls` with a URL in `docs/plans/probe/task_plan.md` | not collected | 109 URLs, the probe's not among them | pass |
| `scripts/bench-ab.sh --force --filter lift/` (identical code) | runs both sides, all `ok`, cleans up | exit 0 in 53 s, 4 rows `ok` (-5.7 % to +0.5 %), no worktree or temp dir left | pass |
| `scripts/bench-ab.sh --force` (identical code, whole suite, one pass per side) | no row flagged | **exit 1**: 3 of 132 rows `TIME-REGRESSED` (+15.7 %, +22.1 %, +57.9 %), 82 s | **fail**: design changed to alternating rounds |
| 20 runs of the suite on identical code, paired into rounds, 2000 pairings | few comparisons flag a row | 80 % at one round, 3.2 % at three, 0.5 % at five, 0.05 % at seven | pass at five |
| `scripts/bench-ab.sh --force --format markdown` (identical code, five rounds) | no row flagged | exit 0, 0 of 132 rows flagged, 254 s, no worktree or temp dir left | pass |
| `scripts/bench-ab.sh --filter lift/forward` with `lift/forward` doing its work twice | flagged, exit 1 | exit 1, both rows `TIME-REGRESSED` (+77.2 %, +208.8 %) | pass |
| The same as `--fabro`; then reverted with `--force`; then a base that does not exist | `regressed`; `ok`; `regressed` with the reason; exit 0 each | as expected; report and log in `.fidfab/reviews/` | pass |
| Python package absent from the environment, `--target` directory on `PYTHONPATH` | module, native extension, `zarr.codecs` entry points, a lane runs | all found; `run_nd_zfp.py` wrote its records | pass |
| actionlint 1.7.12 with shellcheck 0.11 on `.github/workflows/*.yml` | clean | clean | pass |
| `shellcheck -S warning scripts/bench-ab.sh scripts/fabro/sync.sh docker/build.sh` | clean | clean (two info notes: a literal backtick in a `printf`, a function run by `trap`) | pass |
| `fabro validate` on the four workflows after the stage's prompt changed | Validation: OK | OK x4 | pass |
| `docker/build.sh` | both images, environment registered | exit 0 in 157 s; catalog has `nd-image-codecs` with `fidfab:nd-image-codecs` | pass |
| In the image: toolchain, Python, baked clone | 1.98.0 with `wasm32-wasip2`; 3.12 with zarr and the extension | rustc and cargo 1.98.0, targets and components present; Python 3.12.16, zarr 3.4.2, extension loads; b3874b5 | pass |
| `scripts/bench-ab.sh --fabro` in the image on this branch, after `fidfab-bootstrap` | label `ok`, tree clean | exit 0 in 285 s, `ok`, 0 of 132 flagged, `git status` empty, one worktree | pass |
| Probe run under the Fabro server, `--environment nd-image-codecs`, stubbed script | sandbox of the image; `bench` routes `ok` to `done` | container of `fidfab:nd-image-codecs`; rustc 1.98.0 and Python 3.12.16 in a stage; `ok` led to `benchmark.done`, `address` and `rebench` not run; succeeded | pass |
| `npm run check` with a record under `docs/plans/probe/` holding broken links and an unknown directive | exit 0, no mention of it | exit 0, no mention; no `_build/html/plans` | pass |
| `npm run check` on the final pages | no warning from the changed pages | exit 0; the only warnings are the frontmatter keys of the rust-198 pages, which `main` has | pass |
| `python3 scripts/ci/check-docs-toc.py` with `fidfab.md` listed | OK | OK, 38 pages | pass |
| Committed tree: sync, `--check`, `fabro validate` x4 | clean, in sync, OK | clean, in sync, OK x4 | pass |
| `python3 scripts/ci/check-package-versions.py`; `pytest scripts/tests` | pass | 23 locations read 0.2.5; 100 passed | pass |
| `cargo fmt --all -- --check`; `cargo clippy -p ndic-bench-cli --all-targets`; `cargo test -p ndic-bench-cli` | clean | clean; clean; 4 passed | pass |
| `git merge-tree --write-tree origin/main HEAD` | no conflict | merges cleanly with b3874b5 | pass |
| Throwaway repository with a bare `origin`, a new commit on a branch, then `fabro validate` / `graph` / `preflight` | (a check: should push nothing) | **each pushed the branch**; `--version` and `server status` did not; a detached head was left alone; uncommitted files were not pushed | finding, documented |
| `npm run check` and `check-docs-toc.py` after the warning was added to `fidfab.md` | clean | exit 0, no new warning; OK, 38 pages | pass |
| `fabro validate --no-upgrade-check ~/src/fidfab/.fabro/workflows/small/workflow.toml` | Validation: OK, offline | Validation: OK (82 nodes, 134 edges; two "ignored by the standalone runner" warnings) | pass |

### Errors
| Error | Resolution |
|-------|------------|
| `fabro validate` pushed the branch to GitHub (three times; see task_plan.md, Errors Encountered) | Cause found and reproduced; nothing further pushed; documented; the remote left for the human |

### Not Checked
- The false-alarm rate and the duration of the five-round comparison on a GitHub runner:
  measured only on this workstation. The pull request's own `Bench` job is the first data
  point; its Rust code is unchanged and the script is in its path list, so it is an A/A.
- `fidfab/scripts/fabro-version.sh install` on a runner (the `fabro-workflows` job).
- The `regressed` route of the benchmark stage under Fabro: it calls an agent. The script's
  `regressed` label and the report were checked outside Fabro.
- A whole `small`, `medium`, `large` or `verify` run in the new environment. The four
  graphs validate and the stage was run on its own; a full run creates a pull request.
- `cargo clippy --workspace --all-targets` and the workspace's tests: no file under
  `crates/` or `bindings/` changed, and only the bench driver's crate was linted and tested.
- The image's `--cpu` target; only this host's `nvidia` target was built.
