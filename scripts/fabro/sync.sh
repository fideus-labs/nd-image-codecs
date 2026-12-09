#!/usr/bin/env bash
# sync.sh — regenerate .fabro/workflows/ from the fidfab subtree and this repository's additions.
#
#   scripts/fabro/sync.sh                  # regenerate
#   scripts/fabro/sync.sh --remake-patch   # write workflows.patch from the tree as it is
#
# Each of the four workflows is fidfab's workflow.toml and workflow.fabro, its components as
# fidfab's own script vendors them, this repository's benchmark stage beside the graph, and
# workflows.patch on top: the environment and image in the four workflow.toml, the benchmark
# stage in the three graphs that produce code (`large` writes only Markdown).
#
# Nothing under .fabro/workflows/ is edited by hand: CI runs this and fails on a difference.
# After `git subtree pull --prefix fidfab https://github.com/fideus-labs/fidfab.git main --squash`
# run it again. A patch that no longer applies stops it with fidfab's copies in place, which
# is the point: make the edits in those copies again, then --remake-patch, then run it once
# more to see that it reproduces them.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
readonly WORKFLOWS=(small medium large verify)
readonly PATCH=scripts/fabro/workflows.patch

if [[ "${1:-}" == --remake-patch ]]; then
  for workflow in "${WORKFLOWS[@]}"; do
    for file in workflow.toml workflow.fabro; do
      path=".fabro/workflows/$workflow/$file"
      # diff exits 1 where the two differ, which is what a patch is made of.
      diff -u --label "a/$path" --label "b/$path" "fidfab/$path" "$path" || [[ $? -eq 1 ]]
    done
  done > "$PATCH"
  echo "wrote $PATCH"
  exit 0
fi

for workflow in "${WORKFLOWS[@]}"; do
  dir=".fabro/workflows/$workflow"
  mkdir -p "$dir"
  cp "fidfab/$dir/workflow.toml" "fidfab/$dir/workflow.fabro" "$dir/"
  fidfab/scripts/sync-components.sh "$dir" >/dev/null
  if [[ "$workflow" != large ]]; then
    cp scripts/fabro/benchmark.fabro scripts/fabro/benchmark-address.md "$dir/"
  fi
done
git apply "$PATCH"
echo "synced .fabro/workflows/ from fidfab/ ($(git log -1 --format=%h -- fidfab))"
