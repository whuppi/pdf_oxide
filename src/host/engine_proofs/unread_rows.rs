//! A row of the cross-reference table that does not read says nothing about its
//! object. It was taken for a free one, and since a free object is deleted, a
//! page with such a row was gone from the file and from every save of it.
//!
//! No Dart battery holds such tables: the package writes none.
#![cfg(feature = "test-support")]

use super::support::{open_editor_from_bytes, stream_object};
use crate::document::PdfDocument;
use crate::editor::{DocumentEditor, SaveOptions};
use crate::host::dispatch;
use crate::host::positioned_write::CountingWriter;
use crate::object::ObjectRef;

/// The objects of a file of three pages, which show `one`, `two` and `three`.
/// Object `n` is `objects()[n - 1]`; the pages are 3, 4 and 5.
fn objects() -> Vec<Vec<u8>> {
    let mut all = vec![
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>\nendobj\n".to_vec(),
    ];
    all.extend((3..6).map(page));
    all.extend([(6, "one"), (7, "two"), (8, "three")].map(|(id, text)| shows(id, text)));
    all.push(b"9 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_vec());
    all
}

fn page(id: u32) -> Vec<u8> {
    format!("{id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 9 0 R >> >> /Contents {} 0 R >>\nendobj\n", id + 3).into_bytes()
}

fn shows(id: u32, text: &str) -> Vec<u8> {
    stream_object(id, "", format!("BT /F1 12 Tf 20 100 Td ({text}) Tj ET").as_bytes())
}

/// The file of [`objects`], whose rows 0 to 9 `edit` changes. `end` is what each
/// row ends in: 20 bytes in all as the standard has it, or 21.
fn file(end: &str, edit: impl FnOnce(&mut Vec<String>)) -> Vec<u8> {
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut rows = vec![format!("0000000000 65535 f{end}")];
    for object in objects() {
        rows.push(format!("{:010} 00000 n{end}", pdf.len()));
        pdf.extend_from_slice(&object);
    }
    edit(&mut rows);
    let table = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 10\n{}trailer\n<< /Size 10 /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n", rows.concat()).as_bytes());
    pdf
}

/// An update of `pdf`: the object `body` written after it, if there is one, and a
/// table of the one row `row` for object `id`, where `{at}` is the place of `body`.
fn updated(mut pdf: Vec<u8>, id: u32, body: Option<Vec<u8>>, row: &str) -> Vec<u8> {
    let prev = crate::xref::find_xref_offset(&mut std::io::Cursor::new(&pdf)).expect("a table");
    let at = pdf.len();
    pdf.extend(body.unwrap_or_default());
    let table = pdf.len();
    let row = row.replace("{at}", &format!("{at:010}"));
    pdf.extend_from_slice(format!("xref\n{id} 1\n{row}\ntrailer\n<< /Size 10 /Root 1 0 R /Prev {prev} >>\nstartxref\n{table}\n%%EOF\n").as_bytes());
    pdf
}

fn opened(pdf: &[u8]) -> PdfDocument {
    PdfDocument::from_bytes(pdf.to_vec()).expect("opens")
}

/// What each page shows, by its number.
fn read(pdf: &[u8]) -> Vec<String> {
    let doc = opened(pdf);
    (0..doc.page_count().expect("counts")).map(|n| doc.extract_text(n).expect("reads").trim().to_string()).collect()
}

fn saved(pdf: &[u8]) -> Vec<String> {
    let mut editor = open_editor_from_bytes(pdf, "unread_rows");
    let mut out = CountingWriter::new(Vec::new());
    dispatch::edit_save_with_options(&mut editor, &mut out, &SaveOptions::full_rewrite(), &crate::cancel::CancelCheck::none()).expect("saves");
    read(&out.into_inner())
}

const ALL: [&str; 3] = ["one", "two", "three"];

/// A comment is no row and takes no row's number: the rows after it are those of
/// their objects, and the table is one that reads.
#[test]
fn a_comment_between_the_rows_moves_none() {
    let _lane = crate::host::engine_state::EngineState::new();
    for before in 0..=10 {
        let pdf = file(" \n", |rows| rows.insert(before, "% 1415926535897932384626433832795028841971\n".to_string()));
        assert_eq!(read(&pdf), ALL, "before row {before}");
        assert_eq!(saved(&pdf), ALL, "before row {before}, saved");
        assert!(!opened(&pdf).xref_repaired(), "before row {before}: every row reads");
    }
}

/// One row that does not read, of each kind, anywhere in the table, in rows of 20
/// bytes and of 21: every page is there and is itself. The file counts as one that
/// was repaired, as its objects are those that a search found.
#[test]
fn an_unread_row_loses_nothing() {
    let _lane = crate::host::engine_state::EngineState::new();
    let kinds: [(&str, fn(&str) -> String); 4] = [
        ("too few parts", |_| "0000000000".to_string()),
        ("the offset", |row| row.replacen("000000", "00x000", 1)),
        ("the generation", |row| row.replace(" 00000 ", " 0000x ")),
        ("the letter", |row| row.replace(" n", " z")),
    ];
    for end in [" \n", " \r\n"] {
        for (kind, spoil) in kinds {
            for at in 1..=9 {
                let pdf = file(end, |rows| {
                    let whole = rows[at].trim_end().to_string();
                    rows[at] = format!("{}{end}", spoil(&whole));
                    assert_ne!(rows[at].trim_end(), whole);
                });
                let what = format!("{kind} of row {at}, rows ending in {end:?}");
                assert_eq!(read(&pdf), ALL, "{what}");
                assert_eq!(saved(&pdf), ALL, "{what}, saved");
                assert!(opened(&pdf).xref_repaired(), "{what}: the file was searched");
            }
        }
    }
}

/// One row too few or too many moves the rows after it: each then names the place
/// of a neighbour, whose content is never read under the number.
#[test]
fn a_table_one_row_off_shows_no_neighbours_content() {
    let _lane = crate::host::engine_state::EngineState::new();
    for at in 1..=9 {
        let short = file(" \n", |rows| drop(rows.remove(at)));
        assert_eq!(read(&short), ALL, "row {at} is missing");
        assert_eq!(saved(&short), ALL, "row {at} is missing, saved");
        let long = file(" \n", |rows| rows.insert(at, rows[at].clone()));
        assert_eq!(read(&long), ALL, "row {at} stands twice");
        assert_eq!(saved(&long), ALL, "row {at} stands twice, saved");
    }
}

/// What a readable row frees stays deleted, though its body is in the file and
/// another row does not read.
#[test]
fn a_freed_object_stays_deleted_beside_an_unread_row() {
    let _lane = crate::host::engine_state::EngineState::new();
    for unread in [3, 5, 7, 9] {
        let pdf = file(" \n", |rows| {
            rows[4] = "0000000000 00001 f \n".to_string();
            rows[unread] = "no row at all\n".to_string();
        });
        assert!(opened(&pdf).load_object(ObjectRef::new(4, 0)).expect("null").is_null());
        assert_eq!(read(&pdf), ["one", "three"], "row {unread} does not read");
        assert_eq!(saved(&pdf), ["one", "three"], "row {unread} does not read, saved");
    }
}

/// An unread row of an update beside older tables. The object is the newest the
/// file holds: neither the version the older table names, nor nothing. One that
/// a table freed stays deleted, unless it was written again after that.
#[test]
fn an_unread_row_of_an_update_is_the_newest_object() {
    let _lane = crate::host::engine_state::EngineState::new();
    const UNREAD: &str = "{at} 0000x n ";
    const FREE: &str = "0000000000 00001 f ";
    let base = || file(" \n", |_| {});
    let new = || Some(shows(7, "new"));
    let cases = [
        ("written again", updated(base(), 7, new(), UNREAD), vec!["one", "new", "three"]),
        ("not written again", updated(base(), 7, None, UNREAD), vec!["one", "two", "three"]),
        ("written again, twice", updated(updated(base(), 7, Some(shows(7, "between")), "{at} 00000 n "), 7, new(), UNREAD), vec!["one", "new", "three"]),
        ("a page freed before", updated(updated(base(), 4, None, FREE), 4, None, UNREAD), vec!["one", "three"]),
        ("a page freed before, and written again", updated(updated(base(), 4, None, FREE), 4, Some(page(4)), UNREAD), vec!["one", "two", "three"]),
        ("a page freed after", updated(updated(base(), 4, Some(page(4)), UNREAD), 4, None, FREE), vec!["one", "three"]),
        ("read again after", updated(updated(base(), 7, Some(shows(7, "between")), UNREAD), 7, new(), "{at} 00000 n "), vec!["one", "new", "three"]),
    ];
    for (what, pdf, expected) in cases {
        assert_eq!(read(&pdf), expected, "{what}");
        assert_eq!(saved(&pdf), expected, "{what}, saved");
    }
}

/// An object that only an object stream holds has no header to be found by: the
/// older table says where it is.
#[test]
fn an_unread_row_of_an_object_in_an_object_stream_finds_it() {
    let _lane = crate::host::engine_state::EngineState::new();
    let packed = DocumentEditor::from_bytes(file(" \n", |_| {}))
        .expect("edits")
        .save_to_bytes_with_options(SaveOptions { object_streams: true, ..SaveOptions::full_rewrite() })
        .expect("saves");
    let doc = opened(&packed);
    let (id, root) = (doc.all_page_refs().expect("the pages")[1].id, doc.trailer().as_dict().expect("a trailer")["Root"].as_reference().expect("a root"));
    assert!(doc.container_stream_of(id).is_some(), "the page is in an object stream");
    let mut pdf = updated(packed, id, None, "0000000000 0000x n ");
    // The update names the catalog of the packed file.
    let own = format!("/Root {} 0 R", root.id);
    let at = pdf.windows(11).rposition(|w| w == b"/Root 1 0 R").expect("the update's trailer");
    pdf.splice(at..at + 11, own.into_bytes());
    assert_eq!(read(&pdf), ALL);
    assert_eq!(saved(&pdf), ALL);
}

/// A signature over a file whose objects a search chose is not judged, and an
/// update is not appended to one.
#[test]
fn a_file_with_an_unread_row_takes_no_append() {
    let _lane = crate::host::engine_state::EngineState::new();
    let pdf = file(" \n", |rows| rows[5] = "no row at all\n".to_string());
    let mut editor = open_editor_from_bytes(&pdf, "unread_rows_append");
    let mut out = CountingWriter::new(Vec::new());
    let options = SaveOptions { incremental: true, ..SaveOptions::full_rewrite() };
    assert!(dispatch::edit_save_with_options(&mut editor, &mut out, &options, &crate::cancel::CancelCheck::none()).is_err());
}
