//! A line set in two shows that space their words by `TJ` offsets, as TeX
//! sets a justified line, reads as its words at the places they are drawn.

use super::redact_save::{obj, stream, write_pdf};
use crate::document::PdfDocument;
use unicode_normalization::UnicodeNormalization;

const FIRST: &[&str] =
    &["already", "be", "in", "the", "tree", "since", "otherwise", "the", "insert"];
const SECOND: &[&str] = &["image", "call", "would", "have", "resulted", "in"];
/// A Courier glyph and a `TJ` offset of -328, both at 10 pt.
const GLYPH: f32 = 6.0;
const GAP: f32 = 3.28;

/// The line at 10 pt Courier from x = 100, and where each word starts. The
/// second show begins with a `Td` where its first word stands.
fn line() -> (PdfDocument, Vec<(&'static str, f32)>) {
    let mut words = Vec::new();
    let mut x = 100.0;
    for word in FIRST.iter().chain(SECOND) {
        words.push((*word, x));
        x += word.len() as f32 * GLYPH + GAP;
    }
    let show = |list: &[&str]| {
        list.iter().map(|w| format!("({w})")).collect::<Vec<_>>().join("-328")
    };
    let content = format!(
        "BT /F1 10 Tf 100 700 Td [{}] TJ {} 0 Td [{}] TJ ET",
        show(FIRST),
        words[FIRST.len()].1 - 100.0,
        show(SECOND)
    );
    let page = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Contents 4 0 R \
             /Resources << /Font << /F1 5 0 R >> >> >>",
        ),
        stream(4, content.as_bytes()),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>"),
    ]);
    (PdfDocument::from_bytes(page).expect("the fixture parses"), words)
}

/// The space between the shows is one no glyph draws; no letter after it takes
/// the place of a later word's. `Word` positions are not on the wire.
#[test]
fn a_line_of_two_shows_has_each_word_where_it_is_drawn() {
    let (doc, drawn) = line();
    let words = doc.extract_words(0).unwrap();
    let got: Vec<_> = words.iter().map(|w| (w.text.as_str(), w.bbox.x)).collect();
    assert_eq!(got.len(), drawn.len(), "{got:?}");
    for ((text, x), (want, at)) in got.iter().zip(&drawn) {
        assert!(text == want && (x - at).abs() < 0.3, "{got:?}");
    }
}

/// TeX draws an accent and then, a full advance back, the letter under it; the
/// letter may start a hair left of the accent. It takes no later word's letter.
/// `Word` positions are not on the wire.
#[test]
fn a_letter_under_an_accent_keeps_its_place() {
    let page = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Contents 4 0 R \
             /Resources << /Font << /F1 5 0 R >> >> >>",
        ),
        stream(
            4,
            b"BT /F1 10 Tf 100 700 Td [(Bal\\302) 610 (azs)-328(B\\302) 610 (anhelyi)] TJ ET",
        ),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>"),
    ]);
    let words = PdfDocument::from_bytes(page).unwrap().extract_words(0).unwrap();
    let got: Vec<_> = words.iter().map(|w| (w.text.as_str(), w.bbox.x)).collect();
    // Six glyphs, a tenth of a point taken back, and the word gap.
    let second = 100.0 + 6.0 * GLYPH - 0.1 + GAP;
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got[0].0 == "Bal\u{e1}zs" && (got[0].1 - 100.0).abs() < 0.3, "{got:?}");
    assert!(got[1].0 == "B\u{e1}nhelyi" && (got[1].1 - second).abs() < 0.3, "{got:?}");
}

/// A page of Helvetica or Courier, as `font` says, showing `content`.
fn page_of(font: &str, content: &str) -> PdfDocument {
    let page = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Contents 4 0 R \
             /Resources << /Font << /F1 5 0 R >> >> >>",
        ),
        stream(4, content.as_bytes()),
        obj(5, &format!("<< /Type /Font /Subtype /Type1 /BaseFont /{font} >>")),
    ]);
    PdfDocument::from_bytes(page).expect("the fixture parses")
}

/// Every stamped position of page 0 that is not where a glyph of that
/// character is drawn, as the character extraction reads it.
fn misplaced(doc: &PdfDocument) -> Vec<(String, char, f32)> {
    let drawn = doc.extract_chars(0).unwrap();
    let mut wrong = Vec::new();
    for span in doc.extract_spans(0).unwrap() {
        assert_eq!(span.char_x_offsets.len(), span.text.chars().count(), "{:?}", span.text);
        for (c, x) in span.text.chars().zip(&span.char_x_offsets) {
            // A composed letter stands where one of its two glyphs does.
            if !c.is_whitespace()
                && !drawn.iter().any(|d| {
                    let same = d.char == c
                        || std::iter::once(c).nfd().next() == Some(d.char) && c != d.char;
                    same && (d.origin_x - x).abs() < if c == d.char { 0.05 } else { 3.0 }
                })
            {
                wrong.push((span.text.clone(), c, *x));
            }
        }
    }
    wrong
}

/// TeX centres an accent over its letter, so a letter wider than the accent
/// starts before it. Stamped positions are not on the wire.
#[test]
fn a_letter_wider_than_its_accent_keeps_its_place() {
    // The letter goes back the accent's advance and 1.1 pt more.
    let acute = page_of("Helvetica", "BT /F1 10 Tf 100 700 Td (\\302) Tj ET")
        .extract_chars(0)
        .unwrap()[0]
        .advance_width;
    let back = ((acute + 1.1) * 100.0).round();
    let doc = page_of(
        "Helvetica",
        &format!("BT /F1 10 Tf 100 700 Td [(Bal\\302) {back} (azs)-328(B\\302) {back} (anhelyi)] TJ ET"),
    );
    let drawn = doc.extract_chars(0).unwrap();
    let accent = drawn.iter().position(|c| c.char == '\u{b4}').unwrap();
    assert!(
        drawn.iter().any(|c| c.char == 'a'
            && drawn[accent].origin_x - c.origin_x > 0.5
            && drawn[accent].origin_x - c.origin_x < 2.0),
        "the letter starts more than a hair before its accent"
    );
    assert_eq!(misplaced(&doc), []);
}

/// Two words printed over each other that share a letter keep each their own:
/// the `t` of `left` is not the `t` of `right` a tenth of a point before the
/// `f`. Stamped positions are not on the wire.
#[test]
fn words_printed_over_each_other_keep_their_own_letters() {
    let doc = page_of(
        "Helvetica",
        "BT /F1 10 Tf 250 204 Td (left) Tj ET BT /F1 10 Tf 241 204 Td (right) Tj ET",
    );
    let stamped: Vec<_> = doc
        .extract_spans(0)
        .unwrap()
        .into_iter()
        .map(|s| {
            let at: Vec<_> = s.char_x_offsets.iter().map(|x| (x * 100.0).round() / 100.0).collect();
            (s.text, at)
        })
        .collect();
    let want = [
        ("right".to_string(), vec![241.0, 244.33, 246.55, 252.11, 257.67]),
        ("left".to_string(), vec![250.0, 252.22, 257.78, 260.56]),
    ];
    for span in &want {
        assert!(stamped.contains(span), "{stamped:?}");
    }
}

/// A backtick in quotes and a tilde in a path are characters of their own,
/// and every letter around them keeps its place.
#[test]
fn an_accent_that_is_its_own_character_moves_no_letter() {
    let doc = page_of(
        "Helvetica",
        "BT /F1 10 Tf 100 700 Td [(type)-328(\\301a\\301)-328(at)-328(\\304/src/data)] TJ ET",
    );
    assert_eq!(misplaced(&doc), []);
}

/// A reader draws an accent moved back over its letter as one character, so
/// the text holds that character. A Dart battery cannot draw a glyph back over
/// another with the builder.
#[test]
fn an_accent_drawn_over_its_letter_reads_as_one_character() {
    let page = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Contents 4 0 R \
             /Resources << /Font << /F1 5 0 R >> >> >>",
        ),
        stream(4, b"BT /F1 10 Tf 100 700 Td [(Bal\\302) 610 (azs)] TJ ET"),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>"),
    ]);
    let text = PdfDocument::from_bytes(page).unwrap().extract_text(0).unwrap();
    assert_eq!(text.trim(), "Bal\u{e1}zs");
}

/// The advances of a span add up to where its glyphs stand, the gap of a `TJ`
/// offset included. The advances are not on the wire.
#[test]
fn a_spans_advances_reach_each_word_where_it_is_drawn() {
    let (doc, drawn) = line();
    let spans = doc.extract_spans(0).unwrap();
    assert_eq!(spans.len(), 1, "one line, one span");
    let span = &spans[0];
    let mut from = 0;
    for (word, at) in drawn {
        let first = from + span.text[from..].find(word).unwrap();
        from = first + word.len();
        let x = span.bbox.x + span.char_widths[..first].iter().sum::<f32>();
        assert!((x - at).abs() < 0.3, "{word} at {x}, not {at}: {:?}", span.text);
    }
}
