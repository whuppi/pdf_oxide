//! Proofs that a deep page tree is read: a tool that appends a page by wrapping
//! the old root makes one level per page, so depth here is never hostile on its
//! own. No Dart battery reaches the depths that would end a stack.

use std::sync::mpsc;
use std::time::Duration;

use super::support::{stream_object, write_pdf};
use crate::document::PdfDocument;
use crate::editor::DocumentEditor;

fn object(id: u32, body: impl AsRef<str>) -> (u32, Vec<u8>) {
    super::support::obj(id, body.as_ref())
}

/// A chain of `levels` `/Pages` nodes, each holding one page and the next node,
/// with the `/MediaBox` and `/Resources` on the root alone. `pages_at` says
/// which levels hold a page.
fn chain(levels: u32, pages_at: impl Fn(u32) -> bool) -> (Vec<u8>, u32) {
    let node = |level: u32| 10 + level * 3;
    let holds: Vec<bool> = (0..levels).map(|level| pages_at(level)).collect();
    let mut below = vec![0u32; levels as usize + 1];
    for level in (0..levels as usize).rev() {
        below[level] = below[level + 1] + u32::from(holds[level]);
    }
    let mut objects = vec![
        object(1, "<< /Type /Catalog /Pages 10 0 R >>"),
        object(2, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ];
    for level in 0..levels {
        let (id, held) = (node(level), holds[level as usize]);
        let mut kids = String::new();
        if held {
            kids.push_str(&format!("{} 0 R ", id + 1));
        }
        if level + 1 < levels {
            kids.push_str(&format!("{} 0 R", node(level + 1)));
        }
        let parent = if level == 0 {
            "/MediaBox [0 0 200 200] /Resources << /Font << /F1 2 0 R >> >>".to_string()
        } else {
            format!("/Parent {} 0 R", node(level - 1))
        };
        objects.push(object(id, format!("<< /Type /Pages /Kids [{kids}] /Count {} {parent} >>", below[level as usize])));
        if held {
            let number = below[0] - below[level as usize];
            let text = format!("BT /F1 12 Tf 10 100 Td (leaf {number}) Tj ET");
            objects.push(object(id + 1, format!("<< /Type /Page /Parent {id} 0 R /Contents {} 0 R >>", id + 2)));
            objects.push((id + 2, stream_object(id + 2, "", text.as_bytes())));
        }
    }
    (write_pdf(&objects), below[0])
}

/// Every read of the tree finds the last page and what it inherits from the
/// root, and `rewrite` draws it and saves the file again, on the stack a job
/// runs on.
fn reads_whole(bytes: Vec<u8>, pages: u32, rewrite: bool) {
    let last = pages as usize - 1;
    let text = format!("leaf {last}");
    let worker = std::thread::Builder::new().stack_size(2 << 20).spawn(move || {
        let doc = PdfDocument::from_bytes(bytes).expect("opens");
        assert_eq!(doc.page_count().expect("counts"), pages as usize);
        assert_eq!(doc.all_page_refs().expect("lists").len(), pages as usize);
        doc.get_page_ref(last).expect("the last page's reference");
        let media = doc.get_page_media_box(last).expect("the inherited box");
        assert_eq!(media, (0.0, 0.0, 200.0, 200.0));
        assert_eq!(doc.extract_text(last).expect("extracts").trim(), text);
        if !rewrite {
            return;
        }
        #[cfg(feature = "rendering")]
        {
            let options = crate::rendering::RenderOptions { dpi: 72, ..Default::default() };
            let drawn = crate::rendering::render_page(&doc, last, &options).expect("renders");
            assert_eq!((drawn.width, drawn.height), (200, 200));
        }
        let mut editor = DocumentEditor::from_bytes(doc.source_bytes_whole().expect("bytes")).expect("edits");
        let saved = editor.save_to_bytes().expect("rewrites");
        let again = PdfDocument::from_bytes(saved).expect("reopens");
        assert_eq!(again.page_count().expect("counts"), pages as usize);
        assert_eq!(again.extract_text(last).expect("extracts").trim(), text);
    });
    worker.expect("spawns").join().expect("the walks end");
}

/// No Dart battery can observe it: it calls the walks one by one, on a stack of the job's size.
#[test]
fn a_tree_of_300_levels_is_read_whole() {
    let (bytes, pages) = chain(300, |_| true);
    reads_whole(bytes, pages, true);
}

/// Battery: a file of 15,000 objects.
#[test]
fn a_tree_of_5000_levels_is_read_whole() {
    let (bytes, pages) = chain(5_000, |_| true);
    reads_whole(bytes, pages, true);
}

/// Battery: a file of 60,000 objects.
#[test]
fn a_tree_of_20000_levels_is_read_and_saved() {
    let (bytes, pages) = chain(20_000, |_| true);
    reads_whole(bytes, pages, true);
}

/// Battery: a walk that overflows ends the process, and one that is quadratic
/// never returns.
///
/// Reads alone: every step is linear in the levels, and with a page on every
/// level a save of 100,000 levels takes 9 s in a release build and over four
/// minutes in the test build this runs in. The reads here take about 3 s in a
/// release build and 90 s in the test build on a busy machine; the bound is
/// three times the latter, and a quadratic walk would take hours.
#[test]
fn a_tree_of_100000_levels_ends() {
    let (bytes, pages) = chain(100_000, |level| level == 99_999);
    let (done, result) = mpsc::channel();
    std::thread::spawn(move || {
        reads_whole(bytes, pages, false);
        done.send(())
    });
    result.recv_timeout(Duration::from_secs(300)).expect("every walk ends");
}

/// `pages` pages under one `/Pages` node that holds the box and the font, as a
/// full save writes a tree.
fn flat(pages: u32) -> Vec<u8> {
    let kids: String = (0..pages).map(|i| format!("{} 0 R ", 10 + i * 2)).collect();
    let mut objects = vec![
        object(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        object(
            2,
            format!("<< /Type /Pages /Kids [{kids}] /Count {pages} /MediaBox [0 0 200 200] /Resources << /Font << /F1 3 0 R >> >> >>"),
        ),
        object(3, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ];
    for i in 0..pages {
        let id = 10 + i * 2;
        let text = format!("BT /F1 12 Tf 10 100 Td (leaf {i}) Tj ET");
        objects.push(object(id, format!("<< /Type /Page /Parent 2 0 R /Contents {} 0 R >>", id + 1)));
        objects.push((id + 1, stream_object(id + 1, "", text.as_bytes())));
    }
    write_pdf(&objects)
}

/// Battery: a walk that copies the node for each page takes pages times pages,
/// and no result shows it but the time: minutes past the bound, where the
/// linear walk takes under 100 s of it in this build on a busy machine.
#[test]
fn the_pages_of_a_wide_node_are_read_in_linear_time() {
    let bytes = flat(40_000);
    let (done, result) = mpsc::channel();
    std::thread::spawn(move || {
        let doc = PdfDocument::from_bytes(bytes).expect("opens");
        assert_eq!(doc.extract_text(39_999).expect("extracts").trim(), "leaf 39999");
        done.send(())
    });
    result.recv_timeout(Duration::from_secs(240)).expect("linear in the pages");
}
