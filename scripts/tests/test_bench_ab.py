"""Tests for the steps of `scripts/bench-ab.sh` that run after the benchmarks.

The script measures both sides in rounds and, for each benchmark, keeps the
pair of records of the round in which the checkout did best. That step is a
Python program inside the script. Then it hands the pairs to `ndic-bench
compare` and adds a note; when a run breaks before it has a report, it says so
on stdout, which is the pull request comment. Each step is taken out of the
script and run on its own here, on synthetic rounds or against a stub
`ndic-bench`, so a test needs neither a build nor a benchmark run.

Run with:

    uvx --with pytest --with pyyaml --with matplotlib --from pytest pytest scripts/tests -q
"""

from __future__ import annotations

import json
import os
import pathlib
import re
import subprocess
import sys

import pytest

REPO = pathlib.Path(__file__).resolve().parents[2]
SCRIPT = REPO / "scripts" / "bench-ab.sh"


def pick_program() -> str:
    """The Python program the script runs on its rounds."""
    text = SCRIPT.read_text()
    match = re.search(r'python3 - "\$tmp/rounds" "\$tmp/picked" <<\'PY\'\n(.*?)\nPY\n', text, re.S)
    assert match, "the round-picking program is no longer where this test looks for it"
    return match.group(1)


def record(path: pathlib.Path, median_ns: int) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps({"median_ns": median_ns}))


def test_a_base_with_none_of_the_checkouts_benchmarks_is_empty_not_missing(tmp_path):
    # Every benchmark renamed: the base and the checkout have no file in common.
    rounds, picked = tmp_path / "rounds", tmp_path / "picked"
    for rnd in ("1", "2"):
        record(rounds / rnd / "base" / "cfg" / "old.json", 100)
        record(rounds / rnd / "head" / "cfg" / "new.json", 100)

    subprocess.run(
        [sys.executable, "-", str(rounds), str(picked)], input=pick_program(), text=True, check=True
    )

    # `ndic-bench compare` breaks on a missing directory, and reports an empty
    # one as nothing gated.
    assert (picked / "base").is_dir()
    assert list((picked / "base").iterdir()) == []
    assert [p.relative_to(picked / "head") for p in (picked / "head").rglob("*.json")] == [
        pathlib.Path("cfg/new.json")
    ]


# Stands in for `ndic-bench compare`: a report on stdout naming its format,
# a line on stderr naming it too, and the exit status it is told. Like the real
# one, a comparison that broke (2) prints no report.
STUB = """#!/usr/bin/env bash
while [[ $# -gt 0 ]]; do [[ "$1" == --format ]] && format="$2"; shift; done
((STUB_STATUS > 1)) || echo "report:$format"
echo "stderr:$format" >&2
exit "$STUB_STATUS"
"""

LOG = "the log of the run that wrote this"
# What the log is named from: the Fabro wrapper's file, or the GitHub Actions run.
LOG_VARS = ("BENCH_AB_LOG", "GITHUB_RUN_ID", "GITHUB_REPOSITORY", "GITHUB_SERVER_URL")


def script_part(pattern: str) -> str:
    match = re.search(pattern, SCRIPT.read_text(), re.M | re.S)
    assert match, f"{pattern!r} is no longer in the script"
    return match.group(0)


def run_tail(
    tmp_path: pathlib.Path,
    format: str,
    status: int,
    *,
    first: str = "",
    log_env: dict[str, str] | None = None,
) -> subprocess.CompletedProcess[str]:
    """The script's report and its EXIT trap, as the script wires them, with
    the stub for `ndic-bench`. `first` runs before the report, as a step of
    the run that could fail."""
    stub = tmp_path / "ndic-bench"
    stub.write_text(STUB)
    stub.chmod(0o755)
    functions = "".join(
        script_part(rf"^{name}\(\) \{{\n.*?^\}}\n") for name in ("run_log", "broke", "report")
    )
    program = "\n".join(
        [
            "set -euo pipefail",
            f"format={format} base=0123456789abcdef ROUNDS=5",
            script_part(r"^reported=false$"),
            functions,
            "cleanup() { echo cleanup >&2; }",
            script_part(r"^trap '.*' EXIT$"),
            first,
            f'report "{stub}" "{tmp_path}/base" "{tmp_path}/head"',
        ]
    )
    # CI runs these tests on GitHub Actions, which sets what the link is made of.
    env = {k: v for k, v in os.environ.items() if k not in LOG_VARS}
    env.update(log_env or {}, STUB_STATUS=str(status))
    # Its exit status is under test: the caller asserts it.
    return subprocess.run(
        ["bash", "-c", program], cwd=REPO, env=env, capture_output=True, text=True, check=False
    )


def note_start() -> str:
    head = subprocess.run(
        ["git", "rev-parse", "--short", "HEAD"], cwd=REPO, capture_output=True, text=True, check=True
    ).stdout.strip()
    return f"\nBase `0123456` against `{head}`, 5 rounds on this machine."


@pytest.mark.parametrize("status", [0, 1])
def test_markdown_is_the_report_then_the_note_with_every_row_on_stderr(tmp_path, status):
    run = run_tail(tmp_path, "markdown", status)

    assert run.returncode == status, run.stderr
    assert run.stdout.startswith("report:markdown\n" + note_start()), run.stdout
    assert run.stdout.endswith(f" The table with a row for every benchmark is in {LOG}.\n")
    assert "could not run" not in run.stdout
    # The table with every row goes to stderr, before the report's own run;
    # its `regressed:` lines do not, as the report's run prints them.
    assert "report:ascii" in run.stderr
    assert "stderr:ascii" not in run.stderr
    assert run.stderr.index("report:ascii") < run.stderr.index("stderr:markdown")


def test_ascii_is_the_one_table_and_a_note_without_the_log(tmp_path):
    run = run_tail(tmp_path, "ascii", 0)

    assert run.returncode == 0, run.stderr
    assert run.stdout.startswith("report:ascii\n" + note_start()), run.stdout
    assert "The table with a row" not in run.stdout
    assert "report:ascii" not in run.stderr


@pytest.mark.parametrize(
    ("first", "compare", "exited"),
    [
        ("", 2, 2),  # the comparison broke
        ("false", 0, 2),  # a lane crashed with 1, under `set -e`: 1 is a regression's
        ("exit 101", 0, 101),  # a side did not build
    ],
)
def test_a_run_that_broke_before_its_report_says_so_in_markdown(tmp_path, first, compare, exited):
    run = run_tail(tmp_path, "markdown", compare, first=first)

    assert run.returncode == exited, run.stderr
    assert run.stdout == (
        "### Benchmarks: ⚠️ could not run\n\n"
        f"The run exited with status {exited} before it had a report. Its error is in {LOG}.\n"
    )


@pytest.mark.parametrize("first", ["", "false"])
def test_a_run_that_broke_prints_nothing_in_other_formats(tmp_path, first):
    for format in ("ascii", "json"):
        run = run_tail(tmp_path, format, 2, first=first)

        assert run.returncode == 2, run.stderr
        assert run.stdout == ""


@pytest.mark.parametrize("format", ["markdown", "ascii", "json"])
def test_only_a_comparison_exits_with_the_status_of_a_regression(tmp_path, format):
    regressed = run_tail(tmp_path, format, 1)
    assert regressed.returncode == 1, regressed.stderr
    assert regressed.stdout.startswith(f"report:{format}\n")

    # A step before the report that fails with 1 is a run that broke, not a regression.
    crashed = run_tail(tmp_path, format, 1, first="false")
    assert crashed.returncode == 2, crashed.stderr
    assert "report:" not in crashed.stdout
    # The status is changed after the cleanup, which still runs.
    assert crashed.stderr.endswith("cleanup\n")


def test_on_github_actions_both_sentences_link_the_run(tmp_path):
    github = {"GITHUB_RUN_ID": "123", "GITHUB_REPOSITORY": "owner/repo"}
    link = "the log of [the run that wrote this](https://github.com/owner/repo/actions/runs/123)"

    clean = run_tail(tmp_path, "markdown", 0, log_env=github)
    assert clean.stdout.endswith(f" The table with a row for every benchmark is in {link}.\n")

    broke = run_tail(tmp_path, "markdown", 2, log_env=github)
    assert broke.stdout.endswith(f"Its error is in {link}.\n")

    # One of the two alone is no link, and no unbound variable under `set -u`.
    alone = run_tail(tmp_path, "markdown", 0, log_env={"GITHUB_RUN_ID": "123"})
    assert alone.returncode == 0, alone.stderr
    assert alone.stdout.endswith(f" is in {LOG}.\n")


def test_the_file_the_fabro_wrapper_names_is_the_log_in_both_sentences(tmp_path):
    # It wins over the link: the wrapper knows where it wrote the log.
    log_env = {
        "BENCH_AB_LOG": ".fidfab/reviews/benchmark.log",
        "GITHUB_RUN_ID": "123",
        "GITHUB_REPOSITORY": "owner/repo",
    }
    named = "`.fidfab/reviews/benchmark.log`"

    clean = run_tail(tmp_path, "markdown", 0, log_env=log_env)
    assert clean.stdout.endswith(f" The table with a row for every benchmark is in {named}.\n")

    broke = run_tail(tmp_path, "markdown", 2, log_env=log_env)
    assert broke.stdout.endswith(f"Its error is in {named}.\n")


def run_script(*args: str, **env_vars: str) -> subprocess.CompletedProcess[str]:
    """The whole script, for a run that ends before it builds anything."""
    env = {k: v for k, v in os.environ.items() if k not in LOG_VARS}
    env.update(env_vars)
    return subprocess.run(
        ["bash", str(SCRIPT), *args], cwd=REPO, env=env, capture_output=True, text=True, check=False
    )


def test_a_base_that_cannot_be_found_says_so_in_markdown():
    run = run_script("no-such-base-rev", "--format", "markdown")

    assert run.returncode == 2, run.stderr
    assert "no merge base of no-such-base-rev" in run.stderr
    assert run.stdout == (
        "### Benchmarks: ⚠️ could not run\n\n"
        f"The run exited with status 2 before it had a report. Its error is in {LOG}.\n"
    )


FIDFAB_STATE_STUB = """#!/usr/bin/env bash
echo "$1" >> "$FIDFAB_STATE_CALLS"
echo "fidfab-state wrote this on stdout"
[[ "$1" == stage ]] && exit "$FIDFAB_STATE_STAGE_STATUS"
exit 1
"""


def run_fabro(tmp_path, *, run_env=True, stage_status=0):
    """`--fabro` against a base that is not there, in a repository of its own.

    --fabro writes into .fidfab/ of the checkout it is in, so this checkout's review files
    are left alone. fidfab-state is a stub that writes each subcommand it is given to
    tmp_path/calls and something on stdout, and exits with stage_status for `stage` and
    1 (no note to restore) for anything else.
    """
    checkout = tmp_path / "checkout"
    scripts = checkout / "scripts"
    scripts.mkdir(parents=True)
    (scripts / "bench-ab.sh").write_text(SCRIPT.read_text())
    (scripts / "bench-ab.sh").chmod(0o755)  # the wrapper runs "$0"
    (checkout / ".fidfab").mkdir()
    if run_env:
        (checkout / ".fidfab" / "run.env").write_text("")
    git = ["git", "-C", str(checkout), "-c", "user.name=t", "-c", "user.email=t@example.invalid"]
    subprocess.run([*git, "init", "-q"], check=True)
    subprocess.run([*git, "commit", "-q", "--allow-empty", "-m", "base"], check=True)
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    (bin_dir / "fidfab-state").write_text(FIDFAB_STATE_STUB)
    (bin_dir / "fidfab-state").chmod(0o755)
    env = {k: v for k, v in os.environ.items() if k not in LOG_VARS}
    env.update(
        PATH=f"{bin_dir}{os.pathsep}{env['PATH']}",
        FIDFAB_STATE_CALLS=str(tmp_path / "calls"),
        FIDFAB_STATE_STAGE_STATUS=str(stage_status),
    )
    return subprocess.run(
        ["bash", str(scripts / "bench-ab.sh"), "--fabro", "no-such-base-rev"],
        cwd=checkout,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )


@pytest.mark.parametrize(
    ("run_env", "stage_status", "calls"),
    [
        # The stage notes the checkpoint before it, as fidfab's own helpers do (fidfab#63).
        (True, 0, ["stage"]),
        (False, 0, ["stage"]),
        # An image older than `stage` refuses it with 2: restore, when run.env is missing.
        (True, 2, ["stage"]),
        (False, 2, ["stage", "restore"]),
    ],
)
def test_in_a_fabro_run_fidfab_state_sees_the_stage_start_off_stdout(
    tmp_path, run_env, stage_status, calls
):
    run = run_fabro(tmp_path, run_env=run_env, stage_status=stage_status)

    assert run.returncode == 0, run.stderr
    assert (tmp_path / "calls").read_text().split() == calls
    # Its last line is the label the graph routes on.
    assert "fidfab-state wrote this" not in run.stdout
    assert run.stdout.splitlines()[-1] == '{"preferred_next_label":"regressed"}'


def test_in_a_fabro_run_the_report_of_a_run_that_broke_names_its_log(tmp_path):
    run = run_fabro(tmp_path)

    assert run.returncode == 0, run.stderr
    assert run.stdout.splitlines()[-1] == '{"preferred_next_label":"regressed"}'
    reviews = tmp_path / "checkout" / ".fidfab" / "reviews"
    # The run's own notice, once, naming the file its error is in.
    assert (reviews / "benchmark.md").read_text() == (
        "### Benchmarks: ⚠️ could not run\n\n"
        "The run exited with status 2 before it had a report. "
        "Its error is in `.fidfab/reviews/benchmark.log`.\n"
    )
    assert "no merge base of no-such-base-rev" in (reviews / "benchmark.log").read_text()


@pytest.mark.parametrize(
    ("args", "option"),
    [
        (("--format", "markdown", "--filter"), "--filter"),
        (("--filter", "x/", "--format"), "--format"),
        (("--filter", ""), "--filter"),
        (("--changed", "--filter"), "--filter"),
    ],
)
def test_an_option_without_its_value_exits_2_not_1(args, option):
    # 1 would say a regression, or with --changed that nothing changed.
    run = run_script("HEAD", *args)

    assert run.returncode == 2, run.stderr
    assert run.stderr == f"bench-ab: {option} needs a value\n"
    assert run.stdout == ""


@pytest.mark.parametrize("args", [(), ("--changed", "--format", "markdown")])
def test_a_base_that_cannot_be_found_prints_no_notice_but_in_a_report(args):
    run = run_script("no-such-base-rev", *args)

    assert run.returncode == 2, run.stderr
    assert run.stdout == ""


def test_a_run_that_breaks_with_1_before_it_has_a_tmp_dir_exits_2(tmp_path):
    # `mktemp` fails, with 1, when TMPDIR is a file; the run has not built anything yet.
    not_a_dir = tmp_path / "file"
    not_a_dir.write_text("")

    run = run_script("HEAD", "--force", "--filter", "x/", "--format", "markdown", TMPDIR=str(not_a_dir))

    assert run.returncode == 2, run.stderr
    assert run.stdout == (
        "### Benchmarks: ⚠️ could not run\n\n"
        f"The run exited with status 2 before it had a report. Its error is in {LOG}.\n"
    )


# Stands in for `ndic-bench run`: writes a record for each name in $RECORDS
# where the real one does, under its working directory, and nothing when
# there is none, as the real one does when no workload matches the filter.
RUN_STUB = """#!/usr/bin/env bash
for name in $RECORDS; do
  mkdir -p target/benchmarks/0123abc/cfg
  echo '{"median_ns": 100}' > "target/benchmarks/0123abc/cfg/$name.json"
done
"""


def measure_rounds(tmp_path: pathlib.Path, base: str, head: str) -> subprocess.CompletedProcess[str]:
    """One round of the script's `measure` for each side, with --filter, each
    side's `ndic-bench run` a stub that writes the records named."""
    sides = {"base": base, "head": head}
    for side, records in sides.items():
        stub = tmp_path / side / "release" / "ndic-bench"
        stub.parent.mkdir(parents=True)
        stub.write_text(f"#!/usr/bin/env bash\nRECORDS={records!r}\n" + RUN_STUB)
        stub.chmod(0o755)
    calls = [f'measure {side} "{tmp_path}" "{tmp_path / side}" 1' for side in sides]
    program = "\n".join(
        [
            "set -euo pipefail",
            f'tmp="{tmp_path}" ROUNDS=5 PY_SAMPLES=10 filter=new/',
            script_part(r"^measure\(\) \{\n.*?^\}\n"),
            *calls,
        ]
    )
    return subprocess.run(["bash", "-c", program], capture_output=True, text=True, check=False)


def test_a_filter_that_only_the_checkouts_benchmarks_match_leaves_the_base_empty(tmp_path):
    # The filter names a workload this checkout adds: the base runs none.
    run = measure_rounds(tmp_path, base="", head="new")

    assert run.returncode == 0, run.stderr
    assert list((tmp_path / "rounds" / "1" / "base").iterdir()) == []
    assert (tmp_path / "rounds" / "1" / "head" / "cfg" / "new.json").is_file()

    # Which the round picking hands `ndic-bench compare` as an empty base: nothing gated.
    picked = tmp_path / "picked"
    subprocess.run(
        [sys.executable, "-", str(tmp_path / "rounds"), str(picked)],
        input=pick_program(),
        text=True,
        check=True,
    )
    assert list((picked / "base").iterdir()) == []
    assert (picked / "head" / "cfg" / "new.json").is_file()


def test_a_filter_that_none_of_the_checkouts_benchmarks_match_breaks_the_run(tmp_path):
    run = measure_rounds(tmp_path, base="old", head="")

    assert run.returncode == 2
    assert 'this checkout has no Rust benchmark matching "new/"' in run.stderr
