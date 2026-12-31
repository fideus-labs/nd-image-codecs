"""Tests for the steps of `.github/workflows/bench.yml` and
`.github/workflows/bench-comment.yml` that decide what the pull request comment
says, and where it goes.

A run that is cancelled, times out or fails before `scripts/bench-ab.sh` has a
report must still leave one that says so. `Bench` cannot comment on a pull
request from a fork, so it leaves the report and the pull request's number as an
artifact, and `Bench comment` posts it: only to a pull request whose head is the
commit the run measured, since the number was written by the pull request's own
code. All of it is shell in the workflow files; each step's `run:` is taken from
the real file and run here with `bash -e`, as the runner runs it, against a stub
`gh`.

Run with:

    uvx --with pytest --with pyyaml --with matplotlib --from pytest pytest scripts/tests -q
"""

from __future__ import annotations

import os
import pathlib
import subprocess

import pytest
import yaml

REPO = pathlib.Path(__file__).resolve().parents[2]
WORKFLOWS = REPO / ".github" / "workflows"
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
FETCH = "Fetch the report and check it is the head's"

# Answers the three calls the fetch step makes, from the environment, and logs
# every pull request it is asked for.
STUB_GH = r"""#!/usr/bin/env bash
case "$1 $2" in
  "api repos/o/r/actions/runs/7/artifacts")
    printf '%s\n' $STUB_ARTIFACTS ;;
  "run download")
    dir="${@: -1}"
    mkdir -p "$dir"
    printf '### Benchmarks: no regression\n' > "$dir/bench-report.md"
    [[ -z "${STUB_PR_FILE+set}" ]] || printf '%b' "$STUB_PR_FILE" > "$dir/pr-number" ;;
  "api repos/o/r/pulls/"*)
    echo "$2" >> "$STUB_LOG"
    [[ -n "$STUB_HEAD" ]] || exit 1
    echo "$STUB_HEAD" ;;
  *)
    echo "unexpected gh call: $*" >&2
    exit 2 ;;
esac
"""


def load(name: str) -> dict:
    workflow = yaml.safe_load((WORKFLOWS / name).read_text())
    # YAML 1.1 reads the bare key `on` as true.
    workflow["on"] = workflow.pop(True, workflow.get("on"))
    return workflow


@pytest.fixture(scope="module")
def bench() -> dict:
    return load("bench.yml")


@pytest.fixture(scope="module")
def comment() -> dict:
    return load("bench-comment.yml")


def named(job: dict) -> dict[str, dict]:
    return {s["name"]: s for s in job["steps"] if "name" in s}


@pytest.fixture(scope="module")
def steps(bench) -> dict[str, dict]:
    return named(bench["jobs"]["bench"])


@pytest.fixture(scope="module")
def comment_steps(comment) -> dict[str, dict]:
    return named(comment["jobs"]["comment"])


def run_step(step: dict, cwd: pathlib.Path, **env_vars: str) -> subprocess.CompletedProcess[str]:
    env = {**os.environ, **RUN, "GITHUB_OUTPUT": str(cwd / "output"), **env_vars}
    (cwd / "output").touch()
    return subprocess.run(
        ["bash", "-e", "-c", step["run"]], cwd=cwd, env=env, capture_output=True, text=True, check=False
    )


def outputs(cwd: pathlib.Path) -> dict[str, str]:
    lines = (cwd / "output").read_text().splitlines()
    return dict(line.split("=", 1) for line in lines)


# --- bench.yml: the report ---------------------------------------------------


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


def test_the_report_goes_to_the_job_summary(steps, tmp_path):
    (tmp_path / "bench-report.md").write_text("### Benchmarks: no regression\n")
    (tmp_path / "summary").write_text("earlier\n")

    run = run_step(
        steps["Report in the job summary"], tmp_path, GITHUB_STEP_SUMMARY=str(tmp_path / "summary")
    )

    assert run.returncode == 0, run.stderr
    assert (tmp_path / "summary").read_text() == "earlier\n### Benchmarks: no regression\n"


def test_the_pull_request_is_recorded(steps, tmp_path):
    step = steps["Record the pull request"]

    run = run_step(step, tmp_path, PR="56")

    assert step["env"]["PR"] == "${{ github.event.pull_request.number }}"
    assert run.returncode == 0, run.stderr
    assert (tmp_path / "pr-number").read_text() == "56\n"


def test_the_artifact_is_left_whatever_happened(steps):
    for name in [
        "Say so when the run left no report",
        "Report in the job summary",
        "Record the pull request",
        "Upload the report for the comment",
    ]:
        assert steps[name]["if"] == "always()", name
    upload = steps["Upload the report for the comment"]["with"]
    assert upload["name"] == "bench-report"
    assert upload["path"].split() == ["bench-report.md", "pr-number"]


def test_bench_cannot_write(bench):
    # A fork's token is read-only whatever this asks for; asking for more
    # would only make a same-repository pull request behave differently.
    assert bench["permissions"] == {"contents": "read"}
    assert bench["jobs"]["bench"]["permissions"] == {"contents": "read"}


# --- bench-comment.yml: posting it -------------------------------------------


def test_the_comment_listens_for_bench_by_its_name(bench, comment):
    # A rename of either workflow would otherwise stop the comment silently.
    assert comment["on"] == {"workflow_run": {"workflows": [bench["name"]], "types": ["completed"]}}
    assert comment["jobs"]["comment"]["if"] == "github.event.workflow_run.event == 'pull_request'"


def test_only_the_comment_job_can_write(comment):
    assert comment["permissions"] == {}
    assert comment["jobs"]["comment"]["permissions"] == {"actions": "read", "pull-requests": "write"}
    # It runs with a write token, so it must never run the pull request's code.
    for step in comment["jobs"]["comment"]["steps"]:
        assert "actions/checkout" not in step.get("uses", ""), step


def test_the_head_comes_from_the_event(comment_steps):
    env = comment_steps[FETCH]["env"]
    assert env["RUN_ID"] == "${{ github.event.workflow_run.id }}"
    assert env["RUN_HEAD"] == "${{ github.event.workflow_run.head_sha }}"


def test_the_comment_posts_only_what_the_check_let_through(comment_steps):
    post = comment_steps["Sticky PR comment with the report"]
    assert post["if"] == "steps.report.outputs.pr != ''"
    assert post["with"] == {
        "header": "bench-report",
        "number": "${{ steps.report.outputs.pr }}",
        "path": "${{ steps.report.outputs.path }}",
    }


def fetch(comment_steps, tmp_path, **stub: str) -> subprocess.CompletedProcess[str]:
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    (bin_dir / "gh").write_text(STUB_GH)
    (bin_dir / "gh").chmod(0o755)
    (tmp_path / "log").touch()
    env = {
        "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
        "GH_REPO": "o/r",
        "RUN_ID": "7",
        "RUN_HEAD": "abc",
        "RUNNER_TEMP": str(tmp_path / "temp"),
        "STUB_LOG": str(tmp_path / "log"),
        "STUB_ARTIFACTS": "bench-report",
        "STUB_HEAD": "abc",
        **stub,
    }
    return run_step(comment_steps[FETCH], tmp_path, **env)


@pytest.mark.parametrize("pr_file", ["12\n", "12"])
def test_a_report_of_the_head_is_posted(comment_steps, tmp_path, pr_file):
    run = fetch(comment_steps, tmp_path, STUB_PR_FILE=pr_file)

    assert run.returncode == 0, run.stderr
    report = tmp_path / "temp" / "report" / "bench-report.md"
    assert outputs(tmp_path) == {"pr": "12", "path": str(report)}
    assert report.read_text() == "### Benchmarks: no regression\n"
    assert (tmp_path / "log").read_text() == "repos/o/r/pulls/12\n"


@pytest.mark.parametrize("artifacts", ["", "something-else"])
def test_a_run_without_a_report_posts_nothing(comment_steps, tmp_path, artifacts):
    run = fetch(comment_steps, tmp_path, STUB_ARTIFACTS=artifacts, STUB_PR_FILE="12")

    assert run.returncode == 0, run.stderr
    assert outputs(tmp_path) == {}
    assert not (tmp_path / "temp" / "report").exists()


def test_a_run_no_longer_the_head_posts_nothing(comment_steps, tmp_path):
    run = fetch(comment_steps, tmp_path, STUB_PR_FILE="12", STUB_HEAD="def")

    assert run.returncode == 0, run.stderr
    assert outputs(tmp_path) == {}


def test_a_head_that_cannot_be_read_posts_nothing(comment_steps, tmp_path):
    run = fetch(comment_steps, tmp_path, STUB_PR_FILE="12", STUB_HEAD="")

    assert run.returncode != 0
    assert outputs(tmp_path) == {}


@pytest.mark.parametrize(
    "pr_file",
    [
        None,  # no pr-number in the artifact
        "",
        "abc",
        "12; echo pwned",
        "12\npr=13",  # a second line must not reach GITHUB_OUTPUT
        "../12",
    ],
)
def test_a_report_naming_no_pull_request_posts_nothing(comment_steps, tmp_path, pr_file):
    stub = {} if pr_file is None else {"STUB_PR_FILE": pr_file}

    run = fetch(comment_steps, tmp_path, **stub)

    assert run.returncode != 0
    assert outputs(tmp_path) == {}
    assert (tmp_path / "log").read_text() == ""
