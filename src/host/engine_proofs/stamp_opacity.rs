//! A stamp's opacity is in its appearance: ISO 32000-1 Table 170 says the
//! annotation's `/CA` is not used when it has an appearance stream.

#![cfg(feature = "rendering")]

use crate::document::PdfDocument;
use crate::host::dispatch::{edit_add_stamp, edit_flatten_annotations};
use crate::host::engine_state::EngineState;
use crate::rendering::{render_page, RenderOptions};

use super::support::{obj, open_editor_from_bytes, render_of, stream_object, write_pdf};

/// A blue page.
fn blue_page() -> Vec<u8> {
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R >>"),
        (4, stream_object(4, "", b"0 0 1 rg 0 0 300 300 re f")),
    ])
}

/// The pixel of the stamp's left border, which lies on the blue page.
fn border(opacity: f32) -> [u8; 3] {
    let mut editor = open_editor_from_bytes(&blue_page(), "stamp_opacity");
    edit_add_stamp(&mut editor, &[0], "Draft", 50.0, 50.0, 200.0, 100.0, opacity).unwrap();
    let doc = PdfDocument::from_bytes(editor.save_to_bytes().unwrap()).unwrap();
    let rendered = render_page(&doc, 0, &RenderOptions::with_dpi(72)).unwrap();
    let img = image::load_from_memory(&rendered.data).unwrap().to_rgba8();
    let px = img.get_pixel(50, 200).0;
    [px[0], px[1], px[2]]
}

/// The blue page with a stamp whose label is wider than its box, so letters
/// cross the border, flattened or not.
fn wide_label(opacity: f32, flatten: bool) -> image::RgbaImage {
    let mut editor = open_editor_from_bytes(&blue_page(), "stamp_group");
    edit_add_stamp(&mut editor, &[0], "Experimental", 100.0, 100.0, 100.0, 100.0, opacity).unwrap();
    if flatten {
        edit_flatten_annotations(&mut editor, None).unwrap();
    }
    render_of(&editor.save_to_bytes().unwrap())
}

/// The stamp fades as one thing: every pixel at 0.5 is half the page and half
/// the opaque stamp, also where its letters cross its border, as an annotation
/// and flattened.
#[test]
fn the_stamp_fades_as_one_thing_flattened_or_not() {
    let _lane = EngineState::new();
    for flatten in [false, true] {
        let (opaque, page, half) = (wide_label(1.0, flatten), wide_label(0.0, flatten), wide_label(0.5, flatten));
        let worst = half
            .enumerate_pixels()
            .map(|(x, y, got)| {
                (0..3)
                    .map(|i| {
                        let want = (i32::from(opaque.get_pixel(x, y)[i]) + i32::from(page.get_pixel(x, y)[i])) / 2;
                        (i32::from(got[i]) - want).abs()
                    })
                    .max()
                    .unwrap_or(0)
            })
            .max()
            .unwrap_or(0);
        assert!(worst <= 3, "flatten {flatten}: a pixel is {worst} levels off the faded stamp");
    }
}

/// Red over blue at alpha `a` is `(a, 0, 1 - a)`.
#[test]
fn the_stamp_lets_the_page_through_as_far_as_its_opacity_says() {
    let _lane = EngineState::new();
    for (opacity, want) in [(1.0, [255, 0, 0]), (0.4, [102, 0, 153]), (0.0, [0, 0, 255])] {
        let got = border(opacity);
        for i in 0..3 {
            assert!(
                (got[i] as i32 - want[i] as i32).abs() <= 2,
                "opacity {opacity}: {got:?}, expected {want:?}"
            );
        }
    }
}
