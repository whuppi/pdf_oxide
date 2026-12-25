//! Where a redaction places the glyphs of a page that sets its text state the
//! way producers do: inside `q … Q`, through an ExtGState, before a form it
//! draws, and in Type 3 fonts whose `/FontMatrix` is not a thousandth. Each
//! word is under the box only when its state is read as a viewer reads it, so a
//! pass that keeps a state of its own leaves the word in the file.

use super::redact_path_save::{assert_absent_everywhere, save, RED};
use super::redact_save::{obj, render, stream, write_pdf, DPI, PAGE};
use super::support::{contains, open_editor_from_bytes, stream_object};
use crate::error::Error;
use crate::redaction::RedactionReport;
use crate::PdfDocument;

/// Ten `A`s, a space and the secret at 12 pt from x 20: the secret spans x
/// 103.4 to 152.
const LINE: &str = "(AAAAAAAAAA SECRET) Tj";
const UNDER_LINE: [f32; 4] = [103.5, 145.0, 153.0, 165.0];

fn page(content: &str, resources: &str, extra: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] \
                 /Resources << /Font << /F1 5 0 R /F3 6 0 R >> {resources} >> /Contents 4 0 R >>"
            ),
        ),
        stream(4, content.as_bytes()),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ];
    if !extra.iter().any(|(id, _)| *id == 6) {
        objects.push(obj(6, "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>"));
    }
    objects.extend(extra);
    write_pdf(&objects)
}

fn redact(source: &[u8], rect: [f32; 4], garbage_collect: bool) -> Result<(Vec<u8>, RedactionReport), Error> {
    let mut editor = open_editor_from_bytes(source, "redact_text_state");
    editor.add_redaction(0, rect, Some(RED))?;
    let report = editor.apply_redactions_destructive(Default::default())?;
    Ok((save(&mut editor, garbage_collect), report))
}

/// `secret` leaves the file and `public` stays in it, garbage collected or not.
fn assert_removed(case: &str, source: &[u8], rect: [f32; 4], secret: &str, public: &str) {
    for garbage_collect in [true, false] {
        let (out, report) = redact(source, rect, garbage_collect).unwrap();
        println!("{case}: {report:?}");
        assert!(report.glyphs_removed > 0, "{case}: nothing was removed");
        assert_absent_everywhere(&out, secret.as_bytes(), garbage_collect);
        assert!(contains(&out, public.as_bytes()), "{case}: {public} is gone");
    }
}

fn assert_refused(case: &str, source: &[u8], rect: [f32; 4]) {
    match redact(source, rect, true) {
        Err(Error::Unsupported(_)) => {},
        Err(other) => panic!("{case}: refused with {other:?}"),
        Ok((_, report)) => panic!("{case}: not refused, {report:?}"),
    }
}

/// `Q` gives back the font, size, spacing, scaling and rise that `q` saved.
#[test]
fn text_state_set_inside_q_ends_with_its_q() {
    for (case, inner) in [
        ("Tf", "BT /F1 40 Tf (x) Tj ET"),
        ("Tc", "5 Tc"),
        ("Tw", "60 Tw"),
        ("Tz", "150 Tz"),
        ("Ts", "90 Ts"),
        ("quote", "BT 1 0 0 1 20 40 Tm 60 5 (x) \" ET"),
    ] {
        let content =
            format!("/F1 12 Tf q {inner} Q BT 1 0 0 1 20 150 Tm {LINE} ET\n");
        assert_removed(case, &page(&content, "", vec![]), UNDER_LINE, "SECRET", "AAAAAAAAAA");
    }
    // The leading, read by `T*`.
    let content = format!("/F1 12 Tf 20 TL q 90 TL Q BT 1 0 0 1 20 170 Tm T* {LINE} ET\n");
    assert_removed("TL", &page(&content, "", vec![]), UNDER_LINE, "SECRET", "AAAAAAAAAA");
}

/// The text matrix is part of the state `q` saves, as the extractor and the
/// readers keep it.
#[test]
fn a_q_inside_a_text_object_gives_the_text_matrix_back() {
    let content = format!(
        "BT /F1 12 Tf 1 0 0 1 20 150 Tm q 1 0 0 1 20 20 Tm (x) Tj Q {LINE} ET\n"
    );
    assert_removed("Tm", &page(&content, "", vec![]), UNDER_LINE, "SECRET", "AAAAAAAAAA");
}

/// An ExtGState sets the font and the size.
#[test]
fn the_font_of_an_ext_g_state_is_the_font_of_the_text() {
    let content =
        format!("BT /F1 40 Tf /GS1 gs 1 0 0 1 20 150 Tm {LINE} ET\n");
    for font in ["[5 0 R 12]", "7 0 R"] {
        let source = page(
            &content,
            &format!("/ExtGState << /GS1 << /Type /ExtGState /Font {font} >> >>"),
            vec![obj(7, "[5 0 R 12]")],
        );
        assert_removed("gs", &source, UNDER_LINE, "SECRET", "AAAAAAAAAA");
    }
    // A font that is no object cannot be shown to be scrubbed.
    let source = page(
        &content,
        "/ExtGState << /GS1 << /Font [<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> 12] >> >>",
        vec![],
    );
    assert_refused("gs direct font", &source, UNDER_LINE);
}

/// A font only an ExtGState names is scrubbed like one a `Tf` names, and the
/// codes other pages show through one are counted as shown.
#[test]
fn the_font_of_an_ext_g_state_is_scrubbed() {
    let cmap = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
        1 begincodespacerange <00> <FF> endcodespacerange\n\
        2 beginbfchar <41> <0050> <42> <2603> endbfchar\n\
        endcmap end end\n";
    let font = "<< /Type /Font /Subtype /TrueType /BaseFont /AAAAAA+Custom /FirstChar 65 \
                /LastChar 66 /Widths [611 723] /ToUnicode 9 0 R >>";
    let source = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R 10 0 R] /Count 2 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R \
             /Resources << /ExtGState << /GS1 << /Font [8 0 R 12] >> >> >> >>",
        ),
        stream(4, b"BT /GS1 gs 1 0 0 1 20 150 Tm (B) Tj 1 0 0 1 20 60 Tm (A) Tj ET\n"),
        obj(8, font),
        stream(9, cmap),
        obj(
            10,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 11 0 R \
             /Resources << /ExtGState << /GS1 << /Font [8 0 R 12] >> >> >> >>",
        ),
        stream(11, b"BT /GS1 gs 1 0 0 1 20 150 Tm (A) Tj ET\n"),
    ]);
    for garbage_collect in [true, false] {
        let (out, _) = redact(&source, [15.0, 145.0, 60.0, 165.0], garbage_collect).unwrap();
        assert_absent_everywhere(&out, b"2603", garbage_collect);
        assert!(!contains(&out, b"723"), "gc={garbage_collect}: the width of the secret stays");
        assert!(contains(&out, b"611"), "gc={garbage_collect}: the width of the public text went");
    }
}

/// A form is drawn under the text state its `Do` is reached with.
#[test]
fn a_form_starts_with_the_text_state_of_its_do() {
    let form = |content: &str| {
        (
            7,
            stream_object(
                7,
                "/Type /XObject /Subtype /Form /BBox [0 0 300 300] \
                 /Resources << /Font << /F1 5 0 R >> >>",
                content.as_bytes(),
            ),
        )
    };
    let line = format!("BT /F1 12 Tf 1 0 0 1 20 150 Tm {LINE} ET\n");
    // With 5 Tc the secret spans x 158.4 to 232.
    let under = [158.5, 145.0, 236.0, 165.0];
    let source = page("5 Tc /Fm0 Do\n", "/XObject << /Fm0 7 0 R >>", vec![form(&line)]);
    assert_removed("Tc before a form", &source, under, "SECRET", "AAAAAAAAAA");

    // Two draws of one form under two states are two copies.
    let tail = "BT /F1 12 Tf 1 0 0 1 20 150 Tm (AAAAAAAAAA SECRET ZZZZZZZZ) Tj ET\n";
    let source = page(
        "/Fm0 Do 5 Tc /Fm0 Do\n",
        "/XObject << /Fm0 7 0 R >>",
        vec![form(tail)],
    );
    let (out, _) = redact(&source, under, true).unwrap();
    let content = PdfDocument::from_bytes(out).unwrap().get_page_content_data(0).unwrap();
    let text = String::from_utf8_lossy(&content).into_owned();
    let draws: std::collections::BTreeSet<&str> =
        text.lines().filter(|line| line.ends_with(" Do")).collect();
    assert_eq!(draws.len(), 2, "one copy serves two text states: {text}");
}

/// A Type 3 font with the glyphs `a` and `b`, whose procedures carry a marker.
fn type3(matrix: &str, font_box: &str, widths: &str, a: &str, b: &str) -> Vec<(u32, Vec<u8>)> {
    let body = |ops: &str, marker: &str| format!("{ops} % {marker}\n").into_bytes();
    vec![
        obj(
            6,
            &format!(
                "<< /Type /Font /Subtype /Type3 {font_box} {matrix} /FirstChar 97 /LastChar 98 \
                 /Widths {widths} /Encoding << /Type /Encoding /Differences [97 /a /b] >> \
                 /CharProcs << /a 7 0 R /b 8 0 R >> /Resources << >> >>"
            ),
        ),
        stream(7, &body(a, "PUBLICGLYPH")),
        stream(8, &body(b, "SECRETGLYPH")),
    ]
}

/// The advance of a Type 3 glyph is its width through the font's matrix.
#[test]
fn a_type3_advance_goes_through_the_font_matrix() {
    let line = "BT /F3 12 Tf 1 0 0 1 20 150 Tm (aaaaaaaaaaaaaabbbbbb) Tj ET\n";
    // 60 units through 0.01 at 12 pt are 7.2 pt: the `b`s span x 120.8 to 164.
    for (case, matrix, font_box, widths, square) in [
        ("0.01", "[0.01 0 0 0.01 0 0]", "[0 0 60 100]", "[60 60]", "60 0 0 0 60 100 d1 0 0 60 100 re f"),
        ("1", "[1 0 0 1 0 0]", "[0 0 1 1]", "[0.6 0.6]", "0.6 0 0 0 0.6 1 d1 0 0 0.6 1 re f"),
        ("flipped", "[0.01 0 0 -0.01 0 0]", "[0 -100 60 0]", "[60 60]", "60 0 0 -100 60 0 d1 0 -100 60 100 re f"),
        ("no font box", "[0.01 0 0 0.01 0 0]", "[0 0 0 0]", "[60 60]", "60 0 0 0 60 100 d1 0 0 60 100 re f"),
    ] {
        let source = page(
            line,
            "",
            type3(&format!("/FontMatrix {matrix}"), &format!("/FontBBox {font_box}"), widths, square, square),
        );
        assert_removed(case, &source, [121.5, 145.0, 165.0, 165.0], "SECRETGLYPH", "PUBLICGLYPH");
    }
}

/// The box of a Type 3 glyph is its own, however tall, and not the em's.
#[test]
fn a_type3_glyph_is_removed_where_its_ink_is() {
    let line = "BT /F3 12 Tf 1 0 0 1 20 50 Tm (b) Tj 1 0 0 1 200 50 Tm (a) Tj ET\n";
    let source = page(
        line,
        "",
        type3(
            "/FontMatrix [0.01 0 0 0.01 0 0]",
            "/FontBBox [0 0 60 1000]",
            "[60 60]",
            "60 0 0 0 60 1000 d1 0 0 60 1000 re f",
            "60 0 0 0 60 1000 d1 0 0 60 1000 re f",
        ),
    );
    // The glyph is 120 pt tall from y 50, and the box is at y 145 to 165.
    assert_removed("tall", &source, [15.0, 145.0, 60.0, 165.0], "SECRETGLYPH", "PUBLICGLYPH");
}

/// A Type 3 font the pass cannot place refuses.
#[test]
fn a_type3_font_that_cannot_be_placed_is_refused() {
    let line = "BT /F3 12 Tf 1 0 0 1 20 150 Tm (ab) Tj ET\n";
    let d1 = "60 0 0 0 60 100 d1 0 0 60 100 re f";
    let good_box = "/FontBBox [0 0 60 100]";
    for (case, matrix, font_box, ops) in [
        ("rotated", "/FontMatrix [0 0.01 -0.01 0 0 0]", good_box, d1),
        ("slanted baseline", "/FontMatrix [0.01 0.01 0 0.01 0 0]", good_box, d1),
        ("no width", "/FontMatrix [0 0 0 0.01 0 0]", good_box, d1),
        ("no matrix", "", good_box, d1),
        ("no numbers", "/FontMatrix [/a /b /c /d /e /f]", good_box, d1),
        ("no box", "/FontMatrix [0.01 0 0 0.01 0 0]", "/FontBBox [0 0 0 0]", "60 0 d0 0 0 60 100 re f"),
    ] {
        let source = page(line, "", type3(matrix, font_box, "[60 60]", ops, ops));
        assert_refused(case, &source, [15.0, 145.0, 60.0, 165.0]);
    }
}

/// A CID font without `/DW` advances a full em for a CID `/W` leaves out.
#[test]
fn a_cid_font_without_a_default_width_advances_a_full_em() {
    let font = vec![
        obj(
            6,
            "<< /Type /Font /Subtype /Type0 /BaseFont /Custom /Encoding /Identity-H \
             /DescendantFonts [7 0 R] >>",
        ),
        obj(
            7,
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Custom \
             /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
             /W [9 [300]] >>",
        ),
    ];
    // Six glyphs of 12 pt, then the glyph 0x5359 at x 92.
    let content = "BT /F3 12 Tf 1 0 0 1 20 150 Tm <0001000100010001000100015359> Tj ET\n";
    let source = page(content, "", font);
    for garbage_collect in [true, false] {
        let (out, report) = redact(&source, [93.0, 145.0, 103.0, 165.0], garbage_collect).unwrap();
        assert_eq!(report.glyphs_removed, 1);
        assert_absent_everywhere(&out, &[0x53, 0x59], garbage_collect);
    }
}

/// The advance of a code no width is stated for is not known, so what a show
/// draws after it may be under the box; what follows a new position, or is
/// far from every box wherever the pen is, can be told.
#[test]
fn text_after_a_glyph_of_unknown_width_is_refused() {
    let font = || {
        vec![obj(
            6,
            "<< /Type /Font /Subtype /TrueType /BaseFont /Custom /FirstChar 65 /LastChar 90 \
             /Widths [600 600 600 600 600 600 600 600 600 600 600 600 600 600 600 600 600 600 600 \
             600 600 600 600 600 600 600] >>",
        )]
    };
    let unplaced = "BT /F3 12 Tf 1 0 0 1 20 150 Tm (AAAAAAAAAA SECRET) Tj ET\n";
    assert_refused("a space", &page(unplaced, "", font()), UNDER_LINE);
    let placed = "BT /F3 12 Tf 1 0 0 1 20 150 Tm (AAAA ) Tj 1 0 0 1 104 150 Tm (SECRET) Tj ET\n";
    assert_removed("placed again", &page(placed, "", font()), UNDER_LINE, "SECRET", "AAAA");
    let far = "BT /F3 12 Tf 1 0 0 1 104 150 Tm (SECRET) Tj 1 0 0 1 20 60 Tm (A FAR LINE) Tj ET\n";
    assert_removed("far", &page(far, "", font()), UNDER_LINE, "SECRET", "A FAR LINE");
    let split = "BT /F3 12 Tf 1 0 0 1 104 150 Tm (SECRETSECRETSECRET FAR) Tj ET\n";
    assert_refused("a survivor", &page(split, "", font()), UNDER_LINE);
}

/// A show that lost a glyph leaves the lines after it where they were, and so
/// does one the pass only passes by: whatever moved the line in the source,
/// every pixel away from the box is the source's.
#[test]
fn lines_after_a_rewritten_show_stay_where_they_were() {
    // The words, and how far under the first baseline the secret stands.
    let shows = [
        ("TJ then Td", "[(The) -250 (secret) -250 (code)] TJ 0 -14 Td [(next) -250 (line)] TJ", 0.0),
        ("TJ then T*", "14 TL [(The) -250 (secret) -250 (code)] TJ T* (next) Tj T* [(line) -90 (s)] TJ", 0.0),
        ("TJ then TD", "[(The) -250 (secret) -250 (code)] TJ 3 -14 TD (next) Tj T* (line) Tj", 0.0),
        ("Tj Tj then Td", "(The s) Tj (ecret ) Tj (code) Tj 0 -14 Td [(next) -250 (line)] TJ", 0.0),
        ("quote", "14 TL (The secret) ' [(co) -80 (de)] TJ (next) ' T* [(line) -90 (three)] TJ", 14.0),
        ("double quote", "14 TL 6 1 (The secret) \" (code and) Tj 2 0 (next line) \" (of it) Tj T* (x) Tj", 14.0),
    ];
    for (case, text, drop) in shows {
        let source = page(&format!("BT /F1 12 Tf 20 150 Td {text} ET\n"), "", vec![]);
        let before = render(&source);
        // Over the secret, and over nothing the page draws.
        for (rect, hit) in [
            ([44.0, 150.0 - drop, 84.0, 160.0 - drop], true),
            ([200.0, 250.0, 240.0, 270.0], false),
        ] {
            let (out, report) = redact(&source, rect, true).unwrap();
            assert_eq!(report.glyphs_removed > 0, hit, "{case}: {report:?}");
            let scale = DPI as f32 / 72.0;
            for (px, py, pixel) in render(&out).enumerate_pixels() {
                let (x, y) = (px as f32 / scale, PAGE - py as f32 / scale);
                // The glyphs the box touches reach at most a glyph out of it.
                if x > rect[0] - 10.0 && x < rect[2] + 10.0 && y > rect[1] - 5.0 && y < rect[3] + 5.0 {
                    continue;
                }
                let was = before.get_pixel(px, py);
                let levels = if hit { 8 } else { 0 };
                assert!(
                    pixel.0.iter().zip(was.0).all(|(a, b)| a.abs_diff(b) <= levels),
                    "{case}, {rect:?}: ({x}, {y}) is {pixel:?}, not {was:?}"
                );
            }
        }
    }
}

/// A standard font without `/Widths` advances an accented letter as Adobe's
/// metrics say: `Adieresis` is as wide as `A`, so the secret stands where it
/// stands after ten `A`s.
#[test]
fn text_after_an_accented_letter_of_a_standard_font_is_placed() {
    let font = vec![obj(
        6,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
    )];
    let letters = "\\304".repeat(10);
    let content = format!("BT /F3 12 Tf 1 0 0 1 20 150 Tm ({letters} SECRET PUBLIC) Tj ET\n");
    assert_removed("accents", &page(&content, "", font), UNDER_LINE, "SECRET", "PUBLIC");
}
