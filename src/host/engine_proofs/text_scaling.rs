//! `Tz` stretches the glyphs, not only their places (ISO 32000-1 §9.4.4: `Th`
//! is part of the text rendering matrix), and every advance and `TJ` offset is
//! multiplied by it.

#![cfg(all(feature = "rendering", feature = "pdfa"))]

use super::support::{page_with, render_of, stream_object};
use crate::host::font_embed::standard_text_face;

/// A page with `content` showing the embedded TrueType font `/F`, whose codes
/// are WinAnsi and whose widths are those of Helvetica's `A` and `B` (667).
fn page(content: &str) -> Vec<u8> {
    let face = standard_text_face("Helvetica").unwrap();
    let widths = vec!["667"; 26].join(" ");
    let font = format!("5 0 obj\n<< /Type /Font /Subtype /TrueType /BaseFont /Liberation /Encoding /WinAnsiEncoding /FirstChar 65 /LastChar 90 /Widths [{widths}] /FontDescriptor 6 0 R >>\nendobj\n");
    let descriptor = "6 0 obj\n<< /Type /FontDescriptor /FontName /Liberation /Flags 32 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 7 0 R >>\nendobj\n";
    page_with(
        content,
        "/Font << /F 5 0 R >>",
        &[font.into_bytes(), descriptor.as_bytes().to_vec(), stream_object(7, "", &face)],
    )
}

/// The first and last column holding ink, over the whole page.
fn ink(content: &str) -> (u32, u32) {
    let img = render_of(&page(content));
    let columns: Vec<u32> = (0..100)
        .filter(|&x| (0..100).any(|y| img.get_pixel(x, y).0[0] < 160))
        .collect();
    (columns[0], columns[columns.len() - 1])
}

/// The page's text, at 20 points from (5, 40).
fn text(body: &str) -> String {
    format!("BT /F 20 Tf 5 40 Td {body} ET")
}

/// No battery measures the ink width of a stretched glyph.
#[test]
fn the_glyph_is_stretched() {
    let width = |content: &str| {
        let (left, right) = ink(content);
        f64::from(right - left + 1)
    };
    let whole = width("BT /F 80 Tf 5 20 Td (H) Tj ET");
    let half = width("BT /F 80 Tf 5 20 Td 50 Tz (H) Tj ET");
    assert!((half / whole - 0.5).abs() < 0.06, "{half} of {whole}");
}

/// The second show starts where `Th` puts the first one's end.
#[test]
fn a_show_advances_by_th() {
    // 4 letters of 667 thousandths at 20 points, at 80%.
    let at = 5.0 + 4.0 * 13.34 * 0.8;
    assert_eq!(
        ink(&text("80 Tz (AAAA) Tj (B) Tj")),
        ink(&format!("BT /F 20 Tf 5 40 Td 80 Tz (AAAA) Tj ET BT /F 20 Tf {at} 40 Td 80 Tz (B) Tj ET")),
    );
}

/// A `TJ` offset is in text space units, multiplied by `Th`.
#[test]
fn a_tj_offset_moves_by_th() {
    // One letter, then 1000 thousandths at 20 points, at 80%.
    let at = 5.0 + (13.34 + 20.0) * 0.8;
    assert_eq!(
        ink(&text("80 Tz [(A) -1000 (B)] TJ")),
        ink(&format!("BT /F 20 Tf 5 40 Td 80 Tz (A) Tj ET BT /F 20 Tf {at} 40 Td 80 Tz (B) Tj ET")),
    );
}
