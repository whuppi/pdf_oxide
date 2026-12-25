//! The page tree is read once: the page refs do not walk it again, and a page
//! rebuilt from the index loads no `/Pages` node.

use std::sync::atomic::Ordering;

use super::support::{obj, write_pdf};
#[cfg(all(feature = "pdfa", feature = "rendering"))]
use super::support::{open_editor_from_bytes, stream_object};
#[cfg(all(feature = "pdfa", feature = "rendering"))]
use crate::cancel::CancelCheck;
use crate::host::heap;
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

/// A tree of `nodes` `/Pages` nodes under one root, each with one page and a
/// direct `/Resources` of about `bytes`.
fn heavy_nodes(nodes: usize, bytes: usize) -> Vec<u8> {
    let kids: String = (0..nodes).map(|i| format!("{} 0 R ", 10 + 2 * i)).collect();
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, &format!("<< /Type /Pages /Kids [{kids}] /Count {nodes} >>")),
    ];
    let text = "a".repeat(bytes);
    for i in 0..nodes {
        let (node, page) = (10 + 2 * i as u32, 11 + 2 * i as u32);
        objects.push(obj(
            node,
            &format!("<< /Type /Pages /Parent 2 0 R /Kids [{page} 0 R] /Count 1 /Resources << /Note ({text}) >> >>"),
        ));
        objects.push(obj(page, &format!("<< /Type /Page /Parent {node} 0 R /MediaBox [0 0 100 100] >>")));
    }
    write_pdf(&objects)
}

/// The index keeps what a file decides only while it is small: 40 MiB of
/// direct resources on the nodes is not held beside the object cache.
#[test]
fn the_index_holds_no_large_direct_value() {
    let opened = PdfDocument::from_bytes(heavy_nodes(2_000, 20_000)).expect("opens");
    let before = heap::live();
    opened.index_all_pages().expect("indexes");
    let held = heap::live().saturating_sub(before);
    assert!(held < 16 * 1024 * 1024, "{held} bytes held by the index and the cache");
    let page = opened.get_page(1_999).expect("page");
    assert!(page.as_dict().is_some_and(|d| d.contains_key("Resources")), "a value left in the node is read from it");
}

/// A page takes what it lacks from its nearest ancestor that has it: the inner
/// node's box over the root's, the root's rotation, a value given by
/// reference, and its own entry over all of them.
#[test]
fn a_page_inherits_from_the_nearest_node_that_has_the_entry() {
    let pdf = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 2 /MediaBox [0 0 10 10] /Rotate 90 /Resources 6 0 R >>"),
        obj(3, "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R 5 0 R] /Count 2 /MediaBox [0 0 20 20] >>"),
        obj(4, "<< /Type /Page /Parent 3 0 R >>"),
        obj(5, "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 30 30] /Rotate 180 >>"),
        obj(6, "<< /ProcSet [/PDF] >>"),
    ]);
    let opened = PdfDocument::from_bytes(pdf).expect("opens");
    opened.index_all_pages().expect("indexes");
    let value = |page: usize, key: &str| {
        let page = opened.get_page(page).expect("page");
        format!("{:?}", page.as_dict().and_then(|d| d.get(key)))
    };
    let number = |n: i64| format!("Some(Array([Integer(0), Integer(0), Integer({n}), Integer({n})]))");
    assert_eq!(value(0, "MediaBox"), number(20));
    assert_eq!(value(0, "Rotate"), "Some(Integer(90))");
    assert_eq!(value(0, "Resources"), "Some(Reference(ObjectRef { id: 6, gen: 0 }))");
    assert_eq!(value(1, "MediaBox"), number(30));
    assert_eq!(value(1, "Rotate"), "Some(Integer(180))");
}

/// The object loads of a conversion of `pages` pages under one flat root that
/// gives them their boxes, each showing text in one unembedded Helvetica.
#[cfg(all(feature = "pdfa", feature = "rendering"))]
fn conversion_loads(pages: usize) -> usize {
    let kids: String = (0..pages).map(|i| format!("{} 0 R ", 10 + i)).collect();
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(
            2,
            &format!(
                "<< /Type /Pages /Kids [{kids}] /Count {pages} /MediaBox [0 0 200 200] \
                 /Resources << /Font << /F 4 0 R >> >> >>"
            ),
        ),
        (3, stream_object(3, "", b"BT /F 9 Tf 20 40 Td (word) Tj ET")),
        obj(4, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"),
    ];
    for i in 0..pages {
        objects.push(obj(10 + i as u32, "<< /Type /Page /Parent 2 0 R /Contents 3 0 R >>"));
    }
    let mut editor = open_editor_from_bytes(&write_pdf(&objects), "page_tree_reads");
    let before = loads(editor.source());
    crate::host::dispatch::edit_convert_to_pdf_a(&mut editor, 2, &CancelCheck::none()).expect("converts");
    loads(editor.source()) - before
}

#[cfg(all(feature = "pdfa", feature = "rendering"))]
/// No Dart battery can count the objects a conversion reads: its file is the
/// same however often each was read.
#[test]
fn a_conversion_reads_objects_in_proportion_to_its_pages() {
    let (small, large) = (conversion_loads(200), conversion_loads(400));
    assert!((large as f64) < 2.3 * small as f64, "{small} loads at 200 pages, {large} at 400");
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
