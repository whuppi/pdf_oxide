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
