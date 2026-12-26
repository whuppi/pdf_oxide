//! What a node of the page tree hands down: a small value is kept in the index
//! and a large one is read from its node again, however deep the tree is.

use std::sync::atomic::Ordering;

use super::support::{obj, write_pdf};
use crate::host::heap;
use crate::object::ObjectRef;
use crate::PdfDocument;

/// `pages` pages under one root whose direct `/Resources` is about `bytes`.
fn under_a_large_root(pages: usize, bytes: usize) -> Vec<u8> {
    let kids: String = (0..pages).map(|i| format!("{} 0 R ", 10 + i)).collect();
    let note = "a".repeat(bytes);
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(
            2,
            &format!(
                "<< /Type /Pages /Kids [{kids}] /Count {pages} /MediaBox [0 0 100 100] \
                 /Resources << /Note ({note}) >> >>"
            ),
        ),
    ];
    for i in 0..pages {
        objects.push(obj(10 + i as u32, "<< /Type /Page /Parent 2 0 R >>"));
    }
    write_pdf(&objects)
}

/// No Dart battery can count the objects read or what the index holds: the
/// page is the same however it was built.
#[test]
fn a_large_value_of_a_node_is_read_from_it_and_not_kept() {
    let opened = PdfDocument::from_bytes(under_a_large_root(1_000, 100_000)).expect("opens");
    let before = heap::live();
    opened.index_all_pages().expect("indexes");
    let held = heap::live().saturating_sub(before);
    assert!(held < 16 * 1024 * 1024, "{held} bytes held by the index and the cache");
    let loads = |doc: &PdfDocument| doc.object_loads.load(Ordering::Relaxed);
    let root = ObjectRef::new(2, 0);
    let read = loads(&opened);
    for page in 0..1_000 {
        // A cached node is not parsed again, so the root is parsed once.
        assert!(page == 0 || opened.object_is_cached(root), "the root left the cache before page {page}");
        let found = opened.get_page(page).expect("page");
        assert!(found.as_dict().is_some_and(|d| d.contains_key("Resources")), "page {page}");
    }
    // Each page asks for its own object and for the root's large value.
    let asked = loads(&opened) - read;
    assert!(asked <= 2_000, "{asked} objects asked for by a thousand pages under one root");
}

/// A chain of `levels` `/Pages` nodes, the box on the first and one page under
/// the last.
fn chain(levels: u32) -> Vec<u8> {
    let node = |level: u32| 10 + level;
    let leaf = node(levels);
    let mut objects = vec![obj(1, "<< /Type /Catalog /Pages 10 0 R >>")];
    for level in 0..levels {
        let kid = if level + 1 < levels { node(level + 1) } else { leaf };
        let held = if level == 0 {
            "/MediaBox [0 0 200 200]".to_string()
        } else {
            format!("/Parent {} 0 R", node(level - 1))
        };
        objects.push(obj(node(level), &format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 {held} >>")));
    }
    objects.push(obj(leaf, &format!("<< /Type /Page /Parent {} 0 R >>", node(levels - 1))));
    write_pdf(&objects)
}

/// Battery: a file of 20,000 objects and a walk that overflows would end the
/// process.
#[test]
fn a_page_under_20000_levels_is_built_on_a_small_stack() {
    let worker = std::thread::Builder::new().stack_size(2 << 20).spawn(|| {
        let opened = PdfDocument::from_bytes(chain(20_000)).expect("opens");
        opened.index_all_pages().expect("indexes");
        let page = opened.get_page(0).expect("page");
        assert!(page.as_dict().is_some_and(|d| d.contains_key("MediaBox")));
    });
    worker.expect("spawns").join().expect("the walks end");
}

/// The page the index builds is read by its values, which no result of the
/// package's calls names one by one.
#[test]
fn a_middle_node_s_value_wins_over_the_root_s_three_levels_down() {
    let pdf = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 10 10] /Rotate 90 >>"),
        obj(3, "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R] /Count 1 /Rotate 180 >>"),
        obj(4, "<< /Type /Pages /Parent 3 0 R /Kids [5 0 R] /Count 1 >>"),
        obj(5, "<< /Type /Page /Parent 4 0 R >>"),
    ]);
    let opened = PdfDocument::from_bytes(pdf).expect("opens");
    opened.index_all_pages().expect("indexes");
    let page = opened.get_page(0).expect("page");
    let value = |key: &str| format!("{:?}", page.as_dict().and_then(|d| d.get(key)));
    assert_eq!(value("Rotate"), "Some(Integer(180))");
    assert_eq!(value("MediaBox"), "Some(Array([Integer(0), Integer(0), Integer(10), Integer(10)]))");
}
