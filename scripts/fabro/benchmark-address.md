# Verify and address the benchmark regressions

Review file: `.fidfab/reviews/benchmark.md`
Response file: `.fidfab/reviews/benchmark-response.md`

The review file is the report of `scripts/bench-ab.sh`: the merge base with the base
branch and this branch, benchmarked in this sandbox in five alternating rounds, a fresh
process per side per round. Its table lists the rows that did not pass and no others,
each in the round in which the branch did best against the base. Every row of that table
is a finding, with its status as the severity. Nothing else in the report is one:

- The chart shows how the median time changed of every benchmark the base also has (a new
  one has no change to draw, nor one whose base median is zero). A benchmark it names is
  an outlier, far from the rest in either direction. It is a finding only when it is drawn
  `█`, and then it is in the table too. An outlier drawn `▒` has no gated regression.
- The paragraph under the table sums up what passed. A benchmark it counts as new is one
  the base does not have, so nothing gates it.

Every row, passed or not, is in `.fidfab/reviews/benchmark.log`, should you need the
figures of one the report does not list.

How to answer a row of the table:

- `RATIO-REGRESSED` is deterministic: the branch compresses that fixture at least 2 % worse.
  Measuring again changes nothing; find the cause in the diff.
- `TIME-REGRESSED` is a measurement: the median was at least 10 % slower, and outside the
  base's spread, in every one of the five rounds. That is seldom noise, but measure the
  row again on both sides before you change code:
  `scripts/bench-ab.sh "$FIDFAB_MERGE_BASE" --filter <module>/<name>` runs only the Rust
  workloads that match, again in five rounds. Rows of the Python lanes (`nd_delta/`,
  `nd_lift/`, `nd_zfp/`) have no filter: run the script without one. A row that does not
  regress again is `not-an-issue`, with both reports as the evidence.
- A regression the task asks for or accepts (a slower path that is correct where the faster
  one was not) is `deferred`, with the reason. Do not make a row pass by changing the
  benchmark, the thresholds in `bench/rs/ndic-bench-core` or anything under
  `bench/baselines/`, and do not trade exactness for speed: the tests must still pass.
- If the review file says the benchmarks could not run, that is the one finding: read
  `.fidfab/reviews/benchmark.log`, fix what broke, and run
  `scripts/bench-ab.sh "$FIDFAB_MERGE_BASE"` until it reports.

The stage after this one benchmarks both sides again and replaces the review file, so
quote each row you answer in the response file.

{% include "components/prompts/partials/verify-and-address.md" %}

{% include "components/prompts/partials/workspace.md" %}
