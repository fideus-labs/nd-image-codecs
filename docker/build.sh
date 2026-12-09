#!/usr/bin/env bash
# build.sh — build fidfab:nd-image-codecs, the sandbox image of this repository's Fabro runs,
# and register it with the local Fabro server.
#
#   docker/build.sh            # for this host's NVIDIA GPU where it has one, else for the CPU
#   docker/build.sh --cpu      # or --nvidia: fidfab's two targets (fidfab/docs/setup.md)
#
# 1. fidfab's own image, from the subtree (fidfab/docker/build.sh), as
#    fidfab:nd-image-codecs-base. Not as fidfab:latest: other repositories on this
#    workstation run in that image, and a build from this subtree's commit would replace it.
#    The workflows in .fabro/ and the helpers in the image are then of one commit.
# 2. docker/Dockerfile on top of it: the pinned toolchain, Python, a clone of `main` and
#    warm caches.
# 3. The Fabro environment `nd-image-codecs`, which every run selects:
#      fabro run small --environment nd-image-codecs --goal "…"
#
# The environment variables fidfab's build takes (CLAUDE_CODE_VERSION, …) pass through.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

readonly BASE=fidfab:nd-image-codecs-base
readonly IMAGE=fidfab:nd-image-codecs
readonly ENVIRONMENT=nd-image-codecs
readonly REPO_URL=https://github.com/fideus-labs/nd-image-codecs.git
readonly REPO_REF=main

for arg in "$@"; do
  case "$arg" in
    --nvidia|--cpu) ;;
    *) echo "build.sh: unknown argument $arg (the targets are --nvidia and --cpu)" >&2; exit 2 ;;
  esac
done

FIDFAB_IMAGE="$BASE" "$here/fidfab/docker/build.sh" "$@"

# Docker caches the clone by the text of its instruction, which does not change when the
# branch moves; the commit does.
commit="$(git ls-remote "$REPO_URL" "refs/heads/$REPO_REF" | cut -f1)"
[[ -n "$commit" ]] || { echo "build.sh: $REPO_URL has no branch $REPO_REF" >&2; exit 1; }
echo "Building $IMAGE on $BASE for $REPO_URL@$REPO_REF (${commit:0:12})"
DOCKER_BUILDKIT=1 docker build --file "$here/docker/Dockerfile" --tag "$IMAGE" \
  --build-arg "BASE_IMAGE=$BASE" \
  --build-arg "TARGET_REPO_URL=$REPO_URL" \
  --build-arg "TARGET_REPO_REF=$REPO_REF" \
  --build-arg "TARGET_REPO_COMMIT=$commit" \
  "$here/docker"

# Fabro reads [environments.*] from the server's settings.toml alone, never from a
# workflow, and moves the table into its catalog when it starts (fidfab/docs/setup.md,
# step 7; fidfab's scripts/setup.sh does the same for `fidfab`, and only that id).
settings="$HOME/.fabro/settings.toml"
catalog="$HOME/.fabro/storage/db/fabro.sqlite3"
if ! command -v fabro >/dev/null; then
  echo "Built $IMAGE. fabro is not on PATH: set this workstation up (docs/development/fidfab.md), then run this again to register the environment."
# shortcut: reads the server's private SQLite table, as fidfab's setup does; use a catalog command once the CLI has one.
elif command -v sqlite3 >/dev/null && [[ "$(sqlite3 -readonly "$catalog" \
    "select image_docker from environments where id = '$ENVIRONMENT'" 2>/dev/null)" == "$IMAGE" ]]; then
  echo "Built $IMAGE. The Fabro server's catalog already has the environment $ENVIRONMENT."
else
  grep -qxF "[environments.$ENVIRONMENT]" "$settings" 2>/dev/null || cat >> "$settings" <<EOF

# nd-image-codecs: the fidfab sandbox image with this repository's toolchain and warm
# caches (docker/build.sh there). The server imports this table into its catalog on start-up.
[environments.$ENVIRONMENT]
provider = "docker"

[environments.$ENVIRONMENT.image]
docker = "$IMAGE"

[environments.$ENVIRONMENT.lifecycle]
preserve = false
stop_on_terminal = true
EOF
  # A restart interrupts the runs the server is working on, so it waits for a moment when
  # no sandbox is up.
  if docker ps --format '{{.Image}}' | grep -q '^fidfab:'; then
    echo "Built $IMAGE. A fidfab sandbox is running: once its run has ended, load the environment $ENVIRONMENT with"
    echo "  fabro server restart"
  else
    fabro server restart --no-upgrade-check >/dev/null 2>&1 || true
    echo "Built $IMAGE and registered the Fabro environment $ENVIRONMENT."
  fi
fi
echo "Select it per run: fabro run <workflow> --environment $ENVIRONMENT (Fabro ignores the workflow's run.environment.id)."
