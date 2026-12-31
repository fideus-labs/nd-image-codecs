"""Tests for the benchmark figures of the change summary: `.fidfab-evidence.toml`,
`scripts/fabro/benchmark-evidence.py`, and the file `scripts/bench-ab.sh` hands it.

What the producer writes is held to fidfab's own check of a producer's output,
imported from the subtree: a `git subtree pull` that changes the interface
fails here, and not as a missing figure on a pull request.

Run with:

    uvx --with pytest --with pyyaml --with matplotlib --from pytest pytest scripts/tests -q
"""

from __future__ import annotations

import json
import os
import pathlib
import subprocess
import sys
import tomllib

import pytest

REPO = pathlib.Path(__file__).resolve().parents[2]
SCRIPT = REPO / "scripts" / "bench-ab.sh"
sys.path.insert(0, str(REPO / "fidfab" / "docker" / "rootfs" / "usr" / "local" / "lib" / "fidfab"))

import pr_summary  # noqa: E402  (fidfab's, from the subtree)


def git(repo: pathlib.Path, *args: str) -> str:
    identity = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"]
    run = subprocess.run(["git", "-C", str(repo), *identity, *args], capture_output=True, text=True, check=True)
    return run.stdout.strip()


def commit(repo: pathlib.Path, path: str, text: str) -> str:
    (repo / path).parent.mkdir(parents=True, exist_ok=True)
    (repo / path).write_text(text)
    git(repo, "add", path)
    git(repo, "commit", "-q", "-m", path)
    return git(repo, "rev-parse", "HEAD")


@pytest.fixture
def workspace(tmp_path):
    """A repository with a base commit, and the commit whose benchmarks were measured."""
    repo = tmp_path / "workspace"
    repo.mkdir()
    git(repo, "init", "-q")
    base = commit(repo, "crates/a.rs", "1")
    return repo, base, commit(repo, "crates/a.rs", "2")


def row(name: str, change: float | None, **fields) -> dict:
    return {
        "name": name, "config": "cfg", "median_ns": 100, "baseline_median_ns": 100,
        "time_change_pct": change, "ratio": 0.5, "baseline_ratio": 0.5,
        "time_regressed": False, "ratio_regressed": False,
        "changes": [] if change is None else [change, change + 0.02, change + 0.01], **fields,
    }


ROWS = [row(f"lift/b{i}", i / 100) for i in range(-15, 15)] + [
    row("htj2k/slow", 0.24, time_regressed=True),
    row("htj2k/new", None, baseline_median_ns=None, baseline_ratio=None),
]


def produce(tmp_path, workspace, rows, revision=None, measured=None):
    """The producer's output as fidfab reads it, run as the declaration says."""
    repo, base, head = workspace
    producer = pr_summary.producer(tomllib.loads((REPO / ".fidfab-evidence.toml").read_text())["producer"][0], set())
    results = repo / ".fidfab" / "reviews" / "benchmark.json"
    results.parent.mkdir(parents=True)
    if rows is not None:
        results.write_text(json.dumps({
            "base": base, "head": measured or head, "paths": ["crates"], "rounds": 3 if rows else 0, "rows": rows,
        }))
    out = tmp_path / "out"
    out.mkdir()
    env = {k: v for k, v in os.environ.items() if k != "BENCH_AB_RESULTS"}
    env.update(FIDFAB_EVIDENCE_OUT=str(out), FIDFAB_EVIDENCE_REVISION=revision or head,
               FIDFAB_EVIDENCE_PARAM_RESULTS=str(results))
    run = subprocess.run([sys.executable, *producer["command"][1:]], cwd=REPO, env=env,
                         capture_output=True, text=True, check=False)
    if run.returncode:
        return run
    fd = os.open(out, os.O_RDONLY)
    try:
        return pr_summary.producer_output(fd, "head", producer["kind"])
    finally:
        os.close(fd)


def test_the_measured_rows_become_two_figures_and_their_numbers(tmp_path, workspace):
    pytest.importorskip("matplotlib")
    result = produce(tmp_path, workspace, ROWS)

    values = {m["name"]: m["value"] for m in result["metrics"]}
    assert values["Benchmarks compared"] == 31  # the new one has no base to compare with
    assert values["Regressed on time"] == 1
    assert values["Regressed on compression ratio"] == 0
    assert [image["media"] for image in result["images"]] == ["image/png"] * 2
    assert "1 regressed" in result["images"][0]["alt"]
    assert "3 alternating rounds" in result["conditions"]
    assert "since" not in result["conditions"]


def test_code_changed_after_the_benchmarks_is_said_with_the_figures(tmp_path, workspace):
    repo, _, head = workspace
    commit(repo, "docs/a.md", "not benchmarked")
    later = commit(repo, "crates/a.rs", "3")

    result = produce(tmp_path, workspace, [], revision=later)
    assert "NOT the code of this summary: 1 benchmarked file(s) changed since" in result["conditions"]


def test_a_measured_commit_that_is_gone_is_not_taken_for_unchanged(tmp_path, workspace):
    result = produce(tmp_path, workspace, [], measured="0" * 40)
    assert "is not known" in result["conditions"]


@pytest.mark.parametrize("rows", [[], [ROWS[-1]]])
def test_nothing_compared_is_numbers_without_figures(tmp_path, workspace, rows):
    result = produce(tmp_path, workspace, rows)
    assert result["metrics"][0]["value"] == 0
    assert result["images"] == []


def test_benchmarks_that_broke_are_a_failure_not_an_empty_result(tmp_path, workspace):
    run = produce(tmp_path, workspace, None)
    assert run.returncode == 1
    assert "the benchmarks did not run, or broke" in run.stderr


# `ndic-bench compare --format json`, with the one row the rounds below have.
COMPARE = """#!/usr/bin/env bash
echo '[{"name": "m/n", "config": "cfg"}]'
"""


def test_bench_ab_saves_each_rows_change_in_every_round(tmp_path, workspace):
    repo, base, head = workspace
    for rnd, (old, new) in enumerate([(100, 110), (100, 90)], start=1):
        for side, median in (("base", old), ("head", new)):
            record = tmp_path / "rounds" / str(rnd) / side / "cfg" / "m__n.json"
            record.parent.mkdir(parents=True)
            record.write_text(json.dumps({"name": "m/n", "config": "cfg", "median_ns": median}))
    stub = tmp_path / "ndic-bench"
    stub.write_text(COMPARE)
    stub.chmod(0o755)
    text = SCRIPT.read_text()
    function = text[text.index("save_results() {"):text.index("\n}\n", text.index("\nRESULTS\n")) + 3]
    program = f'set -euo pipefail\ntmp="{tmp_path}" base={base} PATHS=(crates)\n{function}save_results "{stub}"\n'
    env = {**os.environ, "BENCH_AB_RESULTS": str(tmp_path / "ab.json")}
    subprocess.run(["bash", "-c", program], cwd=repo, env=env, check=True)

    saved = json.loads((tmp_path / "ab.json").read_text())
    assert saved["rows"][0].pop("changes") == pytest.approx([0.1, -0.1])
    assert saved == {"base": base, "head": head, "paths": ["crates"], "rounds": 2,
                     "rows": [{"name": "m/n", "config": "cfg"}]}


@pytest.mark.parametrize("base", ["HEAD", "no-such-base-rev"])
def test_results_of_an_earlier_run_never_outlive_it(tmp_path, workspace, base):
    repo, _, head = workspace
    (repo / "scripts").mkdir()
    (repo / "scripts" / "bench-ab.sh").write_text(SCRIPT.read_text())
    git(repo, "add", "scripts")
    git(repo, "commit", "-q", "-m", "script")
    results = tmp_path / "ab.json"
    results.write_text("stale")
    env = {**os.environ, "BENCH_AB_RESULTS": str(results)}
    subprocess.run(["bash", str(repo / "scripts" / "bench-ab.sh"), base], cwd=repo, env=env,
                   capture_output=True, check=False)

    if base == "HEAD":  # nothing differs: said as no rows, which is not a run that broke
        assert json.loads(results.read_text())["rows"] == []
    else:
        assert not results.exists()
