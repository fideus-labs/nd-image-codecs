#!/usr/bin/env bash
# test-fork-state.sh — host-side check of fidfab-state: after a stage, .fidfab/ is noted with
# the checkpoint and pushed; a fork, a fresh clone of the checkpoint on fabro/run/<its id>, gets
# it back through the first wrapper that finds .fidfab/run.env missing, past the fork's own
# checkpoints, which have no note. A local bare repository stands in for origin.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$PWD/docker/rootfs/usr/local/bin:$PATH" GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }
checkpoint() { git commit -q --allow-empty -m "fabro($1): $2 (success)" -m "Fabro-Run: $1"; }
fresh() { rm -rf .fidfab; : > .git/info/exclude; git checkout -q -B "fabro/run/$1" "$2"; }   # a fork's workspace
# The script= of every node that names .fidfab/ (a skipped review, the steward's feedback, the preflight's
# walls), unquoted: a fork may start at any of them.
mapfile -t fidfab_scripts < <(awk 'match($0, /script="([^"\\]|\\.)*"/) {
  s = substr($0, RSTART + 8, RLENGTH - 9); if (s ~ /\.fidfab\//) { gsub(/\\"/, "\"", s); print s } }' \
  components/*.fabro .fabro/workflows/*/workflow.fabro)
(( ${#fidfab_scripts[@]} >= 6 )) || fail "found only ${#fidfab_scripts[@]} script nodes that name .fidfab/"

git init -q --bare "$tmp/origin.git"
git clone -q "$tmp/origin.git" "$tmp/run" 2>/dev/null; cd "$tmp/run"
git commit -q --allow-empty -m "start"
git push -q origin HEAD:main
# A commit that is not a checkpoint, or a checkpoint before run.env exists, is not noted.
mkdir -p .fidfab/reviews
fidfab-state save || fail "save fails outside a checkpoint"
checkpoint 01RUN start
echo 'partial' > .fidfab/reviews/x.md
fidfab-state save
[[ -z "$(git ls-remote origin 'refs/notes/*')" ]] || fail "a note pushed outside a checkpoint or without run.env"
out="$(fidfab-state restore 2>&1)" && fail "restore succeeds outside fabro/run/<id>"
[[ -z "$out" ]] || fail "restore said something outside a run's sandbox: $out"

checkpoint 01RUN review
noted="$(git rev-parse HEAD)"
echo 'FIDFAB_BASE_BRANCH=main' > .fidfab/run.env && echo 'skipped' > .fidfab/reviews/codex-review.md
fidfab-state save
git push -q origin HEAD:fabro/run/01RUN

# The fork: a fresh workspace at the checkpoint. fidfab-diff, like every wrapper that reads
# run.env, restores .fidfab/ first.
git clone -q "$tmp/origin.git" "$tmp/fork" 2>/dev/null; cd "$tmp/fork"
fresh 01FORK "$noted"
fidfab-diff --stat >/dev/null 2>&1 || true
[[ "$(cat .fidfab/reviews/codex-review.md 2>/dev/null)" == skipped ]] || fail "the reviews were not restored"
grep -qx 'FIDFAB_BASE_BRANCH=main' .fidfab/run.env || fail "run.env was not restored"
grep -qxF '.fidfab/' .git/info/exclude || fail ".fidfab/ is not excluded in the fork"
[[ -z "$(git status --porcelain)" ]] || fail "the restore left changes for git: $(git status --porcelain)"

# A script node that writes .fidfab/ itself, or through a helper, restores it first as well: as a
# fork's first stage it neither fails for want of the folder nor leaves its files for the checkpoint.
for s in "${fidfab_scripts[@]}"; do
  fresh 01FORK "$noted"
  sh -c "$s" </dev/null >/dev/null 2>&1 || fail "a script node fails as a fork's first stage: $s"
  grep -qx 'FIDFAB_BASE_BRANCH=main' .fidfab/run.env 2>/dev/null || fail "a script node wrote .fidfab/ before restoring it: $s"
  [[ -z "$(git status --porcelain)" ]] || fail "a script node left changes for git as a fork's first stage: $s"
done

# A fork that starts after the history rewrite was recorded on the branch of the run it was forked
# from: fidfab-pr-label remove restores the record before it reads it, and fails without asking
# GitHub, since the fork is on a branch of its own (docs/workflows.md). Unrestored, it would find no
# pull request for the fork's branch, as gh answers here, and succeed with the label left on.
cd "$tmp/run"
checkpoint 01RUN record
recorded="$(git rev-parse HEAD)"
printf '%s\n' "$(git rev-parse 'HEAD^{tree}')" fabro/run/01RUN "$recorded" > .fidfab/reviews/history-tree
fidfab-state save
git push -q origin HEAD:fabro/run/01RUN
cd "$tmp/fork" && git fetch -q origin
mkdir -p "$tmp/stub"
cat > "$tmp/stub/gh" <<'STUB'
#!/bin/sh
echo "$*" >> "$GH_CALLS"
echo "no pull requests found for branch \"$(git branch --show-current)\"" >&2
exit 1
STUB
chmod +x "$tmp/stub/gh"
fresh 01FORK "$recorded"
out="$(PATH="$tmp/stub:$PATH" GH_CALLS="$tmp/gh-calls" fidfab-pr-label remove 2>&1)" &&
  fail "fidfab-pr-label remove succeeded in a fork that starts after the record: $out"
grep -qF 'HEAD is on fabro/run/01FORK, the history rewrite was recorded on fabro/run/01RUN' <<<"$out" ||
  fail "fidfab-pr-label remove did not go by the restored record: $out"
[[ ! -e "$tmp/gh-calls" ]] || fail "fidfab-pr-label remove asked GitHub in the fork: $(cat "$tmp/gh-calls")"
grep -qx 'FIDFAB_BASE_BRANCH=main' .fidfab/run.env 2>/dev/null || fail "fidfab-pr-label did not restore run.env"
[[ -z "$(git status --porcelain)" ]] || fail "fidfab-pr-label left changes for git in the fork: $(git status --porcelain)"

# The fork's stages run no hook: their checkpoints (a gate's, a script's) have no note, and an agent
# may have committed and written to .fidfab/ meanwhile. The next helper restores the note before
# them, and keeps what the stages wrote.
fresh 01FORK "$noted"
git commit -q --allow-empty -m "an agent's commit"
checkpoint 01FORK gate
checkpoint 01FORK pass
mkdir -p .fidfab/reviews && echo 'rerun' > .fidfab/reviews/codex-review.md
fidfab-state restore 2>/dev/null || fail "the note before the fork's checkpoints was not restored"
[[ -f .fidfab/run.env && "$(cat .fidfab/reviews/codex-review.md)" == rerun ]] || fail "the restore lost or overwrote state"

# A checkpoint of the run forked from without a note is a failed save: the older note is stale.
git checkout -q "$noted" && checkpoint 01RUN base
fresh 01FORK HEAD
fidfab-state restore 2>/dev/null && fail "restore took a note older than a failed save"
[[ ! -e .fidfab ]] || fail "a failed save let an older note through"
mkdir .fidfab && echo x > .fidfab/y
[[ -z "$(git status --porcelain)" ]] || fail ".fidfab/ is not out of git when nothing was restored"

# A new run from the branch of a run that left notes takes nothing from it.
fresh 01NEW "$noted"
checkpoint 01NEW start
fidfab-state restore 2>/dev/null && fail "a new run restored the .fidfab/ of the run it started from"
[[ ! -e .fidfab ]] || fail "a new run restored something"

# However many checkpoints a fork made before its first helper ran, the note before them is found.
fresh 01FORK "$noted"
for i in $(seq 120); do checkpoint 01FORK "step$i"; done
fidfab-state restore 2>/dev/null || fail "the note was not found past 120 checkpoints of the fork"
[[ -f .fidfab/run.env ]] || fail "run.env was not restored past 120 checkpoints"

# What a restore cut short left aside is cleared, and a restore leaves nothing aside: files come in
# by rename, whole or not at all.
fresh 01FORK "$noted"
mkdir -p .fidfab/.restore.cut/.fidfab && echo half > .fidfab/.restore.cut/.fidfab/run.env
fidfab-state restore 2>/dev/null || fail "a restore after one cut short failed"
grep -qx 'FIDFAB_BASE_BRANCH=main' .fidfab/run.env || fail "run.env is not the note's after a restore cut short"
compgen -G '.fidfab/.restore.*' >/dev/null && fail "a restore left its files aside in .fidfab/"

# A note that cannot be read leaves no run.env: the next helper tries the restore again.
git notes --ref=refs/notes/fidfab/01RUN add -f -m 'not a tarball' "$noted" && git push -q -f origin refs/notes/fidfab/01RUN
fresh 01FORK "$noted"
fidfab-state restore 2>/dev/null && fail "an unreadable note was taken as restored"
[[ ! -e .fidfab/run.env ]] || fail "an unreadable note left run.env, and no helper would restore again"

# A note only extracts .fidfab/: whoever pushes one cannot write elsewhere in the workspace.
mkdir -p "$tmp/evil/.fidfab" && echo x > "$tmp/evil/.fidfab/run.env" && echo x > "$tmp/evil/planted"
blob="$(tar czf - -C "$tmp/evil" .fidfab planted | git hash-object -w --stdin)"
git notes --ref=refs/notes/fidfab/01RUN add -f -C "$blob" "$noted" 2>/dev/null && git push -q -f origin refs/notes/fidfab/01RUN
git update-ref -d refs/notes/fidfab/01RUN
fresh 01FORK "$noted"
fidfab-state restore 2>/dev/null || fail "restore of the second note failed"
[[ ! -e planted ]] || fail "a note wrote outside .fidfab/"
echo "test-fork-state: ok"
