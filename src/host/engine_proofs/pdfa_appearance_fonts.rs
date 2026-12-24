//! PDF/A validation reports a font that only an annotation's appearance, or a
//! form an appearance draws, shows glyphs with, with the clause of the level,
//! and only for a font that shows glyphs.

use super::redact_save::{obj, write_pdf};
use super::support::stream_object;
use crate::compliance::{validate_pdf_a, ErrorCode, PdfALevel};
use crate::PdfDocument;

/// A page with a stamp whose appearance is the form object 5, which draws the
/// form object 6; `inner` is the inner form's content, its font `/F1`.
fn stamped(inner: &str) -> Vec<u8> {
    let form = |id, resources: &str, content: &str| {
        let dict = format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 60] /Resources << {resources} >>"
        );
        (id, stream_object(id, &dict, content.as_bytes()))
    };
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Annots [4 0 R] >>"),
        obj(
            4,
            "<< /Type /Annot /Subtype /Stamp /F 4 /Rect [20 200 120 260] /AP << /N 5 0 R >> >>",
        ),
        form(5, "/XObject << /Fm 6 0 R >>", "/Fm Do"),
        form(6, "/Font << /F1 7 0 R /Unused 8 0 R >>", inner),
        obj(7, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        obj(8, "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>"),
    ])
}

/// The names and clauses of the fonts the validator says are not embedded.
fn unembedded(pdf: Vec<u8>, level: PdfALevel) -> Vec<(String, String)> {
    let mut doc = PdfDocument::from_bytes(pdf).expect("opens");
    validate_pdf_a(&mut doc, level)
        .expect("validates")
        .errors
        .into_iter()
        .filter(|e| e.code == ErrorCode::FontNotEmbedded)
        .map(|e| (e.location.unwrap_or_default(), e.clause.unwrap_or_default()))
        .collect()
}

/// No Dart battery can observe the clause or the name: the report it gets
/// counts errors only.
#[test]
fn a_font_an_appearance_shows_glyphs_with_is_reported() {
    let shown = stamped("BT /F1 14 Tf 5 20 Td (OK) Tj ET");
    assert_eq!(
        unembedded(shown.clone(), PdfALevel::A1b),
        [("Helvetica".to_string(), "6.3.4".to_string())]
    );
    assert_eq!(
        unembedded(shown, PdfALevel::A2b),
        [("Helvetica".to_string(), "6.2.11.4.1".to_string())]
    );
}

/// A font a resource dictionary merely lists, or one the content shows only
/// with rendering mode 3, draws nothing a reader needs the program for.
#[test]
fn a_font_that_paints_nothing_is_not_reported() {
    assert!(unembedded(stamped("q Q"), PdfALevel::A2b).is_empty());
    assert!(unembedded(stamped("BT /F1 14 Tf 3 Tr 5 20 Td (OK) Tj ET"), PdfALevel::A2b).is_empty());
}
