//! Ink that passes a glyph's advance: the hook of an italic `f` reaches over the
//! letter after it and the tail of a `j` under the one before, and a box over
//! the overhang alone is a box over the letter.

use super::redact_path_save::{assert_absent_everywhere, save, RED};
use super::redact_save::{obj, write_pdf};
use super::support::{open_editor_from_bytes, stream_object};
use crate::host::font_embed::standard_text_face;

/// An italic font: its objects (the font is object 5), the advance of its `f`
/// and how far that inks past it, and how far its `j` inks left of its origin,
/// in ems.
struct Italic {
    name: &'static str,
    objects: Vec<(u32, Vec<u8>)>,
    advance: f32,
    hook: f32,
    tail: f32,
}

fn italics() -> [Italic; 2] {
    let program = standard_text_face("Times-Italic").unwrap();
    let face = ttf_parser::Face::parse(&program, 0).unwrap();
    let em = f32::from(face.units_per_em());
    let ink = |c: char| face.glyph_bounding_box(face.glyph_index(c).unwrap()).unwrap();
    let advance = f32::from(face.glyph_hor_advance(face.glyph_index('f').unwrap()).unwrap()) / em;
    let widths: Vec<String> = (32u8..127)
        .map(|code| {
            let glyph = face.glyph_index(char::from(code)).unwrap();
            format!("{:.0}", f32::from(face.glyph_hor_advance(glyph).unwrap()) * 1000.0 / em)
        })
        .collect();
    let embedded = vec![
        obj(
            5,
            &format!(
                "<< /Type /Font /Subtype /TrueType /BaseFont /ABCDEF+Slanted /FirstChar 32 \
                 /LastChar 126 /Widths [{}] /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>",
                widths.join(" ")
            ),
        ),
        obj(
            6,
            "<< /Type /FontDescriptor /FontName /ABCDEF+Slanted /Flags 96 /ItalicAngle -16 \
             /Ascent 891 /Descent -216 /CapHeight 650 /StemV 80 /FontBBox [-200 -300 1100 1000] \
             /FontFile2 7 0 R >>",
        ),
        (7, stream_object(7, &format!("/Length1 {}", program.len()), &program)),
    ];
    [
        // N f ; WX 278 ; B -147 -207 424 678 and N j ; B -124 -207 276 654
        Italic {
            name: "Times-Italic",
            objects: vec![obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Times-Italic >>")],
            advance: 0.278,
            hook: 0.424 - 0.278,
            tail: 0.124,
        },
        Italic {
            name: "an embedded italic",
            objects: embedded,
            advance,
            hook: f32::from(ink('f').x_max) / em - advance,
            tail: -f32::from(ink('j').x_min) / em,
        },
    ]
}

const SIZE: f32 = 40.0;

/// `text` at x 100, y 150.
fn page(font: &Italic, text: &str) -> Vec<u8> {
    let content = format!("BT /F1 {SIZE} Tf 1 0 0 1 100 150 Tm ({text}) Tj ET\n");
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R \
             /Resources << /Font << /F1 5 0 R >> >> >>",
        ),
        (4, stream_object(4, "", content.as_bytes())),
    ];
    objects.extend(font.objects.iter().cloned());
    write_pdf(&objects)
}

fn redact(source: &[u8], rect: [f32; 4]) -> (Vec<u8>, usize) {
    let mut editor = open_editor_from_bytes(source, "redact_overhang");
    editor.add_redaction(0, rect, Some(RED)).unwrap();
    let report = editor.apply_redactions_destructive(Default::default()).unwrap();
    (save(&mut editor, true), report.glyphs_removed)
}

/// A box over the hook or the tail takes the letter, and one past it does not.
#[test]
fn a_box_over_the_overhang_of_an_italic_letter_takes_the_letter() {
    for font in &italics() {
        assert!(font.hook * SIZE > 2.0 && font.tail * SIZE > 2.0, "{}", font.name);
        let end = 100.0 + font.advance * SIZE;
        // The pass widens a box by half a point of its own: the first box of each
        // letter starts outside the advance by more than that.
        for (what, letter, rect, taken) in [
            ("the hook", "f", [end + 0.8, 170.0, end + 20.0, 178.0], 1),
            ("past the hook", "f", [end + font.hook * SIZE + 2.0, 140.0, end + 40.0, 180.0], 0),
            ("the tail", "j", [80.0, 142.0, 100.0 - 0.8, 147.0], 1),
            ("before the tail", "j", [60.0, 140.0, 100.0 - font.tail * SIZE - 2.0, 180.0], 0),
        ] {
            let (out, removed) = redact(&page(font, letter), rect);
            assert_eq!(removed, taken, "{}: {what}", font.name);
            if taken == 1 {
                assert_absent_everywhere(&out, format!("({letter})").as_bytes(), true);
            }
        }
    }
}

/// A box over one letter takes the italic neighbour whose ink reaches into it,
/// and no letter whose ink does not.
#[test]
fn a_box_over_a_letter_takes_the_neighbour_that_leans_into_it() {
    for font in &italics() {
        // The `f` leans over the `n` after it; the last `n` stands clear of it.
        let source = page(font, "nfnn");
        let first = 100.0 + 0.5 * SIZE + font.advance * SIZE;
        let rect = [first + 1.0, 145.0, first + 0.5 * SIZE - 2.0, 180.0];
        let (_, removed) = redact(&source, rect);
        assert_eq!(removed, 2, "{}: the n under the box and the f over it", font.name);
    }
}
