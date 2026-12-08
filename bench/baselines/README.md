# Committed benchmark baselines

Each subdirectory (e.g. `main/`) mirrors a `target/benchmarks/<git-hash>/` records tree
and carries a `manifest.json`:

```json
{
  "name": "main",
  "git_hash": "<hash the records were captured at>",
  "machine": "<runner class, e.g. gha-ubuntu-24.04-8core>",
  "toolchain": "rustc 1.85.0",
  "captured": "YYYY-MM-DD"
}
```

These records gate nothing. A change is compared with `main` on one machine, by
`scripts/bench-ab.sh` (CI's `Bench` job, the Fabro benchmark stage), because a timing from
another machine or another day is not comparable: against this very directory, records from
a GitHub runner read as 15 to 47 % slower on nearly every row with every ratio unchanged.

What is here is a reference snapshot:

- The **ratios** are deterministic and are what the documentation quotes;
  `ndic-bench compare bench/baselines/main --gate ratio` diffs a run against them.
- The **timings** describe the machine in the manifest and nothing else.
- Refresh it by hand, in a pull request of its own, when the quoted ratios should move:
  run the suite, copy `target/benchmarks/<hash>/` over the directory, and update
  `manifest.json`.
