//! An unembedded ZapfDingbats draws every code of its encoding with a shape of
//! its own, at the font's standard advance.

use std::sync::Arc;

use super::redact_save::{obj, stream, write_pdf};
use super::support::stream_object;
use crate::fonts::FontInfo;
use crate::host::engine_state::EngineState;
use crate::host::font_env::{self, FontEnv, StandardFaces};
use crate::object::ObjectRef;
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

/// Without `/Widths`, a ZapfDingbats code advances by the font's standard
/// metrics, which no Dart call reports glyph by glyph.
#[test]
fn test_zapf_dingbats_standard_widths() {
    let file = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [] /Count 0 >>"),
        obj(3, "<< /Type /Font /Subtype /Type1 /BaseFont /ABCDEF+ZapfDingbats >>"),
    ]);
    let doc = PdfDocument::from_bytes(file).expect("opens");
    let font = doc.load_object(ObjectRef::new(3, 0)).expect("the font loads");
    let f = FontInfo::from_dict(&font, &doc).expect("the font parses");
    assert_eq!(f.get_glyph_width(0x34), 846.0);
    assert_eq!(f.get_glyph_width(0x6C), 791.0);
    assert_eq!(f.get_glyph_width(0x20), 278.0);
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

/// A ticked check box whose appearance draws `code` with ZapfDingbats, its
/// font dictionary carrying `encoding`.
fn check_box(code: &str, encoding: &str) -> Vec<u8> {
    let font = format!("<< /Type /Font /Subtype /Type1 /BaseFont /ZapfDingbats {encoding} >>");
    let draw = format!("q BT /Z 30 Tf 3 8 Td ({code}) Tj ET Q");
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [6 0 R] >> >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Annots [6 0 R] >>"),
        obj(5, &font),
        obj(6, "<< /Type /Annot /Subtype /Widget /FT /Btn /T (a) /V /Yes /AS /Yes /F 4 /P 3 0 R /Rect [0 0 40 40] /AP << /N << /Yes 7 0 R >> >> >>"),
        (7, stream_object(7, "/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Resources << /Font << /Z 5 0 R >> >>", draw.as_bytes())),
    ])
}

fn rendered(pdf: Vec<u8>) -> Vec<u8> {
    let doc = PdfDocument::from_bytes(pdf).expect("opens");
    render_page(&doc, 0, &RenderOptions::with_dpi(72))
        .expect("renders")
        .data
}

/// A file that names a mark by ZapfDingbats' own glyph name (`a20`, the heavy
/// check mark) draws and reads that mark, whatever code it put it at.
#[test]
fn a_glyph_name_of_the_font_draws_and_reads_its_mark() {
    let by_code = rendered(check_box("4", ""));
    let by_name = rendered(check_box("A", "/Encoding << /Differences [65 /a20] >>"));
    assert_ne!(by_code, rendered(check_box(" ", "")), "the check mark by code draws nothing");
    assert_eq!(by_name, by_code, "a20 drew something else than the check mark");

    let page = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /Font << /Z 5 0 R >> >> >>"),
        stream(4, b"BT /Z 10 Tf 0 8 Td (AB) Tj ET"),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /ZapfDingbats /Encoding << /Differences [65 /a20 /a71] >> >>"),
    ]);
    let doc = PdfDocument::from_bytes(page).expect("opens");
    let chars = doc.extract_chars(0).expect("chars");
    let text: String = chars.iter().map(|c| c.char).collect();
    assert_eq!(text, "\u{2714}\u{25CF}");
    let advance = chars[1].origin_x - chars[0].origin_x;
    assert!((advance - 8.46).abs() < 0.01, "got {advance}");
}

/// A caller's fallback faces stand in for characters a face lacks, never for a
/// code ZapfDingbats leaves empty.
#[test]
fn an_empty_code_draws_nothing_with_fallback_faces() {
    let _lane = EngineState::new();
    let face = |name: &str| -> Arc<[u8]> {
        Arc::from(crate::host::font_embed::standard_text_face(name).expect("a bundled face"))
    };
    font_env::install(FontEnv::new(
        StandardFaces::Bundled,
        Vec::new(),
        vec![face("Helvetica"), face("Courier")],
    ));
    let blank = drawn(b' ');
    for code in [0x7F, 0x8E, 0x9F, 0xF0, 0xFF] {
        assert_eq!(drawn(code), blank, "code {code:#04x} drew something");
    }
}
