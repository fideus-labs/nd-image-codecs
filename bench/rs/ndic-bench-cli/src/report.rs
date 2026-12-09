//! Report rendering for `ndic-bench`: records (a plain run) and diff rows
//! (a run or compare against a baseline) in ascii / markdown / json / csv.
//!
//! Every format but one renders a comparison as a table with a row per
//! benchmark. Markdown is what a pull request is shown, and there a hundred
//! rows that all say `ok` bury the one that does not: it renders
//! [`pull_request`] instead.

use core::fmt::NumBuffer;

use ndic_bench_core::{BenchRecord, DiffRow};

use crate::chart::{self, Mark, Quartiles};

/// Render nanoseconds human-readably.
#[allow(clippy::cast_precision_loss)]
fn fmt_ns(ns: u64) -> String {
    let ns_f = ns as f64;
    if ns >= 1_000_000_000 {
        format!("{:.2} s", ns_f / 1e9)
    } else if ns >= 1_000_000 {
        format!("{:.2} ms", ns_f / 1e6)
    } else if ns >= 1_000 {
        format!("{:.2} µs", ns_f / 1e3)
    } else {
        // The one integer branch of the table's busiest cell — every record
        // renders three of these (median, min, max), and the sub-microsecond
        // rows are the block-coder and wavelet lanes, i.e. most of a run.
        // `format_into` writes the digits into a stack `NumBuffer`, so the
        // only allocation left is the returned `String`, sized exactly.
        let mut buf = NumBuffer::new();
        let digits = ns.format_into(&mut buf);
        let mut out = String::with_capacity(digits.len() + 3);
        out.push_str(digits);
        out.push_str(" ns");
        out
    }
}

fn fmt_ratio(ratio: Option<f64>) -> String {
    ratio.map_or_else(|| "-".to_owned(), |r| format!("{r:.4}"))
}

/// Render a fraction as a signed percentage (`0.25` is `+25.0 %`).
fn fmt_pct(fraction: f64) -> String {
    format!("{:+.1} %", fraction * 100.0)
}

/// A row's change in median time: `new` when the base has no record of it,
/// and `n/a` when its base median is zero, which no change is a percent of.
fn fmt_change(row: &DiffRow) -> String {
    match (row.time_change_pct, row.baseline_median_ns) {
        (Some(fraction), _) => fmt_pct(fraction),
        (None, None) => "new".to_owned(),
        (None, Some(_)) => "n/a".to_owned(),
    }
}

/// The status column honors the **active gate**: only regressions of a gated
/// kind shout. A threshold exceeded on an ungated kind renders as an `ok`
/// annotation instead — against records from another machine, such as the
/// committed snapshot under `bench/baselines/`, the time thresholds are not
/// meaningful (`--gate ratio`; see `docs/development/benchmarking.md`).
fn row_status(row: &DiffRow, gate: crate::Gate) -> String {
    match (
        row.time_regressed && gate.gates_time(),
        row.ratio_regressed && gate.gates_ratio(),
    ) {
        (true, true) => "TIME+RATIO-REGRESSED".to_owned(),
        (true, false) => "TIME-REGRESSED".to_owned(),
        (false, true) => "RATIO-REGRESSED".to_owned(),
        (false, false) => {
            let mut ungated = Vec::new();
            if row.time_regressed && !gate.gates_time() {
                ungated.push("time n/a");
            }
            if row.ratio_regressed && !gate.gates_ratio() {
                ungated.push("ratio n/a");
            }
            if ungated.is_empty() {
                "ok".to_owned()
            } else {
                format!("ok ({}: ungated)", ungated.join(", "))
            }
        }
    }
}

/// A trailing note for the human-readable formats when thresholds were
/// exceeded on kinds the active gate does not hold, or, with `times_shown`,
/// when the report shows time changes that the gate does not hold at all.
fn ungated_note(rows: &[DiffRow], gate: crate::Gate, times_shown: bool) -> Option<String> {
    let time = !gate.gates_time() && (times_shown || rows.iter().any(|r| r.time_regressed));
    let ratio = !gate.gates_ratio() && rows.iter().any(|r| r.ratio_regressed);
    let kinds = match (time, ratio) {
        (true, true) => "time and ratio",
        (true, false) => "time",
        (false, true) => "ratio",
        (false, false) => return None,
    };
    Some(format!(
        "note: {kinds} changes are informational only — that gate is not active for this \
         comparison (timing is not comparable across machine classes; \
         see docs/development/benchmarking.md)"
    ))
}

/// Render plain records (no baseline) in the given format.
pub fn records(records: &[BenchRecord], format: crate::Format) -> String {
    let header = ["config", "benchmark", "median", "min", "max", "ratio"];
    let rows: Vec<[String; 6]> = records
        .iter()
        .map(|r| {
            [
                r.config.clone(),
                r.name.clone(),
                fmt_ns(r.median_ns),
                fmt_ns(r.min_ns),
                fmt_ns(r.max_ns),
                fmt_ratio(r.ratio()),
            ]
        })
        .collect();
    match format {
        crate::Format::Json => serde_json::to_string_pretty(records).expect("records serialize"),
        crate::Format::Both => format!(
            "{}\n{}",
            table(&header, &rows, TableStyle::Ascii),
            serde_json::to_string_pretty(records).expect("records serialize")
        ),
        crate::Format::Ascii => table(&header, &rows, TableStyle::Ascii),
        crate::Format::Markdown => table(&header, &rows, TableStyle::Markdown),
        crate::Format::Csv => table(&header, &rows, TableStyle::Csv),
    }
}

/// The columns of a comparison table.
const DIFF_HEADER: [&str; 8] = [
    "config",
    "benchmark",
    "median",
    "baseline",
    "change",
    "ratio",
    "base ratio",
    "status",
];

/// The cells of a comparison table, one row per diff row.
fn diff_cells<'a>(
    rows: impl IntoIterator<Item = &'a DiffRow>,
    gate: crate::Gate,
) -> Vec<[String; 8]> {
    rows.into_iter()
        .map(|d| {
            [
                d.config.clone(),
                d.name.clone(),
                fmt_ns(d.median_ns),
                d.baseline_median_ns.map_or_else(|| "-".to_owned(), fmt_ns),
                fmt_change(d),
                fmt_ratio(d.ratio),
                fmt_ratio(d.baseline_ratio),
                row_status(d, gate),
            ]
        })
        .collect()
}

/// What a pull request is shown of a comparison: the verdict, a chart of how
/// the times moved with the outliers named, a table of only the rows that did
/// not pass, and a few sentences on those that did. The other formats carry
/// every row.
fn pull_request(rows: &[DiffRow], gate: crate::Gate) -> String {
    let failed: Vec<&DiffRow> = rows.iter().filter(|r| gate.tripped(r)).collect();
    // A new benchmark has nothing to regress against, nor has one without
    // what the gate checks, so neither is counted.
    let gated = rows.iter().filter(|r| gate.holds(r)).count();
    // A gate that checked nothing has not passed anything: no green tick.
    // `tripped` implies `holds`, so nothing failed either.
    let mut parts = vec![if gated == 0 {
        "### Benchmarks: ➖ nothing gated".to_owned()
    } else if failed.is_empty() {
        "### Benchmarks: ✅ no regression".to_owned()
    } else {
        format!("### Benchmarks: ❌ {} of {gated} regressed", failed.len())
    }];
    let marks: Vec<Mark> = rows
        .iter()
        .filter_map(|r| {
            Some(Mark {
                change: change_percent(r)?,
                label: format!("{} [{}]", r.name, r.config),
                failed: gate.tripped(r),
            })
        })
        .collect();
    let chart = chart::render(&marks);
    if let Some(chart) = &chart {
        parts.push(format!("```text\n{}\n```", chart.text));
        if chart.outliers > 0 {
            parts.push(chart::OUTLIER_NOTE.to_owned());
        }
    }
    if !failed.is_empty() {
        parts.push(table(
            &DIFF_HEADER,
            &diff_cells(failed, gate),
            TableStyle::Markdown,
        ));
    }
    parts.push(passed_summary(rows, gate));
    // The chart and the summary lead with time changes, which against
    // another machine's records (`--gate ratio`) mean nothing: whenever
    // they are drawn and time does not gate, the note says so.
    if let Some(note) = ungated_note(rows, gate, chart.is_some()) {
        parts.push(format!("> {note}"));
    }
    parts.join("\n\n")
}

/// A row's change in median time in percent, for the chart, or `None` where
/// `diff` has no change. The medians are divided last rather than
/// `time_change_pct` scaled: `0.29 * 100.0` is `28.999999999999996`, which
/// the chart's whole-percent bins would draw below `+29 %`, while
/// `29.0 * 100.0 / 100.0` is exact, as is every change that is a whole
/// percent of its base, i.e. every one that lies on a bin's edge.
#[allow(clippy::cast_precision_loss)]
fn change_percent(row: &DiffRow) -> Option<f64> {
    row.time_change_pct?;
    let base = row.baseline_median_ns? as f64;
    Some((row.median_ns as f64 - base) * 100.0 / base)
}

/// The rows that passed, in sentences: how many, where their time changes
/// lie, whether a compressed size moved, and how many benchmarks the gate
/// did not check, for want of a base record or of what it compares.
fn passed_summary(rows: &[DiffRow], gate: crate::Gate) -> String {
    // Each row in exactly one group, so the three counts add up to the rows
    // whatever `holds` and `diff` come to agree on.
    let (mut gated, mut new, mut ungated) = (Vec::new(), 0, 0);
    for row in rows {
        if gate.holds(row) {
            gated.push(row);
        } else if row.baseline_median_ns.is_none() {
            new += 1;
        } else {
            ungated += 1;
        }
    }
    if new > 0 && new == rows.len() {
        return "**Every benchmark here is new:** the base has no record of any, so nothing \
                gates them."
            .to_owned();
    }
    let compared = gated.len();
    let passed: Vec<&DiffRow> = gated.into_iter().filter(|r| !gate.tripped(r)).collect();
    let mut sentences = vec![match (passed.len(), compared) {
        (_, 0) if ungated > 0 => "**No benchmark was gated.**".to_owned(),
        (_, 0) => "**No benchmark was compared.**".to_owned(),
        (1, 1) => "**The benchmark passed.**".to_owned(),
        (p, n) if p == n => format!("**All {n} benchmarks passed.**"),
        (0, _) => "**No benchmark passed.**".to_owned(),
        (p, n) => format!("**{p} of {n} benchmarks passed.**"),
    }];

    let mut changes: Vec<f64> = passed.iter().filter_map(|r| r.time_change_pct).collect();
    changes.sort_by(f64::total_cmp);
    // A row whose base median is zero passed on its ratio and has no change
    // in time, so when the changes are fewer than the rows that passed, the
    // sentence on them says how many they are.
    match (changes.len(), passed.len()) {
        (timed, passed) if timed == passed => {}
        (0, 1) => sentences.push("It has no base time to compare.".to_owned()),
        (0, _) => sentences.push("None of them has a base time to compare.".to_owned()),
        (1, _) => sentences.push("1 of them has a base time to compare.".to_owned()),
        (timed, _) => sentences.push(format!("{timed} of them have a base time to compare.")),
    }
    // The quartiles are interpolated, so with a few values they need not
    // bound any of them: they are named for what they are, not as "half".
    match (Quartiles::of(&changes), changes.as_slice()) {
        (Some(quartiles), [min, .., max]) => sentences.push(format!(
            "Their time changed by {} at the median and by {} and {} at the quartiles; \
             all of them lie between {} and {}.",
            fmt_pct(quartiles.median),
            fmt_pct(quartiles.q1),
            fmt_pct(quartiles.q3),
            fmt_pct(*min),
            fmt_pct(*max),
        )),
        (_, [only]) => sentences.push(format!("Its time changed by {}.", fmt_pct(*only))),
        _ => {}
    }

    // Sizes are deterministic, so a ratio that moved at all is the change's
    // doing, however far below the gate's threshold.
    let ratios: Vec<f64> = passed
        .iter()
        .filter_map(|r| match (r.ratio, r.baseline_ratio) {
            (Some(ratio), Some(base)) if base > 0.0 => Some(ratio / base - 1.0),
            _ => None,
        })
        .collect();
    let smaller: Vec<f64> = ratios.iter().copied().filter(|c| *c < 0.0).collect();
    let larger: Vec<f64> = ratios.iter().copied().filter(|c| *c > 0.0).collect();
    // The largest move, to two decimals, and never a bare zero for a move
    // that is not one: a byte more in a megabyte is still the change's doing.
    // It is rounded to the nearest, so it is named as the largest and not as
    // a bound: "at most 1.23 %" would be false of 1.234 %. Rounding up instead
    // would print an exact 1 % as 1.01 %, the float being 1.0000000000000009.
    let largest = |moves: &[f64]| {
        let percent = moves.iter().map(|m| m.abs()).fold(0.0, f64::max) * 100.0;
        match moves.len() {
            _ if percent < 0.01 => "by under 0.01 %".to_owned(),
            1 => format!("by {percent:.2} %"),
            _ => format!("the most by {percent:.2} %"),
        }
    };
    // The ratio is `bytes_out / bytes_in`, so it grows as compression gets
    // worse, the reverse of how "compression ratio" is usually read: the
    // sentence speaks of the compressed size, whose direction is plain, and
    // per input byte, since a fixture whose input grew can shrink the ratio
    // while its output grows.
    let mut kinds = Vec::new();
    match ratios.len() - smaller.len() - larger.len() {
        0 => {}
        unchanged => kinds.push(format!("{unchanged} unchanged")),
    }
    if !smaller.is_empty() {
        kinds.push(format!("{} smaller ({})", smaller.len(), largest(&smaller)));
    }
    if !larger.is_empty() {
        kinds.push(format!("{} larger ({})", larger.len(), largest(&larger)));
    }
    if !kinds.is_empty() {
        sentences.push(format!(
            "Compressed size per input byte: {}.",
            kinds.join(", ")
        ));
    }

    // In practice a timing-only benchmark under `--gate ratio`: its time is
    // in the chart, but nothing could have failed it.
    let lacks = match gate {
        crate::Gate::Time => "no base time to compare",
        crate::Gate::Ratio => "no compression ratio to compare, and only ratios gate here",
        crate::Gate::Both => "neither a base time nor a compression ratio to compare",
    };
    match ungated {
        0 => {}
        1 => sentences.push(format!("1 is not gated: it has {lacks}.")),
        n => sentences.push(format!("{n} are not gated: they have {lacks}.")),
    }

    match new {
        0 => {}
        1 => sentences
            .push("1 is new: the base has no record of it, so nothing gates it.".to_owned()),
        n => sentences.push(format!(
            "{n} are new: the base has no record of them, so nothing gates them."
        )),
    }
    sentences.join(" ")
}

/// Render diff rows (current vs baseline) in the given format. `gate` selects
/// which regression kinds the status column shouts about; the JSON encoding
/// keeps the raw per-kind booleans untouched. Markdown is the one format
/// that does not list every row: see [`pull_request`].
pub fn diffs(rows: &[DiffRow], format: crate::Format, gate: crate::Gate) -> String {
    let table_of = |style| table(&DIFF_HEADER, &diff_cells(rows, gate), style);
    let with_note = |table_text: String| match ungated_note(rows, gate, false) {
        Some(note) => format!("{table_text}\n\n{note}"),
        None => table_text,
    };
    match format {
        crate::Format::Json => serde_json::to_string_pretty(rows).expect("rows serialize"),
        crate::Format::Both => format!(
            "{}\n{}",
            with_note(table_of(TableStyle::Ascii)),
            serde_json::to_string_pretty(rows).expect("rows serialize")
        ),
        crate::Format::Ascii => with_note(table_of(TableStyle::Ascii)),
        crate::Format::Markdown => pull_request(rows, gate),
        crate::Format::Csv => table_of(TableStyle::Csv),
    }
}

#[derive(Clone, Copy)]
enum TableStyle {
    Ascii,
    Markdown,
    Csv,
}

fn table<const N: usize>(header: &[&str; N], rows: &[[String; N]], style: TableStyle) -> String {
    match style {
        TableStyle::Csv => {
            let mut out = header.join(",");
            for row in rows {
                out.push('\n');
                out.push_str(&row.join(","));
            }
            out
        }
        TableStyle::Markdown => {
            let mut lines = vec![
                format!("| {} |", header.join(" | ")),
                format!("|{}", " --- |".repeat(N)),
            ];
            lines.extend(rows.iter().map(|row| format!("| {} |", row.join(" | "))));
            lines.join("\n")
        }
        TableStyle::Ascii => {
            let mut widths = header.map(str::len);
            for row in rows {
                for (w, cell) in widths.iter_mut().zip(row) {
                    *w = (*w).max(cell.chars().count());
                }
            }
            let line = |cells: &[String; N]| {
                cells
                    .iter()
                    .zip(&widths)
                    .map(|(c, w)| format!("{c:w$}"))
                    .collect::<Vec<_>>()
                    .join("  ")
                    .trim_end()
                    .to_owned()
            };
            let mut out = line(&header.map(str::to_owned));
            out.push('\n');
            out.push_str(&widths.map(|w| "-".repeat(w)).join("  "));
            for row in rows {
                out.push('\n');
                out.push_str(&line(row));
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Gate;

    fn row(time_regressed: bool, ratio_regressed: bool) -> DiffRow {
        DiffRow {
            name: "m/n".into(),
            config: "cfg".into(),
            median_ns: 120,
            baseline_median_ns: Some(100),
            time_change_pct: Some(0.2),
            ratio: Some(0.5),
            baseline_ratio: Some(0.4),
            time_regressed,
            ratio_regressed,
        }
    }

    #[test]
    fn ns_rendering_is_unchanged_across_the_unit_boundaries() {
        // `format_into` replaced `format!("{ns} ns")`; the rendered column
        // must be byte-identical, boundaries included.
        assert_eq!(fmt_ns(0), "0 ns");
        assert_eq!(fmt_ns(1), "1 ns");
        assert_eq!(fmt_ns(999), "999 ns");
        assert_eq!(fmt_ns(1_000), "1.00 µs");
        assert_eq!(fmt_ns(999_999), "1000.00 µs");
        assert_eq!(fmt_ns(1_000_000), "1.00 ms");
        assert_eq!(fmt_ns(1_000_000_000), "1.00 s");
    }

    #[test]
    fn status_honors_the_active_gate() {
        assert_eq!(row_status(&row(false, false), Gate::Both), "ok");
        assert_eq!(row_status(&row(true, false), Gate::Both), "TIME-REGRESSED");
        assert_eq!(
            row_status(&row(true, true), Gate::Both),
            "TIME+RATIO-REGRESSED"
        );
        // A ratio-only gate renders time thresholds as informational.
        assert_eq!(
            row_status(&row(true, false), Gate::Ratio),
            "ok (time n/a: ungated)"
        );
        assert_eq!(row_status(&row(true, true), Gate::Ratio), "RATIO-REGRESSED");
        assert_eq!(
            row_status(&row(false, true), Gate::Time),
            "ok (ratio n/a: ungated)"
        );
    }

    #[test]
    fn ungated_note_appears_only_when_relevant() {
        assert!(ungated_note(&[row(false, false)], Gate::Ratio, false).is_none());
        assert!(ungated_note(&[row(true, false)], Gate::Both, false).is_none());
        let note = ungated_note(&[row(true, false)], Gate::Ratio, false).expect("note");
        assert!(note.contains("time changes are informational"), "{note}");
    }

    #[test]
    fn markdown_diffs_carry_the_note_json_stays_raw() {
        let rows = [row(true, false)];
        let md = diffs(&rows, crate::Format::Markdown, Gate::Ratio);
        // Time is not gated here, so the row passed: summed up, not listed.
        assert!(md.contains("✅ no regression"), "{md}");
        assert!(!md.contains("| config |"), "{md}");
        assert!(md.contains("> note:"), "{md}");
        let ascii = diffs(&rows, crate::Format::Ascii, Gate::Ratio);
        assert!(ascii.contains("ok (time n/a: ungated)"), "{ascii}");
        assert!(ascii.contains("\n\nnote:"), "{ascii}");
        let json = diffs(&rows, crate::Format::Json, Gate::Ratio);
        assert!(json.contains("\"time_regressed\": true"), "{json}");
    }

    /// A row that passed with its median `percent` slower than the base's,
    /// 1 µs. The chart reads the medians, the summary the change.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn moved(name: &str, percent: f64) -> DiffRow {
        DiffRow {
            name: name.into(),
            config: "cfg".into(),
            median_ns: (1_000.0 + percent * 10.0).round() as u64,
            baseline_median_ns: Some(1_000),
            time_change_pct: Some(percent / 100.0),
            ratio: None,
            baseline_ratio: None,
            time_regressed: false,
            ratio_regressed: false,
        }
    }

    fn with_ratio(row: DiffRow, ratio: f64, baseline_ratio: f64) -> DiffRow {
        DiffRow {
            ratio: Some(ratio),
            baseline_ratio: Some(baseline_ratio),
            ..row
        }
    }

    fn slow(name: &str) -> DiffRow {
        DiffRow {
            time_regressed: true,
            ..moved(name, 30.0)
        }
    }

    fn new(name: &str) -> DiffRow {
        DiffRow {
            baseline_median_ns: None,
            time_change_pct: None,
            ..moved(name, 0.0)
        }
    }

    /// Five rows that passed, from 2 % faster to 2 % slower.
    fn passing() -> Vec<DiffRow> {
        vec![
            moved("m/a", -2.0),
            moved("m/b", -1.0),
            moved("m/c", 0.0),
            moved("m/d", 1.0),
            moved("m/e", 2.0),
        ]
    }

    /// The lines of a report that belong to a markdown table.
    fn table_lines(report: &str) -> Vec<&str> {
        report.lines().filter(|l| l.starts_with('|')).collect()
    }

    #[test]
    fn a_clean_run_has_a_verdict_a_chart_and_a_summary_but_no_table() {
        let md = diffs(&passing(), crate::Format::Markdown, Gate::Both);
        assert!(
            md.starts_with(
                "### Benchmarks: ✅ no regression\n\n```text\nChange in median time, 5 benchmarks"
            ),
            "{md}"
        );
        assert!(table_lines(&md).is_empty(), "{md}");
        // No outlier, so nothing to explain about names in the chart.
        assert!(!md.contains(chart::OUTLIER_NOTE), "{md}");
        assert!(
            md.ends_with(
                "```\n\n**All 5 benchmarks passed.** Their time changed by +0.0 % at the \
                 median and by -1.0 % and +1.0 % at the quartiles; all of them lie between \
                 -2.0 % and +2.0 %."
            ),
            "{md}"
        );
    }

    #[test]
    fn only_rows_that_did_not_pass_are_tabulated() {
        let mut rows = passing();
        rows.insert(2, slow("m/slow"));
        let md = diffs(&rows, crate::Format::Markdown, Gate::Both);
        assert!(
            md.starts_with("### Benchmarks: ❌ 1 of 6 regressed\n\n"),
            "{md}"
        );
        assert_eq!(
            table_lines(&md),
            [
                "| config | benchmark | median | baseline | change | ratio | base ratio | status |",
                "| --- | --- | --- | --- | --- | --- | --- | --- |",
                "| cfg | m/slow | 1.30 µs | 1.00 µs | +30.0 % | - | - | TIME-REGRESSED |",
            ]
        );
        // It stands apart from the five that passed: the chart names it,
        // drawn solid, and the sentence under the chart says what a name is.
        assert!(md.contains("+30.0 % │█ m/slow [cfg]\n```"), "{md}");
        assert!(md.contains(chart::OUTLIER_NOTE), "{md}");
        assert!(md.contains("**5 of 6 benchmarks passed.**"), "{md}");

        // When none passed, the summary says so in words, not as "0 of 1".
        for failed in [vec![slow("m/slow")], vec![slow("m/x"), slow("m/y")]] {
            let md = diffs(&failed, crate::Format::Markdown, Gate::Both);
            assert!(md.contains("**No benchmark passed.**"), "{md}");
            assert!(!md.contains("0 of"), "{md}");
        }
    }

    #[test]
    fn a_ratio_regression_fails_wherever_its_time_lies() {
        let rows = [
            moved("m/a", -1.0),
            DiffRow {
                ratio_regressed: true,
                ..with_ratio(moved("m/b", 0.5), 0.55, 0.5)
            },
            moved("m/c", 1.0),
        ];
        let md = diffs(&rows, crate::Format::Markdown, Gate::Both);
        assert!(md.contains("❌ 1 of 3 regressed"), "{md}");
        // In the middle of the pack, so a solid cell in a bar, not a name.
        assert!(md.contains("0 … +1 % │█ 1"), "{md}");
        assert_eq!(table_lines(&md).len(), 3, "{md}");
        assert!(
            table_lines(&md)[2].ends_with("| 0.5500 | 0.5000 | RATIO-REGRESSED |"),
            "{md}"
        );
    }

    #[test]
    fn the_summary_counts_ratio_moves_and_new_benchmarks() {
        let mut rows = passing();
        rows[0] = with_ratio(rows[0].clone(), 0.48, 0.5);
        rows[1] = with_ratio(rows[1].clone(), 0.5, 0.5);
        rows[2] = with_ratio(rows[2].clone(), 0.505, 0.5);
        rows.push(slow("m/slow"));
        rows.push(new("m/new"));
        assert_eq!(
            passed_summary(&rows, Gate::Both),
            "**5 of 6 benchmarks passed.** Their time changed by +0.0 % at the median and by \
             -1.0 % and +1.0 % at the quartiles; all of them lie between -2.0 % and +2.0 %. \
             Compressed size per input byte: 1 unchanged, 1 smaller (by 4.00 %), 1 \
             larger (by 1.00 %). 1 is new: the base has no record of it, so nothing gates it."
        );

        // Of several moves, the largest, rounded to the nearest: 1.234 % is
        // 1.23 %, and is not called an upper bound, which 1.23 % is not.
        let several = [
            with_ratio(moved("m/a", 0.0), 0.506_17, 0.5),
            with_ratio(moved("m/b", 1.0), 0.502, 0.5),
        ];
        assert!(
            passed_summary(&several, Gate::Both)
                .ends_with("Compressed size per input byte: 2 larger (the most by 1.23 %)."),
        );

        // One byte more in a megabyte is not rounded away to "0.00 %".
        let byte = with_ratio(moved("m/a", 0.0), 0.500_000_5, 0.5);
        assert!(
            passed_summary(&[byte, moved("m/b", 1.0)], Gate::Both)
                .ends_with("Compressed size per input byte: 1 larger (by under 0.01 %)."),
        );

        // Ratios that all held are one short sentence.
        let held: Vec<DiffRow> = passing()
            .into_iter()
            .map(|r| with_ratio(r, 0.5, 0.5))
            .collect();
        assert!(
            passed_summary(&held, Gate::Both)
                .ends_with("Compressed size per input byte: 5 unchanged.")
        );
    }

    #[test]
    fn a_report_of_new_benchmarks_alone_has_no_chart() {
        let rows = [new("m/x"), new("m/y")];
        // Nothing was checked, so the verdict is not a pass.
        assert_eq!(
            diffs(&rows, crate::Format::Markdown, Gate::Both),
            "### Benchmarks: ➖ nothing gated\n\n**Every benchmark here is new:** the base \
             has no record of any, so nothing gates them."
        );
        assert_eq!(
            diffs(&[], crate::Format::Markdown, Gate::Both),
            "### Benchmarks: ➖ nothing gated\n\n**No benchmark was compared.**"
        );
        assert_eq!(
            passed_summary(&[moved("m/only", 1.5)], Gate::Both),
            "**The benchmark passed.** Its time changed by +1.5 %."
        );
    }

    #[test]
    fn several_new_benchmarks_beside_compared_ones_are_counted() {
        let mut rows = passing();
        rows.push(new("m/x"));
        rows.push(new("m/y"));
        // The new rows are not failures: the five compared all passed.
        let summary = passed_summary(&rows, Gate::Both);
        assert!(
            summary.starts_with("**All 5 benchmarks passed.**"),
            "{summary}"
        );
        assert!(
            summary.ends_with("2 are new: the base has no record of them, so nothing gates them."),
            "{summary}"
        );
        // New rows have no change, so the chart counts only the five.
        let md = diffs(&rows, crate::Format::Markdown, Gate::Both);
        assert!(md.contains("Change in median time, 5 benchmarks"), "{md}");

        // Nor do the verdict and the summary count them among the compared.
        rows.push(slow("m/slow"));
        let md = diffs(&rows, crate::Format::Markdown, Gate::Both);
        assert!(md.contains("❌ 1 of 6 regressed"), "{md}");
        assert!(md.contains("**5 of 6 benchmarks passed.**"), "{md}");
    }

    #[test]
    fn rows_the_gate_cannot_check_are_not_counted_as_passed() {
        // Under `--gate ratio` a benchmark without a compression ratio has
        // nothing that could fail it: not gated, rather than passed.
        let rows = [
            with_ratio(moved("m/a", -1.0), 0.5, 0.5),
            DiffRow {
                ratio_regressed: true,
                ..with_ratio(moved("m/b", 0.0), 0.55, 0.5)
            },
            moved("m/c", 1.0),
            moved("m/d", 2.0),
            new("m/x"),
        ];
        let md = diffs(&rows, crate::Format::Markdown, Gate::Ratio);
        assert!(
            md.starts_with("### Benchmarks: ❌ 1 of 2 regressed"),
            "{md}"
        );
        // Their times are still in the chart.
        assert!(md.contains("Change in median time, 4 benchmarks"), "{md}");
        assert!(
            md.contains(
                "\n\n**1 of 2 benchmarks passed.** Its time changed by -1.0 %. Compressed \
                 size per input byte: 1 unchanged. 2 are not gated: they have no compression ratio to \
                 compare, and only ratios gate here. 1 is new: the base has no record of \
                 it, so nothing gates it.\n\n> note: time changes are informational only"
            ),
            "{md}"
        );
        // The same rows under `--gate both` all have a time to compare.
        let md = diffs(&rows, crate::Format::Markdown, Gate::Both);
        assert!(md.contains("❌ 1 of 4 regressed"), "{md}");
        assert!(md.contains("**3 of 4 benchmarks passed.**"), "{md}");
        assert!(!md.contains("not gated"), "{md}");

        // A comparison in which the gate checks nothing at all: a timing-only
        // workload under `--gate ratio` has no green verdict, only its time.
        let md = diffs(&[moved("m/c", 1.0)], crate::Format::Markdown, Gate::Ratio);
        assert!(
            md.starts_with("### Benchmarks: ➖ nothing gated\n\n```text\n"),
            "{md}"
        );
        assert!(
            md.contains(
                "\n\n**No benchmark was gated.** 1 is not gated: it has no compression ratio \
                 to compare, and only ratios gate here.\n\n> note: time changes"
            ),
            "{md}"
        );
        let zero_base = DiffRow {
            baseline_median_ns: Some(0),
            time_change_pct: None,
            ..moved("m/z", 0.0)
        };
        assert!(
            passed_summary(&[zero_base.clone(), zero_base], Gate::Both).ends_with(
                "2 are not gated: they have neither a base time nor a compression ratio to \
                 compare."
            )
        );
    }

    #[test]
    fn the_quartiles_are_named_as_such() {
        // Interpolated between two values, the quartiles bound neither: the
        // sentence does not claim that half of the rows lie between them.
        assert_eq!(
            passed_summary(&[moved("m/a", 0.0), moved("m/b", 8.0)], Gate::Both),
            "**All 2 benchmarks passed.** Their time changed by +4.0 % at the median and by \
             +2.0 % and +6.0 % at the quartiles; all of them lie between +0.0 % and +8.0 %."
        );
    }

    /// A record of one sample, for `ndic_bench_core::diff` to compare, with
    /// `bytes_out` of 1000 input bytes when it has a compression ratio.
    fn record(name: &str, median_ns: u64, bytes_out: Option<u64>) -> BenchRecord {
        BenchRecord {
            name: name.into(),
            config: "cfg".into(),
            git_hash: String::new(),
            num_samples: 1,
            median_ns,
            min_ns: median_ns,
            max_ns: median_ns,
            raw_ns: vec![median_ns],
            bytes_in: bytes_out.map(|_| 1_000),
            bytes_out,
        }
    }

    #[test]
    fn a_whole_percent_change_lands_in_the_bin_it_opens() {
        // 100 ns to 129 ns is exactly +29 %, but `diff`'s fraction scaled to
        // percent falls short of it, and would be drawn in the bin below.
        let rows = ndic_bench_core::diff(&[record("m/n", 129, None)], &[record("m/n", 100, None)]);
        let scaled = rows[0].time_change_pct.expect("a change") * 100.0;
        assert!(scaled < 29.0, "{scaled}");
        let md = diffs(&rows, crate::Format::Markdown, Gate::Both);
        assert!(md.contains("\n+29 … +30 % │"), "{md}");
        assert!(!md.contains("+28 … +29 %"), "{md}");
    }

    #[test]
    fn a_zero_base_median_has_no_change_and_is_not_new() {
        // The base has a record of `m/z` and `m/r`, but their medians are
        // zero: no change in time, so only their ratios gate them, and `m/r`'s
        // grew by a fifth.
        let rows = ndic_bench_core::diff(
            &[
                record("m/t", 1_010, Some(500)),
                record("m/z", 1_000, Some(500)),
                record("m/r", 1_000, Some(600)),
            ],
            &[
                record("m/t", 1_000, Some(500)),
                record("m/z", 0, Some(500)),
                record("m/r", 0, Some(500)),
            ],
        );
        let md = diffs(&rows, crate::Format::Markdown, Gate::Both);
        assert!(
            md.starts_with("### Benchmarks: ❌ 1 of 3 regressed"),
            "{md}"
        );
        assert_eq!(
            table_lines(&md)[2],
            "| cfg | m/r | 1.00 µs | 0 ns | n/a | 0.6000 | 0.5000 | RATIO-REGRESSED |",
        );
        assert!(
            md.ends_with(
                "**2 of 3 benchmarks passed.** 1 of them has a base time to compare. Its \
                 time changed by +1.0 %. Compressed size per input byte: 2 unchanged."
            ),
            "{md}"
        );
        // `new` is kept for a row the base has no record of, in every table.
        let ascii = diffs(&rows, crate::Format::Ascii, Gate::Both);
        assert!(!ascii.contains("new"), "{ascii}");
        let csv = diffs(
            &ndic_bench_core::diff(&[record("m/n", 1_000, None)], &[]),
            crate::Format::Csv,
            Gate::Both,
        );
        assert!(csv.ends_with("\ncfg,m/n,1.00 µs,-,new,-,-,ok"), "{csv}");

        // The count is given whenever it is not the number that passed.
        let zero_base = |name| {
            with_ratio(
                DiffRow {
                    baseline_median_ns: Some(0),
                    time_change_pct: None,
                    ..moved(name, 0.0)
                },
                0.5,
                0.5,
            )
        };
        let timed = |name, percent| with_ratio(moved(name, percent), 0.5, 0.5);
        assert_eq!(
            passed_summary(
                &[timed("m/a", -1.0), timed("m/b", 1.0), zero_base("m/z")],
                Gate::Both
            ),
            "**All 3 benchmarks passed.** 2 of them have a base time to compare. Their time \
             changed by +0.0 % at the median and by -0.5 % and +0.5 % at the quartiles; all \
             of them lie between -1.0 % and +1.0 %. Compressed size per input byte: 3 \
             unchanged."
        );
        assert_eq!(
            passed_summary(&[zero_base("m/y"), zero_base("m/z")], Gate::Ratio),
            "**All 2 benchmarks passed.** None of them has a base time to compare. \
             Compressed size per input byte: 2 unchanged."
        );
        assert_eq!(
            passed_summary(&[zero_base("m/z")], Gate::Both),
            "**The benchmark passed.** It has no base time to compare. Compressed size per \
             input byte: 1 unchanged."
        );
    }

    #[test]
    fn time_changes_drawn_under_a_gate_without_time_carry_the_note() {
        // No row crossed the time threshold, yet the chart and the summary
        // show time changes that `--gate ratio` does not hold: the note says
        // so. The full table keeps its note for crossed thresholds only.
        let rows: Vec<DiffRow> = passing()
            .into_iter()
            .map(|r| with_ratio(r, 0.5, 0.5))
            .collect();
        let md = diffs(&rows, crate::Format::Markdown, Gate::Ratio);
        assert!(md.contains("Change in median time, 5 benchmarks"), "{md}");
        assert!(
            md.ends_with(
                "Compressed size per input byte: 5 unchanged.\n\n> note: time changes are informational \
                 only — that gate is not active for this comparison (timing is not comparable \
                 across machine classes; see docs/development/benchmarking.md)"
            ),
            "{md}"
        );
        let ascii = diffs(&rows, crate::Format::Ascii, Gate::Ratio);
        assert!(!ascii.contains("note:"), "{ascii}");
        // Where time gates, or where no time is drawn, there is no note.
        let md = diffs(&rows, crate::Format::Markdown, Gate::Both);
        assert!(!md.contains("note:"), "{md}");
        let md = diffs(&[new("m/x")], crate::Format::Markdown, Gate::Ratio);
        assert!(!md.contains("note:"), "{md}");
    }

    #[test]
    fn both_is_the_full_table_with_its_note_then_json() {
        let rows = [row(true, false)];
        let both = diffs(&rows, crate::Format::Both, Gate::Ratio);
        let (text, json) = both
            .split_once(
                "
[",
            )
            .expect("json follows");
        assert!(text.contains("ok (time n/a: ungated)"), "{text}");
        assert!(
            text.ends_with(
                "informational only — that gate is not active for this \
             comparison (timing is not comparable across machine classes; \
             see docs/development/benchmarking.md)"
            ),
            "{text}"
        );
        assert!(!text.contains("> note:"), "{text}");
        assert!(json.contains("\"time_regressed\": true"), "{json}");
        // Without an ungated regression there is no note.
        let plain = diffs(&passing(), crate::Format::Both, Gate::Both);
        assert!(!plain.contains("note:"), "{plain}");
    }

    #[test]
    fn the_other_formats_still_carry_every_row() {
        let mut rows = passing();
        rows.push(slow("m/slow"));
        for format in [crate::Format::Ascii, crate::Format::Csv] {
            let text = diffs(&rows, format, Gate::Both);
            for row in &rows {
                assert!(text.contains(&row.name), "{text}");
            }
            assert!(!text.contains("```"), "{text}");
        }
        let csv = diffs(&rows, crate::Format::Csv, Gate::Both);
        assert_eq!(csv.lines().count(), rows.len() + 1, "{csv}");
    }
}
