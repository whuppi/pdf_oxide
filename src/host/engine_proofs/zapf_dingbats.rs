//! An unembedded ZapfDingbats draws every code of its encoding with a shape of
//! its own, at the font's standard advance.

use super::redact_save::{obj, stream, write_pdf};
use crate::rendering::{render_page, RenderOptions};
use crate::PdfDocument;

/// The codes ISO 32000-2, Table D.6 fills, without the space.
fn codes() -> Vec<u8> {
    (0x21..=0x7Eu8)
        .chain(0x80..=0x8D)
        .chain(0xA1..=0xEF)
        .chain(0xF1..=0xFE)
        .collect()
}

/// A 40 x 40 page whose whole content is `content`, with ZapfDingbats as `/Z`.
fn page(content: &[u8]) -> Vec<u8> {
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /Font << /Z 5 0 R >> >> >>"),
        stream(4, content),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /ZapfDingbats >>"),
    ])
}

/// The pixels of the page that draws `code` alone, at 72 dpi.
fn drawn(code: u8) -> Vec<u8> {
    let content = format!("BT /Z 30 Tf 5 8 Td <{code:02X}> Tj ET");
    let doc = PdfDocument::from_bytes(page(content.as_bytes())).expect("opens");
    render_page(&doc, 0, &RenderOptions::with_dpi(72))
        .expect("renders")
        .data
}

/// No Dart battery can hold 202 renders for the shapes of one font cheaply, and
/// only pixels tell a shape from another.
#[test]
fn every_code_draws_a_shape_of_its_own() {
    let blank = drawn(b' ');
    let mut seen: std::collections::HashMap<Vec<u8>, u8> = std::collections::HashMap::new();
    for code in codes() {
        let pixels = drawn(code);
        assert_ne!(pixels, blank, "code {code:#04x} draws nothing");
        if let Some(other) = seen.insert(pixels, code) {
            panic!("codes {other:#04x} and {code:#04x} draw the same shape");
        }
    }
}

/// A code the encoding leaves empty draws nothing, never another shape.
#[test]
fn an_empty_code_draws_nothing() {
    let blank = drawn(b' ');
    for code in [0x7F, 0x8E, 0x9F, 0xF0, 0xFF] {
        assert_eq!(drawn(code), blank, "code {code:#04x} drew something");
    }
}

/// The text after a mark starts where the font's standard width puts it, with
/// no `/Widths` in the file. The page's text is read, so the advance is what
/// extraction and layout use too.
#[test]
fn a_mark_advances_by_the_standard_width() {
    let doc = PdfDocument::from_bytes(page(b"BT /Z 10 Tf 0 8 Td (4l) Tj ET")).expect("opens");
    let chars = doc.extract_chars(0).expect("chars");
    let text: String = chars.iter().map(|c| c.char).collect();
    assert_eq!(text, "\u{2714}\u{25CF}");
    let advance = chars[1].origin_x - chars[0].origin_x;
    assert!((advance - 8.46).abs() < 0.01, "got {advance}");
}
