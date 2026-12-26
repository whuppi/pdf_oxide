//! A font named for a Windows core face, not embedded and without `/Widths`,
//! is measured as the standard font it shares its metrics with (ISO 32000-1
//! 9.6.2.2), and the face that may stand in for it is that one's. A name that
//! is only like one is given neither.

use super::support::{obj, stream_object, write_pdf};
#[cfg(any(feature = "extract", feature = "rendering"))]
use crate::cancel::CancelCheck;
use crate::fonts::FontInfo;
use crate::object::ObjectRef;
#[cfg(feature = "extract")]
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

/// The advance of each character of `codes`, in thousandths of an em, in a font
/// `base_font` that says its codes are what `encoding` names.
fn advances_of(base_font: &str, encoding: &str, codes: &str) -> Vec<f32> {
    let pdf = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>"),
        (4, stream_object(4, "", format!("BT /F1 100 Tf 10 50 Td <{codes}> Tj ET").as_bytes())),
        obj(5, &format!("<< /Type /Font /Subtype /TrueType /BaseFont /{base_font} {encoding} >>")),
    ]);
    let document = PdfDocument::from_bytes(pdf).expect("opens");
    let chars = document.extract_chars(0).expect("reads");
    chars.iter().map(|c| (c.advance_width * 10.0).round()).collect()
}

/// A letter past ASCII advances by its own glyph, whichever code the encoding
/// or `/Differences` puts it at. No Dart battery can see the advance of a
/// character.
#[test]
fn an_accented_letter_advances_by_its_own_glyph() {
    let win = "/Encoding /WinAnsiEncoding";
    // é ü ß ñ
    for (name, expected) in [
        ("Helvetica", [556.0, 556.0, 611.0, 556.0]),
        ("ArialMT", [556.0, 556.0, 611.0, 556.0]),
        ("Helvetica-Bold", [556.0, 611.0, 611.0, 611.0]),
        ("Times-Roman", [444.0, 500.0, 500.0, 500.0]),
        ("TimesNewRomanPS-BoldItalicMT", [444.0, 556.0, 500.0, 556.0]),
        ("CourierNewPSMT", [600.0; 4]),
    ] {
        assert_eq!(advances_of(name, win, "E9FCDFF1"), expected, "{name}");
    }
    assert_eq!(advances_of("ArialMT", "/Encoding /MacRomanEncoding", "8E9FA796"), [556.0, 556.0, 611.0, 556.0]);
    let moved = "/Encoding << /Differences [65 /eacute /germandbls /ae /emdash] >>";
    assert_eq!(advances_of("Helvetica", moved, "41424344"), [556.0, 611.0, 889.0, 1000.0]);
}

#[cfg(feature = "extract")]
/// Narrow accented letters keep the space after them: measured with one width
/// for every letter, the word that follows lies inside the one before. No Dart
/// battery can hand the engine a font without widths.
#[test]
fn a_word_of_accented_letters_keeps_the_next_apart() {
    for name in ["Helvetica", "ArialMT"] {
        // "íllí" is 10 points wide at 10, and "öl" starts 2.8 points after it.
        let content = "BT /F1 10 Tf 10 50 Td <ED6C6CED> Tj 12.8 0 Td <F66C> Tj ET";
        let mut document = page(name, "", content);
        let text = extract_text(&mut document, Some(0), "plainText", &CancelCheck::none()).expect("extracts").text;
        assert_eq!(text.trim(), "íllí öl", "{name}");
    }
}

#[cfg(feature = "extract")]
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

#[cfg(feature = "rendering")]
/// A page draws a core face as it draws its standard one. No Dart battery pins
/// the two renders to each other byte for byte.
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

#[cfg(feature = "rendering")]
/// The face that may stand in for a name in a PDF/A file is one with the
/// metrics the name is measured by, and no other name has one. No Dart battery
/// can ask which face stands in.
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

/// A width the file does not give is reported as not given, whatever the font
/// is called; what the name lets us assume is asked apart. No Dart battery can
/// ask either.
#[test]
fn a_code_outside_the_widths_is_one_the_file_does_not_state() {
    let pdf = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [] /Count 0 >>"),
        obj(3, "<< /Type /Font /Subtype /TrueType /BaseFont /ABCDEF+ArialMT /Encoding /WinAnsiEncoding /FirstChar 65 /LastChar 66 /Widths [600 700] >>"),
    ]);
    let document = PdfDocument::from_bytes(pdf).expect("opens");
    let dictionary = document.load_object(ObjectRef::new(3, 0)).expect("loads");
    let font = FontInfo::from_dict(&dictionary, &document).expect("a font");
    assert_eq!(font.width_the_file_states(65), Some(600.0));
    for uncovered in [32, 64, 67] {
        assert_eq!(font.width_the_file_states(uncovered), None, "code {uncovered}");
    }
    assert_eq!(font.width_assumed_from_name(32), Some(278.0));
    assert_eq!(font.width_assumed_from_name(65), None);
    assert_eq!(font.get_glyph_width(32), 278.0);
}
