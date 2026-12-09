//! The sorts and the reorders of a page's spans put them in the order
//! `slice::sort_by`, and a gather by order, put them in, and take no room for a
//! second copy of them.

use super::own_process::alone;
use crate::extractors::TextExtractor;
use crate::geometry::Rect;
use crate::host::heap;
use crate::host::sort_in_place;
use crate::layout::TextSpan;
use std::cmp::Ordering;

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

/// `len` spans whose y and x come from a pool of the values a page can hold:
/// ordinary ones, a signed zero, a value too large for a row band, an infinity
/// and a NaN. The comparisons of the engine have branches for these.
fn spans_with_odd_values(seed: u64, len: usize) -> Vec<TextSpan> {
    const POOL: [f32; 11] =
        [100.0, 100.4, 99.6, 0.0, -0.0, 1.0e30, -1.0e30, f32::INFINITY, f32::NEG_INFINITY, f32::NAN, 250.0];
    let mut state = seed;
    (0..len)
        .map(|i| {
            let y = POOL[(xorshift(&mut state) % 11) as usize];
            let x = POOL[(xorshift(&mut state) % 11) as usize];
            TextSpan { text: format!("o{i}"), bbox: Rect::new(x, y, 20.0, 10.0), sequence: i, ..TextSpan::default() }
        })
        .collect()
}

/// What tells two spans apart, to the bit.
fn key(s: &TextSpan) -> (String, usize, u32, u32, u32) {
    (s.text.clone(), s.sequence, s.bbox.x.to_bits(), s.bbox.y.to_bits(), s.bbox.width.to_bits())
}

/// The comparisons the sorts of the engine use on spans: the single-column
/// order, the row-aware order of the reading-order paths, and the keyed order of
/// the ordered spans.
fn comparisons() -> Vec<(&'static str, fn(&TextSpan, &TextSpan) -> Ordering)> {
    vec![
        ("reading order", TextExtractor::reading_order),
        ("row aware", |a, b| crate::utils::row_aware_span_cmp(a.bbox.y, a.bbox.x, b.bbox.y, b.bbox.x)),
        ("y then x, then sequence", |a, b| {
            crate::utils::safe_float_cmp(b.bbox.y, a.bbox.y)
                .then(crate::utils::safe_float_cmp(a.bbox.x, b.bbox.x))
                .then(a.sequence.cmp(&b.sequence))
        }),
        ("x only", |a, b| crate::utils::safe_float_cmp(a.bbox.x, b.bbox.x)),
    ]
}

/// Spans of every size and every degree of tie come out in the order
/// `slice::sort_by` gives them with the same comparison, the ties in the order
/// they came in, whether the slice is small enough for the standard sort or is
/// sorted by its places (which this forces at every size). No Dart battery can
/// observe this: it sees the text of a page in the order the spans are joined,
/// not which sort put them there.
#[test]
fn the_sorts_give_the_order_of_the_stable_sort() {
    for (name, compare) in comparisons() {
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
            want.sort_by(compare);
            let want: Vec<_> = want.iter().map(key).collect();

            let mut by_size = original.clone();
            sort_in_place::sort_by(&mut by_size, compare);
            let mut by_places = original.clone();
            sort_in_place::sort_by_places(&mut by_places, compare);
            assert_eq!(by_size.iter().map(key).collect::<Vec<_>>(), want, "{name}: {len} spans, by size");
            assert_eq!(by_places.iter().map(key).collect::<Vec<_>>(), want, "{name}: {len} spans, by places");
        }
    }
    // Pages with values the comparisons have branches for, in lists of the sizes
    // that take the sort of places and the sizes that do not.
    for (name, compare) in comparisons() {
        for (seed, len) in [(41, 7), (42, 300), (43, 1_000), (44, 6_000)] {
            let original = spans_with_odd_values(seed, len);
            let mut want = original.clone();
            want.sort_by(compare);
            let mut got = original.clone();
            sort_in_place::sort_by_places(&mut got, compare);
            assert_eq!(got.iter().map(key).collect::<Vec<_>>(), want.iter().map(key).collect::<Vec<_>>(), "{name}: {len} odd spans");
        }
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
        sort_in_place::sort_by_places(&mut got, TextExtractor::reading_order);
        assert_eq!(got.iter().map(key).collect::<Vec<_>>(), want.iter().map(key).collect::<Vec<_>>());
    }
}

/// The keyed sort is `slice::sort_by_key`, ties kept in the order they came in.
#[test]
fn the_keyed_sort_is_the_stable_keyed_sort() {
    for (seed, len, rows, places) in [(21, 0, 3, 3), (22, 50, 2, 2), (23, 3_000, 5, 3), (24, 6_000, 1, 1)] {
        let original = spans(seed, len, rows, places);
        let rank = |s: &TextSpan| (s.bbox.x.round() as i32, (s.sequence % 3) as u8);
        let mut want = original.clone();
        want.sort_by_key(rank);
        let mut got = original.clone();
        sort_in_place::sort_by_key(&mut got, rank);
        assert_eq!(got.iter().map(key).collect::<Vec<_>>(), want.iter().map(key).collect::<Vec<_>>(), "{len}");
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
    for (name, original) in [
        ("the same box, 4,000 texts", identical_boxes(4_000, 21)),
        ("Y that rounds alike", rounded_alike(4_000, 22)),
        ("no width, four places", no_width(4_000, 23)),
        ("the same box, 2 texts", identical_boxes(2, 24)),
    ] {
        let mut want = original.clone();
        want.sort_by(TextExtractor::reading_order);
        let mut got = original.clone();
        sort_in_place::sort_by_places(&mut got, TextExtractor::reading_order);
        let (want, got): (Vec<_>, Vec<_>) = (want.iter().map(key).collect(), got.iter().map(key).collect());
        assert_eq!(got, want, "{name}");
        if name == "the same box, 4,000 texts" {
            // Every key ties, so a stable sort changes nothing at all.
            let came: Vec<_> = original.iter().map(key).collect();
            assert_eq!(got, came, "{name}: a tie moved");
        }
    }
}

/// Reordering by an order is the gather it replaces, for every shape of order:
/// the identity, a reversal, one cycle of every place, a rotation, pairs, and
/// shuffles.
#[test]
fn applying_an_order_is_the_gather_it_replaces() {
    let mut orders: Vec<(String, Vec<usize>)> = Vec::new();
    for len in [0usize, 1, 2, 3, 64, 65, 1_000, 5_000] {
        orders.push((format!("identity {len}"), (0..len).collect()));
        orders.push((format!("reversal {len}"), (0..len).rev().collect()));
        orders.push((format!("one cycle {len}"), (0..len).map(|p| (p + 1) % len.max(1)).collect()));
        orders.push((format!("pairs {len}"), (0..len).map(|p| if len % 2 == 1 && p == len - 1 { p } else { p ^ 1 }).collect()));
        for seed in 1..=3u64 {
            let mut state = seed * 7 + len as u64;
            let mut shuffle: Vec<usize> = (0..len).collect();
            for i in (1..len).rev() {
                shuffle.swap(i, (xorshift(&mut state) % (i as u64 + 1)) as usize);
            }
            orders.push((format!("shuffle {len} #{seed}"), shuffle));
        }
    }
    for (name, order) in orders {
        let items: Vec<TextSpan> = spans(31, order.len(), 7, 7);
        let want: Vec<_> = order.iter().map(|&i| key(&items[i])).collect();
        let mut got = items;
        sort_in_place::apply_order(&mut got, &order);
        assert_eq!(got.iter().map(key).collect::<Vec<_>>(), want, "{name}");
    }
}

/// On a page of 20,000 spans the sort and the reorder take at most 16 bytes a
/// span and 256 KiB at their peak; `slice::sort_by` and a gather on the same
/// spans take more than that, so the bound is one only the new ones keep. No
/// Dart battery can observe this: the order is the same, and only the allocator
/// counter of the engine sees the buffer the standard sort asks for and the
/// list a gather builds.
#[test]
fn the_sort_and_the_reorder_take_no_room_for_a_second_copy_of_the_spans() {
    alone(module_path!(), "the_sort_and_the_reorder_take_no_room_for_a_second_copy_of_the_spans", || {
        const RUNS: usize = 20_000;
        const BYTES_A_SPAN: usize = 16;
        const C: usize = 256 * 1024;
        let bound = RUNS * BYTES_A_SPAN + C;
        let original = spans(12, RUNS, 700, 60);

        let mut new = original.clone();
        let mut old = original.clone();
        let ((), new_peak) = heap::growth(|| sort_in_place::sort_by(&mut new, TextExtractor::reading_order));
        let ((), old_peak) = heap::growth(|| old.sort_by(TextExtractor::reading_order));
        println!("{RUNS} spans: sort {new_peak} bytes (slice::sort_by took {old_peak}), bound {bound}");
        assert!(new_peak <= bound, "the sort took {new_peak} bytes, over {bound}");
        assert!(old_peak > bound, "slice::sort_by took {old_peak}, not over {bound}");

        let order: Vec<usize> = (0..RUNS).rev().collect();
        let mut moved = original.clone();
        let mut gathered = original.clone();
        let ((), move_peak) = heap::growth(|| sort_in_place::apply_order(&mut moved, &order));
        let ((), gather_peak) = heap::growth(|| {
            let list: Vec<TextSpan> = order.iter().map(|&i| gathered[i].clone()).collect();
            gathered = list;
        });
        println!("{RUNS} spans: reorder {move_peak} bytes (a gather took {gather_peak}), bound {bound}");
        assert!(move_peak <= bound, "the reorder took {move_peak} bytes, over {bound}");
        assert!(gather_peak > bound, "a gather took {gather_peak}, not over {bound}");
    });
}
