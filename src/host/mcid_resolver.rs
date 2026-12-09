//! Which bucket of runs a marked-content reference names, with the tables of
//! bare ids built only when a reference needs them.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! A reference names the bucket of its own key, with its scope, whenever the
//! page's runs carry that key: every reference of a well-formed tagged page.
//! Only a reference whose key no run carries is matched by its bare id, which
//! needs two tables of the ids that one stream numbers, one for the runs and
//! one for the references, at about 55 bytes a run together. They are built at
//! the first such reference and never for a page that has none.

use crate::structure::{resolve_mcid_key, unambiguous_mcid_scopes, McidScope};
use std::cell::OnceCell;
use std::collections::HashMap;

pub(crate) struct BucketResolver<'a, V, R> {
    map: &'a HashMap<(McidScope, u32), V>,
    referenced: R,
    drawn_once: OnceCell<HashMap<u32, McidScope>>,
    referenced_once: OnceCell<HashMap<u32, McidScope>>,
}

impl<'a, V, I, R> BucketResolver<'a, V, R>
where
    I: Iterator<Item = (McidScope, u32)>,
    R: Fn() -> I,
{
    /// A resolver over the buckets in `map`, for the references `referenced`
    /// walks: the references are not held, and are walked at most once, at the
    /// first reference that misses its own key.
    pub(crate) fn new(map: &'a HashMap<(McidScope, u32), V>, referenced: R) -> Self {
        Self { map, referenced, drawn_once: OnceCell::new(), referenced_once: OnceCell::new() }
    }

    /// The key under which `map` holds what `key` names, if it names one.
    pub(crate) fn resolve(&self, key: &(McidScope, u32)) -> Option<(McidScope, u32)> {
        if self.map.contains_key(key) {
            return Some(key.clone());
        }
        let referenced_once = self.referenced_once.get_or_init(|| {
            let keys: Vec<(McidScope, u32)> = (self.referenced)().collect();
            unambiguous_mcid_scopes(keys.iter())
        });
        if !referenced_once.contains_key(&key.1) {
            return None;
        }
        let drawn_once = self.drawn_once.get_or_init(|| unambiguous_mcid_scopes(self.map.keys()));
        resolve_mcid_key(self.map, drawn_once, key)
    }
}
