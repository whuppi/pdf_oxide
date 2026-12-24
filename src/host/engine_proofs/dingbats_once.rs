//! A font that is not ZapfDingbats pays nothing for it per glyph: its name is
//! compared once a font, whatever the text.

use super::support::{obj, open_editor_from_bytes, stream_object, write_pdf};
use crate::editor::{DocumentEditor, SaveOptions};
use crate::fonts::font_dict::ZAPF_CHECKS;
use crate::host::dispatch;

/// A page of `lines` lines of Helvetica without `/Widths`.
fn document(lines: usize) -> Vec<u8> {
    let content: String = (0..lines).map(|i| format!("BT /F1 9 Tf 20 {} Td (some words here) Tj ET\n", 700 - i % 600)).collect();
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>"),
        (4, stream_object(4, "", content.as_bytes())),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"),
    ])
}

fn redact(editor: &mut DocumentEditor) {
    dispatch::edit_add_redaction(editor, 0, [0.0, 0.0, 100.0, 800.0], Some([0.0; 3])).expect("marks");
    dispatch::edit_apply_redactions(editor, &crate::cancel::CancelCheck::none()).expect("applies");
    editor.save_to_bytes_with_options(SaveOptions::full_rewrite()).expect("saves");
}

/// The name comparisons of a redaction over `lines` lines.
fn checks(lines: usize) -> usize {
    let mut editor = open_editor_from_bytes(&document(lines), "dingbats_once");
    let before = ZAPF_CHECKS.with(std::cell::Cell::get);
    redact(&mut editor);
    ZAPF_CHECKS.with(std::cell::Cell::get) - before
}

/// A Dart battery sees the redacted file, which is the same however often the
/// engine compares a name; only the count tells.
#[test]
fn a_font_is_compared_with_zapf_dingbats_no_more_often_for_more_text() {
    assert_eq!(checks(10), checks(200));
}
