//! A text watermark is one appearance, whichever layer it is drawn in.
//!
//! The `background` layer is drawn under the page's content and the
//! `foreground` layer as an annotation over it. Both hold the text in the
//! font's encoding or in an embedded face, blend it with the alpha the caller
//! asked (ISO 32000-1 §11.3.3: over a white page the colour is
//! `1 - alpha * (1 - component)`), and refuse a character no face draws.

#![cfg(all(feature = "rendering", feature = "cjk-form-fonts"))]

use crate::document::PdfDocument;
use crate::editor::DocumentEditor;
use crate::error::Error;
use crate::fonts::form_fallback::{font_bytes, Fallback};
use crate::object::{Object, ObjectRef};
use crate::host::dispatch::{
    edit_add_stamp, edit_flatten_annotations, edit_flatten_forms, edit_watermark, WatermarkPosition,
};
use crate::host::engine_state::EngineState;
use crate::host::font_env::{self, FontEnv, StandardFaces};
use crate::rendering::{render_page, RenderOptions};
use std::sync::Arc;

use super::support::{obj, open_editor_from_bytes, stream_object, write_pdf};

fn install(fallbacks: Vec<Arc<[u8]>>) {
    font_env::install(FontEnv::new(StandardFaces::Bundled, Vec::new(), fallbacks));
}

/// A page whose resources come from its parent, holding one line of text.
fn page_with_inherited_font() -> Vec<u8> {
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(
            2,
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /Resources << /Font << /F9 5 0 R >> >> >>",
        ),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R >>"),
        (4, stream_object(4, "", b"BT /F9 12 Tf 20 20 Td (KEPT) Tj ET")),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ])
}

fn editor() -> DocumentEditor {
    open_editor_from_bytes(&page_with_inherited_font(), "watermark_layers")
}

fn watermark(
    editor: &mut DocumentEditor,
    text: &str,
    opacity: f32,
    rgb: [f32; 3],
    layer: &str,
) -> crate::error::Result<()> {
    edit_watermark(
        editor,
        None,
        text,
        60.0,
        0.0,
        opacity,
        rgb[0],
        rgb[1],
        rgb[2],
        layer,
        WatermarkPosition::Centre,
    )
}

fn saved(text: &str, opacity: f32, rgb: [f32; 3], layer: &str) -> Vec<u8> {
    let mut editor = editor();
    watermark(&mut editor, text, opacity, rgb, layer).unwrap();
    editor.save_to_bytes().unwrap()
}

fn render(pdf: &[u8]) -> image::RgbaImage {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).unwrap();
    let rendered = render_page(&doc, 0, &RenderOptions::with_dpi(72)).unwrap();
    image::load_from_memory(&rendered.data).unwrap().to_rgba8()
}

/// The pixel the watermark's ink darkens the most, above the page's own text.
fn darkest(pdf: &[u8]) -> [u8; 3] {
    let img = render(pdf);
    let mut darkest = [255u8; 3];
    for (_, y, px) in img.enumerate_pixels() {
        // The page's own line is at the bottom, the watermark in the middle.
        let sum: u32 = px.0[..3].iter().map(|&c| c as u32).sum();
        if y < 230 && sum < darkest.iter().map(|&c| c as u32).sum() {
            darkest = [px.0[0], px.0[1], px.0[2]];
        }
    }
    darkest
}

fn near(got: [u8; 3], want: [u8; 3], what: &str) {
    for i in 0..3 {
        assert!(
            (got[i] as i32 - want[i] as i32).abs() <= 2,
            "{what}: the darkest pixel is {got:?}, expected {want:?}"
        );
    }
}

/// Three pages of one line of text each, with no `/XObject` of their own, the
/// first also holding a filled text field.
fn three_text_pages() -> Vec<u8> {
    let page = |id: u32, extra: &str| {
        obj(id, &format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 6 0 R{extra} >>"))
    };
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [8 0 R] >> >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 /Resources << /Font << /F9 7 0 R >> >> >>"),
        page(3, " /Annots [8 0 R]"),
        page(4, ""),
        page(5, ""),
        (6, stream_object(6, "", b"BT /F9 12 Tf 20 20 Td (KEPT) Tj ET")),
        obj(7, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        obj(8, "<< /Type /Annot /Subtype /Widget /FT /Tx /T (f) /V (V) /Rect [10 260 100 280] /AP << /N 9 0 R >> >>"),
        (9, stream_object(9, "/Type /XObject /Subtype /Form /BBox [0 0 90 20]", b"0 g 0 0 90 20 re f")),
    ])
}

/// A mark under every page survives a flatten of a stamp and of a form field:
/// pages that share one `/XObject` dictionary keep it.
#[test]
fn a_flatten_keeps_the_mark_under_the_page() {
    let _lane = EngineState::new();
    install(Vec::new());
    for forms in [false, true] {
        let mut editor = open_editor_from_bytes(&three_text_pages(), "watermark_flatten");
        watermark(&mut editor, "MARK", 1.0, [0.0; 3], "background").unwrap();
        if forms {
            edit_flatten_forms(&mut editor, Some(&[0])).unwrap();
        } else {
            edit_add_stamp(&mut editor, &[0, 1], "Draft", 100.0, 100.0, 100.0, 50.0, 1.0).unwrap();
            edit_flatten_annotations(&mut editor, Some(&[0, 1])).unwrap();
        }
        let doc = PdfDocument::from_bytes(editor.save_to_bytes().unwrap()).unwrap();
        for page in 0..3 {
            let text = doc.extract_text(page).unwrap();
            assert!(text.contains("MARK") && text.contains("KEPT"), "forms {forms}, page {page}: {text:?}");
        }
    }
}

/// No battery reads the page text a background mark and the page leave together.
#[test]
fn a_background_watermark_holds_the_characters_asked_and_keeps_the_page() {
    let _lane = EngineState::new();
    install(Vec::new());
    let text = "PRIVÉ – Entwurf";
    let doc = PdfDocument::from_bytes(saved(text, 1.0, [0.0; 3], "background")).unwrap();
    let extracted = doc.extract_text(0).unwrap();
    assert!(extracted.contains("PRIVÉ"), "{extracted:?}");
    assert!(extracted.contains("– Entwurf"), "{extracted:?}");
    assert!(extracted.contains("KEPT"), "the page lost its own text: {extracted:?}");
}

/// Text wider than the box its position names, turned, is drawn whole: the
/// appearance's box covers it.
#[test]
fn a_turned_watermark_wider_than_its_box_is_not_cut() {
    let _lane = EngineState::new();
    install(Vec::new());
    for layer in ["foreground", "background"] {
        // At 100 points the box of a 300 point page is 240 by 120, and the
        // word at 45 degrees reaches far above and below it.
        let mut editor = editor();
        edit_watermark(
            &mut editor, None, "UNDERNEATH", 60.0, 45.0, 1.0, 0.0, 0.0, 0.0, layer,
            WatermarkPosition::Centre,
        )
        .unwrap();
        let img = render(&editor.save_to_bytes().unwrap());
        let inked = |x: std::ops::Range<u32>, y: std::ops::Range<u32>| {
            x.into_iter().any(|x| y.clone().into_iter().any(|y| img.get_pixel(x, y).0[0] < 128))
        };
        // The box spans y 90..210 (page), 90..210 in image rows too.
        assert!(inked(0..300, 0..88), "{layer}: nothing above the box");
        assert!(inked(0..300, 212..270), "{layer}: nothing below the box");
    }
}

/// A battery sees saved bytes or a lane render, not the pixel this asserts.
#[test]
fn both_layers_blend_the_colour_with_the_alpha_over_white() {
    let _lane = EngineState::new();
    install(Vec::new());
    // Grey 0.5 at alpha 0.3 over white: 1 - 0.3 * 0.5 = 0.85.
    for layer in ["foreground", "background"] {
        near(darkest(&saved("IIII", 0.3, [0.5; 3], layer)), [217; 3], layer);
    }
    // Red at alpha 0.1: only green and blue fall, to 0.9. Less alpha is never darker.
    for layer in ["foreground", "background"] {
        near(darkest(&saved("IIII", 0.1, [1.0, 0.0, 0.0], layer)), [255, 230, 230], layer);
    }
}

/// No battery compares the two layers glyph for glyph.
#[test]
fn the_two_layers_draw_the_same_glyphs() {
    let _lane = EngineState::new();
    install(Vec::new());
    let foreground = render(&saved("éÉ €", 1.0, [0.0; 3], "foreground"));
    let background = render(&saved("éÉ €", 1.0, [0.0; 3], "background"));
    let differs = foreground.pixels().zip(background.pixels()).filter(|(a, b)| a != b).count();
    assert_eq!(differs, 0, "pixels differ between the layers");
}

/// No battery can prove a refused mark left the page as it was.
#[test]
fn a_character_no_face_draws_is_refused_and_the_page_is_not_changed() {
    let _lane = EngineState::new();
    install(Vec::new());
    for layer in ["foreground", "background"] {
        let mut editor = editor();
        let before = editor.save_to_bytes().unwrap();
        let error = watermark(&mut editor, "機密", 1.0, [0.0; 3], layer).unwrap_err();
        assert!(matches!(error, Error::FontMissing { .. }), "{layer}: {error:?}");
        assert_eq!(editor.save_to_bytes().unwrap().len(), before.len(), "{layer}");
    }
}

/// No battery can install the fallback face this draws with.
#[test]
fn a_fallback_face_draws_the_text_in_both_layers() {
    let _lane = EngineState::new();
    install(vec![Arc::from(font_bytes(Fallback::Cjk))]);
    let bytes = saved("機密", 1.0, [0.0; 3], "background");
    let doc = PdfDocument::from_bytes(bytes.clone()).unwrap();
    let extracted = doc.extract_text(0).unwrap();
    assert!(extracted.contains("機密"), "{extracted:?}");
    let type0 = (1..200).any(|id| {
        doc.load_object(ObjectRef::new(id, 0)).is_ok_and(|o| {
            o.as_dict().and_then(|d| d.get("Subtype")).and_then(Object::as_name) == Some("Type0")
        })
    });
    assert!(type0, "no embedded face");
    assert!(darkest(&bytes)[0] < 40, "the fallback's glyphs are drawn");
    assert!(darkest(&saved("機密", 1.0, [0.0; 3], "foreground"))[0] < 40);
}
