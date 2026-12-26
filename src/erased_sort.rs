//! One sort for every element type.
//!
//! `slice::sort_by` is compiled again for each element type and each
//! comparator, several kilobytes a copy. Here the sort itself runs once, over
//! indices, behind a `dyn` comparator; each call site keeps only the closure
//! that compares two elements and the loop that moves them into place. Every
//! sort is stable.

use std::cmp::Ordering;

/// Sorts `order`, a list of positions, by `compare`. The only copy of the
/// sorting algorithm in the crate.
#[inline(never)]
fn sort_positions(order: &mut [usize], compare: &mut dyn FnMut(usize, usize) -> Ordering) {
    order.sort_by(|a, b| compare(*a, *b));
}

/// Slice sorts that share one compiled sort.
pub(crate) trait SortErased<T> {
    /// `sort_by`, stable.
    fn sort_by_erased<F: FnMut(&T, &T) -> Ordering>(&mut self, compare: F);
    /// `sort_by_key`, stable.
    fn sort_by_key_erased<K: Ord, F: FnMut(&T) -> K>(&mut self, key: F);
    /// `sort`, stable.
    fn sort_erased(&mut self)
    where
        T: Ord;
}

impl<T> SortErased<T> for [T] {
    fn sort_by_erased<F: FnMut(&T, &T) -> Ordering>(&mut self, mut compare: F) {
        let len = self.len();
        if len < 2 {
            return;
        }
        // order[i] is the position of the element that belongs at i.
        let mut order: Vec<usize> = (0..len).collect();
        {
            let items: &[T] = self;
            sort_positions(&mut order, &mut |a, b| compare(&items[a], &items[b]));
        }
        // Each cycle of the permutation is walked once; a visited position
        // points at itself.
        for start in 0..len {
            if order[start] == start {
                continue;
            }
            let mut at = start;
            loop {
                let from = order[at];
                order[at] = at;
                if from == start {
                    break;
                }
                self.swap(at, from);
                at = from;
            }
        }
    }

    fn sort_by_key_erased<K: Ord, F: FnMut(&T) -> K>(&mut self, mut key: F) {
        self.sort_by_erased(|a, b| key(a).cmp(&key(b)));
    }

    fn sort_erased(&mut self)
    where
        T: Ord,
    {
        self.sort_by_erased(|a, b| a.cmp(b));
    }
}

#[cfg(test)]
mod tests {
    use super::SortErased;

    #[test]
    fn sorts_like_the_standard_stable_sort() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for len in [0usize, 1, 2, 3, 7, 20, 21, 64, 257, 1000] {
            let mut items: Vec<(u8, usize)> = (0..len)
                .map(|i| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    ((seed % 7) as u8, i)
                })
                .collect();
            let mut expected = items.clone();
            expected.sort_by(|a, b| a.0.cmp(&b.0));
            items.sort_by_erased(|a, b| a.0.cmp(&b.0));
            assert_eq!(items, expected, "len {len}");
            let mut keyed = expected.clone();
            keyed.reverse();
            let mut want = keyed.clone();
            want.sort_by_key(|p| p.1);
            keyed.sort_by_key_erased(|p| p.1);
            assert_eq!(keyed, want);
            let mut plain: Vec<u8> = expected.iter().map(|p| p.0 ^ 5).collect();
            let mut want = plain.clone();
            want.sort();
            plain.sort_erased();
            assert_eq!(plain, want);
        }
    }
}
