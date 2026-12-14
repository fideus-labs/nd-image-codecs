# nd-image-codecs benchmarks

The benchmark layer for nd-image-codecs: a driver CLI over an `inventory`-registered set of
workloads, JSON records per run, and a regression gate that compares a change with `main`
on one machine.

## Layout

```
bench/
├── rs/
│   ├── ndic-bench-core/   # BenchEntry registry, BenchConfig, BenchRecord, baseline IO, gate
│   └── ndic-bench-cli/    # the `ndic-bench` driver (run / compare / list)
├── py/                        # Python-side lanes (nd-delta via zarr-python) + synthetic fixtures
├── baselines/                 # a committed reference snapshot (ratios); gates nothing
├── benchmarks.toml            # suite manifest: workloads × configs × CI contexts
├── viewer/                    # static-site record viewer (target/benchmarks/site/)
└── docs/architecture.md       # full design
```

## Quick start

```sh
python3 bench/py/run_nd_delta.py                       # the nd-delta lanes (needs zarr>=3)
python3 bench/py/run_nd_lift.py                        # the nd-lift lanes (needs zarr>=3.1)
cargo run -p ndic-bench-cli --release -- list
cargo run -p ndic-bench-cli --release -- run
cargo run -p ndic-bench-cli --release -- run --filter htj2k --config simd-53-ht --format markdown
scripts/bench-ab.sh                                    # main, then this checkout: the gate
```

Records land in `target/benchmarks/<git-hash>/<config>/<module>__<name>.json`
(gitignored). The Python lanes write the **same record schema** into the same
tree, so `ndic-bench compare` diffs and gates them identically.

## Comparing a change with `main`

A timing is comparable only with one taken on the same machine under the same
load, so the gate reads no stored baseline. `scripts/bench-ab.sh` checks the
merge base with `main` out into a worktree, builds both sides, measures them in
alternating rounds, and hands `ndic-bench compare` the two record trees. The
`Bench` workflow runs it on every pull request, on one runner, and the
benchmark stage of the Fabro workflows runs it in the sandbox. A row regresses
on time only when it was slower in every round; a worse compression ratio is
the same in every round and fails it whatever its time.

The default output is a table with every row. The pull request comment is
`--format markdown`: the verdict, a text chart of how the median times moved
with the outliers named, a table of only the rows that did not pass, and a
short summary of those that did. The table with every row then goes to stderr,
which is the job's log.

## The gate

Two regression kinds, selected with `--gate time|ratio|both` (default `both`):

- **time** — median ≥ 10 % over the base **and** beyond the base's σ noise
  envelope (`REGRESSION_PCT_THRESHOLD` in `ndic-bench-core`). Only meaningful
  against records taken on the same machine in the same session, which is what
  `scripts/bench-ab.sh` produces.
- **ratio** — compression ratio (`bytes_out / bytes_in`) ≥ 2 % worse than the
  base (`RATIO_REGRESSION_PCT_THRESHOLD`); normalizing by `bytes_in` keeps the
  gate meaningful across fixture-size changes. Deterministic.

Exit codes: `0` clean, `1` regression with `--fail-on-regression`, `2` benchmark
failure.

Full details: [docs/architecture.md](./docs/architecture.md) and
[docs/development/benchmarking.md](../docs/development/benchmarking.md).
