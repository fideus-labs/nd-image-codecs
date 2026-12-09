# Progress Log

## Session: 2026-12-09

### Phase 1: Discovery

- Read `.github/workflows/bench.yml`, `scripts/bench-ab.sh`,
  `bench/rs/ndic-bench-cli/src/{main,report}.rs`, `DiffRow` and `diff` in
  `ndic-bench-core`, `scripts/fabro/{benchmark-address.md,sync.sh}`, and the benchmark
  pages (`docs/development/benchmarking.md`, `bench/README.md`, `bench/docs/architecture.md`).
- Fetched the `Bench` comments of PRs 43 and 44 and computed quartiles, fences and a
  histogram of their `change` column (findings.md).
- Wrote `task_plan.md`. The first version of it had every box ticked and every phase
  complete before any code existed; corrected at once to the real state.

### Phase 2: The chart and the report

- `bench/rs/ndic-bench-cli/src/chart.rs` (new): `Quartiles`, outer fences, bins, bars,
  `render`. `report.rs`: `pull_request`, `passed_summary`, `diff_cells`; `diffs` renders the
  report for `Format::Markdown` and the table for the others, as before. `main.rs`: the
  module and the help text of `--format markdown`.
- Tests: 10 in `chart.rs`, 6 new and 1 rewritten in `report.rs`
  (`markdown_diffs_carry_the_note_json_stays_raw`: under `--gate ratio` a row over the time
  threshold passed, so it is summed up now and the old assertion on its table cell moved
  to the ascii format).
- Errors on the way: two test expectations of mine were wrong about how bin edges are
  padded (`" 0 … +1 %"`, `"-8 …  -6 %"`), the code was right; clippy's
  `format_push_string` on the chart's legend line, fixed by building lines and joining.
- Rendered from the figures of PRs 44 and 43 (record trees rebuilt from the posted
  tables, in `/tmp`): PR 44 names 9 outliers and bins the other 122 in 9 lines; PR 43
  names 2 and shows its second mode at -9 … -8 %.

### Phase 3: The script and the Fabro prompt

- `scripts/bench-ab.sh`: the sentence about the commits and the rounds follows the
  report; with `--format markdown` the every-row table goes to stderr.
- `scripts/fabro/benchmark-address.md` rewritten for the new report, then
  `scripts/fabro/sync.sh`: the three generated copies changed and nothing else.

### Phase 4: Documentation

- `docs/development/benchmarking.md` (new section "The report", with a chart),
  `docs/development/commands.md`, `bench/README.md`, `bench/docs/architecture.md`.
  `docs/development/fidfab.md` needed nothing: it says where the report is, not what is
  in it.

### Phase 5: Verification

| Check | Result |
| --- | --- |
| `cargo fmt --all --check` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo test --workspace --features ndic-zarr/zarrs,ndic-lift/serde` | 241 passed, 0 failed, 35 suites; `ndic-bench-cli` 20 of 20 |
| `cargo doc --workspace --no-deps` | exit 0; no warning under `bench/rs` (also with `--document-private-items`) |
| `scripts/bench-ab.sh "$FIDFAB_MERGE_BASE" --filter htj2k/ --format markdown`, three times | exit 0, 72 rows, report and every-row log table as designed; the last run is of the final code |
| `scripts/bench-ab.sh "$FIDFAB_MERGE_BASE" --filter lift/` (default format) | exit 0, every row, the sentence under the table |
| `scripts/bench-ab.sh --fabro --filter lift/` | `{"preferred_next_label":"ok"}`, report in `.fidfab/reviews/benchmark.md`, every row in `benchmark.log`; both files removed afterwards so that the stage's own run is not mistaken for this one |
| `ndic-bench compare` on record trees rebuilt from PRs 43 and 44, and with regressions put in | reports as expected; exit 1 with `--fail-on-regression` when a row regressed |
| The chart in `docs/development/benchmarking.md` | byte-identical to the tool's output for the same records |
| `scripts/fabro/sync.sh` twice | the second run changes nothing |
| `scripts/ci/check-docs-toc.py`, `scripts/ci/check-docs-links.py` | OK; no dead links |
| `cd docs && HOST=127.0.0.1 npm run check` | exit 0 (without `HOST` it cannot reach its own theme server in this sandbox) |
| `scripts/ci/check-usage-docs.py` (not concerned by this change) | 6 of 7: `typescript.md` needs `bindings/typescript/dist/`, not built here |

The timings of those runs are not measurements of this change, which touches no codec:
findings.md has what they showed about the sandbox instead.

Not committed: the workflow commits each stage.
