#!/usr/bin/env bash
# bench-ab.sh — benchmark the base and this checkout in turn on this machine, and compare.
#
#   scripts/bench-ab.sh [BASE]              # BASE defaults to origin/main
#   scripts/bench-ab.sh --force             # also when no benchmarked path changed
#   scripts/bench-ab.sh --filter lift/      # only the Rust workloads matching "lift/"
#   scripts/bench-ab.sh --format markdown   # any format `ndic-bench compare` takes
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
# The report goes to stdout and everything else to stderr. Exit status, as `ndic-bench`
# has it: 0 clean (or nothing to compare), 1 a regression, anything else a run that broke.
#
# The Python lanes need `zarr>=3.1`, `numpy` and `numcodecs` importable by `python3`. Each
# side's own package is built into a directory of its own; nothing is installed into the
# environment. With --filter the Python lanes are skipped.
#
# --fabro: the base comes from .fidfab/run.env, the report goes to
# .fidfab/reviews/benchmark.md and the last line of output is the label the workflow
# graph routes on. The exit status is then always 0: a regression is an outcome the graph
# expects, and a failed node would end the run.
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
while [[ $# -gt 0 ]]; do
  case "$1" in
    --force) force=true; shift ;;
    --changed) only_changed=true; shift ;;
    --fabro) fabro=true; shift ;;
    --filter) filter="${2:?--filter needs a value}"; shift 2 ;;
    --format) format="${2:?--format needs a value}"; shift 2 ;;
    -h|--help) awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "$0"; exit 0 ;;
    -*) echo "bench-ab: unknown option $1 (see --help)" >&2; exit 2 ;;
    *) base_rev="$1"; shift ;;
  esac
done

if $fabro; then
  # A fork starts without .fidfab/; fidfab-state brings back what its checkpoint had.
  [[ -f .fidfab/run.env ]] || fidfab-state restore >&2 || true
  # shellcheck disable=SC1091
  [[ -f .fidfab/run.env ]] && . .fidfab/run.env
  mkdir -p .fidfab/reviews
  args=("${base_rev:-${FIDFAB_MERGE_BASE:-origin/${FIDFAB_BASE_BRANCH:-main}}}" --format markdown)
  $force && args+=(--force)
  [[ -n "$filter" ]] && args+=(--filter "$filter")
  status=0
  # Run as a process of its own: called in a condition, a function would lose `set -e`.
  "$0" "${args[@]}" > .fidfab/reviews/benchmark.md 2> >(tee .fidfab/reviews/benchmark.log >&2) || status=$?
  case "$status" in
    0) label=ok ;;
    1) label=regressed ;;
    *) label=regressed
       printf '\nThe benchmarks could not run (exit %s). The log is `.fidfab/reviews/benchmark.log`.\n' \
         "$status" >> .fidfab/reviews/benchmark.md ;;
  esac
  cat .fidfab/reviews/benchmark.md >&2
  echo "{\"preferred_next_label\":\"$label\"}"
  exit 0
fi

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
if ! $force && ! changed; then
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
trap cleanup EXIT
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
  # ndic-bench writes to target/benchmarks/<git hash>/ under its working directory.
  (cd "$out/cwd" && "$3/release/ndic-bench" run --quiet ${filter:+--filter "$filter"}) > /dev/null
  cp -R "$out"/cwd/target/benchmarks/*/. "$out"/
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
PY

case "$format" in
  ascii|markdown)
    echo "Base \`${base:0:7}\` against \`$(git rev-parse --short HEAD)\`, $ROUNDS rounds on this machine. Each row is the round in which the checkout did best against the base: a row regresses only when it was slower in every round."
    echo ;;
esac
status=0
"$head_target/release/ndic-bench" compare "$tmp/picked/base" "$tmp/picked/head" \
  --gate both --fail-on-regression --format "$format" || status=$?
exit "$status"
