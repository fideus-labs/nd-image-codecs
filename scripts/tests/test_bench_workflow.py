"""Tests for the steps of `.github/workflows/bench.yml` that decide what the
pull request comment says.

A run that is cancelled, times out or fails before `scripts/bench-ab.sh` has a
report must still post one that says so, and only a run of the pull request's
current head may post at all. Both are shell in the workflow file; each step's
`run:` is taken from the real file and run here with `bash -e`, as the runner
runs it, against a stub `gh`.

Run with:

    uvx --with pytest --with pyyaml --from pytest pytest scripts/tests -q
"""

from __future__ import annotations

import os
import pathlib
import subprocess

import pytest
import yaml

REPO = pathlib.Path(__file__).resolve().parents[2]
WORKFLOW = REPO / ".github" / "workflows" / "bench.yml"
RUN = {
    "GITHUB_SERVER_URL": "https://github.com",
    "GITHUB_REPOSITORY": "o/r",
    "GITHUB_RUN_ID": "7",
}
NOTICE = (
    "### Benchmarks: ⚠️ could not run\n\n"
    "The job ended before the run had a report: it was cancelled, it timed out, or a step"
    " before it failed. Its error is in the log of"
    " [the run that wrote this](https://github.com/o/r/actions/runs/7).\n"
)


@pytest.fixture(scope="module")
def steps() -> dict[str, dict]:
    jobs = yaml.safe_load(WORKFLOW.read_text())["jobs"]
    return {s["name"]: s for s in jobs["bench"]["steps"] if "name" in s}


def run_step(step: dict, cwd: pathlib.Path, **env_vars: str) -> subprocess.CompletedProcess[str]:
    env = {**os.environ, **RUN, "GITHUB_OUTPUT": str(cwd / "output"), **env_vars}
    (cwd / "output").touch()
    return subprocess.run(
        ["bash", "-e", "-c", step["run"]], cwd=cwd, env=env, capture_output=True, text=True, check=False
    )


@pytest.mark.parametrize("report", [None, ""])
def test_a_run_without_a_report_posts_the_notice(steps, tmp_path, report):
    if report is not None:
        (tmp_path / "bench-report.md").write_text(report)

    run = run_step(steps["Say so when the run left no report"], tmp_path)

    assert run.returncode == 0, run.stderr
    assert (tmp_path / "bench-report.md").read_text() == NOTICE


def test_a_run_with_a_report_keeps_it(steps, tmp_path):
    (tmp_path / "bench-report.md").write_text("### Benchmarks: no regression\n")

    run = run_step(steps["Say so when the run left no report"], tmp_path)

    assert run.returncode == 0, run.stderr
    assert (tmp_path / "bench-report.md").read_text() == "### Benchmarks: no regression\n"


@pytest.mark.parametrize(
    ("gh", "stale"),
    [
        ("echo abc", False),  # still the head: posts
        ("echo def", True),  # a newer push: leaves the comment to its run
        ("exit 1", False),  # the head cannot be read: posts, as before the check
    ],
)
def test_only_a_run_of_the_head_posts(steps, tmp_path, gh, stale):
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    (bin_dir / "gh").write_text(f"#!/bin/sh\n{gh}\n")
    (bin_dir / "gh").chmod(0o755)
    step = steps["Is this run's commit still the head of the pull request?"]

    run = run_step(
        step, tmp_path, PATH=f"{bin_dir}{os.pathsep}{os.environ['PATH']}", PR="1", RUN_HEAD="abc"
    )

    assert run.returncode == 0, run.stderr
    assert ((tmp_path / "output").read_text() == "stale=true\n") is stale


def test_the_comment_waits_on_both_steps(steps):
    assert steps["Say so when the run left no report"]["if"] == "always()"
    assert steps["Is this run's commit still the head of the pull request?"]["if"] == "always()"
    assert steps["Sticky PR comment with the report"]["if"] == (
        "always() && steps.head.outputs.stale != 'true'"
    )
