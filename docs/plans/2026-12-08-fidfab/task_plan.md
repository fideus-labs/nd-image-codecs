# Task Plan: Adopt fidfab in nd-image-codecs

## Goal
nd-image-codecs runs the fidfab `small`, `medium`, `large` and `verify` workflows from its own
checkout, in a sandbox image derived from the fidfab image, with a benchmark stage and a CI
job that both measure `main` and then the branch on one machine, replacing the three
baseline-based benchmark workflows.

## Next Step
The human decides about the remote. **The branch is already on GitHub**, at aabbc65, nine
commits of twelve: `fabro validate` pushed it as a side effect, three times, the first time
during planning (see Errors Encountered). The last three commits are local. Either push the
rest and open the pull request, or delete the remote branch
(`git push origin --delete fidfab`) until it is wanted there.

After a pull request exists, read two of its jobs: `Bench`, which is the first measurement
of the five-round rule on a GitHub runner, and `fabro-workflows`, whose download of the
pinned Fabro release has not run on a runner yet.

## Current Phase
Phase 9

## Decisions Settled (human, 2026-12-08)

1. **How fidfab comes in:** a squashed git subtree at `fidfab/`.
2. **Where plan records go:** fidfab's defaults stay, `docs/plans/` (and `docs/roadmap/` for
   `large`, the same kind of record, taken as covered by the same answer). The docs checks
   learn to ignore both directories; see "Plan records stay under `docs/`" below.
3. **The nightly macro grid and the baseline refresh:** removed with nothing in their place.
   `bench/baselines/main/` stays as an ungated reference snapshot; the macro tier on the
   Tier 3 volumes runs only by hand.
4. **Time gates the pull request:** yes, `--gate both --fail-on-regression`, once the A/A
   check in Phase 4 shows identical code does not trip it.

## Design

### One A/B script, used twice

`scripts/bench-ab.sh [BASE] [--force] [--filter S] [--format F] [--changed] [--fabro]`

(As built. The first design measured each side once; Phase 4 showed that flags identical
code, and it became rounds. See Decisions Made.)

1. `base = git merge-base BASE HEAD` (`BASE` defaults to `origin/main`). In CI `HEAD` is the
   pull request's merge commit, so this is the tip of `main`; in a Fabro run it is the commit
   of `main` the branch forked from.
2. `--changed` answers whether anything under `crates`, `bench/rs`, `bench/py`,
   `bindings/python`, `.cargo`, `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml` or the
   script itself differs between `base` and the working tree (exit 0 or 1). Without
   `--force` the script ends there when nothing does. This list exists nowhere else.
3. `git worktree add --detach` of the base in a temporary directory **outside** the
   checkout (removed on exit), and one target dir per side, the base's at
   `<target>/bench-ab-base`.
4. Each side is built once: `pip install --no-deps --target` of its Python package into a
   directory of its own, and `cargo build --release -p ndic-bench-cli`.
5. **Five rounds.** In each, both sides run their suite (the `bench/py/run_nd_*.py` lanes
   with `--samples 10`, then `ndic-bench run`), a fresh process each time; the order of the
   pair is swapped from round to round. `--filter S` runs only the Rust workloads matching `S`.
6. For each benchmark the pair of records from the round in which the checkout did best
   against the base goes to `ndic-bench compare --gate both --fail-on-regression`: a row
   regresses only when it was slower in every round. Exit code as `ndic-bench` has it: 0
   clean, 1 regression, anything else a run that broke.
7. `--fabro`: `BASE` comes from `.fidfab/run.env` (`FIDFAB_MERGE_BASE`), the report goes to
   `.fidfab/reviews/benchmark.md`, the exit code is always 0 and the last line is
   `{"preferred_next_label":"ok"}` or `"regressed"` (regressed also when it could not run).

No Rust changes: `ndic-bench compare` already diffs two record directories.

### The benchmark stage (`small`, `medium`, `verify`)

A local component beside each graph, as upstream's `review-loop.fabro` is (anything put in
`components/` is deleted by the next sync):

```dot
digraph Benchmark {
  start [shape=Mdiamond, label="Start"]
  exit  [shape=Msquare,  label="Exit"]
  bench   [label="Benchmark main, then the branch", script="scripts/bench-ab.sh --fabro",
           timeout="90m", output_schema="routing"]
  address [label="Verify & address regressions (Claude opus)", class="claude opus verify",
           backend="acp", acp.command="fidfab-claude-acp --model opus --effort medium",
           prompt="@benchmark-address.md"]
  rebench [label="Benchmark again", script="scripts/bench-ab.sh --fabro", timeout="90m"]
  done    [shape=diamond, label="Benchmarked"]
  start -> bench
  bench -> address [label="regressed"]
  bench -> done    [label="ok"]
  address -> rebench -> done -> exit
}
```

In each graph: `coverage -> simplify -> benchmark -> review_loop -> security -> …`. After
`simplify`, the stage most likely to reshape hot code; before the review loop, so the fix for
a regression is reviewed. The prompt has the agent re-measure a flagged row on both sides
before changing code, then fix it or record why it stands, in
`.fidfab/reviews/benchmark-response.md`, which upstream's pull request stage already posts.
`large` writes only Markdown and gets no stage.

### Plan records stay under `docs/`

`plans_dir` keeps upstream's value in all four `workflow.toml` (`docs/plans`, `docs/roadmap`),
so a run writes `task_plan.md`, `findings.md`, `progress.md` or a roadmap's `README.md`,
`research.md` and `NN-<slug>.md` into this repository's MyST project root. They are records,
not site pages: no frontmatter, no toc entry. Two scripts walk `docs/**/*.md` and both learn
to skip the two top-level directories (top-level only, so a page under a later
`docs/<section>/roadmap/` is still held to the toc):

- `scripts/ci/check-docs-toc.py` (`pages_on_disk`): else every run's pull request fails the
  `docs` job.
- `scripts/ci/check-docs-links.py` (`collect_urls`): else the monthly `docs-link-check.yml`
  fails on a dead URL in an old `findings.md` or `research.md`.

`AGENTS.md` exempts the two directories from the toc and page-format rules. mystmd builds
from the explicit toc, so the strict build should not read them; Phase 7 proves it with a
record that carries a broken link, and adds a project `exclude` to `docs/myst.yml` only if
the build does read it.

### CI: `.github/workflows/bench.yml` replaces three workflows

Two jobs on `pull_request`. `scope` asks the script whether a benchmarked path changed
(`--changed`); `bench` needs it and is skipped when none did, so a docs-only pull request
gets no toolchain, no cache and no comment, and the path list is still kept once. `bench`
(`ubuntu-24.04`, `timeout-minutes: 60`): checkout with `fetch-depth: 0`, the Rust toolchain
and cache, Python 3.12 with `zarr>=3.1 numpy numcodecs`, then
`scripts/bench-ab.sh "origin/$BASE_REF" --format markdown | tee bench-report.md` and the
sticky comment the old gate posted. `BASE_REF` reaches the shell through `env`.

### Image: `fidfab:nd-image-codecs`

- `docker/Dockerfile`: `FROM ${BASE_IMAGE}`; a Python 3.12 venv on `PATH` with the bench and
  binding-test dependencies CI installs; a clone of this repository at `/opt/fidfab/repo`;
  the toolchain `rust-toolchain.toml` pins (1.98.0, `clippy`, `rustfmt`, `wasm32-wasip2`);
  `fidfab-warm-cache`, then what it leaves cold here: the `--release` build of
  `ndic-bench-cli`, the wheel, and `npm ci` in `docs/` and `bindings/typescript/`.
- `docker/build.sh [--nvidia|--cpu]`: builds the base from the subtree as
  `fidfab:nd-image-codecs-base` (`FIDFAB_IMAGE=… fidfab/docker/build.sh "$@"`, so the
  workstation's `fidfab:latest` is left alone), builds the image above on it, and registers
  the Fabro environment `nd-image-codecs` the way fidfab's `setup.sh environment` registers
  `fidfab`.
- Runs: `fabro run <small|medium|large|verify> --environment nd-image-codecs --goal "…"`.

## Phases

### Phase 1: Requirements & Discovery
- [x] Read fidfab: README, AGENTS.md, docs/setup.md, docs/workflows.md, the four graphs,
      `workflow.toml`, components, prompts, `docker/`, `scripts/`
- [x] Read this repository's benchmark CI, bench harness, Python lanes, docs checks, toolchain
- [x] Record findings, decisions and risks in findings.md
- **Status:** complete

### Phase 2: Plan approval
- [x] Write this plan
- [x] Human settles the four open decisions (2026-12-08); plan revised to match
- [x] Human gives the go-ahead to implement ("start", 2026-12-08)
- **Status:** complete

### Phase 3: Bring fidfab in and generate the four workflows
- [x] `git subtree add --prefix fidfab https://github.com/fideus-labs/fidfab.git main --squash`
      (split af64e5c; commits 4900046 and 3c163fc)
- [x] `.fabro/project.toml` (name and description of this project)
- [x] `scripts/fabro/sync.sh`: for each of `small medium large verify`, copy upstream's
      `workflow.{toml,fabro}`, run `fidfab/scripts/sync-components.sh` on the directory, copy
      the local benchmark component beside the graph (not `large`); then
      `git apply scripts/fabro/workflows.patch`. `--remake-patch` writes the patch from the
      tree as it is, against fidfab's copies
- [x] `scripts/fabro/workflows.patch` (seven files): in the four `workflow.toml`, the
      environment id and image and the example command in the header (`plans_dir` is left as
      upstream has it); in three `workflow.fabro`, the `benchmark` import and its edge
- [x] `scripts/ci/check-docs-toc.py` and `scripts/ci/check-docs-links.py` skip the top-level
      `docs/plans/` and `docs/roadmap/`
- [x] Check: with throwaway records under `docs/plans/probe/` and `docs/roadmap/probe/` the
      toc check passes and the link check collects none of their URLs; with a throwaway
      `docs/development/probe.md` and `docs/development/roadmap/x.md` the toc check still
      fails; all removed
- [x] `.gitignore`: `.fidfab/`
- [x] Check: the sync run twice reproduces the hand-edited tree; `--remake-patch` reproduces
      the patch; `fidfab/scripts/sync-components.sh --check .fabro/workflows/*/` passes;
      `fabro validate` says OK for all four
- **Status:** complete

### Phase 4: The A/B script and the benchmark stage
- [x] `scripts/bench-ab.sh`
- [x] `scripts/fabro/benchmark.fabro` and `scripts/fabro/benchmark-address.md`; the prompt
      includes upstream's `verify-and-address` and `workspace` partials by their path from
      the workflow directory (`components/prompts/partials/…`)
- [x] `fabro validate --no-upgrade-check` on the four `workflow.toml`: `Validation: OK`;
      it fails on a missing prompt file and on a missing include, tried on copies
- [x] A/A with one pass per side: **3 of 132 rows flagged on identical code** (82 s). The
      decision rule applied: rounds
- [x] Sized from 20 separate runs of the suite on identical code: one round flags some row
      in 80 % of pairings; pooling or best-of-five per side still in 15 to 33 %; paired
      rounds with every round required, 3.2 % at three rounds, **0.5 % at five**, 0.05 % at
      seven. Five rounds chosen
- [x] A/A with the script as rewritten: exit 0, 0 of 132 rows flagged, 254 s
- [x] A/B smoke: `lift/forward` made to do its work twice, `--filter lift/forward` without
      `--force`: exit 1, both rows `TIME-REGRESSED` (+77 %, +209 %); as `--fabro`, label
      `regressed` and exit 0; reverted, label `ok`; a base that does not exist, exit 2 and,
      as `--fabro`, `regressed` with the reason in the report
- [x] The Python lanes run from a `--target` directory on `PYTHONPATH` with the package
      absent from the environment (module, native extension, `zarr.codecs` entry points)
- **Status:** complete

### Phase 5: CI
- [x] Deleted `.github/workflows/bench-pr-gate.yml`, `bench-nightly.yml`,
      `bench-baseline-refresh.yml` and the stray `baseline-diff.md` at the root
- [x] `.github/workflows/bench.yml`: `scope` and `bench` jobs
- [x] `ci.yml`: job `fabro-workflows`: `scripts/fabro/sync.sh`, then `git status --porcelain
      -- .fabro` must be empty (a file the sync adds is untracked, which `git diff` misses);
      `fidfab/scripts/fabro-version.sh install`; `fabro validate` on the four workflows
- [x] actionlint 1.7.12 (the release and checksum CI pins), with shellcheck 0.11 for the
      `run:` blocks: clean. `shellcheck -S warning` on the three new scripts: clean
- **Status:** complete

### Phase 6: Sandbox image and Fabro environment
- [x] `docker/Dockerfile` and `docker/build.sh`
- [x] Built: the base entirely from Docker's cache (same Dockerfile and arguments as the
      workstation's `fidfab:latest`), the image on top in 157 s; 25.4 GB against the base's
      17.8 GB. In it: rustc and cargo 1.98.0 with `wasm32-wasip2`, `clippy`, `rustfmt`;
      Python 3.12.16 with zarr 3.4.2 and the native extension; `main` baked at b3874b5
- [x] The server's catalog has `nd-image-codecs` with `fidfab:nd-image-codecs`; the server
      was restarted by the script (no sandbox was running)
- [x] The benchmark stage in the image, on this branch (cloned from a bundle, bootstrapped
      with `FIDFAB_BASE_BRANCH=main`): exit 0 in 285 s, label `ok`, 0 of 132 rows flagged,
      work tree clean afterwards. The base side built in 23 s, its dependencies from sccache
- **Status:** complete

### Phase 7: Documentation and conventions
- [x] New page `docs/development/fidfab.md` and its `docs/myst.yml` toc entry
- [x] `AGENTS.md`: the "Context to load on demand" row; timings are compared with
      `scripts/bench-ab.sh` only; `fidfab/` and `.fabro/workflows/` are not edited by hand;
      a Fabro run leaves `.github/workflows/` alone; `docs/plans/` and `docs/roadmap/` are
      exempt from the page rules
- [x] Rewritten: `docs/development/benchmarking.md`, `docs/development/commands.md`,
      `docs/development/index.md`, `bench/README.md`, `bench/baselines/README.md`,
      `bench/docs/architecture.md`, the `[contexts.*]` tables of `bench/benchmarks.toml`,
      `scripts/README.md`, the `.gitignore` comment, and in `README.md` the badge, the tree
      and the gate command
- [x] Found by `git grep` afterwards and corrected: `docs/development/rust-198/index.md`
      (a note that the gate was replaced; its two links to the removed refresh workflow
      now point at the last commit that had it), `docs/development/test-data.md`,
      `bench/viewer/README.md`, two docstrings in `bench/py/`, one comment in
      `bench/rs/ndic-bench-cli/src/report.rs`
- [x] `python3 scripts/ci/check-docs-toc.py`: OK, 38 pages. `npm run check`: exit 0, also
      with a record under `docs/plans/probe/` holding broken links, an unresolved reference
      and an unknown directive: mystmd does not read what the toc does not list, so no
      `exclude` was added. Two in-page links in `benchmarking.md` warned until their
      headings got explicit labels, as the other pages have
- **Status:** complete

### Phase 8: End-to-end verification
- [x] A probe run under the Fabro server in the `nd-image-codecs` environment: a throwaway
      graph importing the real `bootstrap` and `benchmark` components, clone and run branch
      disabled, no secrets. The sandbox was a container of `fidfab:nd-image-codecs`;
      bootstrap cloned from the image; a stage saw rustc 1.98.0 and Python 3.12.16;
      `benchmark.bench` ran `scripts/bench-ab.sh --fabro` and its label `ok` led to
      `benchmark.done`, with `address` and `rebench` not run; the run succeeded. **The
      script was a stub**: the baked clone is `main`, which has no `scripts/bench-ab.sh`
      until this merges. The real script in the real image is the last item of Phase 6.
      The probe run and its container were removed
- [x] `git grep` for the removed workflows and `baseline-diff`: only `CHANGELOG.md` history
      and the dated Rust 1.98 report
- [x] On the committed tree: the sync leaves `.fabro/` clean; fidfab's `--check` passes;
      `fabro validate` OK for all four; `check-package-versions.py` and the 100 tests of
      `scripts/tests` pass; `cargo fmt --check`, `cargo clippy -p ndic-bench-cli
      --all-targets` and that crate's tests pass; no file under `crates/` or `bindings/`
      changed; the branch merges with today's `origin/main` (b3874b5) without conflict
- [ ] The `regressed` route under Fabro (it needs an agent, so credentials and a real
      regression): not run. The label and the edge are the same mechanism as `ok`
- [x] Found while checking the remote before delivery: `fabro validate`, `fabro graph` and
      `fabro preflight` push the current branch to `origin` when its head is not there
      (reproduced against a bare remote in a throwaway repository). Documented in
      `docs/development/fidfab.md` and `AGENTS.md`
- **Status:** complete

### Phase 9: Delivery
- [x] `task_plan.md`, `findings.md`, `progress.md` moved to `docs/plans/2026-12-08-fidfab/`
      (the slug fidfab's bootstrap derives for this branch)
- [x] Commits by concern, Conventional Commits: the subtree (two, by `git subtree`),
      `bench:` the script, `ci(bench):` the workflow change, `ci:` the docs checks,
      `chore:` the workflows, `ci:` their check, `build:` the image, `docs:` twice, and this
      record
- [ ] Push and open the pull request when the human says so. Not as planned: nine of the
      commits are on the remote already, pushed by `fabro validate`. No pull request exists,
      and no workflow ran (CI triggers on pull requests and on `main` only)
- **Status:** in_progress

## Not Built

- A scheduled or manual full-grid run with the macro tier, and any baseline refresh.
- Building the image in CI, a dev container, GPU handling beyond passing `--nvidia`/`--cpu` on.
- A rebase onto today's `main` (one commit ahead, the logo): the branch merges cleanly as it is, and a rebase would have to carry the subtree's two commits.
- Upstream's structural tests (pipeline order, effort levels) against these graphs; here the
  sync check and `fabro validate` hold them.
- Rounds inside `ndic-bench compare` (it would let the table show the median change while every round gates); the script picks one round per row instead.
- Any change to what the Rust bench harness does (one comment in its reporter was corrected).

## Decisions Made
| Decision | Rationale |
|----------|-----------|
| Squashed subtree at `fidfab/` (human, 2026-12-08) | Upstream's documented path; one commit pins workflows, image helpers and the Fabro release |
| `.fabro/workflows/` is generated by `scripts/fabro/sync.sh` plus one patch | Local edits survive an upstream pull, and a patch that stops applying fails loudly |
| Plan records stay in `docs/plans/` and `docs/roadmap/`; the toc check and the link check skip both (human, 2026-12-08) | fidfab's defaults and its `workflow.toml` text stay as upstream has them; the records are not site pages |
| One script for CI and Fabro; baseline is the merge base | "Works the same" by construction; measures the change, not what landed on `main` since |
| Base then branch, each side builds then measures; time gates the pull request with `--gate both` (human, 2026-12-08), after the A/A check | The order asked for; same machine makes the timing gate valid |
| Stage between `simplify` and `review_loop`; regression routes, never fails | A fix is reviewed; `on_failure="exit"` would otherwise end the run |
| Skip when no benchmarked path changed; list only in the script | No A/B of identical trees, no second list to drift |
| Image `fidfab:nd-image-codecs` on `fidfab:nd-image-codecs-base`, environment `nd-image-codecs` | Derived, and never overwrites the workstation's `fidfab:latest` |
| No nightly grid, no baseline refresh; `bench/baselines/main/` kept ungated; `baseline-diff.md` deleted (human, 2026-12-08) | Still read by `rust198-remeasure.sh` and the docs; the file is a stray artifact |
| The base worktree is made outside the checkout (`mktemp`), not under `target/` | cargo reads every `.cargo/config.toml` above its working directory, and this repository's sets `rustflags`: under the checkout the base would be built with the branch's flags joined to its own |
| Each side has its own target dir, the base's at `<target>/bench-ab-base` | The Python extension is a cdylib with no hash in its file name: in one target dir the two sides overwrite it, and a second run, where neither is rebuilt, packages whichever was built last. Nested, a cache of the one target dir holds both |
| Five alternating rounds, a fresh process per side per round; a row regresses only when it was slower in every round (the script picks, per benchmark, the round where the checkout did best) | Measured: two runs of one binary differ by up to 60 % on some rows, and the gate's sigma is one process's. One round flags identical code in 4 comparisons of 5, five paired rounds in 1 of 200. Costs the slowdowns near the threshold: 79 % of rows made 15 % slower are caught |
| Each side's Python package goes into its own `--target` directory, on `PYTHONPATH` for that side's lanes | Nothing is installed into the caller's environment, and no reinstall between rounds |
| The bench binary runs with a scratch working directory per round | Its records then land outside the checkout's `target/benchmarks/`, which the script neither reads nor clears |
| CI asks the script (`--changed`) in a first job instead of a `paths:` filter | One list of benchmarked paths, and a pull request that touched none gets no benchmark job and no comment |
| Not adopted: pinning the bench process to one core | It roughly halves the spread of the Rust rows (p90 14 % to 7 %), but the every-round rule already holds without it and it would change what the threaded Python lanes measure |
| This adoption lands by hand, not through a Fabro run | A run's token cannot push `.github/workflows/` changes |

## Errors Encountered
| Error | Resolution |
|-------|------------|
| `git subtree add` leaves a directory named like this branch: `git bundle create … fidfab main` fails with "ambiguous argument 'fidfab': both revision and filename" | Name the ref in full: `refs/heads/fidfab` |
| The first A/A flagged 3 of 132 rows on identical code | Not an error of the run: the design was wrong. Rounds (Phase 4) |
| `npm run check` warned about two in-page links in `benchmarking.md` ("implicit heading reference") | Explicit `(label)=` above each heading, as the other pages have |
| **The branch was pushed to GitHub three times without anyone meaning to**: 16:45 at 86ed778 (during planning, before the go-ahead), 17:05 at 3c163fc, 17:37 at aabbc65 (the reflog of `refs/remotes/origin/fidfab`, "update by push"). Each followed a `fabro validate` run from this checkout | Found by reading the remote before delivery. Cause reproduced in a throwaway repository with a bare remote: `fabro validate`, `graph` and `preflight` push the branch when its head is not on `origin`, silently; a detached head is left alone; uncommitted work is not pushed. Nothing was pushed after it was found, and `fabro validate` was not run in the checkout again. The repository is public; the pushed commits hold no secret and nothing personal beyond the commit author. Documented; worth adding to fidfab's own list of Fabro constraints upstream |
| The background task that gathered the noise runs reported exit 1 | Its last command was a `tail -2` on two files, which this `tail` rejects; the gathering itself ended with `rc=0` and all 30 runs were on disk |
