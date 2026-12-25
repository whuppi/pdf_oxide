//! A Type 3 glyph procedure is a content stream run in the state of the show:
//! its clip, its alpha and blend mode, and its colour where the glyph sets
//! none (ISO 32000-1 §9.6.5).

#![cfg(feature = "rendering")]

use super::support::{colour_at, page_with, render_of, stream_object};

/// A page showing one 100-point square of a Type 3 font after `setup`, over a
/// blue page. The glyph is `d0` and sets no colour.
fn page(setup: &str) -> Vec<u8> {
    let font = "5 0 obj\n<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] /FirstChar 97 /LastChar 97 /Widths [1] /Encoding << /Type /Encoding /Differences [97 /sq] >> /CharProcs << /sq 6 0 R >> >>\nendobj\n";
    page_with(
        &format!("0 0 1 rg 0 0 100 100 re f {setup} 1 0 0 rg BT /F 100 Tf 0 0 Td (a) Tj ET"),
        "/Font << /F 5 0 R >> /ExtGState << /Half << /ca 0.5 >> >>",
        &[font.as_bytes().to_vec(), stream_object(6, "", b"1 0 d0 0 0 1 1 re f")],
    )
}

fn at(setup: &str, x: u32, y: u32) -> [u8; 3] {
    colour_at(&render_of(&page(setup)), x, y)
}

/// The bytes a render of 200 glyphs asks for after `setup`.
fn bytes_of_200_glyphs(setup: &str) -> usize {
    let font = "5 0 obj\n<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] /FirstChar 97 /LastChar 97 /Widths [1] /Encoding << /Type /Encoding /Differences [97 /sq] >> /CharProcs << /sq 6 0 R >> >>\nendobj\n";
    let pdf = page_with(
        &format!("{setup} BT /F 0.4 Tf 1 1 Td ({}) Tj ET", "a".repeat(200)),
        "/Font << /F 5 0 R >>",
        &[font.as_bytes().to_vec(), stream_object(6, "", b"1 0 d0 0 0 1 1 re f")],
    );
    let before = crate::host::heap::bytes_asked();
    render_of(&pdf);
    crate::host::heap::bytes_asked() - before
}

/// A glyph procedure runs under the clip of its show without a copy of the
/// mask: the 100 by 100 mask of this page is 10,000 bytes, and 200 copies of
/// it would be 2,000,000.
#[test]
fn a_clip_is_not_copied_for_each_glyph() {
    let (plain, clipped) = (bytes_of_200_glyphs(""), bytes_of_200_glyphs("0 0 90 90 re W n"));
    assert!(clipped < plain + 200_000, "the clip costs {} bytes", clipped as i64 - plain as i64);
}

/// A battery sees saved bytes or a lane render, not the pixel this asserts.
#[test]
fn a_glyph_takes_the_colour_of_the_show() {
    assert_eq!(at("", 50, 50), [255, 0, 0]);
}

/// A battery sees saved bytes or a lane render, not the pixel this asserts.
#[test]
fn a_glyph_is_cut_by_the_clip() {
    let clip = "10 10 30 30 re W n";
    assert_eq!(at(clip, 20, 20), [255, 0, 0], "inside");
    assert_eq!(at(clip, 70, 70), [0, 0, 255], "outside");
}

/// A battery sees saved bytes or a lane render, not the pixel this asserts.
#[test]
fn a_glyph_takes_the_alpha_of_the_show() {
    let got = at("/Half gs", 50, 50);
    for (got, want) in got.iter().zip([128u8, 0, 127]) {
        assert!((i32::from(*got) - i32::from(want)).abs() <= 1, "{got:?}");
    }
}
