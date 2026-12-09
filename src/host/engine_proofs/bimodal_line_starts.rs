//! `has_bimodal_line_starts` answers as it always did without holding a copy
//! of the page's spans: it sorts the (y, x) of each span, not a clone of the
//! span. The answer is compared here with the function as it was, copied
//! unchanged, on pages where it is true and where it is false, and the bytes
//! it takes are bounded in a way the old function does not keep.

use super::own_process::alone;
use crate::document::PdfDocument;
use crate::geometry::Rect;
use crate::host::heap;
use crate::layout::TextSpan;

/// The function as it was before: a clone of every span, sorted, read for its
/// y and x.
#[allow(clippy::all)]
fn reference_has_bimodal_line_starts(spans: &[crate::layout::TextSpan]) -> bool {
    const Y_BAND: f32 = 2.0;
    const BIN_PT: f32 = 5.0;
    const MIN_PEAK_COUNT: usize = 4;
    const MIN_GUTTER_PT: f32 = 30.0;

    if spans.len() < 24 {
        return false;
    }

    // Cluster spans into lines by Y (descending so top-of-page first).
    let mut lines: Vec<(f32, f32)> = Vec::new(); // (y, line_x_min)
    let mut sorted = spans.to_vec();
    sorted.sort_by(|a, b| {
        crate::utils::safe_float_cmp(b.bbox.y, a.bbox.y)
            .then_with(|| crate::utils::safe_float_cmp(a.bbox.x, b.bbox.x))
    });

    let mut current_y: Option<f32> = None;
    let mut current_xmin: f32 = f32::INFINITY;
    for s in &sorted {
        match current_y {
            Some(y) if (y - s.bbox.y).abs() <= Y_BAND => {
                current_xmin = current_xmin.min(s.bbox.x);
            },
            _ => {
                if let Some(y) = current_y {
                    if current_xmin.is_finite() {
                        lines.push((y, current_xmin));
                    }
                }
                current_y = Some(s.bbox.y);
                current_xmin = s.bbox.x;
            },
        }
    }
    if let Some(y) = current_y {
        if current_xmin.is_finite() {
            lines.push((y, current_xmin));
        }
    }
    if lines.len() < 16 {
        return false;
    }

    // Bin line-start X positions.
    let xmin = lines.iter().map(|(_, x)| *x).fold(f32::INFINITY, f32::min);
    let xmax = lines
        .iter()
        .map(|(_, x)| *x)
        .fold(f32::NEG_INFINITY, f32::max);
    if !(xmin.is_finite() && xmax.is_finite()) || xmax - xmin < MIN_GUTTER_PT {
        return false;
    }
    let bin_count = (((xmax - xmin) / BIN_PT).ceil() as usize).max(1);
    if bin_count > 4096 {
        return false; // degenerate CTM
    }
    let mut hist = vec![0usize; bin_count];
    for (_, x) in &lines {
        let idx = (((x - xmin) / BIN_PT) as usize).min(bin_count - 1);
        hist[idx] += 1;
    }

    // Scan for ≥ 2 peaks (count ≥ MIN_PEAK_COUNT) with a long
    // zero-count run between them.
    let mut peaks: Vec<usize> = Vec::new(); // bin indices (peak center)
    let mut in_peak = false;
    let mut peak_start = 0usize;
    for (i, &c) in hist.iter().enumerate() {
        if c >= MIN_PEAK_COUNT {
            if !in_peak {
                peak_start = i;
                in_peak = true;
            }
        } else if c == 0 && in_peak {
            peaks.push((peak_start + i.saturating_sub(1)) / 2);
            in_peak = false;
        }
    }
    if in_peak {
        peaks.push((peak_start + hist.len() - 1) / 2);
    }
    if peaks.len() < 2 {
        return false;
    }

    // Check gutter: at least one pair of consecutive peaks must
    // have ≥ MIN_GUTTER_PT zero-count between them.
    let gutter_bins = (MIN_GUTTER_PT / BIN_PT) as usize;
    for w in peaks.windows(2) {
        let a = w[0];
        let b = w[1];
        if b <= a {
            continue;
        }
        let zeros = hist[a + 1..b].iter().filter(|&&c| c == 0).count();
        if zeros >= gutter_bins {
            return true;
        }
    }
    false
}

fn span_at(x: f32, y: f32) -> TextSpan {
    TextSpan { text: "word".to_string(), bbox: Rect::new(x, y, 20.0, 10.0), ..TextSpan::default() }
}

fn xorshift(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// Two columns whose lines sit on different baselines, so each line starts at
/// one of two places: the page the function answers true for.
fn two_columns(lines: usize) -> Vec<TextSpan> {
    let mut spans = Vec::new();
    for i in 0..lines {
        let y = 700.0 - 12.0 * i as f32;
        for k in 0..3 {
            spans.push(span_at(50.0 + 25.0 * k as f32, y));
            spans.push(span_at(330.0 + 25.0 * k as f32, y - 6.0));
        }
    }
    spans
}

/// One column: every line starts at the same place, so false.
fn one_column(lines: usize) -> Vec<TextSpan> {
    let mut spans = Vec::new();
    for i in 0..lines {
        let y = 700.0 - 12.0 * i as f32;
        for k in 0..4 {
            spans.push(span_at(50.0 + 25.0 * k as f32, y));
        }
    }
    spans
}

/// Line starts anywhere in the width, from a fixed seed, on a few rows that
/// many spans share, and some spans at the same place twice: ties in both
/// keys of the sort.
fn scattered(seed: u64, runs: usize, rows: u64, places: u64) -> Vec<TextSpan> {
    let mut state = seed;
    (0..runs)
        .map(|_| {
            let y = 700.0 - 12.0 * (xorshift(&mut state) % rows) as f32;
            let x = 40.0 + 5.0 * (xorshift(&mut state) % places) as f32;
            span_at(x, y)
        })
        .collect()
}

fn shuffled(mut spans: Vec<TextSpan>, seed: u64) -> Vec<TextSpan> {
    let mut state = seed;
    for i in (1..spans.len()).rev() {
        spans.swap(i, (xorshift(&mut state) % (i as u64 + 1)) as usize);
    }
    spans
}

/// The answer on pages of every kind is the old function's, in the order the
/// spans arrive and in any other. Both answers occur, so the comparison is not
/// one of a function that always says the same.
#[test]
fn the_bimodal_answer_is_the_one_the_clone_gave() {
    let mut pages = vec![
        ("two columns", two_columns(60)),
        ("two columns, few lines", two_columns(9)),
        ("one column", one_column(60)),
        ("one column, 5 spans", one_column(1)),
        ("empty", Vec::new()),
    ];
    for seed in 1..=6u64 {
        pages.push(("scattered", scattered(seed, 400, 40, 60)));
        pages.push(("scattered on few rows", scattered(seed + 100, 400, 3, 60)));
        pages.push(("scattered on few places", scattered(seed + 200, 400, 40, 3)));
        pages.push(("shuffled two columns", shuffled(two_columns(60), seed)));
    }
    let (mut yes, mut no) = (0, 0);
    for (name, spans) in &pages {
        let now = PdfDocument::has_bimodal_line_starts(spans);
        let then = reference_has_bimodal_line_starts(spans);
        assert_eq!(now, then, "{name}");
        if now {
            yes += 1;
        } else {
            no += 1;
        }
    }
    assert!(yes >= 7 && no >= 7, "{yes} pages answered true and {no} false");
    assert!(PdfDocument::has_bimodal_line_starts(&two_columns(60)));
    assert!(!PdfDocument::has_bimodal_line_starts(&one_column(60)));
}

/// On a page of 100,000 runs the function takes at most 32 bytes a run and
/// 256 KiB at its peak, the (y, x) pairs it sorts and the lines it keeps; the
/// function it replaced takes more than that on the same page, so the bound is
/// one only the new one keeps. No Dart battery can observe this: the answer is
/// the same, and only the allocator counter of the engine sees the copy.
#[test]
fn has_bimodal_line_starts_copies_no_span() {
    alone(module_path!(), "has_bimodal_line_starts_copies_no_span", || {
        const RUNS: usize = 100_000;
        const BYTES_A_RUN: usize = 32;
        const C: usize = 256 * 1024;
        let bound = RUNS * BYTES_A_RUN + C;
        let spans = scattered(9, RUNS, 4_000, 60);
        let (now, new_peak) = heap::growth(|| PdfDocument::has_bimodal_line_starts(&spans));
        let (then, old_peak) = heap::growth(|| reference_has_bimodal_line_starts(&spans));
        println!("{RUNS} runs: {new_peak} bytes (was {old_peak}), bound {bound}");
        assert_eq!(now, then);
        assert!(new_peak <= bound, "{new_peak} bytes, over {bound}");
        assert!(old_peak > bound, "the old function took {old_peak}, not over {bound}");
    });
}
