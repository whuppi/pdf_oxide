//! A page's spans are filtered where they stand: the spans a table takes over
//! are dropped, and the spans of a marginal rail are lifted out, with no second
//! list of the page's spans while it is done.

use super::own_process::alone;
use crate::geometry::Rect;
use crate::host::filter_in_place;
use crate::host::heap;
use crate::layout::TextSpan;
use std::collections::HashSet;

/// `len` spans, span `i` reading `s<i>`.
fn spans(len: usize) -> Vec<TextSpan> {
    (0..len)
        .map(|i| TextSpan {
            text: format!("s{i}"),
            bbox: Rect::new(10.0, 700.0 - i as f32 * 0.01, 20.0, 10.0),
            sequence: i,
            ..TextSpan::default()
        })
        .collect()
}

/// The filter as it was written before: a second list that the kept spans are
/// moved into one by one. It is here so that the measurement below is shown to
/// see the second list.
fn retain_into_a_second_list(items: &mut Vec<TextSpan>, mut keep: impl FnMut(usize, &TextSpan) -> bool) {
    let mut kept = Vec::with_capacity(items.len());
    for (i, s) in items.drain(..).enumerate() {
        if keep(i, &s) {
            kept.push(s);
        }
    }
    *items = kept;
}

/// The lift as it was written before: two new lists, the body and the rail.
fn lift_into_two_lists(items: &mut Vec<TextSpan>, places: &HashSet<usize>) -> Vec<TextSpan> {
    let mut keep = Vec::with_capacity(items.len());
    let mut lifted = Vec::new();
    for (i, s) in std::mem::take(items).into_iter().enumerate() {
        if places.contains(&i) {
            lifted.push(s);
        } else {
            keep.push(s);
        }
    }
    *items = keep;
    lifted
}

/// Dropping the spans a predicate names keeps the others in their order and
/// holds almost nothing more than the list: under 4 KiB over 20,000 spans of
/// 192 bytes, against the 3.8 MB of a second list, which the old form is
/// shown to hold. No Dart battery can observe this: the page's text is the same
/// word for word, and only the allocator counter of the engine sees the second
/// list.
#[test]
fn dropping_spans_by_place_holds_no_second_list() {
    alone(module_path!(), "dropping_spans_by_place_holds_no_second_list", || {
        const LEN: usize = 20_000;
        let drop_every_third = |i: usize, _: &TextSpan| i % 3 != 0;

        let mut old = spans(LEN);
        let ((), old_growth) = heap::growth(|| retain_into_a_second_list(&mut old, drop_every_third));
        let mut now = spans(LEN);
        let ((), growth) = heap::growth(|| filter_in_place::retain_by_place(&mut now, drop_every_third));
        println!("dropping a third of {LEN} spans: the second list grew {old_growth} bytes, in place {growth}");

        assert!(old_growth >= LEN * 150, "the measurement sees a second list: {old_growth}");
        assert!(growth <= 4 * 1024, "grew by {growth} bytes");
        let texts = |v: &[TextSpan]| v.iter().map(|s| s.text.clone()).collect::<Vec<_>>();
        assert_eq!(texts(&now), texts(&old), "the same spans in the same order");
        assert_eq!(now.len(), LEN - LEN.div_ceil(3));
        assert_eq!(now[0].text, "s1");
    });
}

/// Lifting spans out by place gives the lifted spans and the body in their
/// order, and holds the lifted spans and no second list of the body: the lifted
/// ones are a tenth of the page here. The old form is shown to hold the body
/// again. No Dart battery can observe this, for the reason above.
#[test]
fn lifting_spans_by_place_holds_no_second_list_of_the_body() {
    alone(module_path!(), "lifting_spans_by_place_holds_no_second_list_of_the_body", || {
        const LEN: usize = 20_000;
        let places: HashSet<usize> = (0..LEN).filter(|i| i % 10 == 3).collect();

        let mut old = spans(LEN);
        let (old_lifted, old_growth) = heap::growth(|| lift_into_two_lists(&mut old, &places));
        let mut now = spans(LEN);
        let (lifted, growth) = heap::growth(|| filter_in_place::take_places(&mut now, &places));
        println!("lifting a tenth of {LEN} spans: two lists grew {old_growth} bytes, in place {growth}");

        let texts = |v: &[TextSpan]| v.iter().map(|s| s.text.clone()).collect::<Vec<_>>();
        assert_eq!(texts(&lifted), texts(&old_lifted), "the same lifted spans in the same order");
        assert_eq!(texts(&now), texts(&old), "the same body in the same order");
        assert_eq!(lifted.len(), LEN / 10);
        assert_eq!(now.len(), LEN - LEN / 10);

        let lifted_bytes = lifted.len() * std::mem::size_of::<TextSpan>();
        assert!(old_growth >= LEN * 150, "the measurement sees the body again: {old_growth}");
        assert!(growth <= lifted_bytes + 8 * 1024, "grew by {growth} bytes over the lifted spans' {lifted_bytes}");
    });
}
