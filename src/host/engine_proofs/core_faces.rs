//! A font named for a Windows core face, not embedded and without `/Widths`,
//! is measured as the standard font it shares its metrics with (ISO 32000-1
//! 9.6.2.2), and the face that may stand in for it is that one's. A name that
//! is only like one is given neither.

use super::support::{obj, stream_object, write_pdf};
use crate::cancel::CancelCheck;
use crate::host::dispatch::extract_text;
use crate::PdfDocument;

/// Each spelling with the standard font that has its metrics.
const SPELLINGS: &[(&str, &str)] = &[
    ("Arial", "Helvetica"),
    ("ArialMT", "Helvetica"),
    ("ABCDEF+ArialMT", "Helvetica"),
    ("Arial,Bold", "Helvetica-Bold"),
    ("Arial-BoldMT", "Helvetica-Bold"),
    ("Arial-ItalicMT", "Helvetica-Oblique"),
    ("Arial,BoldItalic", "Helvetica-BoldOblique"),
    ("ABCDEF+Arial-BoldItalicMT", "Helvetica-BoldOblique"),
    ("TimesNewRoman", "Times-Roman"),
    ("TimesNewRomanPSMT", "Times-Roman"),
    ("TimesNewRoman,Bold", "Times-Bold"),
    ("TimesNewRomanPS-BoldMT", "Times-Bold"),
    ("TimesNewRomanPS-ItalicMT", "Times-Italic"),
    ("ABCDEF+TimesNewRomanPS-BoldItalicMT", "Times-BoldItalic"),
    ("CourierNew", "Courier"),
    ("CourierNewPSMT", "Courier"),
    ("CourierNewPS-BoldMT", "Courier-Bold"),
];

/// Names that look like a core face's and are another face's.
const OTHERS: &[&str] = &["ArialNarrow", "Arial-Black", "ArialUnicodeMS", "Arial,Narrow", "TimesNewRomanPS-CondensedMT"];

/// One page showing `content` in the font `base_font`, of the dictionary
/// entries `entries`.
fn page(base_font: &str, entries: &str, content: &str) -> PdfDocument {
    let pdf = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>"),
        (4, stream_object(4, "", content.as_bytes())),
        obj(5, &format!("<< /Type /Font /Subtype /TrueType /BaseFont /{base_font} /Encoding /WinAnsiEncoding {entries} >>")),
    ]);
    PdfDocument::from_bytes(pdf).expect("opens")
}

fn advances(base_font: &str) -> Vec<f32> {
    let document = page(base_font, "", "BT /F1 10 Tf 10 50 Td (iMa7 W.) Tj ET");
    document.extract_chars(0).expect("reads").iter().map(|c| c.advance_width).collect()
}

/// No Dart battery can see the advance of a character.
#[test]
fn each_spelling_measures_as_its_standard_face() {
    for (name, standard) in SPELLINGS {
        assert_eq!(advances(name), advances(standard), "{name}");
    }
    for name in OTHERS {
        assert_ne!(advances(name), advances("Helvetica"), "{name}");
        assert_ne!(advances(name), advances("Times-Roman"), "{name}");
    }
}

/// Two strings a fifth of an em apart, in a font whose widths start past the
/// space. No Dart battery can hand the engine such a font.
#[test]
fn a_subset_without_a_space_keeps_its_narrow_word_gaps() {
    for name in ["ABCDEF+Arial,Bold", "ABCDEF+CourierNew"] {
        let entries = format!("/FirstChar 65 /LastChar 122 /Widths [{}]", "600 ".repeat(58));
        let mut document = page(name, &entries, "BT /F1 10 Tf 10 50 Td (green) Tj 32.2 0 Td (door) Tj ET");
        let text = extract_text(&mut document, Some(0), "plainText", &CancelCheck::none()).expect("extracts").text;
        assert_eq!(text.trim(), "green door", "{name}");
    }
}

/// A page draws a core face as it draws its standard one. No Dart battery pins
/// the two renders to each other byte for byte.
#[cfg(feature = "rendering")]
#[test]
fn a_render_places_a_core_face_as_its_standard_face() {
    use crate::host::render_stream::{render_pages_streamed, RenderFormat, RenderSize};
    let render = |name: &str| {
        let document = page(name, "", "BT /F1 20 Tf 10 50 Td (Waive 17 tills) Tj ET");
        let mut out = Vec::new();
        let cancel = CancelCheck::none();
        render_pages_streamed(&document, &[0], RenderSize::Dpi(72), RenderFormat::Png, &mut out, &cancel).expect("renders");
        // The image alone: the report that follows it names the font.
        let start = out.windows(4).position(|bytes| bytes == b"\x89PNG").expect("an image");
        let end = out.windows(4).position(|bytes| bytes == b"IEND").expect("the image ends");
        out[start..end].to_vec()
    };
    for (name, standard) in [("ArialMT", "Helvetica"), ("TimesNewRomanPSMT", "Times-Roman"), ("CourierNewPSMT", "Courier")] {
        assert!(render(name) == render(standard), "{name}");
    }
    assert!(render("ArialNarrow") != render("Helvetica"), "other widths place the glyphs elsewhere");
}

/// The face that may stand in for a name in a PDF/A file is one with the
/// metrics the name is measured by, and no other name has one. No Dart battery
/// can ask which face stands in.
#[cfg(feature = "rendering")]
#[test]
fn the_stand_in_of_a_name_is_the_face_of_its_metrics() {
    let db = crate::host::font_env::current().db();
    let stand_in = |name: &str| db.resolve_exact(name);
    for (name, standard) in SPELLINGS {
        assert!(stand_in(standard).is_some(), "{standard}");
        assert_eq!(stand_in(name), stand_in(standard), "{name}");
    }
    for name in OTHERS {
        assert_eq!(stand_in(name), None, "{name}");
    }
}
