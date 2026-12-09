//! A stable sort that does not allocate room for a second copy of the slice.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! `slice::sort_by` is stable, and to be so it allocates a buffer the size of
//! the slice for any slice under 8 MB: a page of 20,000 text spans, at 192
//! bytes a span, holds a second copy of itself for the length of the sort.
//! [`sort_by`] sorts a list of `u32` places instead, with the same stable
//! sort, and then moves the items into those places with swaps: the room it
//! takes is eight bytes for each item and one bit, and the order it gives is
//! the order `slice::sort_by` gives.

use std::cmp::Ordering;

/// Sorts `items` by `compare`, as `slice::sort_by` does (stably), without a
/// second copy of the items. A slice of more than `u32::MAX` items is sorted
/// by `slice::sort_by`, which no page's spans come near.
pub(crate) fn sort_by<T>(items: &mut [T], mut compare: impl FnMut(&T, &T) -> Ordering) {
    let len = items.len();
    if len < 2 {
        return;
    }
    if len > u32::MAX as usize {
        items.sort_by(compare);
        return;
    }
    // `order[p]` is the place of the item that belongs at place `p`.
    let mut order: Vec<u32> = (0..len as u32).collect();
    // The place breaks every tie, so the order is the stable order whatever the
    // sort that finds it.
    order.sort_by(|&a, &b| compare(&items[a as usize], &items[b as usize]).then_with(|| a.cmp(&b)));
    let mut placed = vec![0u64; len.div_ceil(64)];
    for start in 0..len {
        if placed[start / 64] >> (start % 64) & 1 == 1 {
            continue;
        }
        // Each place of the cycle takes its item from `order[at]`, and the
        // item that was in `start` ends in the last place of the cycle.
        let mut at = start;
        loop {
            placed[at / 64] |= 1 << (at % 64);
            let from = order[at] as usize;
            if from == start {
                break;
            }
            items.swap(at, from);
            at = from;
        }
    }
}
