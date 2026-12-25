//! What a flatten reads once stays once: the reads a save makes do not grow
//! with the widgets it flattens.

use std::sync::atomic::Ordering;

use super::support::{obj, open_editor_from_bytes, stream_object, write_pdf};
use crate::editor::{DocumentEditor, SaveOptions};
use crate::host::dispatch;

/// One page of `n` text fields with a value and an appearance, under an
/// inline `/AcroForm`.
fn form(n: usize) -> Vec<u8> {
    let ids: Vec<u32> = (0..n as u32).map(|k| 10 + 2 * k).collect();
    let refs: Vec<String> = ids.iter().map(|id| format!("{id} 0 R")).collect();
    let refs = refs.join(" ");
    let mut objects = vec![
        obj(
            1,
            &format!(
                "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [{refs}] \
                 /DA (/Helv 10 Tf 0 g) /DR << /Font << /Helv 4 0 R >> >> >> >>"
            ),
        ),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, &format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Annots [{refs}] >>")),
        obj(4, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ];
    for (k, id) in ids.iter().enumerate() {
        let widget = format!(
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (f{k}) /V (value) /F 4 \
             /Rect [10 10 110 30] /AP << /N {} 0 R >> >>",
            id + 1
        );
        objects.push(obj(*id, &widget));
        objects.push((
            id + 1,
            stream_object(id + 1, "/Type /XObject /Subtype /Form /BBox [0 0 100 20]", b"0 0 m S"),
        ));
    }
    write_pdf(&objects)
}

fn save(editor: &mut DocumentEditor) -> Vec<u8> {
    editor.save_to_bytes_with_options(SaveOptions::full_rewrite()).expect("saves")
}

/// The catalog reads of a flatten and its save, over `n` widgets. With
/// `filled`, every field got a value first, so every appearance is rebuilt.
fn catalog_reads(n: usize, filled: bool) -> usize {
    let mut editor = open_editor_from_bytes(&form(n), "flatten_scaling");
    if filled {
        for k in 0..n {
            dispatch::edit_set_form_field_value(&mut editor, &format!("f{k}"), "set").expect("sets");
        }
    }
    let before = editor.source().catalog_reads.load(Ordering::Relaxed);
    dispatch::edit_flatten_forms(&mut editor, None).expect("flattens");
    save(&mut editor);
    editor.source().catalog_reads.load(Ordering::Relaxed) - before
}

/// A Dart battery sees the flattened file, not how often the catalog was
/// copied to write it, and a clock would not tell the two apart on a small form.
#[test]
fn a_flatten_reads_the_catalog_no_more_often_for_more_widgets() {
    for filled in [false, true] {
        let (few, many) = (catalog_reads(10, filled), catalog_reads(100, filled));
        assert_eq!(few, many, "filled: {filled}");
    }
}
