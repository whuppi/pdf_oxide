//! A field removed by `removeFormField` is gone from the saved file whatever
//! else the save does: a form flatten neither draws it nor keeps it, and a
//! change the session staged on its page stays beside the removal.

use super::support::{obj, open_editor_from_bytes, stream_object, write_pdf};
use crate::annotation_types::AnnotationSubtype;
use crate::editor::{DocumentEditor, SaveOptions};
use crate::extractors::forms::FormExtractor;
use crate::host::dispatch::{edit_add_image_stamp, edit_flatten_forms, edit_remove_form_field};
use crate::PdfDocument;
use std::sync::atomic::Ordering;

/// Two pages, each with one text field with an appearance that writes the
/// field's value: `ssn` on the first, `other` on the second.
fn document() -> Vec<u8> {
    let appearance = |id: u32, text: &str| {
        (
            id,
            stream_object(
                id,
                "/Type /XObject /Subtype /Form /BBox [0 0 100 20] /Resources << /Font << /F 30 0 R >> >>",
                format!("BT /F 10 Tf 2 5 Td ({text}) Tj ET").as_bytes(),
            ),
        )
    };
    let widget = |id: u32, name: &str, value: &str, page: u32, ap: u32| {
        obj(
            id,
            &format!(
                "<< /Type /Annot /Subtype /Widget /FT /Tx /T ({name}) /V ({value}) /F 4 \
                 /Rect [10 10 110 30] /P {page} 0 R /AP << /N {ap} 0 R >> >>"
            ),
        )
    };
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [8 0 R 9 0 R] /DA (/Helv 10 Tf 0 g) >> >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Annots [8 0 R] >>"),
        obj(4, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Annots [9 0 R] >>"),
        appearance(5, "SECRET"),
        appearance(6, "PUBLIC"),
        widget(8, "ssn", "SECRET", 3, 5),
        widget(9, "other", "PUBLIC", 4, 6),
        obj(30, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ])
}

fn editor() -> DocumentEditor {
    open_editor_from_bytes(&document(), "removed_fields")
}

fn saved(editor: &mut DocumentEditor) -> PdfDocument {
    let bytes = editor
        .save_to_bytes_with_options(SaveOptions {
            compress: false,
            object_streams: false,
            ..SaveOptions::full_rewrite()
        })
        .expect("the editor saves");
    PdfDocument::from_bytes(bytes).expect("the file reopens")
}

fn fields(document: &PdfDocument) -> Vec<String> {
    let mut names: Vec<String> = FormExtractor::extract_fields(document)
        .expect("the fields read")
        .into_iter()
        .map(|f| f.full_name)
        .collect();
    names.sort();
    names
}

fn widgets(document: &PdfDocument, page: usize) -> usize {
    document
        .get_annotations(page)
        .expect("the annotations read")
        .iter()
        .filter(|a| a.subtype_enum == AnnotationSubtype::Widget)
        .count()
}

/// A form as a public tax form lays one out: `topmostSubform[0]` holds
/// `Page1[0]`, which holds a field that is its own widget (`f1_01[0]`), a
/// field with two widgets (`f1_02[0]`), a group of one field (`Group[0]`,
/// `f1_03[0]`) and a field to keep. The calculation order and the structure
/// tree name the removed fields' objects too, as a tagged form's do.
fn hierarchy() -> Vec<u8> {
    let appearance = |id: u32, text: &str| {
        (
            id,
            stream_object(
                id,
                "/Type /XObject /Subtype /Form /BBox [0 0 100 20] /Resources << /Font << /F 30 0 R >> >>",
                format!("BT /F 10 Tf 2 5 Td ({text}) Tj ET").as_bytes(),
            ),
        )
    };
    let widget = |id: u32, parent: u32, rest: &str, ap: u32| {
        obj(
            id,
            &format!(
                "<< /Type /Annot /Subtype /Widget /F 4 /P 3 0 R /Parent {parent} 0 R {rest} \
                 /Rect [10 {y} 110 {top}] /AP << /N {ap} 0 R >> >>",
                y = 20 * id,
                top = 20 * id + 15
            ),
        )
    };
    write_pdf(&[
        obj(
            1,
            "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 40 0 R /MarkInfo << /Marked true >> \
             /AcroForm << /Fields [20 0 R] /CO [8 0 R 9 0 R] /DA (/Helv 10 Tf 0 g) >> >>",
        ),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Annots [8 0 R 10 0 R 11 0 R 12 0 R 13 0 R] >>"),
        appearance(5, "SECRETONE"),
        appearance(6, "SECRETTWO"),
        appearance(7, "PUBLIC"),
        appearance(14, "SECRETTHREE"),
        widget(8, 21, "/FT /Tx /T (f1_01[0]) /V (SECRETONE)", 5),
        obj(9, "<< /FT /Tx /T (f1_02[0]) /V (SECRETTWO) /Parent 21 0 R /Kids [10 0 R 11 0 R] >>"),
        widget(10, 9, "", 6),
        widget(11, 9, "", 6),
        widget(12, 22, "/FT /Tx /T (f1_03[0]) /V (SECRETTHREE)", 14),
        widget(13, 21, "/FT /Tx /T (keep[0]) /V (PUBLIC)", 7),
        obj(20, "<< /T (topmostSubform[0]) /Kids [21 0 R] >>"),
        obj(21, "<< /T (Page1[0]) /Parent 20 0 R /Kids [8 0 R 9 0 R 22 0 R 13 0 R] >>"),
        obj(22, "<< /T (Group[0]) /Parent 21 0 R /Kids [12 0 R] >>"),
        obj(30, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        obj(40, "<< /Type /StructTreeRoot /K 41 0 R >>"),
        obj(41, "<< /Type /StructElem /S /Form /P 40 0 R /K [<< /Type /OBJR /Obj 8 0 R /Pg 3 0 R >> << /Type /OBJR /Obj 10 0 R /Pg 3 0 R >> << /Type /OBJR /Obj 12 0 R /Pg 3 0 R >>] >>"),
    ])
}

const PAGE1: &str = "topmostSubform[0].Page1[0]";

fn removed_from_hierarchy(names: &[&str]) -> (PdfDocument, Vec<u8>) {
    let mut editor = open_editor_from_bytes(&hierarchy(), "removed_fields");
    for name in names {
        edit_remove_form_field(&mut editor, name).expect("removes");
    }
    let bytes = editor
        .save_to_bytes_with_options(SaveOptions {
            compress: false,
            object_streams: false,
            ..SaveOptions::full_rewrite()
        })
        .expect("the editor saves");
    (PdfDocument::from_bytes(bytes.clone()).expect("the file reopens"), bytes)
}

fn holds(bytes: &[u8], text: &str) -> bool {
    bytes.windows(text.len()).any(|window| window == text.as_bytes())
}

/// A removed field leaves the file wherever it sits in the tree: its value is
/// data the user removed.
#[test]
fn a_removed_field_with_a_parent_leaves_no_trace() {
    for (removed, secret) in [
        ("f1_01[0]", "SECRETONE"),
        ("f1_02[0]", "SECRETTWO"),
        ("Group[0].f1_03[0]", "SECRETTHREE"),
    ] {
        let name = format!("{PAGE1}.{removed}");
        let (document, bytes) = removed_from_hierarchy(&[&name]);
        let left = fields(&document);
        assert!(!left.contains(&name), "{name} is still listed: {left:?}");
        assert!(left.contains(&format!("{PAGE1}.keep[0]")), "{left:?}");
        assert!(!holds(&bytes, secret), "{name}: its value is still in the file");
        assert!(holds(&bytes, "PUBLIC"), "a kept value is gone");
    }
}

/// A parent with no kid left goes with its last one.
#[test]
fn a_group_that_loses_its_only_field_goes_with_it() {
    let (_, bytes) = removed_from_hierarchy(&[&format!("{PAGE1}.Group[0].f1_03[0]")]);
    assert!(!holds(&bytes, "Group[0]"), "the empty group stays in the form");
}

/// A form that loses every field is gone from the saved bytes, not left empty.
#[test]
fn a_form_that_loses_every_field_has_none() {
    let names: Vec<String> = ["f1_01[0]", "f1_02[0]", "Group[0].f1_03[0]", "keep[0]"]
        .iter()
        .map(|leaf| format!("{PAGE1}.{leaf}"))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (document, bytes) = removed_from_hierarchy(&names);
    assert!(fields(&document).is_empty(), "{:?}", fields(&document));
    assert!(!holds(&bytes, "topmostSubform"), "the empty form stays");
}

/// What a removal knows it keeps: a flatten page by page after one reads the
/// form no more often than without one.
#[test]
fn a_flatten_after_a_removal_does_not_read_the_form_again() {
    let reads = |remove: bool| {
        let mut editor = editor();
        if remove {
            edit_remove_form_field(&mut editor, "ssn").expect("removes");
        }
        let before = editor.source().catalog_reads.load(Ordering::Relaxed);
        for page in [0, 1] {
            edit_flatten_forms(&mut editor, Some(&[page])).expect("flattens");
        }
        editor.source().catalog_reads.load(Ordering::Relaxed) - before
    };
    assert_eq!(reads(true), reads(false));
}

/// Deleted data must not come back as page content: the Dart battery removes a
/// field and reads the form, and never flattens after it.
#[test]
fn a_removed_field_is_not_drawn_by_a_flatten() {
    let mut editor = editor();
    edit_remove_form_field(&mut editor, "ssn").expect("removes");
    editor.flatten_forms().expect("flattens");
    let document = saved(&mut editor);
    let text = document.extract_text(0).expect("page text");
    assert!(!text.contains("SECRET"), "the removed value is drawn into the page: {text:?}");
    assert!(document.extract_text(1).expect("page text").contains("PUBLIC"), "the other field is drawn");
    assert!(fields(&document).is_empty(), "{:?}", fields(&document));
}

/// A flatten of another page leaves no widget of the removed field in the saved objects.
#[test]
fn a_removed_field_is_gone_beside_a_flatten_of_another_page() {
    let mut editor = editor();
    edit_remove_form_field(&mut editor, "other").expect("removes");
    editor.flatten_forms_on_page(0).expect("flattens");
    let document = saved(&mut editor);
    assert!(!fields(&document).contains(&"other".to_string()), "{:?}", fields(&document));
    assert_eq!(widgets(&document, 1), 0, "the removed field's widget is still on its page");
}

/// The saved objects hold the stamp staged on the page and no widget of the removed field.
#[test]
fn a_stamp_staged_on_the_page_stays_beside_a_removed_field() {
    let image = image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 20, 20, 255]));
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).expect("the PNG encodes");

    let mut editor = editor();
    edit_add_image_stamp(&mut editor, &[0], png.into_inner(), 200.0, 10.0, 40.0, 40.0, 1.0).expect("stamps");
    edit_remove_form_field(&mut editor, "ssn").expect("removes");
    let document = saved(&mut editor);
    assert_eq!(widgets(&document, 0), 0, "the removed field's widget is still on its page");
    let stamps = document
        .get_annotations(0)
        .expect("the annotations read")
        .iter()
        .filter(|a| a.subtype_enum == AnnotationSubtype::Stamp)
        .count();
    assert_eq!(stamps, 1, "the stamp is gone");
}
