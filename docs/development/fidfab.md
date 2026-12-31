---
title: Agentic Development with fidfab
short_title: fidfab
description: How nd-image-codecs runs the fidfab Fabro workflows — the sandbox image, the four workflows and their benchmark stage, and how the copy of fidfab in this repository is updated.
---

# Agentic Development with fidfab

[fidfab](https://github.com/fideus-labs/fidfab) is a set of [Fabro](https://fabro.sh)
workflows that turn a goal into a planned, verified and reviewed pull request, in a
Docker sandbox on your own workstation. This repository carries it as a git subtree at
[`fidfab/`](https://github.com/fideus-labs/nd-image-codecs/tree/main/fidfab) and adds two
things of its own: a sandbox image with this project's toolchain and warm caches, and a
benchmark stage that measures a change against `main` on the machine the run is on.

fidfab's own documentation describes the pipeline, the human gates and the pull request
steward: start with its
[README](https://github.com/fideus-labs/nd-image-codecs/blob/main/fidfab/README.md) and
[workflows page](https://github.com/fideus-labs/nd-image-codecs/blob/main/fidfab/docs/workflows.md).
This page covers only what differs here.

## The four workflows

| Workflow | Starts from | Leaves |
| --- | --- | --- |
| `small` | a one-shot goal | an implementation, verified, as a stewarded pull request |
| `medium` | a goal, then a plan you approve at a gate | the plan and its implementation, as a stewarded pull request |
| `large` | a goal, then a roadmap you approve at two gates | a roadmap of work items, each sized for `medium`, as a pull request |
| `verify` | an existing branch | that branch verified, as a stewarded pull request |

```bash
fabro run small  --environment nd-image-codecs --goal "Add a --threads flag to ndic compress"
fabro run medium --environment nd-image-codecs --goal-file task.md
fabro run large  --environment nd-image-codecs --goal "Roadmap for sharded HTJ2K chunks"
fabro run verify --environment nd-image-codecs --goal "Verify the current branch"
```

`--environment nd-image-codecs` is required on every run. Fabro ignores the environment a
workflow names for itself, and without the flag it runs in its default image, where the
first stage fails with `fidfab-bootstrap: command not found`.

`small`, `medium` and `verify` write their plan to `docs/plans/<slug>/` (`task_plan.md`,
`findings.md`, `progress.md`), and `large` writes its roadmap to `docs/roadmap/<slug>/`.
Both are committed with the work. They are records, not pages of this site: they carry no
frontmatter, have no entry in the table of contents, and `scripts/ci/check-docs-toc.py`
and `scripts/ci/check-docs-links.py` skip those two directories.

## Set up a workstation

1. Install Fabro, the LiteLLM proxy and the agent credentials as
   [fidfab's setup page](https://github.com/fideus-labs/nd-image-codecs/blob/main/fidfab/docs/setup.md)
   describes, with the scripts of the subtree, from the repository root:

   ```bash
   fidfab/scripts/litellm-proxy.sh init PROJECT_ID
   fidfab/scripts/litellm-proxy.sh start
   fidfab/scripts/setup.sh
   ```

2. Build this repository's sandbox image and register its environment:

   ```bash
   docker/build.sh
   ```

## The sandbox image

`docker/build.sh` does three things.

1. It builds fidfab's image from the subtree, tagged `fidfab:nd-image-codecs-base`. The
   tag is not `fidfab:latest`, which other repositories on the same workstation run in:
   the workflows under `.fabro/` and the helpers inside the image are then of one fidfab
   commit, and a build here never replaces an image another project depends on.
2. It builds
   [`docker/Dockerfile`](https://github.com/fideus-labs/nd-image-codecs/blob/main/docker/Dockerfile)
   on top, tagged `fidfab:nd-image-codecs`: the toolchain `rust-toolchain.toml` pins, a
   Python 3.12 environment with the binding's test dependencies, a clone of `main`, and
   the builds a run would otherwise start cold (the dev profile and the tests, the release
   build of the bench driver, the Python extension, the npm packages of this site and of
   the TypeScript binding).
3. It adds the environment `nd-image-codecs` to the Fabro server's catalog and restarts
   the server. When a fidfab sandbox is running it leaves the restart to you, since a
   restart interrupts the runs in progress.

`docker/build.sh --cpu` and `--nvidia` choose fidfab's two image targets; without either
the host's `nvidia-smi` decides. Build again after a `git subtree pull` of fidfab, after a
change to `rust-toolchain.toml`, and whenever `main` has moved far enough that a run
spends its first minutes compiling.

## The benchmark stage

fidfab has no notion of this project's benchmarks, so `small`, `medium` and `verify` get
one more stage here, between the ponytail review and the review loop:

```text
coverage → ponytail review → benchmark → review loop → security → … → pull request
```

It runs [`scripts/bench-ab.sh`](https://github.com/fideus-labs/nd-image-codecs/blob/main/scripts/bench-ab.sh),
the same script the `Bench` workflow runs on a pull request: the commit of `main` the
branch forked from and the branch itself are benchmarked in the sandbox in alternating
rounds, and a row regresses only when it was slower in every round.
[Benchmarking](./benchmarking.md) has how, and why nothing is compared with a stored
baseline.

- No benchmarked path changed, or no row regressed: the run goes on.
- A row regressed, or the benchmarks could not run: an agent measures the row again,
  fixes it or records why it stands, and the benchmarks run once more. The stage comes
  before the review loop so that such a fix is reviewed like any other change.

The report is `.fidfab/reviews/benchmark.md` and the record of what was done about it
`.fidfab/reviews/benchmark-response.md`; the pull request stage posts the latter with the
other review records. `large` writes only Markdown and has no such stage.

### The figures on the pull request

A run publishes a change summary as a
[pull request artifact](https://github.com/fideus-labs/nd-image-codecs/blob/main/fidfab/docs/pr-summary.md),
`change-summary`, in the pull request's **Artifacts** tab (each reader enables **Pull Request
Artifacts** under GitHub's **Feature preview** once). Here it includes what the benchmark
stage measured:

- **Every benchmark's change in median time**, a dot each, by workload family, with the time
  gate's threshold drawn in and what regressed marked.
- **Every round of the ten fastest and the ten slowest changes**, which shows whether a change
  held in all five rounds or came from one.
- The number compared and regressed, and the spread of the changes in time and compressed size.

[`.fidfab-evidence.toml`](https://github.com/fideus-labs/nd-image-codecs/blob/main/.fidfab-evidence.toml)
declares them and
[`scripts/fabro/benchmark-evidence.py`](https://github.com/fideus-labs/nd-image-codecs/blob/main/scripts/fabro/benchmark-evidence.py)
draws them from `.fidfab/reviews/benchmark.json`, which the benchmark stage leaves. They
measure nothing again, so where a later stage changed benchmarked code, the summary says that
the figures are of the code before it. A pull request without a benchmarked change has
zeros and no figure; benchmarks that broke are a failed row.

fidfab runs what a repository declares there only when a run approves it
(`-I summary_evidence=true`). `small`, `medium` and `verify` approve it by default here, since
they run the branch's own `scripts/bench-ab.sh` and tests anyway; `-I summary_evidence=false`
turns the figures off.

## What a run cannot change

A run pushes with a token that may not change files under `.github/workflows/`: GitHub
rejects the push, and Fabro pushes after every stage. A task that needs a workflow file
changed leaves it alone and hands the change over as a patch in its plan directory, for a
person to apply.

## `fabro validate` pushes

`fabro validate`, `fabro graph` and `fabro preflight` are not read-only. Run inside a
checkout, on a branch whose head `origin` does not have yet, each of them first pushes that
branch to `origin`, and says nothing about it (Fabro 0.423; committed work only, never the
uncommitted). So validate a branch once it is meant to be on GitHub, or from a detached
head, which they leave alone:

```bash
git switch --detach
for workflow in .fabro/workflows/*/workflow.toml; do fabro validate "$workflow"; done
git switch -
```

CI's checkout of a pull request is detached and holds no credentials.

## Updating fidfab

`.fabro/workflows/` is generated, never edited by hand:
[`scripts/fabro/sync.sh`](https://github.com/fideus-labs/nd-image-codecs/blob/main/scripts/fabro/sync.sh)
copies fidfab's four workflows, lets fidfab's own script vendor the components they
import, puts the benchmark stage beside each graph, and applies
`scripts/fabro/workflows.patch` (the environment in each `workflow.toml`, the stage and the
approval of its figures in three workflows).

```bash
git subtree pull --prefix fidfab https://github.com/fideus-labs/fidfab.git main --squash
scripts/fabro/sync.sh
for workflow in .fabro/workflows/*/workflow.toml; do fabro validate "$workflow"; done   # pushes the branch: see above
docker/build.sh
```

When fidfab has changed the lines the patch touches, `git apply` stops the sync with
fidfab's unpatched copies in place. Make the edits in those copies again, then:

```bash
scripts/fabro/sync.sh --remake-patch   # the patch, from the tree as it now is
scripts/fabro/sync.sh                  # and a clean run to see that it reproduces them
```

The `fabro-workflows` job of CI runs the sync and fails when `.fabro/` differs from what
it generates, then validates the four workflows with the Fabro release fidfab pins in
`fidfab/.github/fabro-version`.
