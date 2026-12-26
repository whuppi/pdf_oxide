//! What a page prints is text. A page is anyone's, so in the Markdown and the
//! HTML of its text nothing it prints may act: in Markdown a `<` can open a tag,
//! `![` an image that is loaded when it is shown and `](` a link (CommonMark
//! 6.3, 6.4, 6.6), and in HTML any `<`, or a quote inside an attribute.

use super::support::{obj, stream_object, write_pdf};
use crate::cancel::CancelCheck;
use crate::host::dispatch::extract_text;
use crate::PdfDocument;

/// Strings a page might print to be taken for markup, as PDF literal strings.
const HOSTILE: &[&str] = &[
    "<script>alert\\(1\\)</script>",
    "<img src=x onerror=y>",
    "<!-- hidden -->",
    "![p]\\(https://example.com/p.png\\)",
    "[click]\\(javascript:alert\\(1\\)\\)",
    "\\\\<b>bold</b>",
    "[x]: javascript:alert\\(1\\)",
];

/// One page showing `content`, with the annotations `annotations`.
fn page(content: &str, annotations: &[&str]) -> PdfDocument {
    let ids: String = (0..annotations.len()).map(|i| format!("{} 0 R ", 7 + i)).collect();
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, &format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Annots [{ids}] /Resources << /Font << /F1 5 0 R /F2 6 0 R >> >> >>")),
        (4, stream_object(4, "", content.as_bytes())),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        obj(6, "<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman >>"),
    ];
    for (i, annotation) in annotations.iter().enumerate() {
        objects.push(obj(7 + i as u32, annotation));
    }
    PdfDocument::from_bytes(write_pdf(&objects)).expect("opens")
}

fn text(document: &mut PdfDocument, format: &str) -> String {
    extract_text(document, Some(0), format, &CancelCheck::none()).expect("extracts").text
}

/// The places in `markdown` a reader would take for a tag, an image or a link
/// to a script.
fn live(markdown: &str) -> Vec<&str> {
    let bytes = markdown.as_bytes();
    (0..bytes.len())
        .filter(|&i| {
            let next = bytes.get(i + 1).copied().unwrap_or(b' ');
            let opens = match bytes[i] {
                b'<' => next.is_ascii_alphabetic() || b"/!?".contains(&next),
                b'!' => next == b'[',
                b']' => {
                    let line = markdown[..i].rfind('\n').map_or(0, |at| at + 1);
                    markdown[i..].starts_with("](javascript:") || (next == b':' && markdown[line..].starts_with('['))
                },
                _ => false,
            };
            opens && bytes[..i].iter().rev().take_while(|&&b| b == b'\\').count() % 2 == 0
        })
        .map(|i| &markdown[i..])
        .collect()
}

/// Neither format of `document` holds anything that acts.
fn assert_inert(document: &mut PdfDocument, what: &str) {
    let markdown = text(document, "markdown");
    assert!(live(&markdown).is_empty(), "{what}, markdown: {markdown}");
    let html = text(document, "html").to_ascii_lowercase();
    for acting in ["<script", "<img", "<!-- hidden", "<b>", "href=\"javascript:", "onerror=y>"] {
        assert!(!html.contains(acting), "{what}, html holds {acting:?}: {html}");
    }
}

/// No Dart battery can hand the engine these pages: the package's builder
/// writes no link over chosen words and no replacement text.
#[test]
fn what_a_page_prints_stays_text_as_a_line_and_as_a_heading() {
    for hostile in HOSTILE {
        let line = format!("BT /F1 12 Tf 72 700 Td ({hostile}) Tj ET");
        assert_inert(&mut page(&line, &[]), hostile);
        let body: String = (0..6).map(|i| format!("BT /F1 10 Tf 72 {} Td (Body text of the page, long enough to set the size.) Tj ET ", 600 - 14 * i)).collect();
        assert_inert(&mut page(&format!("BT /F1 24 Tf 72 700 Td ({hostile}) Tj ET {body}"), &[]), &format!("heading {hostile}"));
    }
    let split = "BT /F1 12 Tf 72 700 Td (<) Tj /F2 12 Tf (script>x) Tj ET \
                 BT /F1 12 Tf 72 600 Td (!) Tj /F2 12 Tf ([p]\\(https://example.com/p.png\\)) Tj ET";
    assert_inert(&mut page(split, &[]), "split between runs");
}

/// No Dart battery can hand the engine these pages.
#[test]
fn what_a_page_prints_stays_text_in_a_table_cell() {
    let mut content = String::from("0.5 w ");
    for row in 0..=3 {
        content += &format!("60 {0} m 480 {0} l S ", 700 - row * 30);
    }
    for x in [60, 200, 340, 480] {
        content += &format!("{x} 610 m {x} 700 l S ");
    }
    for row in 0..3 {
        for (column, x) in [66, 206, 346].into_iter().enumerate() {
            let cell = if (row, column) == (1, 1) { "<img src=x>" } else { "value" };
            content += &format!("BT /F1 10 Tf {x} {} Td ({cell}) Tj ET ", 680 - row * 30);
        }
    }
    let mut document = page(&content, &[]);
    assert!(text(&mut document, "markdown").contains("|---"), "the page has a table");
    assert_inert(&mut document, "table cell");
}

/// The words over a link and the address it gives are the file's as much as
/// any. No Dart battery can hand the engine these links.
#[test]
fn what_a_link_says_and_where_it_goes_stay_text() {
    let line = "BT /F1 12 Tf 72 700 Td (<img src=x> ![a] here) Tj ET";
    for address in ["https://example.com/a", "https://example.com/\"><script>x</script>", "https://example.com/\\) <img src=x>", "javascript:alert\\(1\\)"] {
        let link = format!("<< /Type /Annot /Subtype /Link /Rect [70 690 300 715] /A << /S /URI /URI ({address}) >> >>");
        assert_inert(&mut page(line, &[&link]), &format!("link to {address}"));
    }
}

/// A field's value is text of the page too. No Dart battery pins how it is
/// written into either format.
#[test]
fn a_field_value_stays_text() {
    for hostile in HOSTILE {
        let widget = format!("<< /Type /Annot /Subtype /Widget /FT /Tx /T (name) /V ({hostile}) /Rect [72 650 400 670] >>");
        let mut document = page("BT /F1 12 Tf 72 700 Td (Name) Tj ET", &[&widget]);
        assert_inert(&mut document, &format!("field value {hostile}"));
    }
}

/// `/ActualText` is printed in place of what the page draws (14.9.4). No Dart
/// battery can hand the engine such a page.
#[test]
fn what_replaces_the_drawn_words_stays_text() {
    for hostile in HOSTILE {
        let content = format!("/Span << /ActualText ({hostile}) >> BDC BT /F1 12 Tf 72 700 Td (x) Tj ET EMC");
        assert_inert(&mut page(&content, &[]), &format!("replacement text {hostile}"));
    }
}
