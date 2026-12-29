//! A save numbers the objects it adds itself: the streams it packs objects into,
//! the table. A number was taken from the end of the file, though the file may
//! name it for an object it does not hold, which is null. The null and the new
//! object were then written under one number, and no reader opened the file; the
//! save had reported success.
//!
//! No Dart battery holds such files: the package writes no reference to an
//! object that is not there.
#![cfg(feature = "test-support")]

use super::support::{open_editor_from_bytes, pdf_from_objects, stream_object};
use crate::document::PdfDocument;
use crate::editor::{DocumentEditor, DocumentInfo, EncryptionAlgorithm, EncryptionConfig, SaveOptions};
use crate::error::Result;
use crate::host::dispatch;
use crate::host::positioned_write::CountingWriter;
use crate::object::{Object, ObjectRef};

/// Two pages, which show `one` and `two`, in objects 1 to 7. The catalog, the
/// first page and the page tree get these entries and kids more.
fn file(catalog: &str, page: &str, kids: &str) -> Vec<u8> {
    let resources = "/Resources << /Font << /F1 7 0 R >> >>";
    let shows = |id: u32, text: &str| stream_object(id, "", format!("BT /F1 12 Tf 20 100 Td ({text}) Tj ET").as_bytes());
    pdf_from_objects(&[
        format!("1 0 obj\n<< /Type /Catalog /Pages 2 0 R {catalog} >>\nendobj\n").into_bytes(),
        format!("2 0 obj\n<< /Type /Pages /Kids [3 0 R 4 0 R {kids}] /Count 2 >>\nendobj\n").into_bytes(),
        format!("3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] {resources} /Contents 5 0 R {page} >>\nendobj\n").into_bytes(),
        format!("4 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] {resources} /Contents 6 0 R >>\nendobj\n").into_bytes(),
        shows(5, "one"),
        shows(6, "two"),
        b"7 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_vec(),
    ])
}

/// The first number past the file, those a save takes after it, one it does not
/// reach, one that no file of this length has, and the last there is.
const MISSING: [u32; 8] = [8, 9, 10, 11, 12, 50, 99_999, u32::MAX];

fn save(editor: &mut DocumentEditor, options: &SaveOptions) -> Result<Vec<u8>> {
    let mut out = CountingWriter::new(Vec::new());
    dispatch::edit_save_with_options(editor, &mut out, options, &crate::cancel::CancelCheck::none())?;
    Ok(out.into_inner())
}

fn edited(pdf: &[u8]) -> DocumentEditor {
    open_editor_from_bytes(pdf, "new_numbers")
}

fn stamped(pdf: &[u8]) -> DocumentEditor {
    let mut editor = edited(pdf);
    dispatch::edit_add_stamp(&mut editor, &[0, 1], "Draft", 10.0, 10.0, 80.0, 30.0, 0.5).expect("stamps");
    editor
}

fn merged(into: &[u8], from: &[u8]) -> Result<Vec<u8>> {
    let mut editor = edited(into);
    editor.merge_from_bytes(from)?;
    save(&mut editor, &SaveOptions::full_rewrite())
}

/// `pdf` written in every way there is, each with the pages it must show.
fn written(pdf: &[u8]) -> Vec<(&'static str, Result<Vec<u8>>, Vec<&'static str>)> {
    let two = || vec!["one", "two"];
    let full = SaveOptions::full_rewrite;
    let locked = |algorithm| SaveOptions::with_encryption(EncryptionConfig::new("", "owner").with_algorithm(algorithm));
    let other = file("", "", "");
    let mut ways = vec![
        ("a full save", save(&mut edited(pdf), &full()), two()),
        ("saved again", {
            let mut editor = edited(pdf);
            save(&mut editor, &full()).and_then(|_| save(&mut editor, &full()))
        }, two()),
        ("without object streams", save(&mut edited(pdf), &SaveOptions { object_streams: false, ..full() }), two()),
        ("every object kept", save(&mut edited(pdf), &SaveOptions { garbage_collect: false, compress: false, ..full() }), two()),
        ("AES-256", save(&mut edited(pdf), &locked(EncryptionAlgorithm::Aes256)), two()),
        ("RC4", save(&mut edited(pdf), &locked(EncryptionAlgorithm::Rc4_128)), two()),
        ("stamped", save(&mut stamped(pdf), &full()), two()),
        ("stamped, without object streams", save(&mut stamped(pdf), &SaveOptions { object_streams: false, ..full() }), two()),
        ("another file merged into it", merged(pdf, &other), vec!["one", "two", "one", "two"]),
        ("merged into another file", merged(&other, pdf), vec!["one", "two", "one", "two"]),
        ("its second page alone", {
            let mut editor = edited(pdf);
            dispatch::edit_select_pages(&mut editor, &[1]).and_then(|()| save(&mut editor, &full()))
        }, vec!["two"]),
        ("a title, appended", {
            let mut editor = edited(pdf);
            dispatch::edit_set_metadata(&mut editor, DocumentInfo { title: Some("A title".to_string()), ..Default::default() })
                .and_then(|()| save(&mut editor, &SaveOptions::incremental()))
        }, two()),
    ];
    #[cfg(all(feature = "pdfa", feature = "rendering"))]
    ways.push(("PDF/A-2", {
        let mut editor = edited(pdf);
        dispatch::edit_convert_to_pdf_a(&mut editor, 2, &crate::cancel::CancelCheck::none()).and_then(|_| save(&mut editor, &full()))
    }, two()));
    ways
}

/// The value of `key` in the catalog, or in the page that shows `one`, followed.
fn names(doc: &PdfDocument, key: &str) -> Object {
    let mut holders = vec![doc.catalog().expect("a catalog")];
    holders.extend(doc.all_page_refs().expect("the pages").into_iter().map(|page| doc.load_object(page).expect("a page")));
    let value = holders.iter().find_map(|holder| holder.as_dict()?.get(key).cloned()).unwrap_or(Object::Null);
    match value {
        Object::Reference(r) => doc.load_object(r).expect("reads"),
        direct => direct,
    }
}

/// Every written file opens as it stands, shows its pages, and what named nothing
/// names nothing still.
fn assert_sound(what: &str, out: Result<Vec<u8>>, pages: &[&str], key: &str) {
    let out = out.unwrap_or_else(|e| panic!("{what}: {e}"));
    let doc = PdfDocument::from_bytes(out.clone()).unwrap_or_else(|e| panic!("{what}: does not open: {e}"));
    assert!(!doc.xref_repaired(), "{what}: opens by a rebuild alone");
    let count = doc.page_count().unwrap_or_else(|e| panic!("{what}: {e}"));
    let shown: Vec<String> = (0..count).map(|n| doc.extract_text(n).unwrap_or_else(|e| panic!("{what}, page {n}: {e}")).trim().to_string()).collect();
    let shown: Vec<&str> = shown.iter().map(|text| text.trim_start_matches("DRAFT").trim_end_matches("DRAFT").trim()).collect();
    assert_eq!(shown, pages, "{what}");
    if !key.is_empty() {
        assert_eq!(names(&doc, key), Object::Null, "{what}: {key} was missing, and is an object now");
    }
    // qpdf refuses a file with a number above a third of its length.
    let highest = doc.all_object_ids().last().copied().expect("objects");
    assert!((highest as usize) < out.len() / 3, "{what}: object {highest} in {} bytes", out.len());
}

/// One missing object, named from the catalog, from a page and in the page tree,
/// by each number, in every way of writing the file.
#[test]
fn a_missing_object_stays_missing_and_every_save_opens() {
    let _lane = crate::host::engine_state::EngineState::new();
    for n in MISSING {
        for (place, key, pdf) in [
            ("the form", "AcroForm", file(&format!("/AcroForm {n} 0 R"), "", "")),
            ("the catalog", "Extra", file(&format!("/Extra {n} 0 R"), "", "")),
            ("the outlines", "Outlines", file(&format!("/Outlines {n} 0 R"), "", "")),
            ("a page", "Thumb", file("", &format!("/Thumb {n} 0 R"), "")),
            ("the pages", "", file("", "", &format!("{n} 0 R"))),
        ] {
            for (way, out, pages) in written(&pdf) {
                // A form of the file itself may be made by the save it is merged in.
                assert_sound(&format!("{place} names {n}, {way}"), out, &pages, key);
            }
        }
    }
}

/// Several missing ones in a row: all the numbers a save would take next.
#[test]
fn no_number_of_a_row_of_missing_ones_is_taken() {
    let _lane = crate::host::engine_state::EngineState::new();
    let row: String = (8..40).map(|n| format!("{n} 0 R ")).collect();
    let pdf = file(&format!("/Extra [{row}] /AcroForm 8 0 R"), &format!("/Annots [{row}]"), "");
    for (way, out, pages) in written(&pdf) {
        assert_sound(&format!("a row, {way}"), out, &pages, "AcroForm");
    }
}

/// A `/Size` far past the objects is no reason for a far number.
#[test]
fn a_size_past_the_objects_moves_no_number() {
    let _lane = crate::host::engine_state::EngineState::new();
    let pdf = file("", "", "");
    let at = pdf.windows(7).rposition(|w| w == b"/Size 8").expect("a size");
    let mut wrong = pdf.clone();
    wrong.splice(at..at + 7, *b"/Size 100000");
    for (way, out, pages) in written(&wrong) {
        // An append keeps what the file says of itself.
        if way != "a title, appended" {
            assert_sound(&format!("Size 100000, {way}"), out, &pages, "");
        }
    }
}

/// [`file`] whose second page has `/Contents n 0 R`, with `more` before the table,
/// which does not list it.
fn unlisted(n: u32, more: &[u8]) -> Vec<u8> {
    let mut pdf = file("", "", "");
    let own = b"6 0 R >>\nendobj";
    let at = pdf.windows(own.len()).position(|w| w == own).expect("the second page");
    pdf[at..at + 8].copy_from_slice(format!("{:<8}", format!("{n} 0 R>>")).as_bytes());
    let table = pdf.windows(10).rposition(|w| w == b"xref\n0 8\n0").expect("a table");
    let end = pdf.windows(9).rposition(|w| w == b"startxref").expect("an end");
    pdf.truncate(end);
    pdf.splice(table..table, more.iter().copied());
    pdf.extend_from_slice(format!("startxref\n{}\n%%EOF\n", table + more.len()).as_bytes());
    pdf
}

/// An object that is in the file and not in its table is there to be read, and
/// every way of writing the file writes it. What it names goes with it.
#[test]
fn an_object_the_table_does_not_list_is_written() {
    let _lane = crate::host::engine_state::EngineState::new();
    let shows = |id: u32| stream_object(id, "/Beside 41 0 R", b"BT /F1 12 Tf 20 100 Td (unlisted) Tj ET");
    let beside = b"41 0 obj\n<< /Is /Beside >>\nendobj\n".to_vec();
    for n in [8, 9, 12, 30] {
        let pdf = unlisted(n, &[shows(n), beside.clone()].concat());
        let doc = PdfDocument::from_bytes(pdf.clone()).expect("opens");
        assert_eq!(doc.extract_text(1).expect("reads").trim(), "unlisted", "object {n}");
        for (way, out, pages) in written(&pdf) {
            let pages: Vec<&str> = pages.into_iter().scan(false, |seen, page| {
                // The other file of a merge shows its own second page.
                let own = page == "two" && !std::mem::replace(seen, true) && way != "merged into another file";
                Some(if own { "unlisted" } else { page })
            }).collect();
            let pages = if way == "merged into another file" { vec!["one", "two", "one", "unlisted"] } else { pages };
            assert_sound(&format!("object {n} is not listed, {way}"), out, &pages, "");
        }
    }
}

/// One that does not parse is null to every reader and an error to a save that
/// needs it, as a listed one is: written as null it would be lost. A page itself
/// is never left out.
#[test]
fn an_unlisted_object_that_does_not_parse_is_an_error_and_so_is_a_page() {
    let _lane = crate::host::engine_state::EngineState::new();
    let broken = b"9 0 obj\n<< /Length (( >>\nendobj\n";
    let pdf = unlisted(9, broken);
    assert_eq!(PdfDocument::from_bytes(pdf.clone()).expect("opens").extract_text(1).expect("reads").trim(), "", "null to a reader");
    let at = pdf.windows(broken.len()).position(|w| w == broken).expect("the object");
    let refused = save(&mut edited(&pdf), &SaveOptions::full_rewrite()).expect_err("saved without the object").to_string();
    assert!(refused.contains(&format!("at byte {at}: object 9 0 R is in the file")), "{refused}");
    let mut pdf = file("", "", "9 0 R");
    let table = pdf.windows(10).rposition(|w| w == b"xref\n0 8\n0").expect("a table");
    let end = pdf.windows(9).rposition(|w| w == b"startxref").expect("an end");
    pdf.truncate(end);
    pdf.splice(table..table, broken.iter().copied());
    pdf.extend_from_slice(format!("startxref\n{}\n%%EOF\n", table + broken.len()).as_bytes());
    assert!(save(&mut edited(&pdf), &SaveOptions::full_rewrite()).is_err(), "a page that does not read was left out");
}

/// Ten pages in objects 4 to 13, far from the page tree, so that the opening does
/// not read those in the middle. The fifth has the entries `page`; its content is
/// object `content`. The file ends at object 24.
fn long(page: &str, content: u32) -> Vec<u8> {
    long_from("", page, content)
}

/// [`long`] with entries more in its catalog.
fn long_from(catalog: &str, page: &str, content: u32) -> Vec<u8> {
    let mut objects = vec![
        format!("1 0 obj\n<< /Type /Catalog /Pages 2 0 R {catalog} >>\nendobj\n").into_bytes(),
        format!("2 0 obj\n<< /Type /Pages /Kids [{}] /Count 10 >>\nendobj\n", (4..14).map(|id| format!("{id} 0 R ")).collect::<String>()).into_bytes(),
        stream_object(3, "", &[b' '; 70_000]),
    ];
    for id in 4..14 {
        let (entries, content) = if id == 8 { (page, content) } else { ("", id + 10) };
        objects.push(format!("{id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 24 0 R >> >> /Contents {content} 0 R {entries} >>\nendobj\n").into_bytes());
    }
    objects.extend((14..24).map(|id| stream_object(id, "", format!("BT /F1 12 Tf 20 100 Td (p{}) Tj ET", id - 14).as_bytes())));
    objects.push(b"24 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_vec());
    pdf_from_objects(&objects)
}

/// What each page of a written file shows, and the fifth page's `/Thumb`.
fn shown(what: &str, out: &[u8]) -> (Vec<String>, Object) {
    let doc = PdfDocument::from_bytes(out.to_vec()).unwrap_or_else(|e| panic!("{what}: does not open: {e}"));
    assert!(!doc.xref_repaired(), "{what}: opens by a rebuild alone");
    let count = doc.page_count().unwrap_or_else(|e| panic!("{what}: {e}"));
    let texts = (0..count).map(|n| doc.extract_text(n).expect("reads").trim().replace("DRAFT", "").trim().to_string()).collect();
    (texts, names(&doc, "Thumb"))
}

/// A page that the opening does not read names a missing object by the number the
/// first new object gets, before an edit and in the save itself.
#[test]
fn a_missing_object_that_is_named_late_stays_missing() {
    let _lane = crate::host::engine_state::EngineState::new();
    let pages: Vec<String> = (0..10).map(|n| format!("p{n}")).collect();
    for n in 25..32 {
        let pdf = long(&format!("/Thumb {n} 0 R"), 18);
        for (way, out, _) in written(&pdf) {
            // An append leaves the bytes of the page as they are.
            if way == "a title, appended" || way == "its second page alone" {
                continue;
            }
            let what = format!("a page names {n}, {way}");
            let (texts, thumb) = shown(&what, &out.unwrap_or_else(|e| panic!("{what}: {e}")));
            let own: Vec<&String> = texts.iter().filter(|text| text.starts_with('p')).collect();
            assert_eq!(own, pages.iter().collect::<Vec<_>>(), "{what}");
            assert_eq!(thumb, Object::Null, "{what}: it was missing, and is an object now");
        }
    }
}

/// An unlisted object that is met late is written. Where a new object has its
/// number by then, the save fails: the two were taken for one.
#[test]
fn an_unlisted_object_that_is_met_late_is_written_or_the_save_fails() {
    let _lane = crate::host::engine_state::EngineState::new();
    for n in [25, 26, 40] {
        let pdf = long("", n);
        let table = pdf.windows(9).rposition(|w| w == b"xref\n0 25").expect("a table");
        let end = pdf.windows(9).rposition(|w| w == b"startxref").expect("an end");
        let more = stream_object(n, "", b"BT /F1 12 Tf 20 100 Td (p4) Tj ET");
        let pdf = [&pdf[..table], &more[..], &pdf[table..end], format!("startxref\n{}\n%%EOF\n", table + more.len()).as_bytes()].concat();
        let all: Vec<String> = (0..10).map(|n| format!("p{n}")).collect();
        for (way, out, _) in written(&pdf) {
            // An append reads no page: its new title can take the number.
            if way == "a title, appended" {
                continue;
            }
            let what = format!("object {n} is met late, {way}");
            let numbers_first = ["AES-256", "RC4", "stamped", "stamped, without object streams", "another file merged into it", "PDF/A-2"].contains(&way);
            match out {
                Ok(_) if way == "its second page alone" => {},
                Ok(out) => {
                    let own: Vec<String> = shown(&what, &out).0.into_iter().filter(|text| text.starts_with('p')).collect();
                    assert_eq!(own, all, "{what}");
                },
                Err(e) => assert!(numbers_first && n < 40, "{what}: {e}"),
            }
        }
    }
}

/// What an unlisted object names is written with it, also where nothing of it is
/// in memory any more: its objects are larger than what the document keeps.
#[test]
fn what_an_unlisted_object_names_is_written_with_it() {
    let _lane = crate::host::engine_state::EngineState::new();
    // Where the catalog names 52 the new objects begin past the unlisted ones,
    // and else before them.
    for catalog in ["", "/Extra 52 0 R"] {
    let pdf = long_from(catalog, "/Thumb 40 0 R", 18);
    let table = pdf.windows(9).rposition(|w| w == b"xref\n0 25").expect("a table");
    let end = pdf.windows(9).rposition(|w| w == b"startxref").expect("an end");
    // Twelve in a row, each naming the next, of a megabyte each.
    let more: Vec<u8> = (40..52).flat_map(|id| {
        let filler = "x".repeat(1 << 20);
        format!("{id} 0 obj\n<< /Is {id} /Next {} 0 R /Filler ({filler}) >>\nendobj\n", id + 1).into_bytes()
    }).collect();
    let pdf = [&pdf[..table], &more[..], &pdf[table..end], format!("startxref\n{}\n%%EOF\n", table + more.len()).as_bytes()].concat();
    for (what, options) in [
        ("a full save", SaveOptions::full_rewrite()),
        ("every object kept", SaveOptions { garbage_collect: false, ..SaveOptions::full_rewrite() }),
    ] {
        let out = save(&mut edited(&pdf), &options).unwrap_or_else(|e| panic!("{what}: {e}"));
        let (texts, mut object) = shown(what, &out);
        assert_eq!(texts.len(), 10, "{what}");
        let doc = PdfDocument::from_bytes(out).expect("opens");
        for id in 40..52 {
            let dict = object.as_dict().unwrap_or_else(|| panic!("{what}: object {id} is lost")).clone();
            assert_eq!(dict.get("Is").and_then(Object::as_integer), Some(id), "{what}");
            object = match dict.get("Next") {
                Some(Object::Reference(next)) => doc.load_object(*next).expect("reads"),
                _ => Object::Null,
            };
        }
        assert_eq!(object, Object::Null, "{what}: the last names nothing");
    }
    }
}

/// The wall behind all of it: a number of the save's own that is written twice is
/// known to it, and it fails. An object of the source or of an edit may be written
/// again as it is.
#[test]
#[cfg(feature = "rendering")]
fn a_new_number_written_twice_is_known() {
    let mut entries = crate::editor::XrefEntries::new(8);
    for id in [3, 8, 3, 9] {
        entries.push((id, 0, 0, true));
    }
    assert_eq!(entries.twice(), None);
    entries.push((8, 0, 0, true));
    assert_eq!(entries.twice(), Some(8));
}

/// A file that leaves no number for a new object says so when it is edited.
#[test]
fn a_file_with_the_last_number_takes_no_new_object() {
    let _lane = crate::host::engine_state::EngineState::new();
    let mut pdf = file("", "", "");
    let prev = crate::xref::find_xref_offset(&mut std::io::Cursor::new(&pdf)).expect("a table");
    let at = pdf.len();
    let last = u32::MAX - 1;
    pdf.extend_from_slice(format!("{last} 0 obj\n<< /Last true >>\nendobj\n").as_bytes());
    let table = pdf.len();
    pdf.extend_from_slice(format!("xref\n{last} 1\n{at:010} 00000 n \ntrailer\n<< /Size 8 /Root 1 0 R /Prev {prev} >>\nstartxref\n{table}\n%%EOF\n").as_bytes());
    let doc = PdfDocument::from_bytes(pdf.clone()).expect("opens");
    assert!(doc.load_object(ObjectRef::new(last, 0)).expect("reads").as_dict().is_some());
    let refused = DocumentEditor::from_bytes(pdf).map(|_| ()).expect_err("no number is left").to_string();
    assert!(refused.contains("leaves no number"), "{refused}");
}
