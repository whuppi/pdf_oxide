//! An object that is in the file and does not parse is null to every reader, so the
//! rest of the file can be shown. A save wrote that null and reported success: the
//! object was gone, and with it what another reader still made of it, such as the
//! font of a page whose name holds a space. A save that needs the object is
//! refused now, as it was where the table names bytes that are no object.
//!
//! No Dart battery holds these files in every place and operation.
#![cfg(feature = "test-support")]

use super::support::{open_editor_from_bytes, pdf_from_objects, stream_object};
use crate::cancel::CancelCheck;
use crate::document::PdfDocument;
use crate::editor::{DocumentEditor, DocumentInfo, EncryptionConfig, SaveOptions};
use crate::error::Result;
use crate::host::binary_codec::{kind_of, ErrorKind};
use crate::host::positioned_write::CountingWriter;
use crate::host::{dispatch, probe};
use crate::object::{Object, ObjectRef};

const NONE: fn() -> CancelCheck = CancelCheck::none;

/// What stands at the place the table gives for object 7.
const DAMAGE: [(&str, &str); 6] = [
    ("no object", "%%%% not an object %%%%\n"),
    ("cut short", "7 0 obj\n<< /Mark /Seven /Box [0 0 200\nendobj\n"),
    ("a wrong token", "7 0 obj\n) /Mark /Seven >>\nendobj\n"),
    ("a font name with a space", "7 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /AAAAAA+Two Words >>\nendobj\n"),
    ("a stream whose dictionary is cut short", "7 0 obj\n<< /Mark /Seven /Box [0 0 200\nstream\nx\nendstream\nendobj\n"),
    ("a stream without an end", "7 0 obj\n<< /Mark /Seven >>\nstream\nx\nendobj\n"),
];

const SOUND: &str = "7 0 obj\n<< /Mark /Seven >>\nendobj\n";

/// Where object 7 is named.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Named {
    Catalog,
    /// By the first page.
    First,
    /// By an object that the first page names.
    Behind,
    /// As the content of the first page.
    Content,
    /// By the second page.
    Second,
    Nowhere,
}

const PLACES: [Named; 6] = [Named::Catalog, Named::First, Named::Behind, Named::Content, Named::Second, Named::Nowhere];

/// Two pages, objects 3 and 4, and object 7 named from `place`.
fn file(place: Named, seven: &str) -> Vec<u8> {
    let at = |here: Named, entry: &'static str| if place == here { entry } else { "" };
    let content = if place == Named::Content { 7 } else { 5 };
    pdf_from_objects(&[
        format!("1 0 obj\n<< /Type /Catalog /Pages 2 0 R {} >>\nendobj\n", at(Named::Catalog, "/Extra 7 0 R")).into_bytes(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>\nendobj\n".to_vec(),
        format!(
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents {content} 0 R {} {} >>\nendobj\n",
            at(Named::First, "/Extra 7 0 R"),
            at(Named::Behind, "/Extra 8 0 R")
        )
        .into_bytes(),
        format!("4 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 6 0 R {} >>\nendobj\n", at(Named::Second, "/Extra 7 0 R")).into_bytes(),
        stream_object(5, "", b"q Q"),
        stream_object(6, "", b"q Q"),
        seven.as_bytes().to_vec(),
        format!("8 0 obj\n<< /Beside [{}] >>\nendobj\n", at(Named::Behind, "7 0 R")).into_bytes(),
    ])
}

/// [`file`], object 7 being the first member of an object stream, beside a sound one.
fn packed(place: Named) -> Vec<u8> {
    let mut pdf = file(place, "");
    let prev = crate::xref::find_xref_offset(&mut std::io::Cursor::new(&pdf)).expect("a table");
    let small = |at: usize| u32::try_from(at).expect("small");
    let members = ") /Mark /Seven >> << /Beside true >>";
    let list = format!("7 0 9 {} ", members.find("<< /Beside").expect("the sound one"));
    let stream = small(pdf.len());
    pdf.extend(stream_object(10, &format!("/Type /ObjStm /N 2 /First {}", list.len()), format!("{list}{members}").as_bytes()));
    let table = small(pdf.len());
    let rows: Vec<u8> = [(2u8, 10u32, 0u8), (2, 10, 1), (1, stream, 0), (1, table, 0)]
        .iter()
        .flat_map(|(kind, at, last)| [&[*kind][..], &at.to_be_bytes(), &[*last]].concat())
        .collect();
    pdf.extend(stream_object(11, &format!("/Type /XRef /W [1 4 1] /Index [7 1 9 3] /Size 12 /Root 1 0 R /Prev {prev}"), &rows));
    pdf.extend_from_slice(format!("startxref\n{table}\n%%EOF\n").as_bytes());
    pdf
}

/// Every damage from every place, object 7 on its own and in an object stream.
fn damaged() -> Vec<(String, Named, Vec<u8>)> {
    let mut all = Vec::new();
    for place in PLACES {
        for (kind, seven) in DAMAGE {
            all.push((format!("{kind}, named {place:?}"), place, file(place, seven)));
        }
        if place != Named::Content {
            all.push((format!("in an object stream, named {place:?}"), place, packed(place)));
        }
    }
    all
}

fn edited(pdf: &[u8]) -> DocumentEditor {
    open_editor_from_bytes(pdf, "unparsed_object")
}

/// A file an operation wrote, or its error; one that fails leaves no finished file.
fn written(run: impl FnOnce(&mut CountingWriter<Vec<u8>>) -> Result<()>) -> Result<Vec<u8>> {
    let mut out = CountingWriter::new(Vec::new());
    let result = run(&mut out);
    let bytes = out.into_inner();
    if result.is_err() {
        assert!(!bytes.ends_with(b"%%EOF\n") && !bytes.ends_with(b"%%EOF"), "a finished file");
    }
    result.map(|()| bytes)
}

fn save(editor: &mut DocumentEditor, options: &SaveOptions) -> Result<Vec<u8>> {
    written(|out| dispatch::edit_save_with_options(editor, out, options, &NONE()))
}

fn merged(first: &[u8], second: &[u8], pages: Option<&[usize]>) -> Result<Vec<u8>> {
    let mut editor = edited(first);
    probe::merge_pages(&mut editor, second.to_vec(), pages, &NONE())?;
    save(&mut editor, &SaveOptions::full_rewrite())
}

/// `pdf` written in every way, each with whether it takes the first page, the
/// second, and what the catalog names.
fn ways(pdf: &[u8]) -> Vec<(&'static str, Result<Vec<u8>>, [bool; 3])> {
    let full = SaveOptions::full_rewrite;
    let other = file(Named::Nowhere, SOUND);
    let chosen = |pages: &[usize]| {
        let mut editor = edited(pdf);
        dispatch::edit_select_pages(&mut editor, pages).and_then(|()| save(&mut editor, &full()))
    };
    let taken = |pages: &[usize]| {
        let mut editor = edited(pdf);
        written(|out| probe::extract_pages(&mut editor, pages, out, &NONE()))
    };
    let mut ways = vec![
        ("a full save", save(&mut edited(pdf), &full()), [true; 3]),
        ("without object streams", save(&mut edited(pdf), &SaveOptions { object_streams: false, ..full() }), [true; 3]),
        ("a compressing save", save(&mut edited(pdf), &SaveOptions { object_streams: true, prune_resources: true, merge_duplicates: true, ..full() }), [true; 3]),
        ("encrypted", save(&mut edited(pdf), &SaveOptions::with_encryption(EncryptionConfig::new("", "owner"))), [true; 3]),
        ("another file merged into it", merged(pdf, &other, None), [true; 3]),
        ("merged into another file", merged(&other, pdf, None), [true, true, false]),
        ("its first page merged into another file", merged(&other, pdf, Some(&[0])), [true, false, false]),
        ("its second page merged into another file", merged(&other, pdf, Some(&[1])), [false, true, false]),
        ("the second page deleted", chosen(&[0]), [true, false, true]),
        ("the first page deleted", chosen(&[1]), [false, true, true]),
        ("the first page extracted", taken(&[0]), [true, false, true]),
        ("the second page extracted", taken(&[1]), [false, true, true]),
    ];
    #[cfg(all(feature = "pdfa", feature = "rendering"))]
    ways.push((
        "PDF/A-2",
        {
            let mut editor = edited(pdf);
            dispatch::edit_convert_to_pdf_a(&mut editor, 2, &NONE()).and_then(|_| save(&mut editor, &full()))
        },
        [true; 3],
    ));
    ways
}

/// The save that needs the object is refused as a damaged file, and says which
/// object it is or where; every other one is written and opens.
#[test]
fn a_save_that_needs_an_object_that_does_not_parse_is_refused() {
    let _lane = crate::host::engine_state::EngineState::new();
    for (what, place, pdf) in damaged() {
        let doc = PdfDocument::from_bytes(pdf.clone()).expect("opens");
        assert_eq!(doc.page_count().expect("counts"), 2, "{what}: both pages read as before");
        let at = pdf.windows(5).position(|w| w == b"%%%% ");
        for (way, out, [first, second, catalog]) in ways(&pdf) {
            // The search for duplicates reads every object, needed or not.
            if way == "a compressing save" && place == Named::Nowhere && at.is_some() {
                assert!(out.is_err(), "{what}: {way}: reads less now, so this exception can go");
                continue;
            }
            let needed = match place {
                Named::Catalog => catalog,
                Named::First | Named::Behind | Named::Content => first,
                Named::Second => second,
                Named::Nowhere => false,
            };
            match out {
                Ok(out) => {
                    assert!(!needed, "{what}: {way}: saved without the object");
                    assert!(PdfDocument::from_bytes(out).expect("opens").page_count().expect("counts") > 0, "{what}: {way}");
                },
                Err(e) => {
                    let said = e.to_string();
                    assert!(needed, "{what}: {way}: refused for an object it does not need: {said}");
                    assert_eq!(kind_of(&e), ErrorKind::Corrupted, "{what}: {way}: {said}");
                    // By its number and its place, or by its place where it has no number.
                    let header = b"7 0 obj\n";
                    let place = at.or_else(|| pdf.windows(header.len()).position(|w| w == header));
                    let place = place.or_else(|| pdf.windows(9).position(|w| w == b"\n10 0 obj").map(|at| at + 1)).expect("a place");
                    assert!(said.contains(&format!("at byte {place}")), "{what}: {way}: {said}");
                    assert!(at.is_some() || said.contains("object 7 0 R is in the file and does not parse"), "{what}: {way}: {said}");
                },
            }
        }
    }
}

/// Where every object is asked for, one that nothing names is as well.
#[test]
fn a_save_that_keeps_unreached_objects_needs_each_of_them() {
    let _lane = crate::host::engine_state::EngineState::new();
    for (what, _, pdf) in damaged() {
        let out = save(&mut edited(&pdf), &SaveOptions { garbage_collect: false, ..SaveOptions::full_rewrite() });
        assert!(out.is_err(), "{what}: saved without the object");
    }
}

/// A sound object, a written null and a number the file has no object for are no
/// damage, in every way and from every place.
#[test]
fn a_null_and_an_absent_object_stop_no_save() {
    let _lane = crate::host::engine_state::EngineState::new();
    for place in PLACES {
        let sound = file(place, if place == Named::Content { "7 0 obj\n<< /Length 3 >>\nstream\nq Q\nendstream\nendobj\n" } else { SOUND });
        let absent = String::from_utf8(sound.clone()).expect("text").replace("Extra 7 0 R", "Extra 70 0 R").replace("[7 0 R]", "[70 0 R]");
        // The table is one byte off then; the file opens by its headers.
        for (what, pdf) in [("sound", sound), ("null", file(place, "7 0 obj\nnull\nendobj\n")), ("absent", absent.into_bytes())] {
            for (way, out, _) in ways(&pdf) {
                assert!(out.is_ok(), "{what}, named {place:?}: {way}: {:?}", out.err());
            }
        }
    }
}

/// What the caller put in the object's place is written, and nothing is refused.
#[test]
fn a_replaced_object_is_not_asked_for() {
    let _lane = crate::host::engine_state::EngineState::new();
    for (kind, seven) in DAMAGE {
        let mut editor = edited(&file(Named::First, seven));
        let new = Object::Dictionary([("Mark".to_string(), Object::Name("New".to_string()))].into_iter().collect());
        editor.insert_modified(7, new.clone());
        let out = save(&mut editor, &SaveOptions::full_rewrite()).unwrap_or_else(|e| panic!("{kind}: {e}"));
        let doc = PdfDocument::from_bytes(out).expect("opens");
        let page = doc.load_object(doc.all_page_refs().expect("the pages")[0]).expect("a page");
        let extra = page.as_dict().expect("a page")["Extra"].as_reference().expect("a reference");
        assert_eq!(doc.load_object(ObjectRef::new(extra.id, 0)).expect("reads"), new, "{kind}");
    }
}

/// An append leaves the object's bytes where they are, so it goes on.
#[test]
fn an_append_keeps_the_damaged_bytes() {
    let _lane = crate::host::engine_state::EngineState::new();
    for (what, _, pdf) in damaged() {
        let mut editor = edited(&pdf);
        dispatch::edit_set_metadata(&mut editor, DocumentInfo { title: Some("A title".to_string()), ..Default::default() }).expect("sets");
        let out = save(&mut editor, &SaveOptions::incremental()).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(out.len() > pdf.len() && out.starts_with(&pdf), "{what}");
    }
}
