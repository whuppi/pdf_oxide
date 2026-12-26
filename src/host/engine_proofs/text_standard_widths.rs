//! Where text stands after characters above ASCII in a standard font a file
//! names without `/Widths`: as far along as Adobe's metrics say, which is where
//! a reader draws it. The words, the glyphs and a search hit agree, and a
//! redaction of the hit takes the word alone.

use super::redact_path_save::RED;
use super::redact_save::{obj, stream, write_pdf};
use super::support::open_editor_from_bytes;
use crate::search::{SearchOptions, TextSearcher};
use crate::PdfDocument;

fn page(font: &str, text: &str) -> Vec<u8> {
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R \
             /Resources << /Font << /F1 5 0 R >> >> >>",
        ),
        stream(4, format!("BT /F1 12 Tf 1 0 0 1 20 150 Tm ({text}) Tj ET\n").as_bytes()),
        obj(5, &format!("<< /Type /Font /Subtype /Type1 {font} >>")),
    ])
}

/// The fonts, the text before the word, and the thousandths of an em that
/// Adobe's AFM files give it.
const CASES: [(&str, &str, &str, f32); 8] = [
    (
        "Helvetica",
        "/BaseFont /Helvetica /Encoding /WinAnsiEncoding",
        // A, O, U with diaeresis, germandbls; e acute, e grave, a grave,
        // c cedilla; copyright, registered.
        r"\304\326\334\337 \351\350\340\347 \251\256 ",
        667.0 + 778.0 + 722.0 + 611.0 + 278.0 + 3.0 * 556.0 + 500.0 + 278.0 + 2.0 * 737.0 + 278.0,
    ),
    (
        "Times-Italic",
        "/BaseFont /Times-Italic /Encoding /WinAnsiEncoding",
        r"\304\326\334\337 \351\350\340\347 \251\256 ",
        611.0 + 722.0 + 722.0 + 500.0 + 250.0 + 444.0 + 444.0 + 500.0 + 444.0 + 250.0 + 2.0 * 760.0 + 250.0,
    ),
    (
        "Helvetica-Bold, MacRoman",
        "/BaseFont /Helvetica-Bold /Encoding /MacRomanEncoding",
        // Adieresis, eacute, germandbls.
        r"\200\216\247 ",
        722.0 + 556.0 + 611.0 + 278.0,
    ),
    (
        "Helvetica, Differences",
        "/BaseFont /Helvetica /Encoding << /Type /Encoding /Differences [65 /eacute /W /i] >>",
        "ABC ",
        556.0 + 944.0 + 222.0 + 278.0,
    ),
    (
        "Courier",
        "/BaseFont /Courier /Encoding /WinAnsiEncoding",
        r"\304\326\334 ",
        2400.0,
    ),
    // The codes 39 and 96 are straight in WinAnsi and curly in the standard
    // encoding.
    (
        "Helvetica, straight quotes",
        "/BaseFont /Helvetica /Encoding /WinAnsiEncoding",
        "'` ",
        191.0 + 333.0 + 278.0,
    ),
    (
        "Times-Roman, straight quotes",
        "/BaseFont /Times-Roman /Encoding /WinAnsiEncoding",
        "'` ",
        180.0 + 333.0 + 250.0,
    ),
    ("Helvetica, curly quotes", "/BaseFont /Helvetica", "'` ", 222.0 + 222.0 + 278.0),
];

/// No Dart battery sees it: the glyph, the word and the span must agree on one
/// place, and the package returns none of the three.
#[test]
fn a_word_after_characters_above_ascii_starts_where_a_reader_draws_it() {
    for (name, font, before, units) in CASES {
        let want = 20.0 + units * 0.012;
        let doc = PdfDocument::from_bytes(page(font, &format!("{before}xyz"))).unwrap();
        let near = |what: &str, x: f32| {
            assert!((x - want).abs() < 0.05, "{name}, {what}: {x}, not {want}");
        };
        let glyphs = doc.extract_chars(0).unwrap();
        near("glyph", glyphs.iter().find(|c| c.char == 'x').unwrap().origin_x);
        let words = doc.extract_words(0).unwrap();
        let word = words.iter().find(|word| word.text == "xyz").unwrap();
        near("word", word.bbox.x);
        let spans = doc.extract_spans(0).unwrap();
        let end = spans.iter().map(|span| span.bbox.x + span.bbox.width).fold(0.0, f32::max);
        let last = glyphs.last().unwrap();
        near("span", end - (last.origin_x + last.advance_width - want));
    }
}

/// The start of a hit is not known here, since a hit has the box of its whole
/// run; its end is, and a redaction by the word's own glyphs takes them alone.
#[test]
fn a_word_after_characters_above_ascii_is_found_and_redacted() {
    for (name, font, before, _) in CASES {
        let source = page(font, &format!("{before}xyz"));
        let doc = PdfDocument::from_bytes(source.clone()).unwrap();
        let hits = TextSearcher::search(&doc, "xyz", &SearchOptions::default()).unwrap();
        assert_eq!(hits.len(), 1, "{name}");
        let words = doc.extract_words(0).unwrap();
        let word = words.iter().find(|word| word.text == "xyz").unwrap();
        let mut editor = open_editor_from_bytes(&source, "text_standard_widths");
        // The pass widens a box by half a point, so the box is drawn that much in.
        let rect = [word.bbox.x + 0.6, 148.0, word.bbox.x + word.bbox.width, 160.0];
        editor.add_redaction(0, rect, Some(RED)).unwrap();
        let report = editor.apply_redactions_destructive(Default::default()).unwrap();
        assert_eq!(report.glyphs_removed, 3, "{name}");
        let out = PdfDocument::from_bytes(editor.save_to_bytes().unwrap()).unwrap();
        let left = out.extract_text(0).unwrap();
        assert!(!left.contains('x') && !left.contains('z'), "{name}: {left:?}");
    }
}
