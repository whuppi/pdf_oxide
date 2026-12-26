//! A CID font of an Adobe CJK collection the file does not embed is drawn with
//! a substitute face, so the renderer needs the collection's CID to Unicode
//! table whatever else the build keeps.
//!
//! No Dart battery can observe the build without extraction: the batteries run
//! the engine with every capability.

#![cfg(feature = "rendering")]

use super::support::{obj, stream_object, write_pdf};
use crate::document::PdfDocument;
use crate::rendering::{render_page, RenderOptions};

/// One glyph of a Japan1 font the file does not embed, `code` shown under
/// `encoding`, rendered.
fn drawn(encoding: &str, code: &str) -> Vec<u8> {
    let content = format!("BT /F1 100 Tf 40 60 Td <{code}> Tj ET");
    let pdf = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>"),
        obj(4, &format!("<< /Type /Font /Subtype /Type0 /BaseFont /HeiseiMin-W3 /Encoding /{encoding} /DescendantFonts [6 0 R] >>")),
        (5, stream_object(5, "", content.as_bytes())),
        obj(6, "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /HeiseiMin-W3 /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 4 >> /DW 1000 >>"),
    ]);
    let doc = PdfDocument::from_bytes(pdf).expect("fixture parses");
    let rendered = render_page(&doc, 0, &RenderOptions::with_dpi(72)).expect("renders");
    image::load_from_memory(&rendered.data).expect("PNG decodes").to_luma8().into_raw()
}

/// Japan1 CID 34 is the letter A. Under `UniJIS-UCS2-H` the code is its Unicode
/// value, which needs no table, so it is what the other two must draw.
#[test]
fn a_cid_of_a_cjk_collection_draws_its_character() {
    let a = drawn("UniJIS-UCS2-H", "0041");
    assert!(a.iter().any(|&p| p < 128), "the reference drew nothing");
    assert!(drawn("Identity-H", "0022") == a, "Identity-H, CID 34");
    assert!(drawn("90ms-RKSJ-H", "41") == a, "90ms-RKSJ-H, code 0x41");
}
