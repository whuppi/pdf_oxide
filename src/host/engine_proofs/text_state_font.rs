//! The text of a font an ExtGState selects: read with that font's own mapping
//! and widths, on the page and in a form, whatever `Tf` selected before it and
//! after the `Q` that ends it.

use super::support::{obj, stream_object, write_pdf};
use crate::PdfDocument;

/// F1 is Helvetica. The state GS1 sets object 6, whose codes 1 and 2 read `K`
/// and `L` and advance a full em.
fn page(content: &[u8]) -> PdfDocument {
    page_with("/Font << /F1 5 0 R >>", content)
}

/// The page with `fonts` in its resources.
fn page_with(fonts: &str, content: &[u8]) -> PdfDocument {
    let cmap = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
        1 begincodespacerange <00> <FF> endcodespacerange\n\
        2 beginbfchar <01> <004B> <02> <004C> endbfchar\n\
        endcmap end end\n";
    let state = "/ExtGState << /GS1 << /Type /ExtGState /Font [6 0 R 10] >> >>";
    PdfDocument::from_bytes(write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources \
                 << {fonts} {state} /XObject << /Fm0 8 0 R >> >> >>"
            ),
        ),
        (4, stream_object(4, "", content)),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        obj(
            6,
            "<< /Type /Font /Subtype /TrueType /BaseFont /ABCDEF+Custom /FirstChar 1 /LastChar 2 \
             /Widths [1000 1000] /ToUnicode 7 0 R >>",
        ),
        (7, stream_object(7, "", cmap)),
        (
            8,
            stream_object(
                8,
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 300 300] \
                     /Resources << {state} >>"
                ),
                b"BT /GS1 gs 1 0 0 1 20 80 Tm <0102> Tj ET\n",
            ),
        ),
    ]))
    .unwrap()
}

/// The glyphs of the page: character, origin x, origin y, font.
fn glyphs(doc: &PdfDocument) -> Vec<(char, f32, f32, String)> {
    let chars = doc.extract_chars(0).unwrap();
    chars.iter().map(|c| (c.char, c.origin_x, c.origin_y, c.font_name.clone())).collect()
}

/// No Dart battery sees it: the origin of each glyph, which shows whose widths
/// moved the pen, is in no result the package returns.
#[test]
fn a_font_an_ext_g_state_sets_reads_and_advances_the_text() {
    let doc = page(b"BT /F1 40 Tf q /GS1 gs 1 0 0 1 20 150 Tm <0102> Tj Q 1 0 0 1 20 40 Tm (M) Tj ET\n");
    let custom = "ABCDEF+Custom".to_string();
    assert_eq!(
        glyphs(&doc),
        [
            ('K', 20.0, 150.0, custom.clone()),
            ('L', 30.0, 150.0, custom.clone()),
            ('M', 20.0, 40.0, "Helvetica".to_string()),
        ]
    );
    let spans = doc.extract_spans(0).unwrap();
    let read: Vec<(&str, String, f32)> =
        spans.iter().map(|s| (s.text.as_str(), s.font_name.to_string(), s.font_size)).collect();
    assert!(read.contains(&("KL", custom, 10.0)), "{read:?}");
    assert!(read.contains(&("M", "Helvetica".to_string(), 40.0)), "{read:?}");
}

/// A page whose resources name no font but in an ExtGState shows text too.
#[test]
fn a_page_with_no_font_but_a_state_s_is_read() {
    let doc = page_with("", b"BT /GS1 gs 1 0 0 1 20 150 Tm <0102> Tj ET\n");
    assert!(doc.extract_text(0).unwrap().contains("KL"));
    assert_eq!(glyphs(&doc).len(), 2);
}

/// No Dart battery sees it: a form whose font comes from its own graphics state is
/// made of objects the package's builder does not write.
#[test]
fn a_form_s_own_state_sets_the_font_of_its_text() {
    let doc = page(b"/Fm0 Do BT /F1 12 Tf 1 0 0 1 20 40 Tm (M) Tj ET\n");
    let text = doc.extract_text(0).unwrap();
    assert!(text.contains("KL") && text.contains('M'), "{text:?}");
    for span in doc.extract_spans(0).unwrap() {
        assert!(!span.font_name.contains('\0'), "{:?} is no font name", span.font_name);
    }
}
