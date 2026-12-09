//! Filters of a list that leave its items where they are, with no second list
//! of them.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! A filter that moves the kept items into a list of its own holds the whole
//! page of text spans twice while it runs, at 192 bytes a span. These two keep
//! the list they are given and move its items inside it.

use std::collections::HashSet;

/// Drops the items for which `keep(place, item)` is false, where `place` is the
/// item's place in the list as it was given. The kept items keep their order.
pub(crate) fn retain_by_place<T>(items: &mut Vec<T>, mut keep: impl FnMut(usize, &T) -> bool) {
    let mut place = 0usize;
    items.retain(|item| {
        let here = place;
        place += 1;
        keep(here, item)
    });
}

/// Takes the items at `places` out of the list and returns them, in their
/// order. The others close up over the gaps in their order, in the list they
/// were in: the room it takes is the taken items. No item is replaced by a
/// stand-in while it waits, since a stand-in of a span allocates.
pub(crate) fn take_places<T>(items: &mut Vec<T>, places: &HashSet<usize>) -> Vec<T> {
    let mut taken = Vec::with_capacity(places.len());
    let mut place = 0usize;
    taken.extend(items.extract_if(.., |_| {
        let here = place;
        place += 1;
        places.contains(&here)
    }));
    taken
}
