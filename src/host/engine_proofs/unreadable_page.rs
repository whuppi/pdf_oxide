//! A page that cannot be read is an error of every operation that writes the
//! file or judges it, and never a page left out. The list of the pages fails as
//! a whole when one page is damaged, and a list that failed was taken as a
//! document without pages: a full save wrote a valid file of none.
//!
//! No Dart battery holds these files in every layout and operation.
#![cfg(feature = "test-support")]

use super::support::{open_editor_from_bytes, pdf_from_objects, stream_object};
use crate::cancel::CancelCheck;
use crate::document::PdfDocument;
use crate::editor::{EditableDocument, SaveOptions};
use crate::error::{Error, Result};
use crate::host::positioned_write::CountingWriter;
use crate::host::{dispatch, probe};

/// What stands at the place the table gives for object 9.
#[derive(Clone, Copy, PartialEq)]
enum Nine {
    /// Bytes that are no object.
    Damaged,
    /// A sound page that shows `gamma`.
    Page,
}

/// Page A (object 3), page B (object 4) and object 9 between or after them, in
/// four trees; the content of A, B and 9 are objects 5, 6 and 7, the font 8,
/// and 10 is a node under the root where the tree has one.
fn layouts(nine: Nine) -> Vec<(&'static str, Vec<u8>)> {
    let tree = |kids: &str, count: u32, node: Option<&str>| {
        let parent = if node.is_some() { 10 } else { 2 };
        let page = |id: u32, parent: u32, content: u32| {
            format!(
                "{id} 0 obj\n<< /Type /Page /Parent {parent} 0 R /MediaBox [0 0 200 200] \
                 /Resources << /Font << /F1 8 0 R >> >> /Contents {content} 0 R >>\nendobj\n"
            )
            .into_bytes()
        };
        let show = |id: u32, word: &str| {
            stream_object(id, "", format!("BT /F1 12 Tf 20 100 Td ({word}) Tj ET").as_bytes())
        };
        pdf_from_objects(&[
            b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
            format!("2 0 obj\n<< /Type /Pages /Kids [{kids}] /Count {count} >>\nendobj\n").into_bytes(),
            page(3, parent, 5),
            page(4, 2, 6),
            show(5, "alpha"),
            show(6, "beta"),
            show(7, "gamma"),
            b"8 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>\nendobj\n".to_vec(),
            match nine {
                Nine::Damaged => b"%%%% not an object %%%%\n".to_vec(),
                Nine::Page => page(9, parent, 7),
            },
            format!("10 0 obj\n<< /Type /Pages /Parent 2 0 R /Kids [{}] /Count 2 >>\nendobj\n", node.unwrap_or("")).into_bytes(),
        ])
    };
    vec![
        ("between, counted", tree("3 0 R 9 0 R 4 0 R", 3, None)),
        ("between, not counted", tree("3 0 R 9 0 R 4 0 R", 2, None)),
        ("in a node", tree("10 0 R 4 0 R", 3, Some("3 0 R 9 0 R"))),
        ("last", tree("3 0 R 4 0 R 9 0 R", 3, None)),
    ]
}

/// A sound file of one page that shows `delta`.
fn sound() -> Vec<u8> {
    pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>\nendobj\n".to_vec(),
        stream_object(4, "", b"BT /F1 12 Tf 20 100 Td (delta) Tj ET"),
        b"5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>\nendobj\n".to_vec(),
    ])
}

/// A file an operation wrote, or its error; an operation that fails leaves no
/// finished file.
fn written(run: impl FnOnce(&mut CountingWriter<Vec<u8>>) -> Result<()>) -> Result<Vec<u8>> {
    let mut out = CountingWriter::new(Vec::new());
    let result = run(&mut out);
    let bytes = out.into_inner();
    if result.is_err() {
        assert!(!bytes.ends_with(b"%%EOF\n") && !bytes.ends_with(b"%%EOF"), "a finished file");
    }
    result.map(|()| bytes)
}

const NONE: fn() -> CancelCheck = CancelCheck::none;

fn save(pdf: &[u8], options: &SaveOptions) -> Result<Vec<u8>> {
    let mut editor = open_editor_from_bytes(pdf, "unreadable_page");
    written(|out| dispatch::edit_save_with_options(&mut editor, out, options, &NONE()))
}

fn merged(first: &[u8], second: &[u8]) -> Result<Vec<u8>> {
    let mut editor = open_editor_from_bytes(first, "unreadable_page_merge");
    probe::merge_pages(&mut editor, second.to_vec(), None, &NONE())?;
    written(|out| dispatch::edit_save_with_options(&mut editor, out, &SaveOptions::full_rewrite(), &NONE()))
}

/// Every operation that writes a file from all or some of the pages, with the
/// words of the pages it must keep when object 9 is a page.
fn writers(pdf: &[u8], order: &[&'static str]) -> Vec<(&'static str, Result<Vec<u8>>, Vec<&'static str>)> {
    let all = order.to_vec();
    let with = |options: SaveOptions| save(pdf, &options);
    let full = SaveOptions::full_rewrite;
    let mut marked = open_editor_from_bytes(pdf, "unreadable_page_marked");
    let marked = dispatch::edit_watermark(
        &mut marked, None, "MARK", 40.0, 0.0, 0.3, 0.5, 0.5, 0.5, "foreground",
        dispatch::WatermarkPosition::Centre,
    )
    .and_then(|_| written(|out| dispatch::edit_save_with_options(&mut marked, out, &full(), &NONE())));
    let mut out = vec![
        ("a full save", with(full()), all.clone()),
        ("a save that keeps unreached objects", with(SaveOptions { garbage_collect: false, ..full() }), all.clone()),
        ("a compressing save", with(SaveOptions { object_streams: true, prune_resources: true, merge_duplicates: true, ..full() }), all.clone()),
        ("a watermark on every page, saved", marked, all.clone()),
        ("a sound file merged into it", merged(pdf, &sound()), [all.clone(), vec!["delta"]].concat()),
        ("it merged into a sound file", merged(&sound(), pdf), [vec!["delta"], all.clone()].concat()),
        ("its first page extracted", {
            let mut editor = open_editor_from_bytes(pdf, "unreadable_page_extract");
            written(|out| probe::extract_pages(&mut editor, &[0], out, &NONE()))
        }, vec![all[0]]),
    ];
    #[cfg(all(feature = "pdfa", feature = "rendering"))]
    out.push(("a PDF/A conversion, saved", {
        let mut editor = open_editor_from_bytes(pdf, "unreadable_page_pdfa");
        dispatch::edit_convert_to_pdf_a(&mut editor, 2, &NONE()).and_then(|_| {
            written(|out| dispatch::edit_save_with_options(&mut editor, out, &full(), &NONE()))
        })
    }, all));
    out
}

#[cfg(feature = "pdfa")]
fn judges(pdf: &[u8]) -> Vec<(&'static str, Result<dispatch::ValidationResult>)> {
    let doc = || PdfDocument::from_bytes(pdf.to_vec()).expect("opens");
    vec![
        ("PDF/A-1b", dispatch::validate_pdf_a(&mut doc(), 1, &NONE())),
        ("PDF/A-2b", dispatch::validate_pdf_a(&mut doc(), 2, &NONE())),
        ("PDF/UA-1", dispatch::validate_pdf_ua(&mut doc(), 1, &NONE())),
    ]
}

/// The word of each page of `pdf`, as its content shows it.
fn words(pdf: &[u8]) -> Vec<String> {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).expect("reopens");
    let pages = doc.page_count().expect("counts");
    let content = (0..pages).map(|page| doc.get_page_content_data(page).expect("the page reads"));
    content
        .map(|data| {
            let text = String::from_utf8_lossy(&data).to_string();
            let known = ["alpha", "beta", "gamma", "delta"].into_iter().find(|w| text.contains(&format!("({w})")));
            known.unwrap_or("?").to_string()
        })
        .collect()
}

fn is_damage(error: &Error) -> bool {
    matches!(error, Error::ParseError { .. })
}

/// No Dart battery sees it whole: a call from Dart reports the kind of an error,
/// and this reads the engine's own error and the bytes written before it.
#[test]
fn an_operation_that_writes_the_file_fails_with_the_damaged_page() {
    let _lane = crate::host::engine_state::EngineState::new();
    let mut wrong = Vec::new();
    for (layout, pdf) in layouts(Nine::Damaged) {
        for (name, result, _) in writers(&pdf, &["alpha", "beta"]) {
            match result {
                Err(e) if is_damage(&e) => println!("{layout} | {name} | the damaged object's error"),
                Err(e) => wrong.push(format!("{layout} | {name} | another error: {e:?}")),
                Ok(bytes) => wrong.push(format!("{layout} | {name} | wrote {:?}", words(&bytes))),
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// No Dart battery sees which object failed: a call from Dart reports the kind
/// of the error alone.
#[test]
#[cfg(feature = "pdfa")]
fn no_verdict_is_given_over_a_page_that_cannot_be_read() {
    let _lane = crate::host::engine_state::EngineState::new();
    let mut wrong = Vec::new();
    for (layout, pdf) in layouts(Nine::Damaged) {
        for (name, result) in judges(&pdf) {
            match result {
                Err(e) if is_damage(&e) => println!("{layout} | {name} | the damaged object's error"),
                Err(e) => wrong.push(format!("{layout} | {name} | another error: {e:?}")),
                Ok(v) => wrong.push(format!("{layout} | {name} | compliant {}, {} errors, {} warnings", v.compliant, v.errors, v.warnings)),
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// The control: with a sound page in the same place every output holds all
/// three, in order, and the judges answer.
#[test]
fn the_same_files_with_a_sound_page_keep_all_three() {
    let _lane = crate::host::engine_state::EngineState::new();
    let mut wrong = Vec::new();
    for (layout, pdf) in layouts(Nine::Page) {
        // A root that says 2 over three pages is read as three by its kids.
        let order: &[&str] = if layout == "last" { &["alpha", "beta", "gamma"] } else { &["alpha", "gamma", "beta"] };
        for (name, result, kept) in writers(&pdf, order) {
            match result.map(|bytes| words(&bytes)) {
                Ok(found) if found == kept => {},
                other => wrong.push(format!("{layout} | {name} | {other:?}, not {kept:?}")),
            }
        }
        #[cfg(feature = "pdfa")]
        for (name, result) in judges(&pdf) {
            if let Err(e) = result {
                wrong.push(format!("{layout} | {name} | {e:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// `pdf` with a form of one text field, `name`, whose widget is on page A.
fn with_a_field(pdf: Vec<u8>) -> Vec<u8> {
    let text = String::from_utf8_lossy(&pdf).to_string();
    let bodies = text.split("\nxref\n").next().expect("a table").replace(
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [11 0 R] /DA (/Helv 0 Tf 0 g) >> >>",
    );
    let mut parts: Vec<Vec<u8>> = bodies
        .split_inclusive("endobj\n")
        .flat_map(|part| part.split_inclusive("%%%% not an object %%%%\n"))
        .map(|part| part.trim_start_matches("%PDF-1.4\n").trim_start_matches("%PDF-1.5\n").trim_start_matches("%PDF-1.7\n"))
        .filter(|part| !part.trim().is_empty())
        .map(|part| part.as_bytes().to_vec())
        .collect();
    assert_eq!(parts.len(), 10, "{parts:?}");
    let page = String::from_utf8(parts[2].clone()).expect("text");
    parts[2] = page.replace("/MediaBox", "/Annots [11 0 R] /MediaBox").into_bytes();
    parts.push(b"11 0 obj\n<< /Type /Annot /Subtype /Widget /FT /Tx /T (name) /V (old) /P 3 0 R /Rect [20 20 120 40] >>\nendobj\n".to_vec());
    pdf_from_objects(&parts)
}

fn shown(pdf: &[u8], page: usize) -> String {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).expect("opens");
    String::from_utf8_lossy(&doc.get_page_content_data(page).expect("reads")).to_string()
}

/// An append writes the file's own bytes first and loses no page of it, so it
/// goes on: the damaged bytes stay, the readable pages read as before, and the
/// edit is in the output. An edit of a page is placed by the list of the pages,
/// and that is an error, whichever page it names.
#[test]
fn an_append_keeps_the_file_and_refuses_an_edit_placed_by_the_page_list() {
    let _lane = crate::host::engine_state::EngineState::new();
    let append = |editor: &mut crate::editor::DocumentEditor| {
        written(|out| probe::save_incremental(editor, out, &SaveOptions::incremental(), &NONE()))
    };
    for (layout, pdf) in layouts(Nine::Damaged) {
        let pdf = with_a_field(pdf);
        assert!(shown(&pdf, 0).contains("(alpha)"), "{layout}");
        assert!(shown(&pdf, 1).contains("(beta)"), "{layout}");

        let mut editor = open_editor_from_bytes(&pdf, "unreadable_page_append");
        let info = crate::editor::DocumentInfo { title: Some("new title".into()), ..Default::default() };
        dispatch::edit_set_metadata(&mut editor, info).expect("sets the title");
        dispatch::edit_set_form_field_value(&mut editor, "name", "new value").expect("fills");
        let out = append(&mut editor).unwrap_or_else(|e| panic!("{layout}: {e:?}"));
        assert!(out.len() > pdf.len() && out.starts_with(&pdf), "{layout}: every byte of the file is kept");
        assert_eq!(shown(&out, 0), shown(&pdf, 0), "{layout}");
        assert_eq!(shown(&out, 1), shown(&pdf, 1), "{layout}");
        let mut again = PdfDocument::from_bytes(out.clone()).expect("reopens");
        let fields = dispatch::doc_form_fields(&mut again).expect("fields");
        assert_eq!(fields.iter().map(|f| (f.name.as_str(), f.text.as_str())).collect::<Vec<_>>(), [("name", "new value")], "{layout}");
        let title = open_editor_from_bytes(&out, "unreadable_page_appended").get_info().expect("info").title;
        assert_eq!(title.as_deref(), Some("new title"), "{layout}");

        let count = PdfDocument::from_bytes(pdf.clone()).expect("opens").page_count().expect("counts");
        for pages in [vec![0], vec![1], (0..count).collect::<Vec<_>>()] {
            let mut editor = open_editor_from_bytes(&pdf, "unreadable_page_turned");
            let result = dispatch::edit_set_rotation(&mut editor, &pages, 90).and_then(|()| append(&mut editor));
            match result {
                Err(e) if is_damage(&e) => {},
                other => panic!("{layout}, pages {pages:?}: {other:?}"),
            }
        }
    }
}

/// The fields of a file with a damaged page still read. A cancel at any poll
/// while they are read, the list of the pages included, is the reader's error
/// and never a shorter answer; a source that fails there reports the same kind.
#[test]
fn the_fields_still_read_and_a_cancel_is_an_error() {
    let _lane = crate::host::engine_state::EngineState::new();
    for (layout, pdf) in layouts(Nine::Damaged) {
        let pdf = with_a_field(pdf);
        let mut editor = open_editor_from_bytes(&pdf, "unreadable_page_field");
        let fields = editor.get_form_fields().expect("the fields read");
        assert_eq!(fields.iter().map(|f| f.name()).collect::<Vec<_>>(), ["name"], "{layout}");
    }
    let (_, pdf) = layouts(Nine::Page).remove(0);
    let pdf = with_a_field(pdf);
    let whole = CancelCheck::tripping_at(usize::MAX);
    let run = |cancel: &CancelCheck| {
        let mut editor = open_editor_from_bytes(&pdf, "unreadable_page_field_cancel");
        let _job = crate::cancel::enter(cancel);
        editor.get_form_fields().map(|fields| fields.iter().map(|f| (f.name().to_string(), f.page_index())).collect::<Vec<_>>())
    };
    let answer = run(&whole).expect("reads");
    assert_eq!(answer, [("name".to_string(), 0)]);
    assert!(whole.polls() >= 4, "{} polls", whole.polls());
    for n in 1..=whole.polls() {
        let ended = run(&CancelCheck::tripping_at(n));
        assert!(matches!(ended, Err(Error::Io(_))), "poll {n}: {ended:?}");
    }
}

/// A form flatten passes over a page it cannot reach while it looks for the
/// widgets to take away. That skip reaches no file: the flatten, or the save
/// after it, is the damaged page's error, whether the pages were read when they
/// were marked or are first read by the save. With a sound page the same calls
/// flatten the field and keep all three pages.
///
/// No Dart battery can mark a flatten without the read that goes with it.
#[test]
fn a_page_the_flatten_passes_over_reaches_no_file() {
    let _lane = crate::host::engine_state::EngineState::new();
    type Mark = fn(&mut crate::editor::DocumentEditor) -> Result<()>;
    let marks: [(&str, Mark); 2] = [
        ("read when marked", |editor| dispatch::edit_flatten_forms(editor, None)),
        ("read by the save", |editor| editor.flatten_forms()),
    ];
    for (name, mark) in marks {
        let run = |pdf: Vec<u8>| {
            let mut editor = open_editor_from_bytes(&with_a_field(pdf), "unreadable_page_flatten");
            mark(&mut editor)?;
            written(|out| dispatch::edit_save_with_options(&mut editor, out, &SaveOptions::full_rewrite(), &NONE()))
        };
        for (layout, pdf) in layouts(Nine::Damaged) {
            let result = run(pdf);
            assert!(matches!(&result, Err(e) if is_damage(e)), "{layout}, {name}: {:?}", result.map(|b| words(&b)));
        }
        for (layout, pdf) in layouts(Nine::Page) {
            let out = run(pdf).unwrap_or_else(|e| panic!("{layout}, {name}: {e:?}"));
            assert_eq!(words(&out).len(), 3, "{layout}, {name}");
            let mut doc = PdfDocument::from_bytes(out).expect("reopens");
            assert!(dispatch::doc_form_fields(&mut doc).expect("fields").is_empty(), "{layout}, {name}: the field is flattened");
        }
    }
}

/// The conversion passes over a page it cannot reach while it draws the
/// appearances its annotations lack. That skip reaches no file: the conversion
/// is the damaged page's error. With a sound page it draws the appearance.
///
/// No Dart battery sees which object failed, as above.
#[test]
#[cfg(all(feature = "pdfa", feature = "rendering"))]
fn a_page_the_appearance_fix_passes_over_reaches_no_file() {
    let _lane = crate::host::engine_state::EngineState::new();
    // A square with no appearance, on page A in place of the field.
    let square = |pdf: Vec<u8>| {
        let text = String::from_utf8(with_a_field(pdf)).expect("text");
        let field = "/Subtype /Widget /FT /Tx /T (name) /V (old) /P 3 0 R /Rect [20 20 120 40]";
        let drawn = "/Subtype /Square /F 4 /C [1 0 0] /P 3 0 R /Rect [20 20 120 40]";
        assert!(text.contains(field));
        let form = " /AcroForm << /Fields [11 0 R] /DA (/Helv 0 Tf 0 g) >>";
        // The same length, so every offset of the table stays true.
        let pad = |new: &str, old: &str| format!("{new}{}", " ".repeat(old.len() - new.len()));
        text.replace(field, &pad(drawn, field)).replace(form, &pad("", form)).into_bytes()
    };
    let run = |pdf: Vec<u8>| {
        let mut editor = open_editor_from_bytes(&square(pdf), "unreadable_page_appearance");
        dispatch::edit_convert_to_pdf_a(&mut editor, 2, &NONE())?;
        written(|out| dispatch::edit_save_with_options(&mut editor, out, &SaveOptions::full_rewrite(), &NONE()))
    };
    for (layout, pdf) in layouts(Nine::Damaged) {
        let result = run(pdf);
        assert!(matches!(&result, Err(e) if is_damage(e)), "{layout}: {:?}", result.map(|b| words(&b)));
    }
    for (layout, pdf) in layouts(Nine::Page) {
        let out = run(pdf).unwrap_or_else(|e| panic!("{layout}: {e:?}"));
        assert_eq!(words(&out).len(), 3, "{layout}");
        let doc = PdfDocument::from_bytes(out).expect("reopens");
        let square = doc.all_object_ids().into_iter().find_map(|id| {
            let object = doc.load_object(crate::object::ObjectRef::new(id, 0)).ok()?;
            let dict = object.as_dict()?.clone();
            (dict.get("Subtype").and_then(|t| t.as_name()) == Some("Square")).then_some(dict)
        });
        assert!(square.expect("the square").contains_key("AP"), "{layout}: its appearance is drawn");
    }
}

/// A cancel that lands while the pages are listed ends the save cancelled. No
/// Dart battery can place a cancel at one poll.
#[test]
fn a_cancel_during_the_list_is_no_empty_list() {
    let _lane = crate::host::engine_state::EngineState::new();
    let (_, pdf) = layouts(Nine::Page).remove(0);
    let whole = CancelCheck::tripping_at(usize::MAX);
    let run = |cancel: &CancelCheck| {
        let mut editor = open_editor_from_bytes(&pdf, "unreadable_page_cancel");
        let _job = crate::cancel::enter(cancel);
        written(|out| dispatch::edit_save_with_options(&mut editor, out, &SaveOptions::full_rewrite(), cancel))
    };
    run(&whole).expect("saves");
    assert!(whole.polls() > 10, "{} polls", whole.polls());
    for n in 1..=whole.polls() {
        let ended = run(&CancelCheck::tripping_at(n));
        assert!(ended.is_err(), "poll {n}: a file of {:?}", ended.map(|b| words(&b)));
    }
}
