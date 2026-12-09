//! What the structure-order assembly of a tagged page keeps while it runs: the
//! page's structure holds its marked content with no room to spare, and the
//! tables that find a run's bucket by a bare id are built when a reference
//! misses its own key, not for every page.

use super::mem_page_text::tagged_page;
use super::support::{pdf_from_objects, stream_object};
use super::own_process::alone;
use crate::document::PdfDocument;
use crate::host::consumed_ids::Consumed;
use crate::host::heap;
use crate::host::mcid_resolver::BucketResolver;
use crate::object::ObjectRef;
use crate::structure::traversal::{page_structure, OrderedContent};
use crate::structure::{resolve_mcid_key, unambiguous_mcid_scopes, McidScope};
use std::collections::{HashMap, HashSet};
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
        drop(page_structure(&doc, &tree, 0, 0).unwrap());
        let before = heap::live();
        let page = page_structure(&doc, &tree, 0, 0).unwrap();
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
        let resolver = BucketResolver::new(&map, || order.iter().cloned());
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
            let resolver = BucketResolver::new(&map, || order.iter().cloned());
            let found = order.iter().filter(|key| resolver.resolve(key).is_some()).count();
            (found, resolver)
        });
        println!("tables built first: {eager_once} bytes, lazily: {now}");
        assert_eq!(found.0, RUNS);
        assert!(eager_once >= RUNS * 40, "the measurement sees the tables: {eager_once}");
        assert!(now <= 4 * 1024, "finding the buckets grew by {now} bytes");
    });
}

/// A tagged page of `n` paragraphs under sections of 100, as the memory proofs
/// build one, with the quirks a producer's structure tree can have: a paragraph
/// that references its id twice, a paragraph that references an id no run
/// carries, an id a run carries that no paragraph references.
fn quirky_tagged_page(n: usize) -> Vec<u8> {
    const PER_SECTION: usize = 100;
    let sections = n.div_ceil(PER_SECTION);
    let (document, first_section) = (7, 8);
    let first_paragraph = first_section + sections;
    let mut content = String::new();
    for mcid in (0..n).filter(|m| m % 13 != 5) {
        content.push_str(&format!(
            "/P <</MCID {mcid}>> BDC BT /F1 6 Tf 10 {} Td (t{mcid}) Tj ET EMC\n",
            780 - mcid % 760
        ));
    }
    for extra in 0..20 {
        content.push_str(&format!(
            "/P <</MCID {}>> BDC BT /F1 6 Tf 300 {} Td (u{extra}) Tj ET EMC\n",
            n + 1000 + extra,
            780 - extra * 7
        ));
    }
    let section_refs: String = (0..sections).map(|s| format!("{} 0 R ", first_section + s)).collect();
    let mut objects = vec![
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R /MarkInfo << /Marked true >> /StructTreeRoot 6 0 R >>\nendobj\n"
            .to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /StructParents 0 \
          /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>\nendobj\n"
            .to_vec(),
        stream_object(4, "", content.as_bytes()),
        b"5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_vec(),
        format!("6 0 obj\n<< /Type /StructTreeRoot /K {document} 0 R >>\nendobj\n").into_bytes(),
        format!("{document} 0 obj\n<< /Type /StructElem /S /Document /P 6 0 R /K [{section_refs}] >>\nendobj\n")
            .into_bytes(),
    ];
    for s in 0..sections {
        let kids: String = (0..PER_SECTION)
            .filter(|k| s * PER_SECTION + k < n)
            .map(|k| format!("{} 0 R ", first_paragraph + s * PER_SECTION + k))
            .collect();
        objects.push(
            format!(
                "{} 0 obj\n<< /Type /StructElem /S /Sect /P {document} 0 R /K [{kids}] >>\nendobj\n",
                first_section + s
            )
            .into_bytes(),
        );
    }
    for e in 0..n {
        let kids = if e % 7 == 0 {
            format!("[{e} {e}]")
        } else if e % 11 == 3 {
            format!("{}", n + e)
        } else {
            format!("{e}")
        };
        objects.push(
            format!(
                "{} 0 obj\n<< /Type /StructElem /S /P /P {} 0 R /Pg 3 0 R /K {kids} >>\nendobj\n",
                first_paragraph + e,
                first_section + e / PER_SECTION
            )
            .into_bytes(),
        );
    }
    pdf_from_objects(&objects)
}

/// FNV-1a over the bytes of a text.
fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// The digests of the text and of the markdown of the quirky pages (a page
/// of 300 paragraphs and one of 1,200), recorded before the assembly kept its
/// consumed ids by slot.
const GOLDEN_QUIRKY: [[u64; 2]; 2] =
    [[2823484368189067582, 16512319498257640412], [14961749529599450877, 16878911629674269869]];

/// A tagged page with references repeated, references to ids no run carries
/// and runs no element references reads as it always read: each id once, in
/// the order of the structure, and the runs no element names after it. No Dart
/// battery can observe how the assembly remembers what it has emitted: it sees
/// the text of a page, and a page like this is a producer's mistake.
#[test]
fn a_page_with_repeated_and_missing_references_reads_as_it_always_read() {
    let got: Vec<[u64; 2]> = [300usize, 1_200]
        .into_iter()
        .map(|n| {
            let doc = PdfDocument::from_bytes(quirky_tagged_page(n)).unwrap();
            let text = doc.extract_text(0).unwrap();
            assert!(text.contains("t1") && text.contains("u3"), "the page is read: {:?}", &text[..text.len().min(60)]);
            let markdown = doc.to_markdown(0, &crate::converters::ConversionOptions::default()).unwrap();
            [fnv(&text), fnv(&markdown)]
        })
        .collect();
    println!("quirky {got:?}");
    assert_eq!(got, GOLDEN_QUIRKY.to_vec());
}

/// Buckets of `n` ids as a page's runs make them: disjoint, none empty, each
/// at the place the one before it ends, keyed by scope and id; the runs they
/// cover are `total`.
fn buckets(state: &mut u64, n: usize) -> (HashMap<(McidScope, u32), Range<usize>>, usize) {
    let scopes = scopes();
    let mut map = HashMap::new();
    let mut at = 0usize;
    while map.len() < n {
        let key = (scopes[(xorshift(state) % 5) as usize].clone(), (xorshift(state) % (4 * n as u64 + 8)) as u32);
        if map.contains_key(&key) {
            continue;
        }
        let len = 1 + (xorshift(state) % 4) as usize;
        map.insert(key, at..at + len);
        at += len;
    }
    (map, at)
}

/// The ids a page has emitted are remembered as a set of keys did: a key
/// added is new once, in the set after, and an id with no bucket is told apart
/// from every other by its key. Checked over random buckets and a long run of
/// additions and questions, with keys the buckets hold and keys they do not.
/// No Dart battery can observe this: it sees the text of a page, not what the
/// assembly remembers.
#[test]
fn the_emitted_ids_of_a_page_are_remembered_as_a_set_of_keys_remembers_them() {
    let scopes = scopes();
    let mut state = 0xA076_1D64_78BD_642Fu64;
    let mut operations = 0usize;
    for round in 0..300 {
        let (map, total) = buckets(&mut state, 1 + round % 40);
        let mut now = Consumed::new(total);
        let mut before: HashSet<(McidScope, u32)> = HashSet::new();
        for _ in 0..200 {
            let key = (scopes[(xorshift(&mut state) % 5) as usize].clone(), (xorshift(&mut state) % 200) as u32);
            let slot = map.get(&key).map(|r| r.start);
            if xorshift(&mut state) % 2 == 0 {
                assert_eq!(now.insert(&key, slot), before.insert(key.clone()), "round {round}, insert {key:?}");
            } else {
                assert_eq!(now.contains(&key, slot), before.contains(&key), "round {round}, contains {key:?}");
            }
            operations += 1;
        }
        for (key, range) in &map {
            assert_eq!(now.contains(key, Some(range.start)), before.contains(key), "round {round}, final {key:?}");
        }
    }
    println!("{operations} operations answered as a set of keys answered");
}

/// Remembering the ids of a page of 20,000 buckets takes under 8 KiB: a bit
/// for each place a bucket can begin at, and a key only for an id with no
/// bucket. The set of keys it was is shown to take over 400 KB. No Dart battery
/// can observe this: the text is the same, and only the allocator counter of
/// the engine sees what the assembly remembers.
#[test]
fn the_emitted_ids_of_a_page_take_a_bit_each() {
    alone(module_path!(), "the_emitted_ids_of_a_page_take_a_bit_each", || {
        let mut state = 7u64;
        let (map, total) = buckets(&mut state, RUNS);
        let keys: Vec<(&(McidScope, u32), usize)> = map.iter().map(|(k, r)| (k, r.start)).collect();

        let ((), old) = heap::growth(|| {
            let mut set: HashSet<(McidScope, u32)> = HashSet::new();
            for (key, _) in &keys {
                set.insert((*key).clone());
            }
            std::hint::black_box(&set);
        });
        let (now_set, now) = heap::growth(|| {
            let mut consumed = Consumed::new(total);
            for (key, slot) in &keys {
                assert!(consumed.insert(key, Some(*slot)));
            }
            consumed
        });
        println!("a set of keys took {old} bytes, the slots take {now}");
        assert!(old >= RUNS * 24, "the measurement sees the set of keys: {old}");
        assert!(now <= 8 * 1024, "the slots took {now} bytes");
        assert!(keys.iter().all(|(key, slot)| now_set.contains(key, Some(*slot))));
    });
}

/// Walking the structure of a tagged page of 20,000 runs peaks at no more than
/// the room of the items it keeps and 480 KiB, when the caller says
/// how many items to expect: the list the walk fills is reserved once. A list
/// that grows by pushes doubles, and held 32,768 slots of 112 bytes for the
/// 20,000 items at the end of the walk, 1.4 MB over what it needed, and was
/// trimmed only after that peak. The 480 KiB is what the walk holds of its own.
/// No Dart battery can observe this: the text is the same word for word, and
/// only the allocator counter of the engine sees the room a list was given.
#[test]
fn walking_the_structure_of_a_page_never_holds_much_room_past_its_items() {
    alone(module_path!(), "walking_the_structure_of_a_page_never_holds_much_room_past_its_items", || {
        const C: usize = 480 * 1024;
        let doc = PdfDocument::from_bytes(tagged_page(RUNS)).unwrap();
        let tree = doc.struct_tree_trustworthy().expect("the page is tagged");
        drop(page_structure(&doc, &tree, 0, 0).unwrap());
        let (page, unexpected) = heap::growth(|| page_structure(&doc, &tree, 0, 0).unwrap());
        let items = page.content.len();
        drop(page);
        let (page, expected) = heap::growth(|| page_structure(&doc, &tree, 0, items).unwrap());
        let own = page.content.len() * std::mem::size_of::<OrderedContent>();
        println!("{items} items of {own} bytes: the walk peaked at {unexpected} with no expectation, {expected} with one");
        assert!(expected <= own + C, "peaked at {expected} bytes for items of {own}, over +{C}");
        assert!(expected < unexpected, "the expectation saves room: {expected} against {unexpected}");
    });
}
