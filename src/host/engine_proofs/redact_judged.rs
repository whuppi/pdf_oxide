//! What the redaction pass may take as known, and what it must not guess: the
//! width a font states, the resources a stream reads, the ink of a glyph and
//! the picture a pattern or a shading paints. What it cannot tell is refused,
//! never kept. Then the reads and edits of a session between the redaction and
//! its save.

use super::redact_leftovers::{data, pages, IMAGE, TEXT};
use super::redact_path_save::{assert_absent_everywhere, save, RED};
use super::redact_save::{obj, stream};
use super::support::{contains, open_editor_from_bytes};
use crate::editor::DocumentEditor;
use crate::error::{Error, Result};
use crate::object::{Object, ObjectRef};
use crate::PdfDocument;

fn redact(source: &[u8], rect: [f32; 4]) -> Result<Vec<u8>> {
    let mut editor = open_editor_from_bytes(source, "redact_judged");
    editor.add_redaction(0, rect, Some(RED))?;
    editor.apply_redactions_destructive(Default::default())?;
    Ok(save(&mut editor, true))
}

fn assert_refused(case: &str, source: &[u8], rect: [f32; 4]) {
    match redact(source, rect) {
        Err(Error::Unsupported(why)) => assert!(why.contains("page 0"), "{case}: {why}"),
        Err(other) => panic!("{case}: {other}"),
        Ok(_) => panic!("{case}: redacted without a word"),
    }
}

/// One line of `A`, thirty spaces the font lists no width for, and a word.
fn spaced(font: &str) -> Vec<u8> {
    let content = format!("BT /F9 12 Tf 1 0 0 1 20 150 Tm (A{}QXZ) Tj ET\n{TEXT}", " ".repeat(30));
    let widths = ["700"; 26].join(" ");
    let keys = format!(
        "/Resources << /Font << /F1 5 0 R /F9 << /Type /Font /Subtype /TrueType \
         /Encoding /WinAnsiEncoding {font} >> >> >>"
    );
    let keys = keys.replace("@", &format!("/FirstChar 65 /LastChar 90 /Widths [{widths}]"));
    pages("", "", &[(&keys, &content.replacen("1 0 0 1 20 150 Tm (QXZ)", "1 0 0 1 20 250 Tm (KEPT)", 1))], vec![])
}

/// A code outside `/Widths` has the width the font states for one it leaves
/// out, and without that none is known: never the width of a standard face the
/// font is named like. The word after thirty such codes is judged where a reader
/// draws it, or the page is refused.
#[test]
fn a_code_outside_widths_is_not_as_wide_as_a_standard_face() {
    // 20 + 12 * (0.7 + 30 * 0.5): the space of Helvetica puts it 80 points left.
    let word = [207.0, 145.0, 240.0, 165.0];
    for name in ["Helvetica", "ABCDEF+Helvetica", "Arial", "ArialMT", "TimesNewRoman", "CourierNew"] {
        let stated = format!("/BaseFont /{name} @ /FontDescriptor << /Type /FontDescriptor /MissingWidth 500 >>");
        let out = redact(&spaced(&stated), word).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(!contains(&out, b"QXZ"), "{name}: the word after the spaces is left");
        assert_refused(name, &spaced(&format!("/BaseFont /{name} @")), word);
        // With no widths at all only a true standard font has any.
        let bare = spaced(&format!("/BaseFont /{name}"));
        if name == "Helvetica" {
            redact(&bare, word).unwrap();
        } else {
            assert_refused(name, &bare, word);
        }
    }
}

const BOX: [f32; 4] = [15.0, 135.0, 130.0, 170.0];

/// A glyph that states no box of its own (`d0`) is as large as what it draws,
/// whatever the font's box says. One that draws what cannot be measured is
/// refused near the box.
#[test]
fn a_glyph_that_states_no_box_is_measured() {
    let font = |glyph: &str| {
        pages(
            "",
            "",
            &[(
                "/Resources << /Font << /F1 5 0 R /T3 7 0 R >> >>",
                &format!("BT /T3 12 Tf 1 0 0 1 60 120 Tm (a) Tj ET\n{TEXT}"),
            )],
            vec![
                obj(
                    7,
                    "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.001 0 0 0.001 0 0] /FirstChar 97 \
                     /LastChar 97 /Widths [1000] /Encoding << /Differences [97 /a] >> /CharProcs << /a 8 0 R >> /Resources << >> >>",
                ),
                stream(8, glyph.as_bytes()),
            ],
        )
    };
    // The glyph stands at y 120 and its ink reaches 36 points up, into the box.
    for glyph in [
        "1000 0 d0 0 0 1000 3000 re f % SECRETGLYPH",
        "1000 0 d0 q 1 0 0 3 0 0 cm 0 0 m 500 1000 l 1000 0 l f Q % SECRETGLYPH",
        "1000 0 d0 q 1000 0 0 3000 0 0 cm BI /W 1 /H 1 /IM true /D [1 0] ID \\x00 EI Q % SECRETGLYPH",
    ] {
        let out = redact(&font(glyph), BOX).unwrap_or_else(|e| panic!("{glyph}: {e}"));
        assert_absent_everywhere(&out, b"SECRETGLYPH", true);
    }
    assert_refused("a form in a glyph", &font("1000 0 d0 /X0 Do"), BOX);
}

/// Letters that are stroked reach half a line's width past their outline, and a
/// line with square ends reaches past its last point.
#[test]
fn a_stroke_is_judged_with_its_width_and_its_ends() {
    // The letters stand on y 118 and end at 126.6; twenty points of line reach 136.6.
    let letters = "20 w 1 Tr BT /F1 12 Tf 1 0 0 1 20 118 Tm (QXZ) Tj ET 0 Tr 1 w\n\
                   BT /F1 12 Tf 1 0 0 1 20 60 Tm (PUBLIC) Tj ET\n";
    let source = pages("", "", &[("/Resources << /Font << /F1 5 0 R >> >>", letters)], vec![]);
    let out = redact(&source, BOX).unwrap();
    assert!(!contains(&out, b"QXZ"), "a stroked letter that reaches the box is left");
    // A diagonal line of width 20 with projecting ends reaches 14.1 up from 122.
    let line = format!("20 w 2 J 41.25 101.5 m 61.75 122 l S 0 J\n{TEXT}");
    let source = pages("", "", &[("/Resources << /Font << /F1 5 0 R >> >>", &line)], vec![]);
    let out = redact(&source, BOX).unwrap();
    assert!(!contains(&out, b"61.75 122 l"), "the line whose end reaches the box is left whole");
}

const MARKED: &str = "/Span << /MCID 0 >> BDC BT /F1 12 Tf 1 0 0 1 20 150 Tm (QXZ) Tj ET EMC\n\
    BT /F1 12 Tf 1 0 0 1 20 60 Tm (PUBLIC) Tj ET\n";

fn tagged(content: &str, keys: &str, element: &str, root: &str, extra: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    let mut objects = vec![
        obj(7, &format!("<< /Type /StructTreeRoot /K 8 0 R {root} >>")),
        obj(8, &format!("<< /Type /StructElem /S /P /P 7 0 R {element} >>")),
    ];
    objects.extend(extra);
    let keys = format!("/Resources << /Font << /F1 5 0 R >> /XObject << /Fm0 9 0 R /Im0 10 0 R >> >> {keys}");
    pages("/StructTreeRoot 7 0 R", "", &[(&keys, content)], objects)
}
