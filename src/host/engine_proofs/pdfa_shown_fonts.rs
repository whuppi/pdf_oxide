//! A font a content shows glyphs with is noted once for the place it is
//! written, however many operators show it: a font written inline in its
//! resources has no object number to know it by.
//!
//! No Dart battery can observe this: the verdict is the same either way, and
//! only the memory the walk takes differs.

use super::support::{pdf_from_objects, stream_object};
use crate::cancel::CancelCheck;
use crate::document::PdfDocument;

fn plain(id: u32, body: &str) -> Vec<u8> {
    format!("{id} 0 obj\n{body}\nendobj\n").into_bytes()
}

/// The fonts the graphics walk notes as shown in a page whose inline
/// Helvetica is shown by `operators` text operators.
fn shown(operators: usize) -> usize {
    let content = format!("BT /F1 12 Tf {} ET", "(a) Tj ".repeat(operators));
    let pdf = pdf_from_objects(&[
        plain(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        plain(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        plain(
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R \
             /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>",
        ),
        stream_object(4, "", content.as_bytes()),
    ]);
    let mut document = PdfDocument::from_bytes(pdf).expect("parses");
    crate::host::pdfa_graphics::check(&mut document, &CancelCheck::none(), false)
        .expect("walked")
        .shown
        .len()
}

/// No Dart battery can see what the walk keeps: the report and the file are the
/// same however often one font is noted.
#[test]
fn an_inline_font_is_noted_once_however_often_it_is_shown() {
    assert_eq!(shown(10), 1);
    assert_eq!(shown(10_000), 1);
}
