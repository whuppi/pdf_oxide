//! A stable sort, and a reorder, that do not allocate room for a second copy of
//! the slice.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! `slice::sort_by` is stable, and to be so it allocates a buffer the size of
//! the slice for any slice under 8 MB: a page of 20,000 text spans, at 192
//! bytes a span, holds a second copy of itself for the length of the sort. A
//! reorder that gathers `items[order[p]]` into a new list holds a second copy
//! the same way. [`sort_by`] sorts a list of `u32` places instead, with the same
//! stable sort, and then moves the items into those places with swaps: the room
//! it takes is eight bytes for each item and one bit, and the order it gives is
//! the order `slice::sort_by` gives. [`apply_order`] moves the items into the
//! places of an order it is given, the same way.

use crate::erased_sort::SortErased as _;
use std::cmp::Ordering;

/// A slice that takes fewer bytes than this is sorted by `slice::sort_by`, which
/// is the old behaviour exactly and holds a buffer of at most this size: the
/// lists of a line, a cell or a column are this small, and a page's list is
/// not. A bigger slice is sorted by its places.
pub(crate) const STD_SORT_BYTES: usize = 64 * 1024;

/// A run of the tests with `PDF_OXIDE_SORT_PLACES` set sorts every list by its
/// places, however short, so that the proofs of the sites that sort pages of
/// text run through that sort and not through the standard one a short list
/// gets. Only a test build reads it (the crate's own tests, and the tests that
/// link it with the `test-support` feature, which no shipped build lists): a
/// shipped engine has no such switch, and the other build has no lookup.
#[cfg(any(test, feature = "test-support"))]
fn forced_places() -> bool {
    std::env::var_os("PDF_OXIDE_SORT_PLACES").is_some()
}

#[cfg(not(any(test, feature = "test-support")))]
const fn forced_places() -> bool {
    false
}

/// Sorts `items` by `compare`, as `slice::sort_by` does (stably), without a
/// second copy of the items.
pub(crate) fn sort_by<T>(items: &mut [T], compare: impl FnMut(&T, &T) -> Ordering) {
    if std::mem::size_of_val(items) < STD_SORT_BYTES && !forced_places() {
        items.sort_by_erased(compare);
    } else {
        sort_by_places(items, compare);
    }
}

/// Sorts `items` by the key `key` gives each, as `slice::sort_by_key` does.
pub(crate) fn sort_by_key<T, K: Ord>(items: &mut [T], mut key: impl FnMut(&T) -> K) {
    sort_by(items, |a, b| key(a).cmp(&key(b)));
}

/// [`sort_by`] for any size: the sort of places, however few the items.
pub(crate) fn sort_by_places<T>(items: &mut [T], mut compare: impl FnMut(&T, &T) -> Ordering) {
    let len = items.len();
    if len < 2 {
        return;
    }
    if len > u32::MAX as usize {
        items.sort_by_erased(compare);
        return;
    }
    // `order[p]` is the place of the item that belongs at place `p`. The places
    // start in the order of the items and are sorted by the standard stable
    // sort, so a tie keeps its order as it does in `slice::sort_by`, and the
    // comparison the sort sees is the caller's, unchanged.
    let mut order: Vec<u32> = (0..len as u32).collect();
    order.sort_by_erased(|&a, &b| compare(&items[a as usize], &items[b as usize]));
    permute(items, |p| order[p] as usize);
}

/// Moves the items so that place `p` holds the item that was in `order[p]`, the
/// list `order.iter().map(|&i| items[i].clone()).collect()` without a copy of
/// the items. `order` must hold every place of `items` once.
pub(crate) fn apply_order<T>(items: &mut [T], order: &[usize]) {
    assert_eq!(items.len(), order.len(), "an order of every place");
    permute(items, |p| order[p]);
}

/// Each cycle of the permutation `from` is walked once with swaps: place `at`
/// takes its item from `from(at)`, and the item that was in the first place of
/// the cycle ends in the last.
fn permute<T>(items: &mut [T], from: impl Fn(usize) -> usize) {
    let len = items.len();
    let mut placed = vec![0u64; len.div_ceil(64)];
    for start in 0..len {
        if placed[start / 64] >> (start % 64) & 1 == 1 {
            continue;
        }
        let mut at = start;
        loop {
            placed[at / 64] |= 1 << (at % 64);
            let source = from(at);
            if source == start {
                break;
            }
            items.swap(at, source);
            at = source;
        }
    }
}
