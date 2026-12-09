//! The sort of a page's spans by reading order puts them in the order
//! `slice::sort_by` puts them in, and takes no room for a second copy of them.

use super::own_process::alone;
use crate::extractors::TextExtractor;
use crate::geometry::Rect;
use crate::host::heap;
use crate::host::sort_in_place;
use crate::layout::TextSpan;

fn xorshift(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// `len` spans on `rows` rows and `places` places across, so that many of them
/// tie on both keys of the sort; `sequence` tells the ties apart.
fn spans(seed: u64, len: usize, rows: u64, places: u64) -> Vec<TextSpan> {
    let mut state = seed;
    (0..len)
        .map(|i| {
            let y = 700.0 - 12.0 * (xorshift(&mut state) % rows) as f32 + (xorshift(&mut state) % 3) as f32 * 0.2;
            let x = 40.0 + 5.0 * (xorshift(&mut state) % places) as f32;
            TextSpan { text: format!("s{i}"), bbox: Rect::new(x, y, 20.0, 10.0), sequence: i, ..TextSpan::default() }
        })
        .collect()
}

/// Spans of every size and every degree of tie come out in the order
/// `slice::sort_by` gives them with the same comparison, the ties in the order
/// they came in. No Dart battery can observe this: it sees the text of a page
/// in the order the spans are joined, not which sort put them there.
#[test]
fn the_sort_gives_the_order_of_the_stable_sort() {
    for (seed, len, rows, places) in [
        (1, 0, 5, 5),
        (2, 1, 5, 5),
        (3, 2, 1, 1),
        (4, 3, 2, 2),
        (5, 100, 4, 4),
        (6, 1_000, 3, 500),
        (7, 1_000, 300, 2),
        (8, 5_000, 40, 40),
        (9, 5_000, 1, 1),
        (10, 20_000, 700, 60),
    ] {
        let original = spans(seed, len, rows, places);
        let mut want = original.clone();
        want.sort_by(TextExtractor::reading_order);
        let mut got = original.clone();
        sort_in_place::sort_by(&mut got, TextExtractor::reading_order);
        let want: Vec<(usize, &str)> = want.iter().map(|s| (s.sequence, s.text.as_str())).collect();
        let got: Vec<(usize, &str)> = got.iter().map(|s| (s.sequence, s.text.as_str())).collect();
        assert_eq!(got, want, "{len} spans on {rows} rows and {places} places");
    }
    // Sorted and reversed lists, whose runs the standard sort treats on their own.
    let mut ascending = spans(11, 3_000, 3_000, 1);
    ascending.sort_by(TextExtractor::reading_order);
    let mut descending = ascending.clone();
    descending.reverse();
    for list in [ascending, descending] {
        let mut want = list.clone();
        want.sort_by(TextExtractor::reading_order);
        let mut got = list;
        sort_in_place::sort_by(&mut got, TextExtractor::reading_order);
        assert_eq!(
            got.iter().map(|s| s.sequence).collect::<Vec<_>>(),
            want.iter().map(|s| s.sequence).collect::<Vec<_>>()
        );
    }
}

/// Spans that tie on both keys of the sort keep the order they came in, which
/// is the order of the page's content: the same box with different texts, boxes
/// whose Y differs but rounds alike, and runs of no width drawn over one
/// another. The sequence numbers are a shuffle, so the order the spans came in
/// is not the order of their numbers. Each is compared element by element with
/// `slice::sort_by`, on the text, the sequence and the exact bits of the box.
#[test]
fn spans_that_tie_keep_the_order_they_came_in() {
    let shuffled_sequences = |len: usize, seed: u64| {
        let mut state = seed;
        let mut numbers: Vec<usize> = (0..len).collect();
        for i in (1..len).rev() {
            numbers.swap(i, (xorshift(&mut state) % (i as u64 + 1)) as usize);
        }
        numbers
    };
    let identical_boxes = |len: usize, seed: u64| -> Vec<TextSpan> {
        shuffled_sequences(len, seed)
            .into_iter()
            .enumerate()
            .map(|(i, n)| TextSpan {
                text: format!("t{i}"),
                bbox: Rect::new(72.0, 500.0, 30.0, 10.0),
                sequence: n,
                ..TextSpan::default()
            })
            .collect()
    };
    let rounded_alike = |len: usize, seed: u64| -> Vec<TextSpan> {
        let mut state = seed;
        shuffled_sequences(len, seed + 1)
            .into_iter()
            .enumerate()
            .map(|(i, n)| {
                // 499.6, 500.0, 500.4 all round to 500.
                let y = 499.6 + 0.4 * (xorshift(&mut state) % 3) as f32;
                TextSpan {
                    text: format!("t{i}"),
                    bbox: Rect::new(72.0, y, 30.0, 10.0),
                    sequence: n,
                    ..TextSpan::default()
                }
            })
            .collect()
    };
    let no_width = |len: usize, seed: u64| -> Vec<TextSpan> {
        let mut state = seed;
        shuffled_sequences(len, seed + 2)
            .into_iter()
            .enumerate()
            .map(|(i, n)| {
                let x = 72.0 + 6.0 * (xorshift(&mut state) % 4) as f32;
                TextSpan {
                    text: format!("t{i}"),
                    bbox: Rect::new(x, 500.0, 0.0, 10.0),
                    sequence: n,
                    ..TextSpan::default()
                }
            })
            .collect()
    };
    let key = |s: &TextSpan| (s.text.clone(), s.sequence, s.bbox.x.to_bits(), s.bbox.y.to_bits(), s.bbox.width.to_bits());
    for (name, original) in [
        ("the same box, 4,000 texts", identical_boxes(4_000, 21)),
        ("Y that rounds alike", rounded_alike(4_000, 22)),
        ("no width, four places", no_width(4_000, 23)),
        ("the same box, 2 texts", identical_boxes(2, 24)),
    ] {
        let mut want = original.clone();
        want.sort_by(TextExtractor::reading_order);
        let mut got = original.clone();
        sort_in_place::sort_by(&mut got, TextExtractor::reading_order);
        let (want, got): (Vec<_>, Vec<_>) = (want.iter().map(key).collect(), got.iter().map(key).collect());
        assert_eq!(got, want, "{name}");
        if name == "the same box, 4,000 texts" {
            // Every key ties, so a stable sort changes nothing at all.
            let came: Vec<_> = original.iter().map(key).collect();
            assert_eq!(got, came, "{name}: a tie moved");
        }
    }
}

/// On a page of 20,000 spans the sort takes at most 16 bytes a span and
/// 256 KiB at its peak; `slice::sort_by` on the same spans takes more than
/// that, so the bound is one only the new sort keeps. No Dart battery can
/// observe this: the order is the same, and only the allocator counter of the
/// engine sees the buffer the standard sort asks for.
#[test]
fn the_sort_takes_no_room_for_a_second_copy_of_the_spans() {
    alone(module_path!(), "the_sort_takes_no_room_for_a_second_copy_of_the_spans", || {
        const RUNS: usize = 20_000;
        const BYTES_A_SPAN: usize = 16;
        const C: usize = 256 * 1024;
        let bound = RUNS * BYTES_A_SPAN + C;
        let original = spans(12, RUNS, 700, 60);
        let mut new = original.clone();
        let mut old = original.clone();
        let ((), new_peak) = heap::growth(|| sort_in_place::sort_by(&mut new, TextExtractor::reading_order));
        let ((), old_peak) = heap::growth(|| old.sort_by(TextExtractor::reading_order));
        println!("{RUNS} spans: {new_peak} bytes (slice::sort_by took {old_peak}), bound {bound}");
        assert!(new_peak <= bound, "{new_peak} bytes, over {bound}");
        assert!(old_peak > bound, "slice::sort_by took {old_peak}, not over {bound}");
    });
}
