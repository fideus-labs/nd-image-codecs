---
title: Benchmarking
description: 'nd-image-codecs uses a driver-plus-registry benchmarking model: a driver CLI wraps a registry of workloads, writes per-benchmark JSON records, and gates a change by measuring it and main in turn on one machine.'
---

# Benchmarking

nd-image-codecs uses a driver-plus-registry benchmarking model: a driver CLI wraps a registry
of benchmark workloads, writes per-benchmark JSON records, and gates a change by measuring
it and `main` in turn on one machine. Full design:
[`bench/docs/architecture.md`](https://github.com/fideus-labs/nd-image-codecs/blob/main/bench/docs/architecture.md); day-to-day usage:
[`bench/README.md`](https://github.com/fideus-labs/nd-image-codecs/blob/main/bench/README.md).

## The pieces

- **`bench/rs/ndic-bench-core`** — the shared layer: `BenchEntry` (an
  `inventory`-registered benchmark descriptor), `BenchConfig` (one point of the
  codec-configuration matrix), `BenchRecord` (the JSON record schema, including
  `bytes_in`/`bytes_out` for ratio tracking), `Baseline` load/save, the
  `diff` comparer, and the regression threshold constants.
- **`bench/rs/ndic-bench-cli`** — the `ndic-bench` driver: `run`, `compare`,
  `list`; `--filter`, `--config`, `--format ascii|json|both|markdown|csv`,
  `--baseline`, `--fail-on-regression`, `--gate time|ratio|both`, `--quiet`.
- **`bench/py/`** — Python-side lanes that exercise codecs through
  `zarr-python` (`run_nd_delta.py` for the nd-delta family;
  `run_nd_lift.py` for the `transpose → nd_lift → bytes → blosc`
  validation series on the correlated z-stack fixture; shared machinery in
  `lanes.py`) plus the deterministic synthetic-fixture generators
  (`synthetic.py`). They emit the same `BenchRecord` JSON into the same
  records tree, so `ndic-bench compare` gates them like any Rust workload.
- **`bench/benchmarks.toml`** — the declarative suite manifest: which benchmarks run in
  which CI contexts, per-config sample counts, fixture sizes.
- **`scripts/bench-ab.sh`** — the comparison with `main`: both sides built and
  measured in alternating rounds on this machine, then handed to `ndic-bench compare`
  (see [Comparing a change with `main`](#comparing-a-change-with-main)).
- **`bench/baselines/<name>/`** — a committed reference snapshot (e.g. `main/`) with a
  `manifest.json` recording machine, toolchain, and git hash. It gates nothing.
- **`bench/viewer/`** — a static-site viewer for record JSON (compare runs, plot
  history), served from `target/benchmarks/site/`.

## The configuration matrix

Every workload is swept across the **codec-configuration** matrix:

| Label | Family | SIMD | Wavelet | Lift levels |
| --- | --- | --- | --- | --- |
| `blosc-zstd` | baseline | (blosc) | — | — |
| `nd-delta-zstd` | nd-delta | (blosc) | — | — |
| `nd-delta-lz4` | nd-delta | (blosc) | — | — |
| `nd-lift-delta-zstd` | nd-lift | (blosc) | — | delta (t, z) |
| `nd-lift-53-zstd` | nd-lift | (blosc) | 5/3 | 2 (t, z) |
| `scalar-53-ht` | nd-lift-ht | off | 5/3 | 0 |
| `simd-53-ht` | nd-lift-ht | on | 5/3 | 0 |
| `simd-97-ht` | nd-lift-ht | on | 9/7 | 0 |
| `simd-53-lift-z2` | nd-lift-ht | on | 5/3 | 2 (z) |
| `zfp-rate8` | nd-zfp | on | — | — |
| `zfp-reversible` | nd-zfp | on | — | — |

The `blosc-zstd` lane is the standing comparison bar: a stock
`bytes → blosc(zstd)` pipeline on the same fixtures, so every ratio in the table
is read against what a user gets today without this project.

:::{note} Reference lanes are specified, not yet wired up
`bench/benchmarks.toml` declares three lanes that would shell out to external
implementations — OpenJPH's `ojph_compress`/`ojph_expand`, the C ZFP library via
`zfp-sys`, and Python `imagecodecs` — to ground speed and ratio claims against
the C/C++ state of the art. All three carry `enabled = false`, no driver code
reads them, and no baseline records exist for them, so **no published number
here is a comparison against a C/C++ implementation.**

What *is* verified today is correctness rather than speed, in the test suite
rather than the bench suite: `imagecodecs` interop runs in the `python` CI job
(`test_imagecodecs_interop.py`, `test_nd_zfp_roundtrip.py`), and OpenJPH
round-trip interop runs from `crates/ndic-codestream/tests/openjph_interop.rs`
when a local OpenJPH build is present — it skips otherwise, including in CI.
:::

The nd-lift-ht lanes are told apart by the `lift_ht/*` workloads:
the composed `nd_lift → htj2k` chunk path over a correlated z-stack
(`chunk_encode`/`chunk_decode`, ratio + throughput) and the byte-range plan
economy (`thumbnail_bytes`: bytes a 16-px thumbnail plan fetches, as a
fraction of the chunk). The committed dev-box baselines record the
**z-decorrelation gain**: ratio 0.2933 undecorrelated
(`simd-53-ht`) vs **0.2549** with two z-lifting levels (`simd-53-lift-z2`)
on the correlated fixture — ~13 % smaller chunks — with the blosc-backed
analog on the Python correlated fixture at 0.4007 (`nd-lift-delta-zstd`,
the nd-delta-style differencing) vs 0.3766 (`nd-lift-53-zstd`). Thumbnail
plans fetch 2.1–2.4 % of the chunk in ≤ 3 ranges.

The nd-zfp lanes run the `zfp/*` workloads over a correlated float
volume: `chunk_encode`/`chunk_decode` (ratio + throughput; `zfp-rate8`
pins the fixed-rate 0.25 ratio by construction, `zfp-reversible` the
lossless ratio) and `brick_bytes` — the fixed-rate random-access economy:
the timed region decodes one `4³` brick at its computed offset and
`bytes_out` is that brick's byte span, ~0.05 % of the chunk. The
zarr-python analog (`bench/py/run_nd_zfp.py`) runs `transpose → nd_zfp`
against a stock `bytes → blosc(zstd)` float baseline on the same fixture.

## Records & baselines

Each `(benchmark, config)` run writes one JSON `BenchRecord` to
`target/benchmarks/<git-hash>/<config>/<module>__<name>.json` (gitignored):
median/min/max plus raw per-sample nanoseconds, and — for codec workloads —
`bytes_in`/`bytes_out` so ratio is tracked alongside throughput.

`bench/baselines/main/` is a committed copy of one such tree. It is a reference
snapshot: its ratios are deterministic and are the ones this page quotes, and its
timings describe the machine named in its manifest and no other. No gate reads it.
Refreshing it is a reviewed pull request of its own:

```bash
python3 bench/py/run_nd_delta.py
python3 bench/py/run_nd_lift.py
python3 bench/py/run_nd_zfp.py
cargo run -p ndic-bench-cli --release -- run
cp -r target/benchmarks/<hash>/* bench/baselines/main/   # + update manifest.json
```

(comparing-a-change-with-main)=
## Comparing a change with `main`

A timing can only be compared with one taken on the same machine under the same load.
Records from a GitHub runner, diffed against the snapshot above, read 15 to 47 % slower
on nearly every row with every ratio unchanged: the difference was the machine. So the
gate measures its own base, every time:

```bash
scripts/bench-ab.sh                    # the merge base with origin/main, against this checkout
scripts/bench-ab.sh --filter htj2k/    # only the Rust workloads matching a substring
scripts/bench-ab.sh --force            # also when no benchmarked path changed
```

It needs `zarr>=3.1`, `numpy` and `numcodecs` importable by `python3` for the Python
lanes (skipped with `--filter`), and installs nothing into that environment.

What it does:

1. Takes the **merge base** of the base branch and `HEAD`. For a pull request's merge
   commit that is the tip of `main`; for a topic branch it is the commit of `main` the
   branch forked from, so what landed on `main` since is not counted as the branch's
   doing.
2. Stops when no benchmarked path differs from it (the crates, `bench/rs`, `bench/py`,
   the Python binding, the cargo configuration and manifests, the toolchain pin, and the
   script itself). The list is in the script and nowhere else.
3. Checks the base out into a worktree outside the checkout and builds both sides, each
   into its own target dir, each side's Python package into a directory of its own.
4. Measures the two sides in **five rounds**: a fresh process per side per round, and the
   order of the pair swapped from round to round.
5. For each benchmark, hands `ndic-bench compare --gate both --fail-on-regression` the
   pair of records from the round in which the checkout did best against the base.

So **a row regresses only when it was slower in every round**, and the times a row shows
are those of its best round: its change is the least the checkout lost, or the most it
gained. Exit codes are `ndic-bench`'s: `0` clean or nothing to compare, `1` a regression,
anything else a run that broke.

(why-rounds)=
### Why rounds

The same machine is necessary and not sufficient. Two runs of one binary, minutes apart
on an idle workstation, differ by more than the gate's 10 % on some rows: where the
process's memory and threads land is drawn again at every start. The σ envelope cannot
see this, since it is taken from the samples of a single process. Measured on identical
code, 20 runs of the suite:

- the medians of a row's 20 runs spread by 3.9 % for the median row, by 22 % or more for
  one row in ten, and by 60 % for the worst (`nd_lift/decode_tczyx_corr_16mib`, which
  runs at one of two speeds);
- compared one run against one, **four comparisons in five flag some row**;
- pooling several runs per side, or taking each side's best, still flags some row in one
  comparison in six at five runs a side;
- pairing the runs into rounds and flagging a row only when every round has it slower
  flags some row in **1 comparison in 30 at three rounds, 1 in 200 at five**, 1 in 2000 at
  seven (2000 random pairings each).

The price is at the threshold. Of rows made 15 % slower, five rounds flag four in five;
of rows made 20 % slower, 86 %; a slowdown of just 10 % passes almost always. The gate
catches consistent slowdowns of about 15 % and up, and says nothing false about noise.

### Where it runs

- **On every pull request**: the `Bench` workflow
  ([`bench.yml`](https://github.com/fideus-labs/nd-image-codecs/blob/main/.github/workflows/bench.yml))
  runs the script in one job on one runner and posts the report as a sticky comment. A
  first job asks the script whether a benchmarked path changed (`--changed`) and skips the
  rest when none did.
- **In a Fabro workflow run**: the benchmark stage runs it in the sandbox before the
  reviews, and hands a regression to an agent ([fidfab](./fidfab.md)).
- **By hand**, before quoting any speed-up or slowdown.

## Tiers

Micro and meso lanes run on the committed synthetic fixtures and are what the comparison
above measures. The **macro** tier runs on the fetched Tier 3 domain volumes — real
OME-Zarr data where the decorrelation gain a generator can only approximate is the
actual measurement — and runs by hand:

```bash
scripts/fetch-bench-data.sh          # once; verifies the pinned SHA-256s
python3 bench/py/run_macro.py
```

The macro lanes skip cleanly when nothing is cached, so they never block a run. No
scheduled workflow runs them. See [Test data](./test-data.md) for what is pinned and why.

## Profiling

```bash
scripts/profile.sh --filter zfp/encode                 # perf report
scripts/profile.sh --filter htj2k --flamegraph         # SVG flamegraph
```

Both build the workspace's `profiling` profile — release codegen plus line
tables — so hot loops resolve to source lines rather than addresses, and both
want `kernel.perf_event_paranoid=1`. Allocation audits use the same binary
under `valgrind --tool=dhat` or `heaptrack`; no special build is needed.

## The regression gate

Two regression kinds, selected with `--gate time|ratio|both` (default `both`):

**Time** — a benchmark regresses when, versus the base record:

1. its median is ≥ **10 %** slower (`REGRESSION_PCT_THRESHOLD = 0.10`), **and**
2. the increase exceeds the base's noise envelope (σ of the base samples).

Both conditions must hold — this suppresses false alarms from noisy micro-benchmarks
while still catching real slowdowns. The σ envelope is that of one process, so the rule
means something only between records taken on the same machine in the same session, and
`scripts/bench-ab.sh` applies it to every round ([Why rounds](#why-rounds)).

**Ratio** — the compression ratio (`bytes_out / bytes_in`) worsened ≥ **2 %**
over the base (`RATIO_REGRESSION_PCT_THRESHOLD = 0.02`). Normalizing by
`bytes_in` keeps the gate meaningful when a fixture changes size, and
compressed sizes are deterministic, so this gate holds across machines and rounds.

The report's status column honors the selected gate: a threshold exceeded on
an **ungated** kind renders as `ok (time n/a: ungated)` plus a trailing note,
rather than `TIME-REGRESSED`, so a ratio-only comparison against records
from another machine (`compare bench/baselines/main --gate ratio`) cannot be
misread as a real slowdown. The JSON encoding keeps the raw per-kind booleans.

## Adding a benchmark

In the workload crate (e.g. `ndic-htj2k`), register an entry returning a
`BenchOutput` (per-sample nanoseconds, plus `bytes_in`/`bytes_out` for codec
workloads; a bare `Vec<u64>` converts via `.into()`):

```rust
inventory::submit! {
    ndic_bench_core::BenchEntry::new(
        "htj2k", "cleanup_encode_64x64",
        |cfg| bench_cleanup_encode(cfg),
    )
}
```

Guidelines:

- Benchmark the smallest meaningful unit (one pass over one code-block; one plane
  transform), plus one end-to-end encode/decode per crate.
- Fixture data comes from `bench`-generated synthetic planes and the shared corpus in
  [test data](./test-data.md) — never generate randomness inside the timed region.
- Any PR touching a hot path (block coder, transforms, packet assembly) must include or
  update a benchmark; reviewers hold the line.
- **A newly registered benchmark is ungated in the pull request that adds it.** The base
  has no record of it, so `compare` renders it `new` with status `ok`. From the next pull
  request on the base has it too, and it is compared like any other row.
