//! The chart of a comparison report: how the benchmarks' median times moved,
//! as a text histogram with the outliers taken off its axis and named.
//!
//! It is text because of where it is read. A pull request comment renders an
//! image only from a URL, and the same characters read alike in the comment,
//! in a terminal and in the review file a Fabro stage hands to an agent. The
//! bars run along the line because block characters stacked over several
//! lines show gaps at a comment's line height, and the glyphs are the few
//! every common monospace font has, so the columns hold.
//!
//! An outlier is a change beyond Tukey's outer fences, three interquartile
//! ranges outside the quartiles, and never nearer to them than
//! [`MIN_REACH`]. On the axis one such row would set the scale and flatten
//! every other into a bin or two, so each gets a line of its own with its
//! exact change and its name, and the histogram covers the rest.

/// A change is an outlier when it lies more than this many interquartile
/// ranges outside the quartiles. Tukey's inner fences (1.5) name a tenth of
/// the suite on identical code, which is not a highlight.
const OUTER_FENCE: f64 = 3.0;

/// The least reach of a fence beyond its quartile, in percentage points:
/// half the time gate's threshold. The interquartile range of a pack that
/// barely moved shrinks towards zero, and the fences with it: where most
/// changes are identical, as quantized sub-microsecond timings are, a change
/// of one timer tick would be named. A change this close to the middle half
/// is not one to look at.
const MIN_REACH: f64 = ndic_bench_core::REGRESSION_PCT_THRESHOLD * 100.0 / 2.0;

/// The sentences that go under a chart with outliers, so that a name in it
/// is not read as a failure. They state [`OUTER_FENCE`] and [`MIN_REACH`]:
/// change them together. A fence need not fall on a bin's edge, so the
/// outermost bin's range can take in a named change that its bar does not
/// count: the second sentence says so.
pub const OUTLIER_NOTE: &str = "A line with a name is an outlier: a benchmark whose change lies \
    more than three interquartile ranges, and more than five percentage points, outside the \
    quartiles of all the changes. No bar counts it, even one whose range takes in its change.";

/// Outliers named on one side of the histogram. A longer tail keeps this
/// many, the most extreme, and folds the others into one line.
const NAMED_PER_SIDE: usize = 5;

/// The histogram's bins are widened until there are at most this many.
const MAX_BINS: f64 = 12.0;

/// Cells of the longest bar. Up to this many rows a cell is one benchmark.
const BAR_CELLS: usize = 40;

/// A benchmark that passed.
const PASSED: char = '▒';

/// A benchmark that did not pass.
const FAILED: char = '█';

/// One benchmark's place in the chart.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    /// Change in median time, in percent (`+25.0` is 25 % slower).
    pub change: f64,
    /// What an outlier's line calls it: `<module>/<name> [<config>]`.
    pub label: String,
    /// Whether the benchmark tripped the gate. It is then drawn solid.
    pub failed: bool,
}

/// The rendered chart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chart {
    /// The lines of the chart, for a fenced block.
    pub text: String,
    /// How many benchmarks it shows as outliers.
    pub outliers: usize,
}

/// The quartiles of a set of values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quartiles {
    /// A quarter of the values lie below this.
    pub q1: f64,
    /// Half of the values lie below this.
    pub median: f64,
    /// Three quarters of the values lie below this.
    pub q3: f64,
}

impl Quartiles {
    /// The quartiles of `sorted`, ascending, interpolated linearly between
    /// neighbours. `None` when there are no values.
    pub fn of(sorted: &[f64]) -> Option<Self> {
        if sorted.is_empty() {
            return None;
        }
        // Positions are far below 2^52, and `below` is a whole number within
        // the slice.
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let at = |fraction: f64| {
            let position = (sorted.len() - 1) as f64 * fraction;
            let below = position.floor() as usize;
            let above = (below + 1).min(sorted.len() - 1);
            sorted[below] + (position - position.floor()) * (sorted[above] - sorted[below])
        };
        Some(Self {
            q1: at(0.25),
            median: at(0.5),
            q3: at(0.75),
        })
    }

    /// Tukey's outer fences, at least [`MIN_REACH`] out: a value outside
    /// them is an outlier.
    fn fences(self) -> (f64, f64) {
        let reach = (OUTER_FENCE * (self.q3 - self.q1)).max(MIN_REACH);
        (self.q1 - reach, self.q3 + reach)
    }
}

/// The width in percent of the bins that cover `min..=max` in at most
/// [`MAX_BINS`] of them: the first of 1, 2, 5, 10, 20, 50, … that does. Bins
/// start at multiples of the width, so one edge is always zero and no bin
/// mixes faster with slower.
fn bin_width(min: f64, max: f64) -> f64 {
    let mut decade = 1.0;
    loop {
        for step in [1.0, 2.0, 5.0] {
            let width = step * decade;
            if (max / width).floor() - (min / width).floor() < MAX_BINS {
                return width;
            }
        }
        decade *= 10.0;
    }
}

/// A bin edge: signed, with a bare `0`.
fn edge(percent: f64) -> String {
    if percent == 0.0 {
        "0".to_owned()
    } else {
        format!("{percent:+}")
    }
}

/// A bar of `rows` benchmarks of which `failed` did not pass, at
/// `tallest` rows to [`BAR_CELLS`] cells. Whatever is not zero gets a cell.
fn bar(rows: usize, failed: usize, tallest: usize) -> String {
    let cells = if tallest <= BAR_CELLS {
        rows
    } else {
        (rows * BAR_CELLS).div_ceil(tallest)
    };
    let solid = if rows == 0 {
        0
    } else {
        (failed * cells).div_ceil(rows)
    };
    let mut out = String::with_capacity(cells * FAILED.len_utf8());
    out.extend(std::iter::repeat_n(FAILED, solid));
    out.extend(std::iter::repeat_n(PASSED, cells - solid));
    out
}

/// What follows the count of a bar of `rows` benchmarks of which `failed`
/// did not pass: how many did not, when the bar mixes the two. A scaled bar
/// rounds its split, down to one solid cell for a bin of two at a tallest
/// of eighty, so the cells alone cannot say it.
fn failed_note(rows: usize, failed: usize) -> String {
    if failed > 0 && failed < rows {
        format!(", {failed} did not pass")
    } else {
        String::new()
    }
}

/// One line of the chart before the label column is aligned.
struct Line {
    /// The change, or the range of changes, the line stands for.
    label: String,
    /// What follows the axis.
    body: String,
}

impl Line {
    /// An outlier: its change, its mark and its name.
    fn outlier(mark: &Mark) -> Self {
        Self {
            label: format!("{:+.1} %", mark.change),
            body: format!(
                "{} {}",
                if mark.failed { FAILED } else { PASSED },
                mark.label
            ),
        }
    }

    /// The outliers of one side that are not named, as one bar.
    fn folded(marks: &[&Mark], tallest: usize) -> Option<Self> {
        let (first, last) = (marks.first()?, marks.last()?);
        let failed = marks.iter().filter(|m| m.failed).count();
        Some(Self {
            label: format!("{:+.1} … {:+.1} %", first.change, last.change),
            body: format!(
                "{} {} more outliers{}",
                bar(marks.len(), failed, tallest),
                marks.len(),
                failed_note(marks.len(), failed)
            ),
        })
    }

    /// The gap in the axis between the outliers and the histogram.
    fn gap() -> Self {
        Self {
            label: String::new(),
            body: String::new(),
        }
    }
}

/// The histogram of `pack`, sorted ascending: per bin, its two edges and how
/// many benchmarks fall in it, of which how many did not pass.
fn bins(pack: &[&Mark]) -> Vec<(f64, f64, usize, usize)> {
    let (Some(first), Some(last)) = (pack.first(), pack.last()) else {
        return Vec::new();
    };
    let width = bin_width(first.change, last.change);
    let lowest = (first.change / width).floor();
    // At most MAX_BINS, by the choice of the width; the index is a whole
    // number from zero up because the pack is sorted.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let index = |change: f64| ((change / width).floor() - lowest) as usize;
    let mut counts = vec![(0_usize, 0_usize); index(last.change) + 1];
    for mark in pack {
        let (rows, failed) = &mut counts[index(mark.change)];
        *rows += 1;
        *failed += usize::from(mark.failed);
    }
    let mut from = lowest * width;
    counts
        .into_iter()
        .map(|(rows, failed)| {
            let bin = (from, from + width, rows, failed);
            from += width;
            bin
        })
        .collect()
}

/// Render the chart of `marks`, or `None` when there is nothing to draw.
///
/// Top to bottom is fastest to slowest: the outliers that got faster, the
/// histogram of the rest, the outliers that got slower.
pub fn render(marks: &[Mark]) -> Option<Chart> {
    // A change is a quotient of two medians with a non-zero divisor, so it is
    // finite; the filter keeps the bin search finite whatever is passed in.
    let mut marks: Vec<&Mark> = marks.iter().filter(|m| m.change.is_finite()).collect();
    marks.sort_by(|a, b| {
        a.change
            .total_cmp(&b.change)
            .then_with(|| a.label.cmp(&b.label))
    });
    let changes: Vec<f64> = marks.iter().map(|m| m.change).collect();
    let (low, high) = Quartiles::of(&changes)?.fences();
    // Sorted, so the outliers are what comes before and after the rest.
    let split = marks.partition_point(|m| m.change < low);
    let (faster, rest) = marks.split_at(split);
    let (pack, slower) = rest.split_at(rest.partition_point(|m| m.change <= high));

    // One more than the limit is named rather than folded into a line that
    // would stand for a single benchmark.
    let named = |side: usize| {
        if side > NAMED_PER_SIDE + 1 {
            NAMED_PER_SIDE
        } else {
            side
        }
    };
    let (faster_named, faster_folded) = faster.split_at(named(faster.len()));
    let (slower_folded, slower_named) = slower.split_at(slower.len() - named(slower.len()));

    let bins = bins(pack);
    let tallest = bins
        .iter()
        .map(|bin| bin.2)
        .chain([faster_folded.len(), slower_folded.len()])
        .max()
        .unwrap_or(0);
    let edges: Vec<(String, String)> = bins.iter().map(|b| (edge(b.0), edge(b.1))).collect();
    let edge_width = edges
        .iter()
        .map(|(from, to)| from.len().max(to.len()))
        .max()
        .unwrap_or(0);

    let mut lines: Vec<Line> = faster_named.iter().map(|m| Line::outlier(m)).collect();
    lines.extend(Line::folded(faster_folded, tallest));
    if !faster.is_empty() {
        lines.push(Line::gap());
    }
    for ((from, to), &(_, _, rows, failed)) in edges.iter().zip(&bins) {
        let bar = bar(rows, failed, tallest);
        lines.push(Line {
            label: format!("{from:>edge_width$} … {to:>edge_width$} %"),
            body: if rows == 0 {
                bar
            } else {
                format!("{bar} {rows}{}", failed_note(rows, failed))
            },
        });
    }
    if !slower.is_empty() {
        lines.push(Line::gap());
    }
    lines.extend(Line::folded(slower_folded, tallest));
    lines.extend(slower_named.iter().map(|m| Line::outlier(m)));

    let label_width = lines
        .iter()
        .map(|line| line.label.chars().count())
        .max()
        .unwrap_or(0);
    let mut text = vec![format!(
        "Change in median time, {} {}: faster at the top, slower at the bottom",
        marks.len(),
        if marks.len() == 1 {
            "benchmark"
        } else {
            "benchmarks"
        }
    )];
    if marks.iter().any(|m| m.failed) {
        text.push(format!(
            "{PASSED} no gated regression   {FAILED} did not pass"
        ));
    }
    text.push(String::new());
    text.extend(lines.iter().map(|line| {
        let axis = if line.label.is_empty() { ':' } else { '│' };
        format!("{:>label_width$} {axis}{}", line.label, line.body)
            .trim_end()
            .to_owned()
    }));
    Some(Chart {
        text: text.join("\n"),
        outliers: faster.len() + slower.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(change: f64) -> Mark {
        Mark {
            change,
            label: format!("m/{change} [cfg]"),
            failed: false,
        }
    }

    fn failed(change: f64) -> Mark {
        Mark {
            failed: true,
            ..mark(change)
        }
    }

    /// Forty changes from -1 % up to just under +1 %, twenty to a bin.
    fn pack() -> Vec<Mark> {
        (0..40).map(|i| mark(f64::from(i) / 20.0 - 1.0)).collect()
    }

    #[test]
    fn quartiles_interpolate_between_neighbours() {
        let quartiles = |q1, median, q3| Some(Quartiles { q1, median, q3 });
        assert_eq!(Quartiles::of(&[]), None);
        assert_eq!(Quartiles::of(&[7.0]), quartiles(7.0, 7.0, 7.0));
        assert_eq!(Quartiles::of(&[0.0, 10.0]), quartiles(2.5, 5.0, 7.5));
        assert_eq!(
            Quartiles::of(&[1.0, 2.0, 3.0, 4.0, 5.0]),
            quartiles(2.0, 3.0, 4.0)
        );
    }

    #[test]
    fn nothing_to_draw_is_no_chart() {
        assert_eq!(render(&[]), None);
        // Not a change `diff` can produce; it must not hang the bin search.
        assert_eq!(render(&[mark(f64::NAN), mark(f64::INFINITY)]), None);
    }

    #[test]
    fn a_small_pack_is_a_cell_a_benchmark() {
        let marks = [-1.5, -0.5, -0.2, 0.3, 0.4, 1.7].map(mark);
        let chart = render(&marks).expect("chart");
        assert_eq!(chart.outliers, 0);
        assert_eq!(
            chart.text,
            "Change in median time, 6 benchmarks: faster at the top, slower at the bottom\n\
             \n\
             -2 … -1 % │▒ 1\n\
             -1 …  0 % │▒▒ 2\n\
             \x200 … +1 % │▒▒ 2\n\
             +1 … +2 % │▒ 1"
        );
    }

    #[test]
    fn outliers_leave_the_histogram_and_are_named() {
        // Whatever order the rows come in, the chart is sorted.
        let mut marks = vec![
            Mark {
                label: "a/slow [cfg]".into(),
                ..failed(30.0)
            },
            Mark {
                label: "a/fast [cfg]".into(),
                ..mark(-46.6)
            },
        ];
        marks.extend([1.7, 0.4, 0.3, -0.2, -0.5, -1.5].map(mark));
        let chart = render(&marks).expect("chart");
        assert_eq!(chart.outliers, 2);
        // The histogram is the one of the test above: neither outlier
        // stretched its axis.
        assert_eq!(
            chart.text,
            "Change in median time, 8 benchmarks: faster at the top, slower at the bottom\n\
             ▒ no gated regression   █ did not pass\n\
             \n\
             \x20 -46.6 % │▒ a/fast [cfg]\n\
             \x20         :\n\
             -2 … -1 % │▒ 1\n\
             -1 …  0 % │▒▒ 2\n\
             \x200 … +1 % │▒▒ 2\n\
             +1 … +2 % │▒ 1\n\
             \x20         :\n\
             \x20 +30.0 % │█ a/slow [cfg]"
        );
    }

    #[test]
    fn a_pack_that_moved_as_one_has_no_outliers_and_shows_what_failed() {
        let marks = [
            mark(20.1),
            mark(20.5),
            failed(20.9),
            failed(21.5),
            failed(22.5),
        ];
        let chart = render(&marks).expect("chart");
        assert_eq!(chart.outliers, 0);
        assert_eq!(
            chart.text,
            "Change in median time, 5 benchmarks: faster at the top, slower at the bottom\n\
             ▒ no gated regression   █ did not pass\n\
             \n\
             +20 … +21 % │█▒▒ 3, 1 did not pass\n\
             +21 … +22 % │█ 1\n\
             +22 … +23 % │█ 1"
        );
    }

    #[test]
    fn a_single_benchmark_is_one_bar() {
        let chart = render(&[mark(1.5)]).expect("chart");
        assert_eq!(chart.outliers, 0);
        assert_eq!(
            chart.text,
            "Change in median time, 1 benchmark: faster at the top, slower at the bottom\n\
             \n\
             +1 … +2 % │▒ 1"
        );
    }

    #[test]
    fn identical_changes_are_one_bin() {
        // A comparison of a tree with itself: the fences collapse onto the
        // one value and nothing lies outside them.
        let chart = render(&[0.0, 0.0, 0.0].map(mark)).expect("chart");
        assert_eq!(chart.outliers, 0);
        assert!(chart.text.ends_with("\n 0 … +1 % │▒▒▒ 3"), "{}", chart.text);
    }

    #[test]
    fn bins_widen_until_at_most_twelve_remain() {
        let labels = |marks: &[Mark]| -> Vec<String> {
            let chart = render(marks).expect("chart");
            chart
                .text
                .lines()
                .skip(2)
                .filter_map(|line| Some(line.split_once(" │")?.0.trim().to_owned()))
                .collect()
        };
        // -3 … +4 fits in bins of 1 %.
        let narrow = labels(&[-2.5, -0.5, 0.5, 3.5].map(mark));
        assert_eq!(narrow.len(), 7, "{narrow:?}");
        assert_eq!(narrow[0], "-3 … -2 %");
        // -8 … +10 does not, nor would it in bins of 1 %: 2 %.
        let wider = labels(&[-7.5, -0.5, 0.5, 9.5].map(mark));
        assert_eq!(wider.len(), 9, "{wider:?}");
        // Edges are aligned to the widest of them, `+10`.
        assert_eq!(wider[0], "-8 …  -6 %");
        assert_eq!(wider[8], "+8 … +10 %");
        // An edge is always zero, so no bin holds both faster and slower.
        assert_eq!(wider[3], "-2 …   0 %");
        // -40 … +50 takes bins of 10 %.
        let wide = labels(&[-35.0, -5.0, 5.0, 45.0].map(mark));
        assert_eq!(wide.len(), 9, "{wide:?}");
        assert_eq!(wide[0], "-40 … -30 %");
    }

    #[test]
    fn long_bars_are_scaled_and_keep_a_cell_for_one_benchmark() {
        let mut marks: Vec<Mark> = (0..60).map(|i| mark(f64::from(i) / 60.0)).collect();
        marks.extend((0..30).map(|i| mark(1.0 + f64::from(i) / 30.0)));
        marks.push(mark(2.5));
        let chart = render(&marks).expect("chart");
        assert_eq!(chart.outliers, 0);
        let lines: Vec<&str> = chart.text.lines().skip(2).collect();
        assert_eq!(
            lines,
            [
                format!(" 0 … +1 % │{} 60", "▒".repeat(40)),
                format!("+1 … +2 % │{} 30", "▒".repeat(20)),
                "+2 … +3 % │▒ 1".to_owned(),
            ]
        );
    }

    #[test]
    fn a_scaled_bar_that_mixes_passed_and_failed_says_how_many_failed() {
        // Eighty in the tallest bin: a bin of two is one cell, which cannot
        // show one passed and one failed. The count beside it does.
        let mut marks: Vec<Mark> = (0..80).map(|i| mark(f64::from(i) / 80.0)).collect();
        marks.extend([mark(1.2), failed(1.6)]);
        let chart = render(&marks).expect("chart");
        assert_eq!(chart.outliers, 0);
        let lines: Vec<&str> = chart.text.lines().skip(3).collect();
        assert_eq!(
            lines,
            [
                format!(" 0 … +1 % │{} 80", "▒".repeat(40)),
                "+1 … +2 % │█ 2, 1 did not pass".to_owned(),
            ]
        );
    }

    #[test]
    fn a_long_tail_of_outliers_is_folded_into_one_line() {
        let slow = |change: f64| Mark {
            label: format!("slow/{change} [cfg]"),
            ..mark(change)
        };
        // One more than the limit: all six are named.
        let mut marks = pack();
        marks.extend([10.0, 11.0, 12.0, 13.0, 14.0, 15.0].map(slow));
        let chart = render(&marks).expect("chart");
        assert_eq!(chart.outliers, 6);
        assert!(!chart.text.contains("more outliers"), "{}", chart.text);
        assert_eq!(chart.text.matches("slow/").count(), 6, "{}", chart.text);

        // Eight: the five most extreme by name, the three nearest the
        // histogram as one bar that still shows which of them failed.
        let mut marks = pack();
        marks.extend([10.0, 12.0, 13.0, 14.0, 15.0, 16.0, 17.0].map(slow));
        marks.push(Mark {
            failed: true,
            ..slow(11.0)
        });
        let chart = render(&marks).expect("chart");
        assert_eq!(chart.outliers, 8);
        let lines: Vec<&str> = chart.text.lines().skip(3).collect();
        assert_eq!(
            lines,
            [
                "      -1 …  0 % │▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒ 20",
                "       0 … +1 % │▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒ 20",
                "                :",
                "+10.0 … +12.0 % │█▒▒ 3 more outliers, 1 did not pass",
                "        +13.0 % │▒ slow/13 [cfg]",
                "        +14.0 % │▒ slow/14 [cfg]",
                "        +15.0 % │▒ slow/15 [cfg]",
                "        +16.0 % │▒ slow/16 [cfg]",
                "        +17.0 % │▒ slow/17 [cfg]",
            ]
        );
    }

    #[test]
    fn a_long_tail_of_faster_outliers_names_the_most_extreme_first() {
        let fast = |change: f64| Mark {
            label: format!("fast/{change} [cfg]"),
            ..mark(change)
        };
        let mut marks = pack();
        marks.extend([-17.0, -16.0, -15.0, -14.0, -13.0, -12.0, -11.0].map(fast));
        marks.push(Mark {
            failed: true,
            ..fast(-10.0)
        });
        let chart = render(&marks).expect("chart");
        assert_eq!(chart.outliers, 8);
        let lines: Vec<&str> = chart.text.lines().skip(3).collect();
        assert_eq!(
            lines,
            [
                "        -17.0 % │▒ fast/-17 [cfg]",
                "        -16.0 % │▒ fast/-16 [cfg]",
                "        -15.0 % │▒ fast/-15 [cfg]",
                "        -14.0 % │▒ fast/-14 [cfg]",
                "        -13.0 % │▒ fast/-13 [cfg]",
                "-12.0 … -10.0 % │█▒▒ 3 more outliers, 1 did not pass",
                "                :",
                "      -1 …  0 % │▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒ 20",
                "       0 … +1 % │▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒ 20",
            ]
        );
    }

    #[test]
    fn an_empty_pack_has_no_bins() {
        // `render` never passes one (the quartiles lie inside the fences),
        // but the histogram of nothing is nothing, not a panic.
        assert_eq!(bins(&[]), Vec::new());
    }

    #[test]
    fn the_note_states_the_fence() {
        // The sentence under the chart spells the constants out.
        assert!(OUTLIER_NOTE.contains("three interquartile ranges"));
        assert!((OUTER_FENCE - 3.0).abs() < f64::EPSILON);
        assert!(OUTLIER_NOTE.contains("more than five percentage points"));
        assert!((MIN_REACH - 5.0).abs() < f64::EPSILON);
    }

    #[test]
    fn an_outlier_whose_change_lies_in_a_bins_range_is_not_counted_in_it() {
        // The fence (-6.5 %) is not a bin edge: -6.8 % is named, and the bin
        // of -7 to -6 % above the pack counts only -6.2 %. The note says so.
        let mut marks: Vec<Mark> = (0..40).map(|i| mark(-f64::from(i) / 20.0)).collect();
        marks.extend([-6.2, -6.8].map(mark));
        let chart = render(&marks).expect("chart");
        assert_eq!(chart.outliers, 1);
        let lines: Vec<&str> = chart.text.lines().skip(2).take(4).collect();
        assert_eq!(
            lines,
            [
                "   -6.8 % │▒ m/-6.8 [cfg]",
                "          :",
                "-7 … -6 % │▒ 1",
                "-6 … -5 % │",
            ]
        );
        assert!(OUTLIER_NOTE.contains("No bar counts it"));
    }

    #[test]
    fn a_pack_that_barely_moved_names_only_what_lies_five_points_out() {
        // Most changes identical, as quantized timings come: the
        // interquartile range is zero, yet a change of a tick or two stays
        // in the histogram rather than being named.
        let mut marks: Vec<Mark> = [0.0; 23].map(mark).into();
        marks.extend([-2.0, -1.0, -1.0, 1.0, 1.0, 1.0, 2.0].map(mark));
        let chart = render(&marks).expect("chart");
        assert_eq!(chart.outliers, 0);
        let lines: Vec<&str> = chart.text.lines().skip(2).collect();
        assert_eq!(
            lines,
            [
                "-2 … -1 % │▒ 1".to_owned(),
                "-1 …  0 % │▒▒ 2".to_owned(),
                format!(" 0 … +1 % │{} 23", "▒".repeat(23)),
                "+1 … +2 % │▒▒▒ 3".to_owned(),
                "+2 … +3 % │▒ 1".to_owned(),
            ]
        );

        // Five points beyond the quartiles is still the pack; past it, a name.
        marks.extend([mark(5.0), mark(6.0)]);
        let chart = render(&marks).expect("chart");
        assert_eq!(chart.outliers, 1);
        assert!(chart.text.contains("\n+5 … +6 % │▒ 1\n"), "{}", chart.text);
        assert!(
            chart.text.ends_with("+6.0 % │▒ m/6 [cfg]"),
            "{}",
            chart.text
        );
    }
}
