//! What a flatten call reads the save draws from, and every edit between them
//! drops it.

use std::sync::atomic::Ordering;

use super::support::{obj, open_editor_from_bytes, stream_object, write_pdf};
use crate::editor::{DocumentEditor, SaveOptions};
use crate::host::dispatch;

/// Two pages: the first with `squares` square annotations that share one
/// appearance, and both with a text field that has a value and an appearance.
fn document(squares: usize) -> Vec<u8> {
    let annots: Vec<String> = (0..squares).map(|k| format!("{} 0 R", 20 + k)).collect();
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [8 0 R 9 0 R] /DA (/Helv 10 Tf 0 g) >> >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
        obj(3, &format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Annots [8 0 R {}] >>", annots.join(" "))),
        obj(4, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Annots [9 0 R] >>"),
        (5, stream_object(5, "/Type /XObject /Subtype /Form /BBox [0 0 100 20]", b"0 0 m S")),
        obj(8, "<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /V (one) /F 4 /Rect [10 10 110 30] /AP << /N 5 0 R >> >>"),
        obj(9, "<< /Type /Annot /Subtype /Widget /FT /Tx /T (b) /V (two) /F 4 /Rect [10 10 110 30] /AP << /N 5 0 R >> >>"),
    ];
    for k in 0..squares {
        objects.push(obj(
            20 + k as u32,
            "<< /Type /Annot /Subtype /Square /F 4 /Rect [20 40 60 80] /AP << /N 5 0 R >> >>",
        ));
    }
    write_pdf(&objects)
}

fn save(editor: &mut DocumentEditor) -> Vec<u8> {
    editor.save_to_bytes_with_options(SaveOptions::full_rewrite()).expect("saves")
}

/// The annotations parsed by an annotation flatten and its save.
fn parses(squares: usize) -> usize {
    let mut editor = open_editor_from_bytes(&document(squares), "flatten_reading");
    let before = editor.source().annotation_parses.load(Ordering::Relaxed);
    dispatch::edit_flatten_annotations(&mut editor, Some(&[0])).expect("flattens");
    save(&mut editor);
    editor.source().annotation_parses.load(Ordering::Relaxed) - before
}

/// A Dart battery sees the flattened file, not how often an annotation was
/// parsed for it.
#[test]
fn a_flattened_annotation_is_parsed_once() {
    // The squares, and the one widget of the page: the call reads each once.
    assert_eq!(parses(10) - 10, parses(100) - 100, "parses beyond one a square");
    assert!(parses(100) <= 110, "{} parses for 100 squares", parses(100));
}

type Edit = fn(&mut DocumentEditor);

const EDITS: [(&str, Edit); 9] = [
    ("a field value", |e| dispatch::edit_set_form_field_value(e, "a", "new").expect("sets")),
    ("a field property", |e| dispatch::edit_set_form_field_readonly(e, "a", true).expect("sets")),
    ("an added annotation", |e| {
        dispatch::edit_add_stamp(e, &[0], "Approved", 10.0, 10.0, 80.0, 20.0, 1.0).expect("adds")
    }),
    ("a removed field", |e| dispatch::edit_remove_form_field(e, "a").expect("removes")),
    ("a removed page", |e| dispatch::edit_delete_pages(e, &[1]).expect("deletes")),
    ("a moved page", |e| dispatch::edit_move_page(e, 0, 1).expect("moves")),
    ("a merge", |e| dispatch::edit_merge(e, &[document(1)]).expect("merges")),
    ("a second flatten", |e| {
        e.flatten_forms().expect("flattens");
    }),
    ("an applied redaction", |e| {
        dispatch::edit_add_redaction(e, 0, [0.0, 0.0, 50.0, 50.0], None).expect("marks")
    }),
];

/// The reading is state inside the editor. A Dart battery would see a stale
/// one only for an edit that changes what an annotation draws, and most of
/// these change none today.
#[test]
fn every_edit_after_a_flatten_drops_what_it_read() {
    let mut kept = Vec::new();
    for (name, edit) in EDITS {
        let mut editor = open_editor_from_bytes(&document(3), "flatten_reading");
        dispatch::edit_flatten_annotations(&mut editor, None).expect("flattens");
        assert!(editor.has_flatten_reading(), "{name}: nothing was read");
        edit(&mut editor);
        if editor.has_flatten_reading() {
            kept.push(name);
        }
    }
    assert!(kept.is_empty(), "the reading survived: {kept:?}");
}

/// The same state, after an undo and after a save: no Dart call shows it.
#[test]
fn an_undone_edit_and_a_save_drop_what_was_read() {
    let mut editor = open_editor_from_bytes(&document(3), "flatten_reading");
    dispatch::edit_flatten_annotations(&mut editor, None).expect("flattens");
    let failed: crate::error::Result<()> = editor.undoable(|e| {
        e.set_modified(true);
        Err(crate::error::Error::InvalidOperation("undone".to_string()))
    });
    assert!(failed.is_err());
    assert!(!editor.has_flatten_reading());
    dispatch::edit_flatten_annotations(&mut editor, None).expect("flattens");
    save(&mut editor);
    assert!(!editor.has_flatten_reading());
}
