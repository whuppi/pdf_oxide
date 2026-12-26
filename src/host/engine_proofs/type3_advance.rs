//! A Type 3 glyph's width is in glyph space, which `/FontMatrix` maps to text
//! space (ISO 32000-1 §9.6.5), so the next glyph starts that far on.

#![cfg(feature = "rendering")]

use super::support::{colour_at, page_with, render_of, stream_object};

/// Two squares of a Type 3 font whose glyph space is the unit square: each is
/// 20 points at `20 Tf` and one unit wide.
fn page(show: &str) -> Vec<u8> {
    let font = "5 0 obj\n<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] /FirstChar 97 /LastChar 97 /Widths [1] /Encoding << /Type /Encoding /Differences [97 /sq] >> /CharProcs << /sq 6 0 R >> >>\nendobj\n";
    page_with(
        &format!("BT /F 20 Tf 10 40 Td {show} ET"),
        "/Font << /F 5 0 R >>",
        &[font.as_bytes().to_vec(), stream_object(6, "", b"1 0 d0 0 0 0.5 0.5 re f")],
    )
}

/// The squares are 10 points wide, at x 10 and then 30.
#[test]
fn the_next_glyph_starts_one_width_on() {
    for show in ["(aa) Tj", "(a) Tj (a) Tj", "[(a) 0 (a)] TJ"] {
        let img = render_of(&page(show));
        assert_eq!(colour_at(&img, 15, 45)[0], 0, "{show}: the first square");
        assert_eq!(colour_at(&img, 35, 45)[0], 0, "{show}: the second square");
        assert_eq!(colour_at(&img, 25, 45)[0], 255, "{show}: the gap");
    }
}
