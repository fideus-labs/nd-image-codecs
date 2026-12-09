# Findings

## Where the post comes from

- `.github/workflows/bench.yml` runs `scripts/bench-ab.sh "origin/$BASE_REF" --format markdown`,
  tees it to `bench-report.md`, and a sticky comment (`header: bench-report`) posts that
  file. Nothing else shapes the comment.
- `scripts/bench-ab.sh` prints one sentence (base, head, rounds) and then the stdout of
  `ndic-bench compare <base> <head> --gate both --fail-on-regression --format <format>`.
  The comparison is rendered by the **head** binary, so a change to the report shows in the
  run that introduces it.
- `ndic-bench compare` renders with `report::diffs` in
  `bench/rs/ndic-bench-cli/src/report.rs`: one table row per `(config, benchmark)`.
- `scripts/bench-ab.sh --fabro` writes the same markdown to `.fidfab/reviews/benchmark.md`,
  which `scripts/fabro/benchmark-address.md` tells an agent how to read. That prompt is
  copied into `.fabro/workflows/{small,medium,verify}/` by `scripts/fabro/sync.sh`, and
  CI's `fabro-workflows` job fails when the copies differ.
- `bench/rs` and `scripts/bench-ab.sh` are both in the script's list of benchmarked paths,
  so this change makes the benchmark stage and the `Bench` job run in full.

## What the post looked like (PRs 43 and 44, read with `gh pr view --json comments`)

- 131 table rows each, about 13 kB, every status `ok`.
- Time change, PR 44: quartiles -1.95 / -1.1 / -0.35 %, range -46.6 … +6.0 %. One row at
  -46.6 % (`nd_lift/decode_tczyx_corr_16mib`, the row `docs/development/benchmarking.md`
  already names as running at one of two speeds), one at -13.5 %, the rest within ±9 %.
- Time change, PR 43: quartiles -3.55 / -2.3 / -1.35 %, range -16.4 … +0.6 %, with a second
  mode of about 19 rows at -7 … -10 %: the two `transform/dwt*` workloads, which run under
  every config.
- The centre sits below zero on identical code because each row is the best of five
  rounds. The report has to say so, or the chart reads as a speed-up.
- No ratio differed in either post; 30 rows have no ratio.

## Choosing the outlier rule (measured on those two posts)

| Rule | PR 44 | PR 43 |
| --- | --- | --- |
| Tukey inner fences, 1.5 × IQR | 14 rows | 21 rows |
| Tukey outer fences, 3 × IQR | 9 rows (5 faster, 4 slower) | 2 rows |

The outer fences are the rule. With the inner ones the "highlight" is a tenth of the
suite, and PR 43's second mode is better shown by the histogram than by 19 names.

## Why a text chart

- A comment renders an image only from a URL. A workflow artifact is not one, a branch to
  push images to needs write access a fork's pull request does not have, and a chart
  service would be sent the project's figures.
- Mermaid is the one chart GitHub draws from the comment's own text. `xychart-beta` has no
  per-bar colour, no annotation and no label on a mark, so it could show the histogram and
  neither the outliers nor the failures; and there is no Mermaid renderer in the sandbox
  to check the result with.
- A fenced `text` block renders the same in the comment, in a terminal and in the review
  file the Fabro agent reads, and a unit test can pin it byte for byte.
- Glyphs are kept to ones the usual monospace fonts carry (`█ ▒ │ …`), so the columns hold.
  Bars run along the line: stacked block characters show gaps at a comment's line height.

## What the first real runs showed (this sandbox, 2026-12-09)

`scripts/bench-ab.sh "$FIDFAB_MERGE_BASE" --filter htj2k/ --format markdown`, three times,
on a branch that changes no codec: 72 rows, exit 0, medians of the time change **-6.7 %**,
**-10.6 %** and **-2.1 %**, with a second cluster around -10 … -18 % every time. (During
the first run I was building and editing beside it; the other two had the sandbox to
themselves.) Per workload the changes ranged from about -1 % to -18 % across configs that
run the same code, so it is noise and not a speed-up: the sandbox is noisier than a GitHub
runner (medians -1.1 % and -2.3 % in PRs 43 and 44), and best-of-five turns noise into a
lean towards faster. None of these figures is a measurement of this change.

Two things followed from it:

- **The every-row table goes to stderr with `--format markdown`.** The chart showed two
  clusters and the report could not say which benchmarks were in which. stderr is the
  `Bench` job's log and `.fidfab/reviews/benchmark.log`, so nothing is lost and
  `bench.yml` needs no change. The script's closing sentence says where the table is.
- **The docs say the centre leans faster, with these figures**, and that a histogram that
  moved as a whole is not a speed-up.

A follow-up this suggests, not done here: `scripts/bench-ab.sh` already carries a
`shortcut:` note that `ndic-bench compare` could be taught rounds, to gate on every round
and *show* the median one. With the chart now the first thing a reader sees, that would
centre it on zero for identical code. It changes what the figures of a failing row mean
(today: the least the checkout lost), so it is a decision for the maintainers.

## Running the docs check in the sandbox

`cd docs && npm run check` fails here with `ECONNREFUSED 127.0.0.1:3000`: the book theme's
server binds `::1` and mystmd fetches from `127.0.0.1`. `HOST=127.0.0.1 npm run check`
passes. It has nothing to do with the pages. A failed build leaves `node ./server.js`
running; stop it by process id.

## `scripts/ci/check-usage-docs.py` broke the sandbox's build cache (repaired)

This change touches no usage page, crate or binding, so that check has nothing to say
about it. I ran it anyway, and it has a side effect here: it builds throwaway crates that
depend on the workspace crates by path with a lockfile of their own, and the sandbox sets
one `CARGO_TARGET_DIR` for every cargo call, so those builds overwrote the workspace's own
dev artifacts. `cargo build -p ndic-cli --features zarr` then failed with "multiple
different versions of crate `ndic_lift` / `serde_core` in the dependency graph".

Repaired with `cargo clean --profile dev -p ndic-core -p ndic-codestream -p ndic-lift
-p ndic-zfp -p ndic-zarr -p ndic-htj2k -p ndic-cli` (773 files of derived dev artifacts;
the release profile, which the benchmarks use, was never involved), after which that build,
clippy and the whole test suite pass again. Run the check with a `CARGO_TARGET_DIR` of its
own. Done so, it reports 6 of 7 pages green: `typescript.md` fails because
`bindings/typescript/dist/` is not built in the sandbox, which CI builds first.

## Not verified

- How GitHub's own fonts render the chart. It is plain text in a code fence, checked here
  in a terminal and in the built docs page; the first `Bench` comment on the pull request
  is the first rendering on GitHub.
- The full suite through the script (Python lanes included). The runs here used `--filter`,
  which skips them; the report is rendered from the same record schema either way, and
  the two 131-row renderings came from posted figures, not from a run in this sandbox.
  The benchmark stage of this workflow run is the first full run.
