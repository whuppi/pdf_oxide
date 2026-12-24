//! A field removed by `removeFormField` is gone from the saved file whatever
//! else the save does: a form flatten neither draws it nor keeps it, and a
//! change the session staged on its page stays beside the removal.

use super::support::{obj, open_editor_from_bytes, stream_object, write_pdf};
use crate::annotation_types::AnnotationSubtype;
use crate::editor::{DocumentEditor, SaveOptions};
use crate::extractors::forms::FormExtractor;
use crate::host::dispatch::{edit_add_image_stamp, edit_remove_form_field};
use crate::PdfDocument;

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

#[test]
fn a_removed_field_is_gone_beside_a_flatten_of_another_page() {
    let mut editor = editor();
    edit_remove_form_field(&mut editor, "other").expect("removes");
    editor.flatten_forms_on_page(0).expect("flattens");
    let document = saved(&mut editor);
    assert!(!fields(&document).contains(&"other".to_string()), "{:?}", fields(&document));
    assert_eq!(widgets(&document, 1), 0, "the removed field's widget is still on its page");
}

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
