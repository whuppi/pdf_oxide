//! Two lines on a turned page are two lines in its text, their words whole,
//! for every `/Rotate` and for upright and turned content.

use super::support::{back_under_acute, obj, stream, write_pdf};
use crate::cancel::CancelCheck;
use crate::document::PdfDocument;
use crate::host::dispatch::{search_text, SearchMode};

/// Two lines of 12 pt Helvetica, 13.2 pt apart: upright, or turned a quarter
/// turn so that the second stands to the right of the first.
fn page(rotate: i32, turned: bool) -> Vec<u8> {
    let lines = if turned {
        "BT /F1 12 Tf 0 1 -1 0 100 100 Tm (alpha bravo) Tj 0 1 -1 0 113.2 100 Tm (charlie delta) Tj ET"
    } else {
        "BT /F1 12 Tf 1 0 0 1 100 113.2 Tm (alpha bravo) Tj 1 0 0 1 100 100 Tm (charlie delta) Tj ET"
    };
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Rotate {rotate} \
                 /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>"
            ),
        ),
        stream(4, lines.as_bytes()),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ])
}

/// Three upright lines of a half-turned page read in the order of the text, as
/// poppler reads them, not mirrored into one another. A Dart battery cannot set
/// a leading this exactly.
#[test]
fn upright_lines_of_a_half_turned_page_keep_their_order() {
    let lines = "BT /F1 12 Tf 1 0 0 1 60 180 Tm (above above above) Tj 1 0 0 1 60 166.8 Tm \
                 (public SECRET public) Tj 1 0 0 1 60 153.6 Tm (below below below) Tj ET";
    let source = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [20 30 420 330] /Rotate 180 \
             /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        ),
        stream(4, lines.as_bytes()),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ]);
    let text = PdfDocument::from_bytes(source).unwrap().extract_text(0).unwrap();
    assert_eq!(text.trim(), "above above above\npublic SECRET public\nbelow below below");
}

/// `/Rotate` changes nothing in the text: a page with a margin stamp turned a
/// quarter beside its lines, and an accent drawn over its letter, reads as it
/// does unturned. A Dart battery cannot draw either with the builder.
#[test]
fn a_turned_page_reads_as_the_unturned_one() {
    // The `a` is set under its accent, as TeX sets it.
    let back = back_under_acute("Helvetica", 12.0);
    let content = format!(
        "BT /F1 9 Tf 0 1 -1 0 30 40 Tm (stamped along the margin of the page) Tj ET \
                   BT /F1 12 Tf 1 0 0 1 60 180 Tm [(Bal\\302) {back} (azs wrote the first line of it)] TJ \
                   1 0 0 1 60 165.6 Tm (and then the second line of the same) Tj \
                   1 0 0 1 60 151.2 Tm (paragraph ran on to a third one) Tj ET"
    );
    let text = |rotate: i32| {
        let source = write_pdf(&[
            obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
            obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            obj(
                3,
                &format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 420 330] /Rotate {rotate} \
                     /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>"
                ),
            ),
            stream(4, content.as_bytes()),
            obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        ]);
        PdfDocument::from_bytes(source).unwrap().extract_text(0).unwrap()
    };
    let unturned = text(0);
    assert!(unturned.contains("Bal\u{e1}zs"), "{unturned:?}");
    for rotate in [90, 180, 270] {
        assert_eq!(text(rotate), unturned, "/Rotate {rotate}");
    }
}

/// The text of a page holds no break a reader does not see, and every break it
/// does: a Dart battery cannot turn the content of a page it builds.
#[test]
fn two_lines_of_a_turned_page_stay_two_lines() {
    let mut wrong = Vec::new();
    for rotate in [0, 90, 180, 270] {
        for turned in [false, true] {
            let mut doc = PdfDocument::from_bytes(page(rotate, turned)).unwrap();
            let text = doc.extract_text(0).unwrap();
            let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
            let mut got: Vec<&str> = lines.iter().map(|l| l.trim()).collect();
            got.sort_unstable();
            let whole = got == ["alpha bravo", "charlie delta"];
            let found = ["alpha", "bravo", "charlie", "delta"].iter().all(|word| {
                let mode = SearchMode { whole_word: true, ..SearchMode::default() };
                search_text(&mut doc, word, mode, None, &CancelCheck::none()).unwrap().hits.len() == 1
            });
            if !whole || !found {
                wrong.push((rotate, turned, text));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
