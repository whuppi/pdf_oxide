//! A comment is white space (ISO 32000-1 7.2.3), so it may stand between a stream's
//! dictionary and the keyword `stream`. Such a stream was taken for damaged and read
//! as null: a page showed no image, and a save wrote the file without it.
//!
//! No Dart battery holds such files: the package writes no comment there.
#![cfg(feature = "test-support")]

use super::support::{open_editor_from_bytes, pdf_from_objects, stream_object};
use crate::document::PdfDocument;
use crate::editor::SaveOptions;
use crate::host::dispatch;
use crate::host::positioned_write::CountingWriter;
use crate::object::{Object, ObjectRef};

/// What stands between `>>` and `stream`.
fn between() -> Vec<(&'static str, Vec<u8>)> {
    let long = [&b"\n% "[..], &[b'c'; 9000], b"\n"].concat();
    vec![
        ("a line end", b"\n".to_vec()),
        ("a comment that ends in LF", b"\n% why\n".to_vec()),
        ("a comment that ends in CR", b"\r% why\r".to_vec()),
        ("a comment that ends in CRLF", b"\r\n% why\r\n".to_vec()),
        ("a comment right after the dictionary", b"% why\n".to_vec()),
        ("two comments", b"\n% one\n% two\n".to_vec()),
        ("two comments with space and a NUL around", b" \t% one\r\n \0\x0c% two\n  ".to_vec()),
        ("an empty comment", b"\n%\n".to_vec()),
        ("a comment that says stream", b"\n% the stream\n".to_vec()),
        ("a comment that is stream and data", b"\n% >> stream\n% stream\n".to_vec()),
        ("a comment that says endobj and endstream", b"\n% endstream endobj\n".to_vec()),
        ("a comment with brackets never closed", b"\n% (<< [ <\n".to_vec()),
        ("a comment of 9,000 bytes", long),
    ]
}

/// Data whose first and last bytes a reader could take for something else: each is
/// the stream's own.
const DATA: [&[u8]; 5] = [b"% not a comment\nq Q", b" q Q ", b"\nq Q", b"stream\nq Q", b"\x00\xff\r"];

/// One page; object 4 is a stream of `data` after `gap`, and `length` its `/Length`.
fn file(gap: &[u8], data: &[u8], length: &str) -> Vec<u8> {
    pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Extra 4 0 R >>\nendobj\n".to_vec(),
        [format!("4 0 obj\n<< /Mark /Four /Length {length} >>").as_bytes(), gap, b"stream\n", data, b"\nendstream\nendobj\n"].concat(),
        format!("5 0 obj\n{}\nendobj\n", data.len()).into_bytes(),
    ])
}

/// The data of the stream that the page names, and the entry that marks it.
fn read(pdf: &[u8]) -> Option<Vec<u8>> {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).expect("opens");
    let page = doc.load_object(doc.all_page_refs().expect("the pages")[0]).expect("a page");
    let extra = page.as_dict().expect("a page").get("Extra")?.as_reference()?;
    match doc.load_object(extra).expect("reads") {
        Object::Stream { dict, body } => {
            assert_eq!(dict.get("Mark").and_then(|m| m.as_name()), Some("Four"));
            Some(body.read_whole_raw().expect("the data"))
        },
        _ => None,
    }
}

/// The table and what follows it cut off, so the file is rebuilt from its objects.
fn without_table(pdf: &[u8]) -> Vec<u8> {
    let table = pdf.windows(7).rposition(|w| w == b"\nxref\n0").expect("a table") + 1;
    [&pdf[..table], b"trailer\n<< /Root 1 0 R >>\n"].concat()
}

/// The stream is the same with every one of them as with a line end alone, byte for
/// byte, by its length, by one behind a reference, and by its end where the length
/// is wrong; in a file whose table is lost; and saved.
#[test]
fn a_comment_before_the_keyword_changes_nothing() {
    let _lane = crate::host::engine_state::EngineState::new();
    for (what, gap) in between() {
        for data in DATA {
            let own = data.len().to_string();
            for length in [own.as_str(), "5 0 R"] {
                let what = format!("{what}, {data:?}, /Length {length}");
                let pdf = file(&gap, data, length);
                assert_eq!(read(&pdf).as_deref(), Some(data), "{what}");
                assert_eq!(read(&without_table(&pdf)).as_deref(), Some(data), "{what}, the table lost");
                let mut out = CountingWriter::new(Vec::new());
                let options = SaveOptions { compress: false, object_streams: false, ..SaveOptions::full_rewrite() };
                dispatch::edit_save_with_options(&mut open_editor_from_bytes(&pdf, "stream_comment"), &mut out, &options, &crate::cancel::CancelCheck::none())
                    .unwrap_or_else(|e| panic!("{what}: {e}"));
                assert_eq!(read(&out.into_inner()).as_deref(), Some(data), "{what}, saved");
            }
        }
        // Found by `endstream`, the line end before that is not the data's.
        let pdf = file(&gap, b"q Q", "99999");
        assert_eq!(read(&pdf).as_deref(), Some(&b"q Q"[..]), "{what}, a wrong length");
    }
}

/// A file that ends inside the comment, or behind it, has no stream there: it opens
/// as it does without the comment, and the object is no data.
#[test]
fn a_comment_the_file_ends_in_is_no_stream() {
    let _lane = crate::host::engine_state::EngineState::new();
    let head = |gap: &[u8]| {
        let pdf = file(gap, b"q Q", "3");
        let at = pdf.windows(8).position(|w| w == b"/Mark /F").expect("the object");
        let end = at + pdf[at..].windows(2).position(|w| w == b">>").expect("its end") + 2;
        (pdf, end)
    };
    let (plain, end) = head(b"\n");
    let bare = PdfDocument::from_bytes(plain[..end].to_vec()).map(|doc| doc.page_count().ok()).ok();
    for gap in [&b"\n% cut stream"[..], b"\n% whole\n", b"\n% one\n% strea", b"\n%"] {
        let (pdf, end) = head(gap);
        let cut = &pdf[..end + gap.len()];
        assert_eq!(PdfDocument::from_bytes(cut.to_vec()).map(|doc| doc.page_count().ok()).ok(), bare, "{gap:?}");
        if let Ok(doc) = PdfDocument::from_bytes(cut.to_vec()) {
            let four = doc.load_object(ObjectRef::new(4, 0));
            assert!(!matches!(four, Ok(Object::Stream { .. })), "{gap:?}: {four:?}");
        }
    }
}

/// An object stream and the table that is a stream are read past it too, the first
/// also by the rebuild of a file whose table is lost.
#[test]
fn an_object_stream_and_a_table_stream_read_past_it() {
    let _lane = crate::host::engine_state::EngineState::new();
    for (what, gap) in between() {
        let commented = |id: u32, entries: &str, data: &[u8]| {
            let plain = stream_object(id, entries, data);
            let at = plain.windows(8).position(|w| w == b"\nstream\n").expect("the keyword");
            [&plain[..at], &gap, &plain[at + 1..]].concat()
        };
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let members = "<< /Type /Catalog /Pages 2 0 R >> << /Type /Pages /Kids [3 0 R] /Count 1 >> << /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>";
        let starts: Vec<usize> = members.match_indices("<< ").map(|(at, _)| at).filter(|at| at == &0 || members.as_bytes()[at - 2] == b'>').collect();
        let list: String = starts.iter().zip(1..).map(|(at, id)| format!("{id} {at} ")).collect();
        let packed = pdf.len();
        pdf.extend(commented(4, &format!("/Type /ObjStm /N 3 /First {}", list.len()), format!("{list}{members}").as_bytes()));
        let table = pdf.len();
        let small = |at: usize| u32::try_from(at).expect("small");
        let rows: Vec<u8> = [(0u8, 0u32, 255u8), (2, 4, 0), (2, 4, 1), (2, 4, 2), (1, small(packed), 0), (1, small(table), 0)]
            .iter()
            .flat_map(|(kind, at, last)| [&[*kind][..], &at.to_be_bytes(), &[*last]].concat())
            .collect();
        pdf.extend(commented(5, "/Type /XRef /W [1 4 1] /Size 6 /Root 1 0 R", &rows));
        let lost = pdf[..table].to_vec();
        pdf.extend_from_slice(format!("startxref\n{table}\n%%EOF\n").as_bytes());

        let doc = PdfDocument::from_bytes(pdf).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(!doc.xref_repaired(), "{what}: the table was not read");
        assert_eq!(doc.page_count().expect("counts"), 1, "{what}");
        let doc = PdfDocument::from_bytes(lost).unwrap_or_else(|e| panic!("{what}, rebuilt: {e}"));
        assert_eq!(doc.page_count().expect("counts"), 1, "{what}, rebuilt");
    }
}
