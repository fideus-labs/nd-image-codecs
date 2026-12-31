# syntax=docker/dockerfile:1
# fidfab:nd-image-codecs — the sandbox image of nd-image-codecs' Fabro runs.
#
# The fidfab image (fidfab/docker/Dockerfile) and, on top of it, what a run in this
# repository would otherwise fetch or compile every time: the Rust toolchain that
# rust-toolchain.toml pins, the Python that CI tests with, and a clone of the repository
# built the ways a run builds it. Build it with docker/build.sh, which builds the base
# first; nothing secret is in either image.
ARG BASE_IMAGE=fidfab:nd-image-codecs-base
FROM ${BASE_IMAGE}
SHELL ["/bin/bash", "-o", "pipefail", "-c"]

# Python 3.12 as CI has it (the base has the distribution's, 3.14, which pip may not
# install into). First on PATH, so `python3` and `pip` in a stage are this environment:
# the Python lanes of the benchmark stage (scripts/bench-ab.sh) import zarr from it, and
# the binding's tests run in it.
RUN uv venv --seed --python 3.12 /opt/ndic/venv
ENV VIRTUAL_ENV=/opt/ndic/venv \
    PATH="/opt/ndic/venv/bin:${PATH}"

# The clone fidfab-bootstrap falls back to and the warm caches come from. The commit is an
# argument only so that a new commit on the branch reruns the layers from here on:
# docker/build.sh passes what the branch points at.
ARG TARGET_REPO_URL=https://github.com/fideus-labs/nd-image-codecs.git
ARG TARGET_REPO_REF=main
ARG TARGET_REPO_COMMIT=""
RUN git clone --branch "${TARGET_REPO_REF}" "${TARGET_REPO_URL}" "${FIDFAB_REPO}" \
    && git -C "${FIDFAB_REPO}" log -1 --format='baked %H %s'

# The base has the stable toolchain; this repository pins its own, with its components and
# targets, and a cargo that does not find it downloads it at the start of every run.
# Without arguments rustup installs what the rust-toolchain.toml of this directory names.
RUN cd "${FIDFAB_REPO}" && rustup toolchain install && rustup show active-toolchain

# fidfab's warm build: dependencies fetched, the dev profile and the tests compiled.
RUN fidfab-warm-cache "${FIDFAB_REPO}"

# What that leaves cold here, since it knows only a repository's root manifests:
# - the release build of the bench driver, which the benchmark stage runs on both sides
#   (the base side builds into a target dir of its own and takes these from sccache);
# - the Python package with its test dependencies (pyproject.toml's `test` extra: the one
#   list of them), built by maturin, which also compiles the extension; fsspec's HTTP
#   backend opens the Tier 3 benchmark volumes; matplotlib draws the benchmark figures of the
#   change summary (scripts/fabro/benchmark-evidence.py);
# - the npm packages of the documentation site and the TypeScript binding, so that
#   `npm ci` in a run reads them from npm's cache.
# sccache writes its entries asynchronously: stopping the server puts them on disk before
# the layer is committed.
RUN cd "${FIDFAB_REPO}" \
    && cargo build --release -p ndic-bench-cli \
    && uv pip install "./bindings/python/nd-image-codecs[test]" maturin "fsspec[http]" matplotlib \
    && npm --prefix docs ci \
    && npm --prefix bindings/typescript ci \
    && sccache --stop-server

# The manifest fidfab-doctor shows names the baked repository.
RUN fidfab-doctor --write-manifest "${FIDFAB_HOME}/manifest.json" || true
