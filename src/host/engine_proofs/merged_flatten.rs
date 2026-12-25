//! A flatten of every page does every page or refuses: a merged page goes into
//! the file as its document wrote it, so one that holds what the flatten would
//! draw is refused, as naming it is.

use super::support::{obj, open_editor_from_bytes, stream_object, write_pdf};
use crate::editor::DocumentEditor;
use crate::error::Error;
use crate::host::dispatch;

/// A page with one annotation, `rest` its dictionary, and a form that lists it
/// when `rest` is a widget.
fn page_with(rest: &str) -> Vec<u8> {
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] /DA (/Helv 10 Tf 0 g) >> >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [4 0 R] >>"),
        obj(4, &format!("<< /Type /Annot /F 4 /P 3 0 R /Rect [10 10 110 30] /AP << /N 5 0 R >> {rest} >>")),
        (5, stream_object(5, "/Type /XObject /Subtype /Form /BBox [0 0 100 20]", b"0 0 m S")),
    ])
}

const WIDGET: &str = "/Subtype /Widget /FT /Tx /T (m) /V (one)";
const SQUARE: &str = "/Subtype /Square";
const LINK: &str = "/Subtype /Link";

fn merged(rest: &str) -> DocumentEditor {
    let mut editor = open_editor_from_bytes(&page_with(WIDGET), "merged_flatten");
    dispatch::edit_merge(&mut editor, &[page_with(rest)]).expect("merges");
    editor
}

fn assert_refused(result: crate::error::Result<()>, what: &str) {
    match result {
        Err(Error::Unsupported(message)) => {
            assert!(message.contains("save the document"), "{what}: {message}")
        },
        other => panic!("{what}: {other:?}"),
    }
}

/// No Dart battery needs this one: the typed error crosses the wire, and the
/// engine's answer for each kind of annotation is what is proven here.
#[test]
fn a_flatten_of_every_page_refuses_a_merged_page_it_would_leave_behind() {
    assert_refused(dispatch::edit_flatten_forms(&mut merged(WIDGET), None), "forms, a widget");
    assert_refused(dispatch::edit_flatten_forms(&mut merged(WIDGET), Some(&[1])), "forms, named");
    assert_refused(dispatch::edit_flatten_annotations(&mut merged(WIDGET), None), "annotations, a widget");
    assert_refused(dispatch::edit_flatten_annotations(&mut merged(SQUARE), None), "annotations, a square");
    assert_refused(dispatch::edit_flatten_annotations(&mut merged(SQUARE), Some(&[1])), "annotations, named");
    // What a flatten leaves alone is no reason to refuse.
    dispatch::edit_flatten_forms(&mut merged(SQUARE), None).expect("forms beside a square");
    dispatch::edit_flatten_annotations(&mut merged(LINK), None).expect("annotations beside a link");
}

/// A refusal marks nothing: the save after it flattens nothing.
#[test]
fn a_refused_flatten_leaves_the_editor_as_it_was() {
    let mut editor = merged(WIDGET);
    dispatch::edit_flatten_forms(&mut editor, None).expect_err("refused");
    assert!(editor.flatten_warnings().is_empty());
    assert!(!editor.will_remove_acroform());
    assert!(!editor.has_flatten_reading());
}
