//! The page tree is read once: the page refs do not walk it again, and a page
//! rebuilt from the index loads no `/Pages` node.

use std::sync::atomic::Ordering;

use super::support::{obj, write_pdf};
use crate::PdfDocument;

/// `pages` pages under one flat root that gives them their `/MediaBox`.
fn document(pages: usize) -> Vec<u8> {
    let kids: String = (0..pages).map(|i| format!("{} 0 R ", 10 + i)).collect();
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, &format!("<< /Type /Pages /Kids [{kids}] /Count {pages} /MediaBox [0 0 100 100] >>")),
    ];
    for i in 0..pages {
        objects.push(obj(10 + i as u32, "<< /Type /Page /Parent 2 0 R >>"));
    }
    write_pdf(&objects)
}

fn loads(document: &PdfDocument) -> usize {
    document.object_loads.load(Ordering::Relaxed)
}

/// No Dart battery can see how often the engine read an object: the file it
/// writes is the same.
#[test]
fn the_page_refs_are_read_once() {
    let opened = PdfDocument::from_bytes(document(100)).expect("opens");
    let first = opened.all_page_refs().expect("walks");
    let before = loads(&opened);
    assert_eq!(opened.all_page_refs().expect("again"), first);
    assert_eq!(loads(&opened) - before, 0, "objects loaded by the second ask");
}

/// The same: only the count of objects read tells.
#[test]
fn a_page_from_the_index_loads_its_own_object_alone() {
    let opened = PdfDocument::from_bytes(document(200)).expect("opens");
    // Past the walks after which the index is built.
    for page in 0..100 {
        opened.get_page(page).expect("page");
    }
    let before = loads(&opened);
    for page in 100..200 {
        let found = opened.get_page(page).expect("page");
        assert!(found.as_dict().is_some_and(|d| d.contains_key("MediaBox")));
    }
    assert_eq!(loads(&opened) - before, 100, "objects loaded for a hundred pages");
}
