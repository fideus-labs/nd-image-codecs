#!/usr/bin/env python3
"""Draws the A/B benchmarks of a Fabro run for the change summary on its pull request.

An evidence producer of fidfab (.fidfab-evidence.toml; the interface is in
fidfab/docs/pr-summary.md). It reads what `scripts/bench-ab.sh` wrote to BENCH_AB_RESULTS and
writes evidence.json and two PNG files to FIDFAB_EVIDENCE_OUT:

    changes.png  every benchmark's change in median time, by workload family
    rounds.png   the benchmarks that changed most, with each of their rounds

What regressed is what `ndic-bench compare` says; nothing is judged here. By hand, in a
checkout whose benchmarks have run (matplotlib must be importable):

    BENCH_AB_RESULTS=$PWD/ab.json scripts/bench-ab.sh
    BENCH_AB_RESULTS=$PWD/ab.json FIDFAB_EVIDENCE_OUT=/tmp/figures \\
      FIDFAB_EVIDENCE_REVISION=$(git rev-parse HEAD) scripts/fabro/benchmark-evidence.py
"""

import json
import os
import pathlib
import statistics
import subprocess
import sys

INK, MUTED, GRID, AXIS = "#191919", "#666666", "#e7e7e7", "#c2c2c2"
BLUE, LIGHT_BLUE, RED = "#257de0", "#84b9f3", "#dc3c3d"
GATE = 10  # percent: REGRESSION_PCT_THRESHOLD of ndic-bench-core
EXTREMES = 10  # rows of rounds.png on either side


def regressed(row):
    return row["time_regressed"] or row["ratio_regressed"]


def label(row):
    kinds = [kind for kind in ("time", "ratio") if row[f"{kind}_regressed"]]
    mark = f"✕ {' and '.join(kinds)} regressed   " if kinds else ""
    return f"{mark}{row['name']} [{row['config']}]"


def axes(plt, rows, height, title, subtitle):
    """An axis of percent changes, with a row for each label."""
    fig, ax = plt.subplots(figsize=(10, height), layout="constrained")
    ax.set_title(f"{title}\n", loc="left", color=INK, fontsize=13, fontweight="bold")
    ax.text(0, 1, f"{subtitle}\n", transform=ax.transAxes, color=MUTED, fontsize=9, va="bottom", linespacing=0.6)
    ax.set_yticks(range(len(rows)), rows, color=INK, fontsize=9)
    ax.set_ylim(len(rows) - 0.4, -0.6)
    ax.set_xlabel("Change in median time (%): faster to the left, slower to the right", color=MUTED, fontsize=9)
    ax.xaxis.set_major_formatter(lambda x, _: f"{x:+g}" if x else "0")
    ax.tick_params(length=0, labelcolor=MUTED, axis="x")
    ax.tick_params(length=0, axis="y")
    ax.grid(axis="x", color=GRID, linewidth=0.8)
    ax.set_axisbelow(True)
    ax.spines[:].set_visible(False)
    ax.axvline(0, color=AXIS, linewidth=1.2, zorder=1)
    ax.axvline(GATE, color=MUTED, linewidth=1.5, dashes=(4, 2.7), zorder=1)
    ax.annotate(f"time gate +{GATE} %", (GATE, 0), xycoords=("data", "axes fraction"), xytext=(4, 4),
                textcoords="offset points", color=MUTED, fontsize=8)
    return fig, ax


def draw_changes(plt, rows, out):
    families = sorted({row["name"].split("/")[0] for row in rows})
    counts = [sum(row["name"].startswith(f"{family}/") for row in rows) for family in families]
    fig, ax = axes(plt, [f"{family}  ({n})" for family, n in zip(families, counts)], 1.6 + 0.55 * len(families),
                   "Change in median time of every benchmark",
                   "A dot is one benchmark under one config, in the round in which the branch did best")
    for bad, color, marker, name in ((False, BLUE, "o", "no gated regression"), (True, RED, "X", "regressed")):
        points = []
        for y, family in enumerate(families):
            group = sorted((r for r in rows if r["name"].startswith(f"{family}/")), key=lambda r: r["time_change_pct"])
            # Spread over the row's height in a fixed pattern, so that close values stay apart.
            points += [(100 * r["time_change_pct"], y + (i % 5 - 2) * 0.13)
                       for i, r in enumerate(group) if regressed(r) == bad]
        if points:
            ax.scatter(*zip(*points), s=64, color=color, marker=marker, edgecolors="white", linewidths=1.2,
                       label=f"{name} ({len(points)})", zorder=3)
    fig.legend(loc="outside lower right", ncols=2, frameon=False, fontsize=9, labelcolor=INK)
    fig.savefig(out, dpi=110)


def draw_rounds(plt, rows, out):
    ranked = sorted(rows, key=lambda row: row["time_change_pct"])
    if len(ranked) > 2 * EXTREMES:
        ranked = ranked[:EXTREMES] + ranked[-EXTREMES:]
    fig, ax = axes(plt, [label(row) for row in ranked], 1.8 + 0.3 * len(ranked),
                   "Every round of the benchmarks that changed most",
                   f"The {len(ranked)} at the two ends, fastest first; a time regression is slower in every round")
    for y, row in enumerate(ranked):
        rounds = [100 * change for change in row["changes"]]
        ax.plot([min(rounds), max(rounds)], [y, y], color=LIGHT_BLUE, linewidth=2, solid_capstyle="round", zorder=2)
        ax.scatter(rounds, [y] * len(rounds), s=36, color=LIGHT_BLUE, edgecolors="white", linewidths=1,
                   label="a round" if y == 0 else None, zorder=3)
    for bad, color, marker, name in ((False, BLUE, "o", "the round reported"), (True, RED, "X", "the round reported, regressed")):
        points = [(100 * row["time_change_pct"], y) for y, row in enumerate(ranked) if regressed(row) == bad]
        if points:
            ax.scatter(*zip(*points), s=64, color=color, marker=marker, edgecolors="white", linewidths=1.2, label=name, zorder=4)
    fig.legend(loc="outside lower right", ncols=3, frameon=False, fontsize=9, labelcolor=INK)
    fig.savefig(out, dpi=110)


def moved_since(results, path):
    """What the summary must say where the code it describes is not the code that was measured."""
    revision = os.environ["FIDFAB_EVIDENCE_REVISION"]
    # In the repository the results lie in: a producer's own checkout has no history.
    diff = subprocess.run(["git", "-C", str(path.parent), "diff", "--name-only", results["head"], revision, "--",
                           *(f":/{p}" for p in results["paths"])], capture_output=True, text=True, check=False)
    if diff.returncode:
        return ". Whether the benchmarked code changed since is not known"
    changed = len(diff.stdout.splitlines())
    return f". NOT the code of this summary: {changed} benchmarked file(s) changed since" if changed else ""


def main():
    path = pathlib.Path(os.environ.get("BENCH_AB_RESULTS") or os.environ["FIDFAB_EVIDENCE_PARAM_RESULTS"])
    out = pathlib.Path(os.environ["FIDFAB_EVIDENCE_OUT"])
    if not path.is_file():
        sys.exit(f"no {path}: the benchmarks did not run, or broke before they had a result")
    results = json.loads(path.read_text())
    rows = results["rows"]
    timed = [row for row in rows if row["time_change_pct"] is not None]
    sizes = [round(100 * (row["ratio"] / row["baseline_ratio"] - 1), 2) for row in rows if row["ratio"] and row["baseline_ratio"]]
    changes = [round(100 * row["time_change_pct"], 2) for row in timed]

    metrics = [{"name": "Benchmarks compared", "value": len(timed)},
               {"name": "Regressed on time", "value": sum(r["time_regressed"] for r in rows), "lower_is_better": True},
               {"name": "Regressed on compression ratio", "value": sum(r["ratio_regressed"] for r in rows), "lower_is_better": True}]
    for name, values in (("Median change in time", changes), ("Median change in compressed size", sizes)):
        if values:
            metrics.append({"name": name, "value": round(statistics.median(values), 2), "unit": "%", "samples": values, "lower_is_better": True})

    images = []
    if timed:
        import matplotlib
        matplotlib.use("Agg")
        from matplotlib import pyplot as plt
        plt.rcParams["font.family"] = "sans-serif"
        out.mkdir(parents=True, exist_ok=True)
        draw_changes(plt, timed, out / "changes.png")
        draw_rounds(plt, timed, out / "rounds.png")
        summary = (f"{len(timed)} benchmarks, median {statistics.median(changes):+.1f} %, "
                   f"from {min(changes):+.1f} to {max(changes):+.1f} %; {sum(map(regressed, timed))} regressed.")
        images = [{"path": "changes.png", "title": "Change in median time of every benchmark, by workload family", "alt": summary},
                  {"path": "rounds.png", "title": "Every round of the benchmarks that changed most", "alt": summary}]

    commits = f"base {results['base'][:7]} and branch {results['head'][:7]}"
    # Without a period at the end: the report adds it.
    if results["rounds"]:
        conditions = (f"{commits}, measured in {results['rounds']} alternating rounds on one machine; each benchmark is "
                      f"shown in the round in which the branch did best")
    else:
        conditions = f"no benchmarked path differs between {commits}, so nothing was measured"
    conditions += moved_since(results, path)
    (out / "evidence.json").write_text(json.dumps({"metrics": metrics, "images": images, "conditions": conditions}))


if __name__ == "__main__":
    main()
