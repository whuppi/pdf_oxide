//! What the structure-order assembly of a tagged page keeps while it runs: the
//! page's structure holds its marked content with no room to spare, and the
//! tables that find a run's bucket by a bare id are built when a reference
//! misses its own key, not for every page.

use super::mem_page_text::tagged_page;
use super::own_process::alone;
use crate::document::PdfDocument;
use crate::host::heap;
use crate::host::mcid_resolver::BucketResolver;
use crate::object::ObjectRef;
use crate::structure::traversal::{page_structure, OrderedContent};
use crate::structure::{resolve_mcid_key, unambiguous_mcid_scopes, McidScope};
use std::collections::HashMap;
use std::ops::Range;

const RUNS: usize = 20_000;

/// The structure of a tagged page of 20,000 runs, once walked, holds its
/// marked content in the room of its items and 64 KiB: the list the walk grows
/// is trimmed to what it holds before the page's structure is handed on. A
/// list that doubles as it grows held 32,768 slots of 112 bytes for the 20,000
/// items, 1.4 MB over what it needed. No Dart battery can observe this: the
/// text is the same word for word, and only the allocator counter of the engine
/// sees the room a list was given.
#[test]
fn the_structure_of_a_page_holds_its_content_with_no_room_to_spare() {
    alone(module_path!(), "the_structure_of_a_page_holds_its_content_with_no_room_to_spare", || {
        const C: usize = 64 * 1024;
        let doc = PdfDocument::from_bytes(tagged_page(RUNS)).unwrap();
        let tree = doc.struct_tree_trustworthy().expect("the page is tagged");
        // The elements the walk reads are in the object cache before it is measured.
        drop(page_structure(&doc, &tree, 0).unwrap());
        let before = heap::live();
        let page = page_structure(&doc, &tree, 0).unwrap();
        let held = heap::live().saturating_sub(before);
        let items = page.content.len();
        let own = items * std::mem::size_of::<OrderedContent>();
        println!("{items} items of {} bytes: the structure holds {held}", std::mem::size_of::<OrderedContent>());
        assert!(items >= RUNS, "the page's content is read: {items}");
        assert!(held <= own + C, "the structure holds {held} bytes for items of {own} bytes, over +{C}");
    });
}

fn xorshift(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

fn scopes() -> [McidScope; 5] {
    [
        McidScope::Page(0),
        McidScope::Form(ObjectRef::new(7, 0)),
        McidScope::Form(ObjectRef::new(9, 0)),
        McidScope::Pattern(ObjectRef::new(7, 0)),
        McidScope::Page(1),
    ]
}

/// The lookup as it was written before: both tables of bare ids built first,
/// for every page, and the key named by them.
fn eager_bucket(
    map: &HashMap<(McidScope, u32), Range<usize>>,
    order: &[(McidScope, u32)],
    key: &(McidScope, u32),
) -> Option<(McidScope, u32)> {
    let drawn_once = unambiguous_mcid_scopes(map.keys());
    let referenced_once = unambiguous_mcid_scopes(order.iter());
    if !referenced_once.contains_key(&key.1) {
        return map.contains_key(key).then(|| key.clone());
    }
    resolve_mcid_key(map, &drawn_once, key)
}

/// The bucket a reference names comes out the same as before on pages that mix
/// scopes: forms and patterns numbering their ids from 0, a bare reference to a
/// form's id, an id two streams number, ids nobody draws. Checked for every
/// key the scopes and ids can make, on many random maps. No Dart battery can
/// observe this at every key: it sees the text of a page, not the bucket a
/// lookup names, and a page that mixes scopes this way is rare.
#[test]
fn a_reference_names_the_bucket_it_always_named() {
    let scopes = scopes();
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut checked = 0usize;
    for round in 0..400 {
        let ids = 2 + (xorshift(&mut state) % 14) as u32;
        let mut map: HashMap<(McidScope, u32), Range<usize>> = HashMap::new();
        for _ in 0..(xorshift(&mut state) % 40) {
            let scope = scopes[(xorshift(&mut state) % 5) as usize].clone();
            let id = (xorshift(&mut state) % ids as u64) as u32;
            map.insert((scope, id), 0..1);
        }
        let order: Vec<(McidScope, u32)> = (0..(xorshift(&mut state) % 40))
            .map(|_| (scopes[(xorshift(&mut state) % 5) as usize].clone(), (xorshift(&mut state) % (ids as u64 + 2)) as u32))
            .collect();
        let resolver = BucketResolver::new(&map, &order);
        for scope in &scopes {
            for id in 0..ids + 3 {
                let key = (scope.clone(), id);
                assert_eq!(resolver.resolve(&key), eager_bucket(&map, &order, &key), "round {round}, key {key:?}");
                checked += 1;
            }
        }
    }
    println!("{checked} keys named the same bucket");
}

/// A page whose references all name a bucket by their own key, as a tagged page
/// of 20,000 runs does, builds no table of bare ids: finding every bucket takes
/// under 4 KiB, where the two tables built first took over 1 MB. No Dart
/// battery can observe this: the buckets are the same, and only the allocator
/// counter of the engine sees the tables.
#[test]
fn finding_the_buckets_of_a_page_builds_no_table_of_bare_ids() {
    alone(module_path!(), "finding_the_buckets_of_a_page_builds_no_table_of_bare_ids", || {
        let order: Vec<(McidScope, u32)> = (0..RUNS as u32).map(|i| (McidScope::Page(0), i)).collect();
        let map: HashMap<(McidScope, u32), Range<usize>> =
            order.iter().map(|key| (key.clone(), key.1 as usize..key.1 as usize + 1)).collect();

        // The form before built both tables once for the page.
        let ((), eager_once) = heap::growth(|| {
            let held = (unambiguous_mcid_scopes(map.keys()), unambiguous_mcid_scopes(order.iter()));
            std::hint::black_box(&held);
        });
        let (found, now) = heap::growth(|| {
            let resolver = BucketResolver::new(&map, &order);
            let found = order.iter().filter(|key| resolver.resolve(key).is_some()).count();
            (found, resolver)
        });
        println!("tables built first: {eager_once} bytes, lazily: {now}");
        assert_eq!(found.0, RUNS);
        assert!(eager_once >= RUNS * 40, "the measurement sees the tables: {eager_once}");
        assert!(now <= 4 * 1024, "finding the buckets grew by {now} bytes");
    });
}
