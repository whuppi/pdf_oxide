//! A word a file sets in two pieces reads as one word where the font's widths
//! are known: a standard 14 font, or a core face with the same metrics, needs no
//! `/Widths` (ISO 32000-1 9.6.2.2). A box measured by them ends where the text
//! ends, so a piece that begins there begins no word. A font whose widths are a
//! guess is no such font, whatever part of a standard one it has.

use super::support::{obj, stream, write_pdf};
use crate::cancel::CancelCheck;
use crate::fonts::FontInfo;
use crate::host::dispatch::{extract_text, search_text, SearchMode};
use crate::object::ObjectRef;
use crate::PdfDocument;

/// One page of `content` in the font of the dictionary entries `font`, whose
/// object 6 is `other`.
fn page(font: &str, other: &str, content: &str) -> PdfDocument {
    let pdf = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 100] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>"),
        stream(4, content.as_bytes()),
        obj(5, &format!("<< /Type /Font {font} >>")),
        obj(6, other),
        stream(7, b"not a font program"),
        obj(8, "<< /Length 4 /Filter /FlateDecode >>\nstream\nnone\nendstream"),
    ]);
    PdfDocument::from_bytes(pdf).expect("opens")
}

/// Fonts of known widths, and the thousandths of an em their "Kto I" takes.
const KNOWN: [(&str, f32); 8] = [
    ("/Subtype /Type1 /BaseFont /Helvetica", 2057.0),
    ("/Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding", 2057.0),
    // Codes the file names itself, each with a glyph of the metrics.
    ("/Subtype /Type1 /BaseFont /Helvetica /Encoding << /Differences [0 /.notdef 149 /bullet 228 /adieresis] >>", 2057.0),
    ("/Subtype /Type1 /BaseFont /Helvetica-Bold", 722.0 + 333.0 + 611.0 + 278.0 + 278.0),
    ("/Subtype /TrueType /BaseFont /ArialMT /Encoding /WinAnsiEncoding", 2057.0),
    ("/Subtype /Type1 /BaseFont /Times-Roman", 722.0 + 278.0 + 500.0 + 250.0 + 333.0),
    ("/Subtype /Type1 /BaseFont /Times-Italic", 667.0 + 278.0 + 500.0 + 250.0 + 333.0),
    ("/Subtype /Type1 /BaseFont /Courier", 3000.0),
];

/// "Kto IBAN: 7" at 10 points, its last word in two pieces, the second `apart`
/// points from the end of the first.
fn two_pieces(width: f32, apart: f32) -> String {
    format!("BT /F1 10 Tf 20 50 Td (Kto I) Tj {:.3} 0 Td (BAN: 7) Tj ET", width / 100.0 + apart)
}

/// The pieces of the file this comes from overlap by a thousandth and a half of
/// a point, less than the numbers of a file are rounded by. The Dart batteries
/// can hold one such file; this holds each face and each output.
#[test]
fn a_word_in_two_pieces_is_one_word() {
    for (font, width) in KNOWN {
        for apart in [-0.3, -0.015, 0.0, 0.015] {
            let content = two_pieces(width, apart);
            for format in ["plainText", "markdown", "html"] {
                let text = extract_text(&mut page(font, "null", &content), Some(0), format, &CancelCheck::none()).expect("extracts").text;
                assert!(text.contains("Kto IBAN: 7"), "{font}, {apart} apart, {format}: {text:?}");
            }
            let hits = search_text(&mut page(font, "null", &content), "IBAN", SearchMode::default(), None, &CancelCheck::none());
            assert_eq!(hits.expect("searches").hits.len(), 1, "{font}, {apart} apart");
        }
    }
}

/// Two words more than half the widest of these spaces apart stay two.
#[test]
fn two_words_stay_two() {
    for (font, width) in KNOWN {
        let content = two_pieces(width, 3.5);
        let text = extract_text(&mut page(font, "null", &content), Some(0), "plainText", &CancelCheck::none()).expect("extracts").text;
        assert!(text.contains("Kto I BAN: 7"), "{font}: {text:?}");
    }
}

fn is_known(font: &str, other: &str) -> bool {
    let document = page(font, other, "");
    let dictionary = document.load_object(ObjectRef::new(5, 0)).expect("the dictionary");
    FontInfo::from_dict(&dictionary, &document).expect("a font").has_standard_widths()
}

/// What makes the widths of a font a guess, or the file's own. No Dart battery
/// can ask it: the package returns the text alone.
#[test]
fn a_guess_stays_a_guess() {
    for (font, _) in KNOWN {
        assert!(is_known(font, "null"), "{font}");
    }
    let program = "<< /Type /FontDescriptor /FontName /Helvetica /Flags 32 /FontFile2 7 0 R >>";
    let unreadable = "<< /Type /FontDescriptor /FontName /Helvetica /Flags 32 /FontFile3 8 0 R >>";
    let plain = "<< /Type /FontDescriptor /FontName /Helvetica /Flags 32 >>";
    let helvetica = "/Subtype /TrueType /BaseFont /Helvetica /FontDescriptor 6 0 R";
    assert!(is_known(helvetica, plain));
    let dingbats = "/Subtype /Type1 /BaseFont /ZapfDingbats /Encoding << /Differences [65 /a10] >>";
    assert!(is_known(dingbats, "null"), "a mark ZapfDingbats names in its own way");
    for (why, font, other) in [
        ("a program of its own", helvetica, program),
        ("a program that does not load", helvetica, unreadable),
        ("another name", "/Subtype /Type1 /BaseFont /Futura", "null"),
        ("a name that is only like one", "/Subtype /TrueType /BaseFont /ArialNarrow", "null"),
        ("a glyph the metrics do not hold", "/Subtype /Type1 /BaseFont /Helvetica /Encoding << /Differences [65 /g17] >>", "null"),
        ("a mark the face lacks", "/Subtype /Type1 /BaseFont /Helvetica /Encoding << /Differences [65 /alpha] >>", "null"),
        ("the file's own widths", "/Subtype /Type1 /BaseFont /Helvetica /FirstChar 65 /LastChar 65 /Widths [700]", "null"),
        ("a composite font", "/Subtype /Type0 /BaseFont /Helvetica /Encoding /Identity-H /DescendantFonts [6 0 R]", "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Helvetica >>"),
    ] {
        assert!(!is_known(font, other), "{why}");
    }
}
