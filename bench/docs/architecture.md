# Benchmark Layer Architecture

> **Version:** 0.1
> **Status:** Draft

## Design

The layer separates **what to measure** (workloads registered where the code lives)
from **how to measure and judge** (the driver). The matrix axis — the dimension every
workload is swept across — is the **codec configuration**, not a compute backend.

```
src/workloads/* ── inventory::submit!(BenchEntry) ──┐   (link time)
                                                     ▼
ndic-bench-cli (driver)                 registry walk
  run: for entry × config → timings → BenchRecord JSON
  target/benchmarks/<git-hash>/<config>/<module>__<name>.json
  compare: records vs bench/baselines/<name>/ → report + exit code
```

### BenchEntry (registration)

Workloads live in the driver, one module per measured crate under
`bench/rs/ndic-bench-cli/src/workloads/`:

```rust
inventory::submit! {
    BenchEntry::new("htj2k", "cleanup_encode_64x64", |cfg| run_it(cfg))
}
```

A new entry in an existing module needs nothing else — the registry walk finds it at
link time, so there is **no** central list of benchmarks to edit. A new *file*, on the
other hand, needs its `mod` line in `workloads/mod.rs`: Rust does not discover files in
a directory, and without the declaration the module is never compiled and its
`inventory::submit!` entries never link.

They deliberately do *not* live in the codec crates: `ndic-bench-core` is
`publish = false`, and any published crate naming it — even behind an
off-by-default feature — fails `cargo publish`, because packaging rewrites
every `version`-carrying path dependency into a registry dependency and
resolves it against crates.io. The consequence is that workloads may only use
a crate's **public** API; anything needing internals belongs in that crate's
own harness.

### BenchConfig (the matrix)

Built-in configs: `blosc-zstd` (the plain-compressor comparison bar),
`nd-delta-zstd`, `nd-delta-lz4`, `scalar-53-ht`, `simd-53-ht`, `simd-97-ht`,
`simd-53-lift-z2`, `zfp-rate8`, `zfp-reversible` — the matrix is compiled into
`ndic-bench-cli`, not read from a file.

`bench/benchmarks.toml` records the intended mapping of configs and workload
tiers (micro/meso/macro) onto contexts (pr-gate / on-demand), plus
three `ref_lane` entries that would shell out to pinned external
implementations (`ref-openjph`, `ref-imagecodecs`, `ref-zfp`). **Nothing parses
this file yet**: the lanes are `enabled = false`, no `RefLane` type exists, and
`scripts/bench-ab.sh` drives `ndic-bench` directly rather than reading these
contexts. Treat it as a design record, not configuration.

### Python-side lanes (`bench/py/`)

The nd-delta family is composed entirely of existing Zarr codecs, so
its lanes (`run_nd_delta.py`) exercise the real consumer path — pipelines
authored by `nd_image_codecs.codec_series`, executed by `zarr-python` — on the
deterministic synthetic microscopy fixture (`synthetic.py`). They emit the
same `BenchRecord` schema into the same records tree, so `ndic-bench compare`
diffs and gates them exactly like Rust workloads.

### BenchRecord (the schema)

One JSON file per `(benchmark, config)`: name, config label, git hash, sample count,
median/min/max ns, and raw per-sample ns; codec workloads add
`bytes_in`/`bytes_out` so compression ratio is tracked alongside throughput.
Raw samples are kept so the comparer can
compute noise envelopes without re-running, and so the viewer can plot distributions.
A `psnr` field for rate–distortion gating is a planned extension.

### Baselines

`bench/baselines/<name>/` mirrors a records tree plus `manifest.json` (machine class,
toolchain, git hash, date). It is a reference snapshot for the deterministic ratios and
gates nothing: its timings belong to the machine that recorded them.

### Same-machine comparison (`scripts/bench-ab.sh`)

The gate's two sides are always measured together: the merge base with `main` in a
worktree, then the checkout, each built into its own target dir, over five rounds with a
fresh process per side per round and the order of the pair swapped from round to round.
For each benchmark the script hands `compare` the records of the round in which the
checkout did best against the base, so a row regresses only when it was slower in every
round. One round is not enough: separate runs of one binary differ by more than the 10 %
threshold on some rows, and the σ envelope, taken from the samples of one process, does
not see that.

### The gate

For each record pair (current, baseline), two regression kinds
(`--gate time|ratio|both`, default `both`):

```
time_regressed  = median_cur ≥ median_base × (1 + 0.10)
               && (median_cur − median_base) > σ(baseline raw samples)
ratio_regressed = (bytes_out_cur / bytes_in_cur) ≥ (bytes_out_base / bytes_in_base) × (1 + 0.02)
```

Both time conditions — the percentage catches real slowdowns, the σ envelope suppresses
noisy micro-benchmarks. The ratio gate is deterministic, so it holds across
machine classes; the time gate holds only between records of one machine and one
session, which is why the PR gate measures its own base. `--fail-on-regression` turns
any regressed pair into exit code 1; the PR gate posts the markdown report as a sticky
comment.

### Reports

`--format ascii|json|both|markdown|csv`; `--quiet`/`-v`. Markdown is used by CI
comments; csv feeds ad-hoc analysis; the viewer (static site generated into
`target/benchmarks/site/`) renders record histories and config/ref-lane overlays.

A comparison renders as a table with a row per benchmark in every format but
markdown. There it is the pull request's report (`report::pull_request`): the
verdict, a text chart of the changes in median time (`chart.rs`: a histogram,
with the outliers beyond Tukey's outer fences, and at least five percentage
points out, taken off its axis and named, at most five a side and the rest of a
longer tail folded into one line), a
table of only the rows that tripped the gate, and a few sentences on the rest.
A hundred rows that all say `ok` bury the one that does not.

## Workflows (`.github/workflows/`)

| Workflow | Trigger | What it does |
| --- | --- | --- |
| `bench.yml` | PR | `scripts/bench-ab.sh` on one runner: the base branch and the pull request in alternating rounds, `--gate both --fail-on-regression`, sticky comment. Skipped when no benchmarked path changed |

There is no scheduled run and no workflow that refreshes a baseline. The macro tier on
the Tier 3 volumes runs by hand.

## Invariants

- Timed regions never allocate fixtures or RNG state; setup happens outside.
- Records are append-only artifacts; nothing under `target/` is committed.
- A benchmark rename is a breaking change to baselines — do it with a baseline refresh
  in the same PR.
