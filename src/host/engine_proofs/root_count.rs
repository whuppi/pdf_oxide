//! A root of the page tree that counts as many pages as it has entries counts too
//! few when an entry is a group of several. Such a count was believed: the last
//! pages were in no count, and a save left them out without a word.
//!
//! No Dart battery holds such trees: the package writes none.
#![cfg(feature = "test-support")]

use super::support::{open_editor_from_bytes, pdf_from_objects, stream_object};
use crate::document::PdfDocument;
use crate::editor::{EditableDocument, SaveOptions};
use crate::host::dispatch;
use crate::host::positioned_write::CountingWriter;

/// A file whose root, object 2, has these `kids` and `count`. Page `n` is object
/// `10 + 2n` and shows the word `page-n-`; `groups` are nodes, each its object
/// number, its kids and its count.
fn file(kids: &str, count: usize, pages: usize, groups: &[(u32, &str, usize)], padding: usize) -> Vec<u8> {
    let last = 10 + 2 * pages as u32;
    let numbers = groups.iter().map(|(id, ..)| id + 1).max().unwrap_or(0).max(last);
    let mut objects: Vec<Vec<u8>> = (1..numbers).map(|id| format!("{id} 0 obj\nnull\nendobj\n").into_bytes()).collect();
    let mut put = |id: u32, body: Vec<u8>| objects[id as usize - 1] = body;
    put(1, b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec());
    put(2, format!("2 0 obj\n<< /Type /Pages /Kids [{kids}] /Count {count} >>\nendobj\n").into_bytes());
    put(3, b"3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_vec());
    for (id, kids, count) in groups {
        put(*id, format!("{id} 0 obj\n<< /Type /Pages /Parent 2 0 R /Kids [{kids}] /Count {count} >>\nendobj\n").into_bytes());
    }
    for n in 0..pages as u32 {
        let id = 10 + 2 * n;
        put(id, format!("{id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>\nendobj\n", id + 1).into_bytes());
        if id + 1 < last {
            let content = format!("BT /F1 9 Tf 20 100 Td (page-{n}-) Tj ET\n%{}", "x".repeat(padding));
            put(id + 1, stream_object(id + 1, "", content.as_bytes()));
        }
    }
    pdf_from_objects(&objects)
}

/// The pages by their words, each number read on its own.
fn read(pdf: &[u8]) -> Vec<String> {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).expect("opens");
    let count = doc.page_count().expect("counts");
    (0..count).map(|page| doc.extract_text(page).expect("reads").trim().to_string()).collect()
}

fn saved(pdf: &[u8]) -> Vec<String> {
    let mut editor = open_editor_from_bytes(pdf, "root_count");
    let mut out = CountingWriter::new(Vec::new());
    dispatch::edit_save_with_options(&mut editor, &mut out, &SaveOptions::full_rewrite(), &crate::cancel::CancelCheck::none()).expect("saves");
    read(&out.into_inner())
}

fn words(pages: impl IntoIterator<Item = usize>) -> Vec<String> {
    pages.into_iter().map(|n| format!("page-{n}-")).collect()
}

fn refs(pages: impl IntoIterator<Item = usize>) -> String {
    pages.into_iter().map(|n| format!("{} 0 R ", 10 + 2 * n)).collect()
}

/// Wherever the group stands, each page has its number, and a save and a merge
/// keep them all.
#[test]
fn a_group_among_as_many_entries_as_counted_keeps_every_page() {
    let _lane = crate::host::engine_state::EngineState::new();
    let trees = [
        ("first", format!("5 0 R {}", refs([2])), 2, 3, refs([0, 1]), 2),
        ("last", format!("{}5 0 R", refs([0])), 2, 3, refs([1, 2]), 2),
        ("in the middle", format!("{}5 0 R {}", refs([0]), refs([3])), 3, 4, refs([1, 2]), 2),
        ("last of a wide root", format!("{}5 0 R", refs(0..70)), 71, 73, refs([70, 71, 72]), 3),
        ("first of a wide root", format!("5 0 R {}", refs(3..73)), 71, 73, refs([0, 1, 2]), 3),
    ];
    for (place, kids, count, pages, group, held) in trees {
        // The last page of a file has no content object after it.
        let pdf = file(&kids, count, pages + 1, &[(5, group.as_str(), held)], 0);
        assert_eq!(read(&pdf), words(0..pages), "the group {place}");
        assert_eq!(saved(&pdf), words(0..pages), "the group {place}, saved");
        let one = file(&refs([0]), 1, 2, &[], 0);
        let mut editor = open_editor_from_bytes(&one, "root_count_merge");
        editor.merge_from_bytes(&pdf).expect("merges");
        assert_eq!(editor.page_count().expect("counts"), pages + 1, "the group {place}, merged");
    }
}

/// A tree whose count is too low where the count cannot see it: a group in the
/// middle of a list of pages that are spread over the file. The count stays what
/// the file says, and every whole-file write keeps the pages past it.
fn uncounted() -> Vec<u8> {
    // The group is the last object of the file, far from the root.
    let kids = format!("{}300 0 R {}", refs(0..40), refs(43..83));
    file(&kids, 81, 84, &[(300, refs([40, 41, 42]).as_str(), 3)], 20_000)
}

fn counted(pdf: &[u8]) -> usize {
    PdfDocument::from_bytes(pdf.to_vec()).expect("opens").page_count().expect("counts")
}

fn written(editor: &mut crate::editor::DocumentEditor) -> Vec<String> {
    let mut out = CountingWriter::new(Vec::new());
    dispatch::edit_save_with_options(editor, &mut out, &SaveOptions::full_rewrite(), &crate::cancel::CancelCheck::none()).expect("saves");
    read(&out.into_inner())
}

/// No page is lost in a save, a merge or a conversion, whatever the count is;
/// the same editor saves the same file again, and shows the count it showed.
#[test]
fn a_page_past_the_count_is_written() {
    let _lane = crate::host::engine_state::EngineState::new();
    let pdf = uncounted();
    assert_eq!(counted(&pdf), 81, "what the file says");
    let mut editor = open_editor_from_bytes(&pdf, "root_count_past");
    assert_eq!(written(&mut editor), words(0..83));
    assert_eq!(written(&mut editor), words(0..83), "saved again");
    assert_eq!(editor.page_count().expect("counts"), 81);

    let mut into = open_editor_from_bytes(&file(&refs([0]), 1, 2, &[], 0), "root_count_into");
    into.merge_from_bytes(&pdf).expect("merges");
    assert_eq!(written(&mut into), words([0].into_iter().chain(0..83)), "merged into another file");
    let mut under = open_editor_from_bytes(&pdf, "root_count_under");
    under.merge_from_bytes(&file(&refs([0]), 1, 2, &[], 0)).expect("merges");
    assert_eq!(written(&mut under), words((0..81).chain([0, 81, 82])), "another file merged into it");
}

/// The conversion writes the whole file as well.
#[test]
#[cfg(all(feature = "pdfa", feature = "rendering"))]
fn a_page_past_the_count_is_converted() {
    let _lane = crate::host::engine_state::EngineState::new();
    let mut editor = open_editor_from_bytes(&uncounted(), "root_count_pdfa");
    dispatch::edit_convert_to_pdf_a(&mut editor, 2, &crate::cancel::CancelCheck::none()).expect("converts");
    assert_eq!(written(&mut editor), words(0..83));
}

/// While every page the file counts is in the list, in whatever order and with
/// other pages beside them, the uncounted ones come along at the end. Once a page
/// was taken out they do not: whoever keeps one page to pass it on never saw the
/// others, and their text is in no byte of the output.
#[test]
fn a_page_no_number_shows_leaves_with_the_first_page_taken_out() {
    let _lane = crate::host::engine_state::EngineState::new();
    let pdf = uncounted();
    let edited = |edit: &dyn Fn(&mut crate::editor::DocumentEditor)| {
        let mut editor = open_editor_from_bytes(&pdf, "root_count_edited");
        edit(&mut editor);
        let mut out = CountingWriter::new(Vec::new());
        dispatch::edit_save_with_options(&mut editor, &mut out, &SaveOptions::full_rewrite(), &crate::cancel::CancelCheck::none()).expect("saves");
        out.into_inner()
    };
    let hidden = |out: &[u8]| ["page-81-", "page-82-"].iter().any(|w| out.windows(w.len()).any(|b| b == w.as_bytes()));

    let kept = edited(&|e| dispatch::edit_select_pages(e, &[0]).expect("keeps"));
    assert_eq!(read(&kept), words([0]));
    assert!(!hidden(&kept), "one page kept: a page nobody saw is in the output");
    let removed = edited(&|e| dispatch::edit_delete_pages(e, &[80]).expect("removes"));
    assert_eq!(read(&removed), words(0..80));
    assert!(!hidden(&removed), "one page removed: a page nobody saw is in the output");

    let backwards: Vec<usize> = (0..81).rev().collect();
    let turned = edited(&|e| dispatch::edit_select_pages(e, &backwards).expect("reorders"));
    assert_eq!(read(&turned), words((0..81).rev().chain([81, 82])), "every counted page is there, in another order");
    let appended = edited(&|e| {
        dispatch::edit_select_pages(e, &backwards).expect("reorders");
        e.merge_from_bytes(&file(&refs([0]), 1, 2, &[], 0)).map(|_| ()).expect("appends");
    });
    assert_eq!(read(&appended), words((0..81).rev().chain([0, 81, 82])), "and with a page appended");

    let mut editor = open_editor_from_bytes(&pdf, "root_count_extract");
    let mut out = CountingWriter::new(Vec::new());
    crate::host::probe::extract_pages(&mut editor, &backwards, &mut out, &crate::cancel::CancelCheck::none()).expect("extracts");
    assert_eq!(read(&out.into_inner()), words((0..81).rev()), "taken into a file of their own, the pages asked for");
}

/// A redaction is refused in a file with a page that no number shows: what the
/// caller searched never held it, and the save would write it with its text. A
/// page is past the count, or behind the number of another one where a group
/// counts too few.
#[test]
fn a_redaction_is_refused_beside_a_page_no_number_shows() {
    let _lane = crate::host::engine_state::EngineState::new();
    let hidden = file(&format!("5 0 R {}", refs([2])), 3, 4, &[(5, refs([0, 1]).as_str(), 1)], 0);
    let doc = PdfDocument::from_bytes(hidden.clone()).expect("opens");
    assert!((0..doc.page_count().expect("counts")).all(|i| !doc.extract_text(i).expect("reads").contains("page-1-")), "page-1- is never shown");
    let none = crate::cancel::CancelCheck::none;
    for (what, pdf) in [("past the count", uncounted()), ("behind another number", hidden)] {
        let refused = |result: crate::error::Result<()>| match result {
            Err(crate::error::Error::Unsupported(why)) => assert!(why.contains("does not count"), "{what}: {why}"),
            other => panic!("{what}: {other:?}"),
        };
        let mut editor = open_editor_from_bytes(&pdf, "root_count_redact");
        refused(dispatch::edit_redact(&mut editor, 0, &[[0.0, 0.0, 200.0, 200.0]], None, &none()).map(|_| ()));
        editor.add_redaction(0, [0.0, 0.0, 200.0, 200.0], None).expect("marks");
        refused(dispatch::edit_apply_redactions(&mut editor, &none()).map(|_| ()));
    }
}

/// Where every page has its number the text is gone from the bytes of the output,
/// also in a file whose root counts too few.
#[test]
fn a_redacted_page_is_gone_from_the_bytes() {
    let _lane = crate::host::engine_state::EngineState::new();
    let none = crate::cancel::CancelCheck::none;
    let pdf = file(&format!("{}5 0 R", refs([0])), 2, 4, &[(5, refs([1, 2]).as_str(), 2)], 0);
    assert_eq!(counted(&pdf), 3);
    let mut editor = open_editor_from_bytes(&pdf, "root_count_gone");
    for page in 0..3 {
        if PdfDocument::from_bytes(pdf.clone()).expect("opens").extract_text(page).expect("reads").contains("page-2-") {
            dispatch::edit_redact(&mut editor, page, &[[0.0, 0.0, 200.0, 200.0]], None, &none()).expect("redacts");
        }
    }
    let mut out = CountingWriter::new(Vec::new());
    dispatch::edit_save_with_options(&mut editor, &mut out, &SaveOptions::full_rewrite(), &none()).expect("saves");
    let out = out.into_inner();
    let holds = |word: &str| out.windows(word.len()).any(|w| w == word.as_bytes());
    assert!(holds("(page-0-)") && holds("(page-1-)") && !holds("page-2-"));
}

/// Sanitising goes through the objects of the file, so a page past the count loses
/// its scripts as every page does.
#[test]
fn a_page_past_the_count_is_sanitised() {
    let _lane = crate::host::engine_state::EngineState::new();
    let none = crate::cancel::CancelCheck::none;
    let text = uncounted();
    let page = 10 + 2 * 82;
    // The last page of the list gets an action that runs a script; the table is
    // rebuilt on opening.
    let head = format!("\n{page} 0 obj\n<< /Type /Page ");
    let at = text.windows(head.len()).position(|w| w == head.as_bytes()).expect("the page") + head.len();
    let mut pdf = text.clone();
    pdf.splice(at..at, b"/AA << /O << /S /JavaScript /JS (hidden-script) >> >> ".iter().copied());
    assert_eq!(counted(&pdf), 81);
    let mut editor = open_editor_from_bytes(&pdf, "root_count_sanitise");
    dispatch::edit_sanitize(&mut editor, &["scripts"], &none()).expect("sanitises");
    let mut out = CountingWriter::new(Vec::new());
    dispatch::edit_save_with_options(&mut editor, &mut out, &SaveOptions::full_rewrite(), &none()).expect("saves");
    let out = out.into_inner();
    assert_eq!(read(&out).len(), 83);
    assert!(!out.windows(13).any(|w| w == b"hidden-script"));
}

/// A group that lists more pages than it counts, under a root that believes it:
/// the save keeps them all.
#[test]
fn a_group_that_counts_too_few_loses_no_page_in_a_save() {
    let _lane = crate::host::engine_state::EngineState::new();
    let pdf = file(&format!("5 0 R {}", refs([2])), 2, 4, &[(5, refs([0, 1]).as_str(), 1)], 0);
    assert_eq!(PdfDocument::from_bytes(pdf.clone()).expect("opens").page_count().expect("counts"), 3);
    assert_eq!(saved(&pdf), words(0..3));
}

/// The trees writers make are counted as before: pages alone, groups of one page
/// each, and groups that add up.
#[test]
fn a_true_count_stays() {
    let _lane = crate::host::engine_state::EngineState::new();
    assert_eq!(read(&file(&refs(0..5), 5, 6, &[], 0)), words(0..5));
    let singles = [(5, refs([0])), (6, refs([1]))];
    let groups: Vec<(u32, &str, usize)> = singles.iter().map(|(id, kids)| (*id, kids.as_str(), 1)).collect();
    assert_eq!(read(&file("5 0 R 6 0 R", 2, 3, &groups, 0)), words(0..2));
    let pairs = [(5, refs([0, 1])), (6, refs([2, 3]))];
    let groups: Vec<(u32, &str, usize)> = pairs.iter().map(|(id, kids)| (*id, kids.as_str(), 2)).collect();
    assert_eq!(read(&file("5 0 R 6 0 R", 4, 5, &groups, 0)), words(0..4));
}

/// The count of a long list of pages looks at two of them, never at each.
#[test]
fn a_wide_root_is_counted_without_its_pages() {
    use std::io::{Read, Seek, SeekFrom};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    struct Counted(std::io::Cursor<Vec<u8>>, Arc<AtomicUsize>);
    impl Read for Counted {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1.fetch_add(n, Ordering::Relaxed);
            Ok(n)
        }
    }
    impl Seek for Counted {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            self.0.seek(to)
        }
    }
    let _lane = crate::host::engine_state::EngineState::new();
    for pages in [60, 400] {
    let pdf = file(&refs(0..pages), pages, pages + 1, &[], 70_000);
    let size = pdf.len();
    let read = Arc::new(AtomicUsize::new(0));
    let doc = PdfDocument::from_external_reader(Box::new(Counted(std::io::Cursor::new(pdf), Arc::clone(&read)))).expect("opens");
    let before = read.load(Ordering::Relaxed);
    assert_eq!(doc.page_count().expect("counts"), pages);
    let asked = read.load(Ordering::Relaxed) - before;
    assert!(asked < 200_000, "{pages} pages: {asked} bytes read of {size}");
    }
}
