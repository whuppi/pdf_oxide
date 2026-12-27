//! A page that cannot be read is an error of every operation that writes the
//! whole file or judges it, and never a page left out; the pages beside it read,
//! take edits and come out by number. The list of the pages fails as
//! a whole when one page is damaged, and a list that failed was taken as a
//! document without pages: a full save wrote a valid file of none.
//!
//! No Dart battery holds these files in every layout and operation.
#![cfg(feature = "test-support")]

use super::support::{open_editor_from_bytes, pdf_from_objects, stream_object};
use crate::cancel::CancelCheck;
use crate::document::PdfDocument;
use crate::editor::{DocumentEditor, EditableDocument, SaveOptions};
use crate::error::{Error, Result};
use crate::host::positioned_write::CountingWriter;
use crate::host::{dispatch, probe};

/// What stands at the place the table gives for object 9.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Nine {
    /// Bytes that are no object.
    Damaged,
    /// An object whose body does not parse: a page cut short.
    Broken,
    /// A stream whose dictionary does not parse.
    BrokenStream,
    /// A stream with no length and no end.
    EndlessStream,
    /// An object written as `null`.
    Null,
    /// A number the table marks free.
    Freed,
    /// A number the file has no entry and no object for.
    Absent,
    /// A sound page that shows `gamma`.
    Page,
}

/// The kinds that are there and cannot be read: each may be a page.
const UNREADABLE: [Nine; 4] = [Nine::Damaged, Nine::Broken, Nine::BrokenStream, Nine::EndlessStream];

/// Page A (object 3), page B (object 4) and object 9 between or after them, in
/// four trees; the content of A, B and 9 are objects 5, 6 and 7, the font 8,
/// and 10 is a node under the root where the tree has one.
fn layouts(nine: Nine) -> Vec<(&'static str, Vec<u8>)> {
    let number = if nine == Nine::Absent { "12 0 R" } else { "9 0 R" };
    let tree = |kids: &str, count: u32, node: Option<&str>| {
        let kids = kids.replace("9 0 R", number);
        let node = node.map(|kids| kids.replace("9 0 R", number));
        let node = node.as_deref();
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
        let mut pdf = pdf_from_objects(&[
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
                Nine::Broken => b"9 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200\nendobj\n".to_vec(),
                Nine::BrokenStream => b"9 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200\nstream\nx\nendstream\nendobj\n".to_vec(),
                Nine::EndlessStream => b"9 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>\nstream\nx\nendobj\n".to_vec(),
                Nine::Null => b"9 0 obj\nnull\nendobj\n".to_vec(),
                Nine::Freed | Nine::Absent => b"9 0 obj\n<< >>\nendobj\n".to_vec(),
                Nine::Page => page(9, parent, 7),
            },
            format!("10 0 obj\n<< /Type /Pages /Parent 2 0 R /Kids [{}] /Count 2 >>\nendobj\n", node.unwrap_or("")).into_bytes(),
        ]);
        if nine == Nine::Freed {
            // Its row of the table: twenty bytes each, after the line of the count.
            let table = pdf.windows(6).rposition(|w| w == b"\nxref\n").expect("a table");
            let row = table + "\nxref\n0 11\n".len() + 9 * 20;
            pdf[row..row + 20].copy_from_slice(b"0000000000 00001 f \n");
        }
        pdf
    };
    vec![
        ("between, counted", tree("3 0 R 9 0 R 4 0 R", 3, None)),
        ("between, not counted", tree("3 0 R 9 0 R 4 0 R", 2, None)),
        ("in a node", tree("10 0 R 4 0 R", 3, Some("3 0 R 9 0 R"))),
        ("last", tree("3 0 R 4 0 R 9 0 R", 3, None)),
    ]
}

/// Every layout of every kind of page that is there and cannot be read.
fn unreadable() -> impl Iterator<Item = (Nine, &'static str, Vec<u8>)> {
    UNREADABLE.into_iter().flat_map(|nine| layouts(nine).into_iter().map(move |(layout, pdf)| (nine, layout, pdf)))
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

/// Every operation that writes a file from all of the pages, with the words of
/// the pages it must keep when object 9 is a page.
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

/// The pages at `pages` taken out, in the three ways there are.
fn taken_out(pdf: &[u8], pages: &[usize]) -> [(&'static str, Result<Vec<u8>>); 3] {
    let extracted = {
        let mut editor = open_editor_from_bytes(pdf, "unreadable_page_extract");
        written(|out| probe::extract_pages(&mut editor, pages, out, &NONE()))
    };
    let full = |editor: &mut DocumentEditor| {
        written(|out| dispatch::edit_save_with_options(editor, out, &SaveOptions::full_rewrite(), &NONE()))
    };
    let mut kept = open_editor_from_bytes(pdf, "unreadable_page_keep");
    let kept = dispatch::edit_select_pages(&mut kept, pages).and_then(|()| full(&mut kept));
    let mut into = open_editor_from_bytes(&sound(), "unreadable_page_chosen");
    let merged = probe::merge_pages(&mut into, pdf.to_vec(), Some(pages), &NONE()).and_then(|()| full(&mut into));
    [("extracted", extracted), ("the others deleted", kept), ("merged into a sound file", merged)]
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
    for (nine, layout, pdf) in unreadable() {
        for (name, result, _) in writers(&pdf, &["alpha", "beta"]) {
            match result {
                Err(e) if is_damage(&e) => println!("{nine:?} | {layout} | {name} | the damaged object's error"),
                Err(e) => wrong.push(format!("{nine:?} | {layout} | {name} | another error: {e:?}")),
                Ok(bytes) => wrong.push(format!("{nine:?} | {layout} | {name} | wrote {:?}", words(&bytes))),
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
    for (nine, layout, pdf) in unreadable() {
        for (name, result) in judges(&pdf) {
            match result {
                Err(e) if is_damage(&e) => println!("{nine:?} | {layout} | {name} | the damaged object's error"),
                Err(e) => wrong.push(format!("{nine:?} | {layout} | {name} | another error: {e:?}")),
                Ok(v) => wrong.push(format!("{nine:?} | {layout} | {name} | compliant {}, {} errors, {} warnings", v.compliant, v.errors, v.warnings)),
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

/// `pdf` with a form of one text field, `name`, whose widget is on page A, and an
/// outline of one entry that goes to page B.
fn with_a_field(pdf: Vec<u8>) -> Vec<u8> {
    let text = String::from_utf8_lossy(&pdf).to_string();
    let bodies = text.split("\nxref\n").next().expect("a table").replace(
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Catalog /Pages 2 0 R /Outlines 12 0 R /AcroForm << /Fields [11 0 R] /DA (/Helv 0 Tf 0 g) >> >>",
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
    parts.push(b"12 0 obj\n<< /Type /Outlines /First 13 0 R /Last 13 0 R /Count 1 >>\nendobj\n".to_vec());
    parts.push(b"13 0 obj\n<< /Title (to beta) /Parent 12 0 R /Dest [4 0 R /Fit] >>\nendobj\n".to_vec());
    pdf_from_objects(&parts)
}

fn shown(pdf: &[u8], page: usize) -> String {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).expect("opens");
    String::from_utf8_lossy(&doc.get_page_content_data(page).expect("reads")).to_string()
}

/// An append writes the file's own bytes first and loses no page of it, so it
/// goes on: the damaged bytes stay, the readable pages read as before, and the
/// edit is in the output. Turning a sound page turns that page alone, and turning
/// every page is the unreadable page's error. Where the page's bytes are no object
/// the pages have no list, and an edit placed by it is that error for each page.
#[test]
fn an_append_keeps_the_file_and_turns_a_sound_page() {
    let _lane = crate::host::engine_state::EngineState::new();
    let append = |editor: &mut DocumentEditor| {
        written(|out| probe::save_incremental(editor, out, &SaveOptions::incremental(), &NONE()))
    };
    for (nine, place, pdf) in unreadable() {
        let layout = format!("{nine:?}, {place}");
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
            if nine == Nine::Damaged || pages.len() > 1 {
                assert!(matches!(&result, Err(e) if is_damage(e)), "{layout}, pages {pages:?}: {:?}", result.map(|b| b.len()));
                continue;
            }
            let out = result.unwrap_or_else(|e| panic!("{layout}, pages {pages:?}: {e:?}"));
            assert!(out.starts_with(&pdf), "{layout}, pages {pages:?}: every byte of the file is kept");
            let again = PdfDocument::from_bytes(out).expect("reopens");
            let turned: Vec<i32> = [3, 4].map(|id| {
                let page = again.load_object(crate::object::ObjectRef::new(id, 0)).expect("the page");
                let turn = page.as_dict().and_then(|d| d.get("Rotate")).and_then(|r| r.as_integer());
                turn.unwrap_or(0) as i32
            }).to_vec();
            let wanted = if pages == [0] { [90, 0] } else { [0, 90] };
            assert_eq!(turned, wanted, "{layout}, pages {pages:?}");
        }
    }
}

/// The pages beside an unreadable one answer as they did in 6.0.9, whose answers
/// these are, and the unreadable one's number is its own error wherever a page is
/// asked for. Where its bytes are no object the pages have no list, and what is
/// placed by the list was that error for each page already.
///
/// No Dart battery holds the four kinds in the four layouts, or sees which object
/// failed.
#[test]
fn the_pages_beside_an_unreadable_one_read_as_before() {
    let _lane = crate::host::engine_state::EngineState::new();
    for (nine, layout, pdf) in unreadable() {
        let pdf = with_a_field(pdf);
        let what = format!("{nine:?}, {layout}");
        let mut doc = PdfDocument::from_bytes(pdf.clone()).expect("opens");
        let counted = layout != "between, not counted";
        assert_eq!(doc.page_count().expect("counts"), if counted { 3 } else { 2 }, "{what}");
        let listed = nine != Nine::Damaged;
        for (page, word, annotations) in [(0, "alpha", 1), (1, "beta", 0)] {
            assert!(doc.extract_text(page).expect("text").contains(word), "{what}, page {page}");
            assert_eq!(dispatch::doc_annotations(&mut doc, page).expect("annotations").len(), annotations, "{what}, page {page}");
            let mut editor = open_editor_from_bytes(&pdf, "unreadable_page_info");
            for info in [dispatch::page_info(&mut doc, &[page], &NONE()), dispatch::edit_page_info(&mut editor, &[page], &NONE())] {
                match info {
                    Ok(info) if listed => assert_eq!((info[0].width, info[0].height), (200.0, 200.0), "{what}, page {page}"),
                    Err(e) if !listed && is_damage(&e) => {},
                    other => panic!("{what}, page {page}: {:?}", other.map(|i| i.len())),
                }
            }
        }
        let fields = dispatch::doc_form_fields(&mut doc).expect("fields");
        assert_eq!(fields.iter().map(|f| (f.name.as_str(), f.text.as_str())).collect::<Vec<_>>(), [("name", "old")], "{what}");
        let outline = doc.get_outline().expect("reads").expect("an outline");
        let to_beta = if listed { "Some(PageIndex(1))" } else { "None" };
        assert_eq!(outline.iter().map(|o| (o.title.as_str(), format!("{:?}", o.dest))).collect::<Vec<_>>(), [("to beta", to_beta.to_string())], "{what}");

        let options = crate::search::SearchOptions::default();
        let found = crate::search::TextSearcher::search(&doc, "beta", &options).map(|hits| hits.iter().map(|h| h.page).collect::<Vec<_>>());
        let on_beta = crate::search::TextSearcher::search_page(&doc, 1, &regex::Regex::new("beta").expect("a pattern"), &options);
        assert_eq!(on_beta.expect("searches").len(), 1, "{what}");
        if !counted {
            assert_eq!(found.expect("searches"), [1], "{what}");
            continue;
        }
        // The pages of a node are counted apart: there the text of page B answers
        // for the number past the pages that read.
        if layout != "in a node" {
            assert!(matches!(&found, Err(e) if is_damage(e)), "{what}: {found:?}");
            let text = doc.extract_text(2);
            assert!(matches!(&text, Err(e) if is_damage(e)), "{what}: {text:?}");
        }
        let mut editor = open_editor_from_bytes(&pdf, "unreadable_page_itself");
        let asked = [
            ("page info", dispatch::page_info(&mut doc, &[2], &NONE()).map(|_| ())),
            ("page info of an editor", dispatch::edit_page_info(&mut editor, &[2], &NONE()).map(|_| ())),
            ("annotations", dispatch::doc_annotations(&mut doc, 2).map(|_| ())),
            ("a turn, appended", dispatch::edit_set_rotation(&mut editor, &[2], 90).and_then(|()| {
                written(|out| probe::save_incremental(&mut editor, out, &SaveOptions::incremental(), &NONE())).map(|_| ())
            })),
        ];
        for (name, result) in asked {
            assert!(matches!(&result, Err(e) if is_damage(e)), "{what}, {name}: {result:?}");
        }
        let failed = doc.unreached_page(2, Error::Io(std::io::Error::other("the source")));
        assert!(matches!(&failed, Error::Io(_)), "{what}: a source that fails keeps its error: {failed:?}");
        let past = doc.extract_text(7);
        assert!(matches!(&past, Err(Error::InvalidPdf(_))), "{what}: a number the file does not count: {past:?}");
    }
}

/// A file that counts one page beside an unreadable one turns that page: the edit
/// names a page, though it is every page the file counts.
///
/// No Dart battery holds such a file.
#[test]
fn the_only_page_a_file_counts_is_turned() {
    let _lane = crate::host::engine_state::EngineState::new();
    for nine in [Nine::Broken, Nine::BrokenStream, Nine::EndlessStream] {
        let (_, pdf) = layouts(nine).pop().expect("the page is last");
        let text = String::from_utf8(pdf).expect("text");
        let (two, one) = ("[3 0 R 4 0 R 9 0 R] /Count 3", "[3 0 R 9 0 R      ] /Count 1");
        assert!(two.len() == one.len() && text.contains(two));
        let pdf = text.replace(two, one).into_bytes();
        let mut editor = open_editor_from_bytes(&pdf, "unreadable_page_single");
        assert_eq!(editor.current_page_count(), 1, "{nine:?}");
        dispatch::edit_set_rotation(&mut editor, &[0], 90).expect("turns");
        let out = written(|out| probe::save_incremental(&mut editor, out, &SaveOptions::incremental(), &NONE()));
        let out = out.unwrap_or_else(|e| panic!("{nine:?}: {e:?}"));
        assert!(out.starts_with(&pdf), "{nine:?}: every byte of the file is kept");
        assert_eq!(PdfDocument::from_bytes(out).expect("reopens").get_page_rotation(0).expect("reads"), 90, "{nine:?}");
    }
}

/// The sound pages come out by number, as in 6.0.9, and the unreadable page's
/// number is its error, where 6.0.9 wrote a file of no pages. Deleting pages of a
/// file that does not count the unreadable one is its error too: no number says
/// that it is left out. Where its bytes are no object there is no list of pages to
/// take one from.
///
/// No Dart battery holds the four kinds in the four layouts.
#[test]
fn sound_pages_come_out_by_number() {
    let _lane = crate::host::engine_state::EngineState::new();
    let mut wrong = Vec::new();
    for (nine, layout, pdf) in unreadable() {
        let counted = layout != "between, not counted";
        for (pages, kept) in [(vec![0], vec!["alpha"]), (vec![1], vec!["beta"]), (vec![0, 1], vec!["alpha", "beta"]), (vec![2], vec![]), (vec![0, 2], vec![])] {
            if !counted && pages.contains(&2) {
                continue;
            }
            for (name, result) in taken_out(&pdf, &pages) {
                let refused = nine == Nine::Damaged || kept.is_empty() || (!counted && name == "the others deleted");
                let mut wanted = kept.clone();
                if name == "merged into a sound file" {
                    wanted.insert(0, "delta");
                }
                match result {
                    Err(e) if refused && is_damage(&e) => {},
                    Ok(bytes) if !refused && words(&bytes) == wanted => {},
                    other => wrong.push(format!("{nine:?} | {layout} | {pages:?} | {name} | {:?}", other.map(|b| words(&b)))),
                }
            }
        }
    }
    for (layout, pdf) in layouts(Nine::Page) {
        for (name, result) in taken_out(&pdf, &[0]) {
            let wanted: &[&str] = if name == "merged into a sound file" { &["delta", "alpha"] } else { &["alpha"] };
            match result.map(|bytes| words(&bytes)) {
                Ok(found) if found == wanted => {},
                other => wrong.push(format!("a sound page | {layout} | {name} | {other:?}")),
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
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
    type Mark = fn(&mut DocumentEditor) -> Result<()>;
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

/// An object that is written as `null`, was deleted or is not in the file is no
/// page (ISO 32000-1 7.3.10): every writer keeps the two pages there are, and the
/// judges answer. A count that holds such a kid makes a merge of the whole file
/// ask for a page that is not there, and that is refused.
///
/// No Dart battery holds these files in every layout and operation.
#[test]
fn a_kid_that_is_null_deleted_or_absent_is_no_page() {
    let _lane = crate::host::engine_state::EngineState::new();
    let mut wrong = Vec::new();
    for nine in [Nine::Null, Nine::Freed, Nine::Absent] {
        for (layout, pdf) in layouts(nine) {
            let counted = nine != Nine::Freed && layout != "between, not counted";
            for (name, result, kept) in writers(&pdf, &["alpha", "beta"]) {
                match result {
                    Ok(bytes) if words(&bytes) == kept => {},
                    Err(Error::InvalidPdf(why)) if counted && name == "it merged into a sound file" && why.contains("out of range") => {},
                    other => wrong.push(format!("{nine:?} | {layout} | {name} | {:?}, not {kept:?}", other.map(|b| words(&b)))),
                }
            }
            #[cfg(feature = "pdfa")]
            for (name, result) in judges(&pdf) {
                if let Err(e) = result {
                    wrong.push(format!("{nine:?} | {layout} | {name} | {e:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// Pages A and B, and page 9 in an object stream between them, whose bytes there
/// are `member`.
fn packed(member: &str) -> Vec<u8> {
    let show = |id: u32, word: &str| stream_object(id, "", format!("BT /F1 12 Tf 20 100 Td ({word}) Tj ET").as_bytes());
    let page = |id: u32, content: u32| {
        format!("{id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 8 0 R >> >> /Contents {content} 0 R >>\nendobj\n").into_bytes()
    };
    let body = format!("9 0 12 {} {member} << /V 1 >>", member.len() + 1);
    let first = body.find(member).expect("the member");
    let objects: Vec<(u32, Vec<u8>)> = vec![
        (1, b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec()),
        (2, b"2 0 obj\n<< /Type /Pages /Kids [3 0 R 9 0 R 4 0 R] /Count 3 >>\nendobj\n".to_vec()),
        (3, page(3, 5)),
        (4, page(4, 6)),
        (5, show(5, "alpha")),
        (6, show(6, "beta")),
        (7, show(7, "gamma")),
        (8, b"8 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>\nendobj\n".to_vec()),
        (10, stream_object(10, &format!("/Type /ObjStm /N 2 /First {first}"), body.as_bytes())),
    ];
    let mut pdf = b"%PDF-1.5\n".to_vec();
    let mut rows = [[0u8; 6]; 13];
    rows[0] = [0, 0, 0, 0, 0xFF, 0xFF];
    let mut place = |id: u32, at: usize| {
        let [_, a, b, c] = (at as u32).to_be_bytes();
        rows[id as usize] = [1, a, b, c, 0, 0];
    };
    for (id, bytes) in &objects {
        place(*id, pdf.len());
        pdf.extend_from_slice(bytes);
    }
    let table = pdf.len();
    place(11, table);
    rows[9] = [2, 0, 0, 10, 0, 0];
    rows[12] = [2, 0, 0, 10, 0, 1];
    pdf.extend_from_slice(&stream_object(11, "/Type /XRef /Size 13 /W [1 3 2] /Root 1 0 R", &rows.concat()));
    pdf.extend_from_slice(format!("startxref\n{table}\n%%EOF\n").as_bytes());
    pdf
}

/// A page kept in an object stream is held to the same rule.
///
/// No Dart battery sees which object failed, as above.
#[test]
fn a_page_in_an_object_stream_that_does_not_parse_is_an_error() {
    let _lane = crate::host::engine_state::EngineState::new();
    let sound = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 8 0 R >> >> /Contents 7 0 R >>";
    for (name, result, kept) in writers(&packed(sound), &["alpha", "gamma", "beta"]) {
        assert_eq!(result.map(|b| words(&b)).unwrap_or_else(|e| panic!("{name}: {e:?}")), kept, "{name}");
    }
    let broken = packed("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200");
    for (name, result, _) in writers(&broken, &["alpha", "beta"]) {
        assert!(matches!(&result, Err(e) if is_damage(e)), "{name}: {:?}", result.map(|b| words(&b)));
    }
    for (name, result, kept) in writers(&packed("null"), &["alpha", "beta"]) {
        if name != "it merged into a sound file" {
            assert_eq!(result.map(|b| words(&b)).unwrap_or_else(|e| panic!("{name}: {e:?}")), kept, "{name}");
        }
    }
}

/// A file cut off inside its last page's object has lost its table and is opened
/// through the rebuild. Wherever the cut fell, the pages before it come out by
/// number. A save of the whole file is the last page's error where nothing of it
/// parses, and holds three pages where the reader still finds some of it. A cut in
/// the object's header leaves no object, and no page.
///
/// No Dart battery cuts a file at every byte.
#[test]
fn a_file_cut_off_in_its_last_page_gives_its_pages_out() {
    let _lane = crate::host::engine_state::EngineState::new();
    let (_, whole) = layouts(Nine::Page).pop().expect("the page is last");
    // The table and the node after the page go with the cut; the pages' content
    // and the tree stand before it.
    let start = whole.windows(8).position(|w| w == b"\n9 0 obj").expect("the last page") + 1;
    let end = start + whole[start..].windows(6).position(|w| w == b"endobj").expect("its end") + b"endobj\n".len();
    let header = b"9 0 obj".len();
    let mut found = std::collections::BTreeMap::new();
    for cut in start..=end {
        let at = cut - start;
        let pdf = &whole[..cut];
        assert_eq!(PdfDocument::from_bytes(pdf.to_vec()).expect("opens").page_count().expect("counts"), 3, "cut {at} bytes in");
        for (name, result) in taken_out(pdf, &[0, 1]) {
            let wanted: &[&str] = if name == "merged into a sound file" { &["delta", "alpha", "beta"] } else { &["alpha", "beta"] };
            assert_eq!(result.map(|b| words(&b)).unwrap_or_else(|e| panic!("cut {at} bytes in, {name}: {e:?}")), wanted, "cut {at} bytes in, {name}");
        }
        let saved = match save(pdf, &SaveOptions::full_rewrite()) {
            Err(e) if is_damage(&e) => "the page's error",
            Err(e) => panic!("cut {at} bytes in: {e:?}"),
            Ok(bytes) => {
                assert!(shown(&bytes, 0).contains("(alpha)") && shown(&bytes, 1).contains("(beta)"), "cut {at} bytes in");
                match PdfDocument::from_bytes(bytes).expect("reopens").page_count().expect("counts") {
                    3 => "three pages",
                    2 if at < header => "two pages, the header cut",
                    n => panic!("cut {at} bytes in: {n} pages"),
                }
            },
        };
        *found.entry(saved).or_insert(0) += 1;
    }
    assert_eq!(
        found.into_iter().collect::<Vec<_>>(),
        [("the page's error", 37), ("three pages", 83), ("two pages, the header cut", 7)]
    );
}
