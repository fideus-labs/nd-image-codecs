# Task Plan: A readable pull request benchmark post

## Goal

The benchmark comment on a pull request shows how the time changes are distributed in a
chart, names the outliers, lists in a table only the rows that did not pass, and sums up
what passed in a sentence or two, in place of one table row per benchmark.

## Next Step

Nothing is left in this stage. On the pull request, read the first `Bench` comment once:
it is the first time GitHub renders the chart (findings.md, "Not verified").

## Current Phase

Phase 5

## Design

The post is `scripts/bench-ab.sh --format markdown`, which is the output of
`ndic-bench compare --format markdown` behind one sentence of the script's own. So the
change is in `bench/rs/ndic-bench-cli`, and `.github/workflows/bench.yml` is not touched
(a Fabro run cannot push a change to it).

`--format markdown` of a comparison becomes a report, top to bottom:

1. A heading with the verdict: `### Benchmarks: ✅ no regression` or
   `### Benchmarks: ❌ 2 of 131 regressed`.
2. A text chart in a `text` fence: a histogram of the change in median time, one line per
   bin, faster at the top. Rows that did not pass are drawn solid (`█`), the rest shaded
   (`▒`). Outliers are taken off the histogram's axis and listed one per line with their
   exact change and their name, at most five a side, the rest of a side on one line.
3. A table of the rows that did not pass, with the columns the old table had. Absent when
   everything passed.
4. A short paragraph on what passed: how many, the median and spread of their time
   change, whether any compression ratio moved, how many benchmarks are new.

An outlier is a row whose change lies more than three interquartile ranges outside the
quartiles of all the changes (Tukey's outer fences), and more than five percentage points
outside them. The inner fences (1.5) named 14 and 21 of 131 rows in the two real reports
at hand, which is not a highlight. The floor came from the second review pass: with no
floor, a pack of mostly identical changes has an interquartile range of zero, and every
change of a timer tick was named.

A text chart, not an image or a Mermaid block: a comment cannot carry an uploaded image
without a host for it, and the same text reads in a terminal and in the review file an
agent is given. findings.md has the alternatives.

`ascii`, `csv`, `json` and `both` keep every row: they are what a person reads locally
before quoting a number, and what a script parses. With `--format markdown` the script also
writes the every-row table to stderr, which is the `Bench` job's log and
`.fidfab/reviews/benchmark.log` (added after the first real run: see Decisions Made).

## Acceptance Criteria

- [x] `ndic-bench compare --format markdown` (and so `scripts/bench-ab.sh --format
  markdown`, the pull request comment and `.fidfab/reviews/benchmark.md`) renders a chart of
  the distribution of the time changes. **Met:** `chart::render` under
  `report::pull_request`; seen in three real five-round runs of the script here (72 rows
  each, exit 0), in a `--fabro` run, and rendered from the figures of PRs 43 and 44.
- [x] Outliers are highlighted: taken out of the histogram, named, with their change.
  **Met:** tests `outliers_leave_the_histogram_and_are_named` and
  `a_long_tail_of_outliers_is_folded_into_one_line`; PR 44's figures name 9 of 131.
- [x] Only the rows that did not pass appear in a table, with the values the old table
  gave them. **Met:** tests `only_rows_that_did_not_pass_are_tabulated` and
  `a_ratio_regression_fails_wherever_its_time_lies`.
- [x] What passed is a short summary, not rows. **Met:** `passed_summary`; tests
  `a_clean_run_has_a_verdict_a_chart_and_a_summary_but_no_table` and
  `the_summary_counts_ratio_moves_and_new_benchmarks`.
- [x] The gate is unchanged: same thresholds, same exit codes, same `--gate` semantics;
  `ascii`, `csv`, `json`, `both` render as before. **Met:** nothing under
  `ndic-bench-core` and nothing in `gate_exit` changed; exit 0 on the clean runs and 1 on
  a record tree with regressions put in; the tests of the other formats pass as they were
  and `the_other_formats_still_carry_every_row` pins it.
- [x] The Fabro benchmark prompt reads the new report correctly, and `.fabro/workflows/`
  is what `scripts/fabro/sync.sh` generates. **Met:** prompt rewritten; a second sync
  leaves the tree as it is and the three copies are byte-identical to the source.
- [x] `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, the
  workspace's tests, and the docs checks (`npm run check`, toc, links) pass. **Met**, with
  one condition of the sandbox: the strict docs build needs `HOST=127.0.0.1` here
  (findings.md). `scripts/ci/check-usage-docs.py`, which this change does not concern,
  is 6 of 7 here for want of a built TypeScript package.
- [x] The documentation says what the post now contains. **Met:**
  `docs/development/benchmarking.md` ("The report"), `docs/development/commands.md`,
  `bench/README.md`, `bench/docs/architecture.md`. `docs/development/fidfab.md`, named
  in the first draft of this criterion, needed nothing: it says where the report is, not
  what is in it.

## Phases

### Phase 1: Discovery

- [x] Trace the post from the workflow to the code that renders it
- [x] Read two real posts and measure what an outlier rule would name in them
- [x] Record findings
- **Status:** complete

### Phase 2: The chart and the report

- [x] `chart.rs`: quartiles, outer fences, bins, rendering, with tests
- [x] `report.rs`: the markdown report of a comparison, with tests
- [x] `main.rs`: module, `--format markdown` help text
- **Status:** complete

### Phase 3: The script and the Fabro prompt

- [x] `scripts/bench-ab.sh`: the sentence about rounds follows the report and fits it; the
  every-row table goes to stderr with `--format markdown`
- [x] `scripts/fabro/benchmark-address.md`, then `scripts/fabro/sync.sh`
- **Status:** complete

### Phase 4: Documentation

- [x] `docs/development/benchmarking.md`, `docs/development/commands.md`, `bench/README.md`,
  `bench/docs/architecture.md` (`docs/development/fidfab.md` needed nothing)
- **Status:** complete

### Phase 5: Verification

- [x] fmt, clippy, tests
- [x] The report rendered from a real five-round run of `scripts/bench-ab.sh`
- [x] The report rendered from the figures of a real 131-row post
- [x] Docs checks
- **Status:** complete

## Decisions Made

| Decision | Rationale |
|----------|-----------|
| Change what `--format markdown` renders for a comparison, no new format or flag | `bench.yml` passes `--format markdown` and a Fabro run cannot change that file; markdown is documented as the format of CI comments and nothing else reads it |
| Text chart in a `text` fence | The only chart a comment renders natively is Mermaid, whose `xychart` has no per-bar label or colour and cannot be rendered here to check; text is the same in the comment, the terminal and the agent's review file |
| Horizontal bars, one line per bin | Stacked block characters leave gaps between lines in a comment's line height; a bar along one line does not, and it leaves room for the count and a name |
| Outliers off the axis, by name | One row at -46.6 % (real, PR 44) would otherwise set the scale and flatten the other 130 into two bins |
| Outer fences (3 × IQR), at most five named a side | Measured on two real posts: 9 and 2 rows, against 14 and 21 for the inner fences |
| The fences reach at least 5 percentage points (half the time threshold) | At an interquartile range of zero (quantized sub-microsecond timings, a quiet machine) the outer fences named every 1 % tick; with the floor the two posts name 8 and 2 rows |
| `ascii`/`csv`/`json`/`both` unchanged | A person quoting a speed-up needs the row; a script needs the columns |
| The script's sentence moves below the report | The verdict is what a reader of the comment wants first |
| No full table in a collapsed `<details>` | The request is for the values of what did not pass only |
| Every row to stderr with `--format markdown` | The first real run showed two clusters and the report could not say which benchmarks were in which; the job's log keeps them at no cost to the post, and `bench.yml` stays as it is |
| In markdown, a run that ends before its report prints `⚠️ could not run` from the `EXIT` trap | A side that did not build, a crashed lane or a failed `cp` left stdout, and so the comment, empty; the sticky comment then kept the last push's report, `✅ no regression` as like as not. The trap sees every way out, where a branch after `compare` saw only its failure |
| Ratio moves counted exactly, to two decimals, "under 0.01 %" below that | Sizes are deterministic, so any move is real; one decimal printed a real move as 0.0 % |
| Show the round each benchmark did best in, as before | Showing the median round would centre the chart on zero for identical code, but it changes what a failing row's figures mean; left to the maintainers (findings.md) |
| A cancelled or timed-out `Bench` job says `could not run` from a step of the workflow, not from the script: **a person applies [`bench-yml.patch`](./bench-yml.patch)** (`git apply docs/plans/2026-12-09-pr-bench-vis/bench-yml.patch`) | The runner signals only the step's shell (`kill(_proc.Id, …)` in `actions/runner`'s `ProcessInvoker`), so the script never sees a cancel and is killed with the job, its report empty; signal traps in the script cannot help. An `if: always()` step that fills an empty or missing `bench-report.md` covers that and a failed setup step. That notice gives a cancelled run something to post, and nothing cancels an older push's run, so the patch also posts only from a run whose commit is still the pull request's head (`gh api …/pulls/N --jq .head.sha`; when that cannot be read the run posts, as before). A Fabro run cannot push `.github/workflows/`, so the change and its docs sentence are a patch |

## Errors Encountered

| Error | Attempt | Resolution |
|-------|---------|------------|
| This plan's first draft had every box ticked and every phase complete before any code existed | 1 | Reset to the real state at once; boxes ticked only after the check they name |
| Two chart tests failed | 1 | My expectations were wrong about edge padding (`" 0 … +1 %"`); the code was as designed, the expectations were fixed |
| clippy `format_push_string` on the legend line | 1 | Build the lines in a `Vec` and join |
| A scratch script to put regressions into a record tree named files that do not exist, three times | 3 | Stopped guessing: listed the tree and asserted every path before editing |
| `npm run check`: `ECONNREFUSED 127.0.0.1:3000` | 2 | `NODE_OPTIONS=--dns-result-order=ipv6first` did nothing; `HOST=127.0.0.1` binds the theme server where mystmd looks |
| `pkill -f "node ./server.js"` killed the shell running it | 1 | The pattern matched its own command line; killed by pid instead |
| `scripts/ci/check-usage-docs.py` overwrote workspace artifacts in the shared target dir; `ndic-cli --features zarr` stopped building | 1 | `cargo clean --profile dev -p` of the seven workspace crates, rebuilt, clippy and all tests green again; the check now runs with a target dir of its own |
