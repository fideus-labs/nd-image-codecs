#!/usr/bin/env bash
# bench-ab.sh — benchmark the base and this checkout in turn on this machine, and compare.
#
#   scripts/bench-ab.sh [BASE]              # BASE defaults to origin/main
#   scripts/bench-ab.sh --force             # also when no benchmarked path changed
#   scripts/bench-ab.sh --filter lift/      # only the Rust workloads matching "lift/"
#   scripts/bench-ab.sh --format markdown   # any format `ndic-bench compare` takes; markdown is
#                                           # the pull request's report (chart, failures, summary)
#   scripts/bench-ab.sh --changed           # exit 0 if a benchmarked path changed, 1 if none
#   scripts/bench-ab.sh --fabro             # as a stage of a Fabro run (see below)
#
# A timing is only comparable with one taken on the same machine under the same load, so
# nothing here reads a stored baseline. The base is the merge base of BASE and HEAD: the
# tip of main for a pull request's merge commit, the commit a topic branch forked from
# otherwise. It is checked out into a worktree and both sides are built.
#
# The same machine is not enough, though. Two runs of one binary differ by more than the
# gate's 10 % on some rows (the process, not the code: where its memory and its threads
# land), and one run cannot see that. So the two sides are measured in rounds, a fresh
# process per side per round, the order of the pair swapped from round to round. For each
# benchmark the report takes the round in which this checkout did best against the base:
# a row regresses only when it was slower in every round. The times shown are that
# round's, so a row's change is the least the checkout lost, or the most it gained.
#
# The report goes to stdout and everything else to stderr. With --format markdown the report
# is the short one a pull request is shown, the table with every row goes to stderr with
# the rest, and a run that breaks before its report says so on stdout. Exit status, as
# `ndic-bench` has it: 0 clean (or nothing to compare), 1 a regression, anything else a
# run that broke. A run that broke with 1 (a lane that crashed) exits 2.
#
# The Python lanes need `zarr>=3.1`, `numpy` and `numcodecs` importable by `python3`. Each
# side's own package is built into a directory of its own; nothing is installed into the
# environment. With --filter the Python lanes are skipped. A filter that only workloads
# this checkout adds match has nothing to gate; one that none of its workloads match is a
# run that broke.
#
# --fabro: the base comes from .fidfab/run.env, the report goes to
# .fidfab/reviews/benchmark.md and the rest to .fidfab/reviews/benchmark.log, which the
# report names, and the last line of output is the label the workflow graph routes on.
# The exit status is then always 0: a regression is an outcome the graph expects, and a
# failed node would end the run. What the figures of the pull request's change summary are
# drawn from goes to .fidfab/reviews/benchmark.json.
#
# BENCH_AB_RESULTS=<file> writes that JSON in any run (save_results below;
# scripts/fabro/benchmark-evidence.py draws it). A run that broke leaves no such file.
#
# shortcut: the report shows one round per row because `ndic-bench compare` takes one
# record per benchmark; teach it rounds (the median change to show, every round to gate)
# when the times in the table have to be the typical ones.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo"

# The paths whose change can move a benchmark. Nothing else lists them: CI asks this script
# (--changed) and the Fabro stage runs it, and both stop here.
readonly PATHS=(crates bench/rs bench/py bindings/python .cargo Cargo.toml Cargo.lock
  rust-toolchain.toml scripts/bench-ab.sh)
# Measured on identical code, 2000 random pairings of 20 runs of the suite: one round flags
# some row in 4 runs of 5, three rounds in 1 of 30, five in 1 of 200. The price is the
# slowdowns near the threshold: of rows made 15 % slower, five rounds catch 4 in 5
# (docs/development/benchmarking.md).
readonly ROUNDS=5
readonly PY_SAMPLES=10

base_rev="" force=false only_changed=false filter="" format=ascii fabro=false
# An option without its value is misuse, which exits 2: `${2:?}` would exit 1, the status
# of a regression (and, with --changed, of nothing changed).
needs_value() { [[ -n "${2:-}" ]] || { echo "bench-ab: $1 needs a value" >&2; exit 2; }; }
while [[ $# -gt 0 ]]; do
  case "$1" in
    --force) force=true; shift ;;
    --changed) only_changed=true; shift ;;
    --fabro) fabro=true; shift ;;
    --filter) needs_value "$@"; filter="$2"; shift 2 ;;
    --format) needs_value "$@"; format="$2"; shift 2 ;;
    -h|--help) awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "$0"; exit 0 ;;
    -*) echo "bench-ab: unknown option $1 (see --help)" >&2; exit 2 ;;
    *) base_rev="$1"; shift ;;
  esac
done

if $fabro; then
  # A fork starts without .fidfab/, and its stages run no hook that saves it. As the stage
  # starts, fidfab-state brings back what its checkpoint had and notes the checkpoint before
  # it, as fidfab's own helpers do. An image older than `stage` refuses it: then restore, as
  # before. All of it on stderr, since the last line of stdout is the label.
  fidfab-state stage >&2 || [[ -f .fidfab/run.env ]] || fidfab-state restore >&2 || true
  # shellcheck disable=SC1091
  [[ -f .fidfab/run.env ]] && . .fidfab/run.env
  mkdir -p .fidfab/reviews
  args=("${base_rev:-${FIDFAB_MERGE_BASE:-origin/${FIDFAB_BASE_BRANCH:-main}}}" --format markdown)
  $force && args+=(--force)
  [[ -n "$filter" ]] && args+=(--filter "$filter")
  status=0
  # The report names its log (run_log), which is this file here.
  log=.fidfab/reviews/benchmark.log
  results=.fidfab/reviews/benchmark.json
  # Run as a process of its own: called in a condition, a function would lose `set -e`.
  BENCH_AB_LOG="$log" BENCH_AB_RESULTS="$results" "$0" "${args[@]}" > .fidfab/reviews/benchmark.md 2> >(tee "$log" >&2) ||
    status=$?
  case "$status" in
    0) label=ok ;;
    1) label=regressed ;;
    # The run's own notice says so already; this is for one that died before it could.
    *) label=regressed
       [[ -s .fidfab/reviews/benchmark.md ]] ||
         printf 'The benchmarks could not run (exit %s). The log is `%s`.\n' \
           "$status" "$log" >> .fidfab/reviews/benchmark.md ;;
  esac
  cat .fidfab/reviews/benchmark.md >&2
  echo "{\"preferred_next_label\":\"$label\"}"
  exit 0
fi

# This run's log: the file the --fabro wrapper tees it to (BENCH_AB_LOG), or on GitHub
# Actions a link the pull request comment can carry.
run_log() {
  if [[ -n "${BENCH_AB_LOG:-}" ]]; then
    echo "\`$BENCH_AB_LOG\`"
  elif [[ -n "${GITHUB_RUN_ID:-}" && -n "${GITHUB_REPOSITORY:-}" ]]; then
    echo "the log of [the run that wrote this](${GITHUB_SERVER_URL:-https://github.com}/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID)"
  else
    echo "the log of the run that wrote this"
  fi
}

# In markdown, stdout is the pull request comment. A run that ends before its report (a
# base that is not fetched, a side that does not build, a lane that crashes, a comparison
# that fails) would leave it empty, and the sticky comment would keep the last push's
# report, which may well say `no regression`: this says the run could not, instead. It
# reads the status the run exits with, so it comes first in the trap, and sets the one the
# trap exits with: a run that broke with 1 (a lane that crashed, a `cp` or `mktemp` that
# failed) exits 2, since 1 says a regression. A run that is killed is not among those it
# covers: a GitHub runner cancels a step (a cancelled run, a job's timeout) by signalling
# the step's shell alone, so this script never sees it and runs on until the job kills it.
# Only the workflow can say so.
reported=false
broke() {
  exited=$?
  if ! $reported && ((exited)); then
    ((exited > 1)) || exited=2
    if [[ "$format" == markdown ]]; then
      # Best effort: under `set -e` a failed write would skip the cleanup and the status.
      printf '### Benchmarks: ⚠️ could not run\n\nThe run exited with status %s before it had a report. Its error is in %s.\n' \
        "$exited" "$(run_log)" || true
    fi
  fi
}
# Until the run has something to clean up, the notice alone; the trap below replaces this
# one. Not for --changed, whose status is an answer and whose stdout is no report.
$only_changed || trap 'broke; exit "$exited"' EXIT
# What an earlier run measured is not this one's.
$only_changed || rm -f "${BENCH_AB_RESULTS:-}"

base="$(git merge-base "${base_rev:-origin/main}" HEAD)" || {
  echo "bench-ab: no merge base of ${base_rev:-origin/main} and HEAD (is the base fetched?)" >&2
  exit 2
}

# Committed, uncommitted or untracked: anything under PATHS that the base does not have.
changed() {
  ! git diff --quiet "$base" -- "${PATHS[@]}" || [[ -n "$(git status --porcelain -- "${PATHS[@]}")" ]]
}
if $only_changed; then
  if changed; then exit 0; else exit 1; fi
fi

# save_results [<ndic-bench>]: to BENCH_AB_RESULTS, where it is set, the two commits, PATHS and
# the rows of `ndic-bench compare`, each with its change in median time in every round
# (`changes`). Without an argument: no rows, since nothing was compared. The report does not
# depend on it, so a failure is only said.
save_results() {
  [[ -n "${BENCH_AB_RESULTS:-}" ]] || return 0
  { [[ -z "${1:-}" ]] ||
      "$1" compare "$tmp/picked/base" "$tmp/picked/head" --gate both --format json > "$tmp/rows.json" 2>/dev/null; } &&
    python3 - "$BENCH_AB_RESULTS" "$base" "$(git rev-parse HEAD)" "${1:+$tmp}" "${PATHS[@]}" <<'RESULTS' ||
import json, pathlib, sys

out, base, head, tmp, *paths = sys.argv[1:]
rows, rounds, changes = [], [], {}
if tmp:
    rows = json.loads(pathlib.Path(tmp, "rows.json").read_text())
    rounds = sorted(pathlib.Path(tmp, "rounds").iterdir())
for rnd in rounds:
    for record in (rnd / "head").glob("*/*.json"):
        other = rnd / "base" / record.relative_to(rnd / "head")
        if other.exists():
            new, old = json.loads(record.read_text()), json.loads(other.read_text())
            if old["median_ns"]:
                change = new["median_ns"] / old["median_ns"] - 1
                changes.setdefault((new["config"], new["name"]), []).append(change)
for row in rows:
    row["changes"] = changes.get((row["config"], row["name"]), [])
result = {"base": base, "head": head, "paths": paths, "rounds": len(rounds), "rows": rows}
pathlib.Path(out).write_text(json.dumps(result))
RESULTS
    echo "bench-ab: could not write $BENCH_AB_RESULTS" >&2
}

if ! $force && ! changed; then
  save_results
  echo "No benchmarked path differs from \`${base:0:12}\`, so there is nothing to compare."
  exit 0
fi

# The base worktree lies outside this checkout: cargo also reads every .cargo/config.toml
# above its working directory, and the base must be built with its own alone.
tmp="$(mktemp -d "${TMPDIR:-/tmp}/bench-ab.XXXXXX")"
wt="$tmp/base"
cleanup() {
  git worktree remove --force "$wt" 2>/dev/null || true
  rm -rf "$tmp"
  git worktree prune
}

# scripts/tests/test_bench_ab.py runs run_log, broke, report and measure on their own.
trap 'broke; cleanup; exit "$exited"' EXIT
git worktree prune   # a run that was killed leaves its worktree registered
git worktree add --quiet --detach "$wt" "$base" >&2

# One target dir per side, the base's inside this one so that a cache of the one holds the
# other. Shared, the two would overwrite each other's cdylib (the Python extension has no
# hash in its file name) and a later run would package whichever was built last.
head_target="${CARGO_TARGET_DIR:-$repo/target}"
base_target="$head_target/bench-ab-base"

# build <side> <checkout> <target dir>
build() {
  echo "bench-ab: building $1 ($(git -C "$2" rev-parse --short HEAD))" >&2
  if [[ -z "$filter" ]]; then
    # The lanes import an installed package before the source tree, and the native codecs
    # exist only in a built one.
    CARGO_TARGET_DIR="$3" python3 -m pip install --quiet --no-deps --target "$tmp/site-$1" \
      "$2/bindings/python/nd-image-codecs" >&2
  fi
  (cd "$2" && CARGO_TARGET_DIR="$3" cargo build --release -p ndic-bench-cli) >&2
}

# measure <side> <checkout> <target dir> <round>: that side's suite, each part a process of
# its own, with the records under $tmp/rounds/<round>/<side>/<config>/. The tables the
# runs print are not the report.
measure() {
  local out="$tmp/rounds/$4/$1"
  echo "bench-ab: round $4 of $ROUNDS, $1" >&2
  mkdir -p "$out/cwd"
  if [[ -z "$filter" ]]; then
    for lane in "$2"/bench/py/run_nd_*.py; do
      PYTHONPATH="$tmp/site-$1${PYTHONPATH:+:$PYTHONPATH}" \
        python3 "$lane" --samples "$PY_SAMPLES" --out "$out" > /dev/null
    done
  fi
  # ndic-bench writes to target/benchmarks/<git hash>/ under its working directory, and
  # nothing when no workload matches the filter. The base may have none, the filter naming a
  # workload this checkout adds; the checkout must have some, or nothing was measured.
  (cd "$out/cwd" && "$3/release/ndic-bench" run --quiet ${filter:+--filter "$filter"}) > /dev/null
  if [[ -d "$out/cwd/target/benchmarks" ]]; then
    cp -R "$out"/cwd/target/benchmarks/*/. "$out"/
  elif [[ "$1" == head ]]; then
    echo "bench-ab: this checkout has no Rust benchmark${filter:+ matching \"$filter\"}" >&2
    exit 2
  fi
  rm -rf "$out/cwd"
}

build base "$wt" "$base_target"
build head "$repo" "$head_target"
for ((round = 1; round <= ROUNDS; round++)); do
  # Whatever the first of a pair leaves the second (heat, a warm cache), each side meets
  # it as often as the other.
  if ((round % 2)); then
    measure base "$wt" "$base_target" "$round"; measure head "$repo" "$head_target" "$round"
  else
    measure head "$repo" "$head_target" "$round"; measure base "$wt" "$base_target" "$round"
  fi
done

# For each benchmark, the pair of records of the round in which the checkout did best
# against the base. A benchmark the base does not have keeps its first round.
# scripts/tests/test_bench_ab.py runs this program on its own.
python3 - "$tmp/rounds" "$tmp/picked" <<'PY'
import json, pathlib, shutil, sys

rounds, picked = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
best = {}
for rnd in sorted(rounds.iterdir()):
    for head in (rnd / "head").glob("*/*.json"):
        key = head.relative_to(rnd / "head")
        base = rnd / "base" / key
        ratio = 0.0
        if base.exists():
            base_ns = json.loads(base.read_text())["median_ns"]
            ratio = json.loads(head.read_text())["median_ns"] / base_ns if base_ns else 0.0
        if key not in best or ratio < best[key][0]:
            best[key] = (ratio, base, head)
for key, (_, base, head) in best.items():
    for side, record in (("base", base), ("head", head)):
        if record.exists():
            (picked / side / key).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(record, picked / side / key)
# A base that has none of the checkout's benchmarks (every one renamed or new) is an
# empty base, not a missing one: the report says nothing was gated, not that it broke.
(picked / "base").mkdir(parents=True, exist_ok=True)
PY

# report <ndic-bench> <base records> <head records>: the comparison in $format, then how to
# read it, and the status of `ndic-bench compare`. A status other than 0 (clean) or 1
# (regressed) is a comparison that broke: it has printed no report, and `broke` says so.
report() {
  # The markdown report tabulates only what did not pass. Whoever wants to know which
  # benchmarks make up a bar of its chart finds every row in the log: the CI job's, or
  # .fidfab/reviews/benchmark.log in a Fabro run. It goes first, so that in a terminal the
  # report below prints in one piece, and without its `regressed:` lines, which the
  # report's own run prints: `>&2 2>/dev/null`, in that order.
  if [[ "$format" == markdown ]]; then
    "$1" compare "$2" "$3" --gate both --format ascii >&2 2>/dev/null || true
  fi
  local status=0
  "$1" compare "$2" "$3" --gate both --fail-on-regression --format "$format" || status=$?
  ((status <= 1)) || return "$status"
  reported=true
  # How to read the report, under it: a pull request comment should open with the
  # verdict. Only for the formats a person reads.
  if [[ "$format" == ascii || "$format" == markdown ]]; then
    local note
    note="Base \`${base:0:7}\` against \`$(git rev-parse --short HEAD)\`, $ROUNDS rounds on this machine. Each benchmark is shown in the round in which the checkout did best against the base: the changes lean faster for it, and a benchmark regresses on time only when it was slower in every round. Its compression ratio is the same in every round and gates on its own, whatever its time."
    if [[ "$format" == markdown ]]; then
      note+=" The table with a row for every benchmark is in $(run_log)."
    fi
    printf '\n%s\n' "$note"
  fi
  return "$status"
}

save_results "$head_target/release/ndic-bench"
# Its status is the script's: under `set -e` any but 0 ends the run with it.
report "$head_target/release/ndic-bench" "$tmp/picked/base" "$tmp/picked/head"
