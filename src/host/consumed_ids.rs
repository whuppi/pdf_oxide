//! The marked-content ids a structure-order assembly has emitted, kept by the
//! slot of the bucket of runs that an id names.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! An id with a bucket is one bit, at the place its bucket begins in the list
//! of the page's runs: buckets are disjoint and none is empty, so no two share
//! a place. A set of keys held 34 bytes for each id of a page. A reference to
//! an id no run carries has no slot and is kept as a key; a page has few.

use crate::structure::McidScope;
use std::collections::HashSet;

pub(crate) struct Consumed {
    bits: Vec<u64>,
    loose: HashSet<(McidScope, u32)>,
}

impl Consumed {
    /// A set for ids whose buckets begin at one of `slots` places.
    pub(crate) fn new(slots: usize) -> Self {
        Self { bits: vec![0; slots.div_ceil(64)], loose: HashSet::new() }
    }

    /// Adds `key`, whose bucket begins at `slot` when it has one. True when it
    /// was not in the set.
    pub(crate) fn insert(&mut self, key: &(McidScope, u32), slot: Option<usize>) -> bool {
        match slot {
            Some(slot) => {
                let (word, bit) = (slot / 64, slot % 64);
                let was = self.bits[word] >> bit & 1 == 1;
                self.bits[word] |= 1 << bit;
                !was
            },
            None => self.loose.insert(key.clone()),
        }
    }

    /// Whether `key`, whose bucket begins at `slot` when it has one, is in the set.
    pub(crate) fn contains(&self, key: &(McidScope, u32), slot: Option<usize>) -> bool {
        match slot {
            Some(slot) => self.bits[slot / 64] >> (slot % 64) & 1 == 1,
            None => self.loose.contains(key),
        }
    }
}
