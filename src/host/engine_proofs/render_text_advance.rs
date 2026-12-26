//! What the renderer draws of text whose place or font comes by a rule it does
//! not follow, against a page that says the same in a way it does. Each ignored
//! proof fails on a defect of the renderer; the extractor and the redactor read
//! both pages alike.

use super::redact_save::{obj, render, stream, write_pdf};

fn page(content: &str) -> Vec<u8> {
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R \
             /Resources << /Font << /F1 5 0 R /F3 6 0 R >> \
             /ExtGState << /GS1 << /Font [5 0 R 12] >> >> >> >>",
        ),
        stream(4, content.as_bytes()),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        obj(
            6,
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 50 100] /FontMatrix [0.01 0 0 0.01 0 0] \
             /FirstChar 97 /LastChar 97 /Widths [100] \
             /Encoding << /Type /Encoding /Differences [97 /a] >> /CharProcs << /a 7 0 R >> \
             /Resources << >> >>",
        ),
        stream(7, b"100 0 0 0 50 100 d1 0 0 50 100 re f\n"),
    ])
}

fn assert_drawn_alike(shown: &str, placed: &str) {
    let (shown, placed) = (render(&page(shown)), render(&page(placed)));
    let apart = shown
        .pixels()
        .zip(placed.pixels())
        .filter(|(a, b)| a.0.iter().zip(b.0).any(|(a, b)| a.abs_diff(b) > 32))
        .count();
    assert_eq!(apart, 0, "pixels that differ between the two pages");
}

/// A number of a `TJ` array moves the pen by itself times the horizontal
/// scaling: 24 pt under `50 Tz` is 12 pt.
#[test]
#[ignore = "the renderer leaves Tz out of a TJ offset"]
fn a_tj_offset_is_scaled_by_tz() {
    // `H` is 722 units wide: 8.664 pt, and 24 pt of offset, both halved.
    assert_drawn_alike(
        "BT /F1 12 Tf 50 Tz 1 0 0 1 20 150 Tm [(H) -2000 (H)] TJ ET\n",
        "BT /F1 12 Tf 50 Tz 1 0 0 1 20 150 Tm (H) Tj 1 0 0 1 36.332 150 Tm (H) Tj ET\n",
    );
}

/// The advance of a Type 3 glyph is its width through the font's matrix: 100
/// units through 0.01 at 12 pt are 12 pt.
#[test]
#[ignore = "the renderer takes a Type 3 width as thousandths, whatever /FontMatrix says"]
fn a_type3_advance_goes_through_the_font_matrix() {
    assert_drawn_alike(
        "BT /F3 12 Tf 1 0 0 1 20 150 Tm (aa) Tj ET\n",
        "BT /F3 12 Tf 1 0 0 1 20 150 Tm (a) Tj 1 0 0 1 32 150 Tm (a) Tj ET\n",
    );
}

/// An ExtGState sets the font and the size, as `Tf` does.
#[test]
#[ignore = "the renderer leaves out the /Font of an ExtGState"]
fn a_font_an_ext_g_state_sets_is_drawn() {
    assert_drawn_alike(
        "BT /F1 40 Tf /GS1 gs 1 0 0 1 20 150 Tm (HH) Tj ET\n",
        "BT /F1 12 Tf 1 0 0 1 20 150 Tm (HH) Tj ET\n",
    );
}
