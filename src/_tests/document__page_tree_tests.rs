//! The page tree is read by one walk, however deep it is, and says so when it
//! stops. A tool that appends a page by wrapping the old root makes one level
//! per page, so depth is never hostile on its own.
//!
//! This file is fork-only code (NOT upstream).

use super::*;
use crate::cancel::{enter, CancelCheck};
use crate::editor::DocumentEditor;
use std::sync::mpsc;
use std::time::Duration;

/// A file of `objects`, each its number and body, with every number in `free`
/// marked free at its own header.
fn file(objects: &[(u32, String)], free: &[u32]) -> Vec<u8> {
    let size = objects.iter().map(|(id, _)| id + 1).max().expect("objects");
    let mut rows = vec!["0000000000 65535 f \n".to_string(); size as usize];
    let mut pdf = b"%PDF-1.7\n".to_vec();
    for (id, body) in objects {
        let flag = if free.contains(id) { 'f' } else { 'n' };
        rows[*id as usize] = format!("{:010} 00000 {flag} \n", pdf.len());
        pdf.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let table = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {size}\n{}", rows.concat()).as_bytes());
    pdf.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n").as_bytes(),
    );
    pdf
}

fn text(id: u32, text: &str) -> (u32, String) {
    let content = format!("BT /F1 12 Tf 10 100 Td ({text}) Tj ET");
    (id, format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()))
}

/// A chain of `levels` `/Pages` nodes, each holding one page and the next node,
/// with the `/MediaBox` and `/Resources` on the root alone. `pages_at` says
/// which levels hold a page.
fn chain(levels: u32, pages_at: impl Fn(u32) -> bool) -> (Vec<u8>, usize) {
    let node = |level: u32| 10 + level * 3;
    let holds: Vec<bool> = (0..levels).map(pages_at).collect();
    let mut below = vec![0u32; levels as usize + 1];
    for level in (0..levels as usize).rev() {
        below[level] = below[level + 1] + u32::from(holds[level]);
    }
    let mut objects = vec![
        (1, "<< /Type /Catalog /Pages 10 0 R >>".to_string()),
        (2, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string()),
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
        let count = below[level as usize];
        objects.push((id, format!("<< /Type /Pages /Kids [{kids}] /Count {count} {parent} >>")));
        if held {
            objects.push((
                id + 1,
                format!("<< /Type /Page /Parent {id} 0 R /Contents {} 0 R >>", id + 2),
            ));
            objects.push(text(id + 2, &format!("leaf {}", below[0] - count)));
        }
    }
    (file(&objects, &[]), below[0] as usize)
}

/// Every read of the tree finds the last page and what it inherits from the
/// root, and `rewrite` draws it and saves the file again, on a small stack.
fn reads_whole(bytes: Vec<u8>, pages: usize, rewrite: bool) {
    let last = pages - 1;
    let expected = format!("leaf {last}");
    let reads = move || {
        let doc = PdfDocument::from_bytes(bytes.clone()).expect("opens");
        assert_eq!(doc.page_count().expect("counts"), pages);
        assert_eq!(doc.get_page_count_by_scanning().expect("counts by the tree"), pages);
        let refs = doc.all_page_refs().expect("lists");
        assert_eq!(refs.len(), pages);
        assert_eq!(doc.get_page_ref(last).expect("the last page"), refs[last]);
        assert_eq!(doc.get_page_media_box(last).expect("a box"), (0.0, 0.0, 200.0, 200.0));
        assert_eq!(doc.extract_text(last).expect("extracts").trim(), expected);
        if !rewrite {
            return;
        }
        #[cfg(feature = "rendering")]
        {
            let options = crate::rendering::RenderOptions { dpi: 72, ..Default::default() };
            let drawn = crate::rendering::render_page(&doc, last, &options).expect("renders");
            assert_eq!((drawn.width, drawn.height), (200, 200));
        }
        let mut editor = DocumentEditor::from_bytes(bytes).expect("edits");
        let saved = editor.save_to_bytes().expect("rewrites");
        let again = PdfDocument::from_bytes(saved).expect("reopens");
        assert_eq!(again.page_count().expect("counts"), pages);
        assert_eq!(again.extract_text(last).expect("extracts").trim(), expected);
    };
    let worker = std::thread::Builder::new().stack_size(2 << 20).spawn(reads);
    worker.expect("spawns").join().expect("the walks end");
}

#[test]
fn a_tree_of_300_levels_is_read_and_saved() {
    let (bytes, pages) = chain(300, |_| true);
    reads_whole(bytes, pages, true);
}

#[test]
fn a_tree_of_20000_levels_is_read_and_saved() {
    let (bytes, pages) = chain(20_000, |_| true);
    reads_whole(bytes, pages, true);
}

/// A walk that overflows ends the process, and one that is quadratic does not
/// return for hours.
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

/// Each page of a wide node takes the node's box without a look at its kids:
/// 40,000 pages of 40,000 kids are 800 million looks.
#[test]
fn every_page_of_a_wide_node_is_read_in_linear_time() {
    let pages: u32 = 40_000;
    let kids: String = (0..pages).map(|i| format!("{} 0 R ", 3 + i)).collect();
    let mut objects = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (2, format!("<< /Type /Pages /Kids [{kids}] /Count {pages} /MediaBox [0 0 200 200] >>")),
    ];
    objects.extend((0..pages).map(|i| (3 + i, format!("<< /Type /Page /Parent 2 0 R /N {i} >>"))));
    let doc = PdfDocument::from_bytes(file(&objects, &[])).expect("opens");
    crate::work::reset();
    for i in 0..pages as usize {
        let page = doc.page_object(i).expect("reads");
        let page = page.as_dict().expect("a dictionary");
        assert_eq!(page.get("N"), Some(&Object::Integer(i as i64)));
        assert!(page.contains_key("MediaBox"));
    }
    // The page in the walk, the page again and the node it takes its box from.
    let loads = crate::work::count(crate::work::Work::PageTreeNodeLoads);
    assert!(loads <= 3 * pages as usize + 1, "{loads} nodes loaded");
    let kept = doc.page_cache.lock_or_recover().bytes();
    assert!(kept <= 256 * 1024, "{kept} bytes of pages kept");
}

/// Thirteen levels that each list the next three times are 1,594,323 pages:
/// more than a walk takes. The pages before the limit read; every other answer
/// is the limit, and never a shorter document.
#[test]
fn a_tree_past_the_node_limit_says_so() {
    let mut objects = vec![(1, "<< /Type /Catalog /Pages 2 0 R >>".to_string())];
    for id in 2..15 {
        let kid = id + 1;
        objects.push((id, format!("<< /Type /Pages /Kids [{kid} 0 R {kid} 0 R {kid} 0 R] >>")));
    }
    objects.push((15, "<< /Type /Page /Parent 14 0 R /MediaBox [0 0 10 10] >>".to_string()));
    let doc = PdfDocument::from_bytes(file(&objects, &[])).expect("opens");
    let limit = |answer: Result<()>| {
        matches!(&answer, Err(Error::ResourceLimit(m)) if m.contains("1000000 nodes"))
    };
    assert!(doc.get_page(600_000).is_ok());
    for _ in 0..2 {
        assert!(limit(doc.page_count().map(drop)));
        assert!(limit(doc.all_page_refs().map(drop)));
        assert!(limit(doc.get_page(900_000).map(drop)));
        assert!(limit(doc.page_ref_table().map(drop)));
    }
    assert!(doc.get_page(600_000).is_ok());
}

fn widths(doc: &PdfDocument) -> Vec<i64> {
    (0..doc.page_count().expect("counts"))
        .map(|i| {
            let page = doc.get_page(i).expect("page");
            let media = page.as_dict().and_then(|d| d.get("MediaBox")).and_then(Object::as_array);
            media.expect("box")[2].as_integer().expect("width")
        })
        .collect()
}

/// A deleted object that a node still lists is null (§7.3.10): no page, no
/// slot, whether the counts above it know or not.
#[test]
fn a_freed_kid_is_no_page() {
    // Pages 3, 4, 5 are 10, 20 and 30 wide; 4 and 5 hang from node 6.
    for (freed, counts, kept) in [
        (3, (3, 2), vec![20, 30]),
        (4, (3, 2), vec![10, 30]),
        (5, (3, 2), vec![10, 20]),
        (6, (3, 2), vec![10]),
        (4, (2, 1), vec![10, 30]),
        (6, (1, 2), vec![10]),
    ] {
        let page = |id: u32, parent: u32| {
            (id, format!("<< /Type /Page /Parent {parent} 0 R /MediaBox [0 0 {} 10] >>", (id - 2) * 10))
        };
        let objects = [
            (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
            (2, format!("<< /Type /Pages /Kids [3 0 R 6 0 R] /Count {} >>", counts.0)),
            page(3, 2),
            page(4, 6),
            page(5, 6),
            (6, format!("<< /Type /Pages /Parent 2 0 R /Kids [4 0 R 5 0 R] /Count {} >>", counts.1)),
        ];
        let doc = PdfDocument::from_bytes(file(&objects, &[freed])).expect("opens");
        assert_eq!(widths(&doc), kept, "{freed} freed, counts {counts:?}");
        assert_eq!(doc.all_page_refs().expect("lists").len(), kept.len(), "{freed} freed");
        assert!(doc.get_page(kept.len()).is_err(), "{freed} freed, counts {counts:?}");
    }
}

/// The page after a node that lists a deleted page takes the next number, not
/// the one the node's `/Count` leaves room for.
#[test]
fn a_page_after_a_node_with_a_freed_kid_takes_the_next_number() {
    let page = |id: u32, parent: u32| {
        (id, format!("<< /Type /Page /Parent {parent} 0 R /MediaBox [0 0 {} 10] >>", (id - 2) * 10))
    };
    for freed in [3, 4] {
        let objects = [
            (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
            (2, "<< /Type /Pages /Kids [6 0 R 5 0 R] /Count 3 >>".to_string()),
            page(3, 6),
            page(4, 6),
            page(5, 2),
            (6, "<< /Type /Pages /Parent 2 0 R /Kids [3 0 R 4 0 R] /Count 2 >>".to_string()),
        ];
        let doc = PdfDocument::from_bytes(file(&objects, &[freed])).expect("opens");
        assert_eq!(widths(&doc), [(7 - i64::from(freed) - 2) * 10, 30], "{freed} freed");
    }
}

/// The one node under the root is deleted: its pages went with it.
#[test]
fn the_pages_under_a_freed_node_are_gone() {
    let objects = [
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string()),
        (3, "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R] /Count 1 >>".to_string()),
        (4, "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 10 10] >>".to_string()),
    ];
    let doc = PdfDocument::from_bytes(file(&objects, &[3])).expect("opens");
    assert_eq!(doc.page_count().expect("counts"), 0);
    assert!(doc.get_page(0).is_err());
}

/// The root says it holds one page; a node under it and a page beside the node
/// hold three.
#[test]
fn a_root_that_counts_too_few_keeps_every_page() {
    let page = |id: u32, parent: u32, width: u32| {
        (id, format!("<< /Type /Page /Parent {parent} 0 R /MediaBox [0 0 {width} 10] >>"))
    };
    let objects = [
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (2, "<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 1 >>".to_string()),
        (3, "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R 5 0 R] /Count 2 >>".to_string()),
        page(4, 3, 10),
        page(5, 3, 20),
        page(6, 2, 30),
    ];
    let doc = PdfDocument::from_bytes(file(&objects, &[])).expect("opens");
    assert_eq!(widths(&doc), [10, 20, 30]);
}

/// A page nested past the limit is that limit when it is read, and the pages
/// beside it keep their numbers.
#[test]
fn a_page_past_a_limit_says_so_and_the_others_read() {
    let deep = format!("{}{}", "[".repeat(5_000), "]".repeat(5_000));
    let page = |id: u32, more: &str| {
        (id, format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {id} 10] {more} >>"))
    };
    let objects = [
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (2, "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>".to_string()),
        page(3, ""),
        page(4, &format!("/Deep {deep}")),
        page(5, ""),
    ];
    let doc = PdfDocument::from_bytes(file(&objects, &[])).expect("opens");
    assert_eq!(doc.page_count().expect("counts"), 3);
    let refused = doc.get_page(1);
    assert!(matches!(refused, Err(Error::ResourceLimit(_))), "{refused:?}");
    assert_eq!(doc.get_page_media_box(2).expect("reads").2, 5.0);
}

/// A cancel at any poll of a walk ends it cancelled, and the walk goes on from
/// there: the next call answers in full.
#[test]
fn a_walk_cancelled_at_any_poll_goes_on_from_there() {
    let (bytes, pages) = chain(700, |_| true);
    type Call = fn(&PdfDocument) -> Result<usize>;
    let calls: [(&str, Call); 4] = [
        ("last page", |doc| doc.get_page(699).map(|_| 700)),
        ("table", |doc| doc.page_ref_table().map(|t| t.len())),
        ("references", |doc| doc.all_page_refs().map(|r| r.len())),
        ("count", PdfDocument::get_page_count_by_scanning),
    ];
    for (name, call) in calls {
        let whole = CancelCheck::tripping_at(usize::MAX);
        {
            let doc = PdfDocument::from_bytes(bytes.clone()).expect("opens");
            let _job = enter(&whole);
            assert_eq!(call(&doc).expect(name), pages);
        }
        assert!(whole.polls() >= 2, "{name}: {} polls", whole.polls());
        let step = (whole.polls() / 40).max(1);
        for n in (1..=whole.polls()).step_by(step) {
            let doc = PdfDocument::from_bytes(bytes.clone()).expect("opens");
            let cut = {
                let _job = enter(&CancelCheck::tripping_at(n));
                call(&doc)
            };
            assert!(
                matches!(&cut, Err(Error::Io(e)) if e.to_string().contains("cancelled")),
                "{name}, poll {n}: {cut:?}"
            );
            assert_eq!(call(&doc).expect(name), pages, "{name} after poll {n}");
            assert_eq!(doc.get_page_media_box(pages - 1).expect("reads").2, 200.0);
        }
    }
}
