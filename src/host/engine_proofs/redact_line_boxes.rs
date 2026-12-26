//! What a box takes vertically: the glyphs whose ink it meets, by the outlines
//! of the font. A box round one line takes that line alone wherever the ink of
//! its neighbours is out of it, however the page moves from line to line; and a
//! box over a part of a line takes the same glyphs however the producer cuts
//! the line into shows.

use super::redact_path_save::RED;
use super::redact_save::{obj, write_pdf};
use super::redact_type1::{block, font_objects, program};
use super::support::{open_editor_from_bytes, stream_object};
use crate::host::font_embed::standard_text_face;
use crate::PdfDocument;

const SIZE: f32 = 12.0;
const LINES: [&str; 3] = ["TOPgj", "SECRETgj", "LOWgj"];

/// A font as the proof states it: its dictionaries, its own ascent and
/// descent, and the lowest and highest ink of its letters, in ems.
struct Font {
    name: &'static str,
    objects: Vec<(u32, Vec<u8>)>,
    ascent: f32,
    descent: f32,
    ink: (f32, f32),
}

/// `ink` is that of the printable ASCII characters in the font's AFM file.
fn standard(name: &'static str, ascent: f32, descent: f32, ink: (f32, f32)) -> Font {
    let dict = format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /{name} /Encoding /WinAnsiEncoding >>"
    );
    Font { name, objects: vec![obj(5, &dict)], ascent, descent, ink }
}

fn fonts() -> [Font; 4] {
    [
        standard("Helvetica", 0.718, -0.207, (-0.225, 0.775)),
        standard("Times-Roman", 0.683, -0.217, (-0.218, 0.782)),
        embedded(),
        type1(),
    ]
}

/// A Type 1 program whose glyphs are rectangles where the letters of the
/// bundled face of Helvetica ink.
fn type1() -> Font {
    let source = standard_text_face("Helvetica").unwrap();
    let face = ttf_parser::Face::parse(&source, 0).unwrap();
    let em = f32::from(face.units_per_em());
    let units = |v: i16| f32::from(v) * 1000.0 / em;
    let names: Vec<(char, String)> = ('A'..='Z')
        .chain('a'..='z')
        .map(|c| (c, c.to_string()))
        .chain([(' ', "space".to_string()), ('\u{C5}', "Aring".to_string())])
        .collect();
    let mut ink = (0.0f32, 0.0f32);
    let mut widths = Vec::new();
    let mut glyphs = Vec::new();
    for (c, name) in &names {
        let glyph = face.glyph_index(*c).unwrap();
        let width = units(face.glyph_hor_advance(glyph).unwrap() as i16).round() as i32;
        let bounds = face.glyph_bounding_box(glyph).map_or([0; 4], |b| {
            [units(b.x_min), units(b.y_min), units(b.x_max), units(b.y_max)].map(|v| v.round() as i32)
        });
        if c.is_ascii() {
            ink = (ink.0.min(bounds[1] as f32 / 1000.0), ink.1.max(bounds[3] as f32 / 1000.0));
        }
        widths.push((*c as u8, width));
        glyphs.push((name.as_str(), block(width, bounds)));
    }
    let objects = font_objects(&program(&[], &[], &glyphs), "/Encoding /WinAnsiEncoding", &widths);
    Font { name: "Type 1", objects, ascent: 0.7, descent: -0.2, ink }
}

/// The bundled face of Helvetica, embedded with its own metrics.
fn embedded() -> Font {
    let program = standard_text_face("Helvetica").unwrap();
    let face = ttf_parser::Face::parse(&program, 0).unwrap();
    let em = f32::from(face.units_per_em());
    let units = |v: i16| f32::from(v) * 1000.0 / em;
    let widths: Vec<String> = (32u8..=255)
        .map(|code| {
            let advance = face.glyph_index(char::from(code)).and_then(|g| face.glyph_hor_advance(g));
            format!("{:.0}", f32::from(advance.unwrap_or(0)) * 1000.0 / em)
        })
        .collect();
    let (ascent, descent) = (units(face.ascender()), units(face.descender()));
    let bounds = face.global_bounding_box();
    let ink = ('A'..='Z').chain('a'..='z').fold((0.0f32, 0.0f32), |(low, high), c| {
        let ink = face.glyph_bounding_box(face.glyph_index(c).unwrap()).unwrap();
        (low.min(f32::from(ink.y_min) / em), high.max(f32::from(ink.y_max) / em))
    });
    let objects = vec![
        obj(
            5,
            &format!(
                "<< /Type /Font /Subtype /TrueType /BaseFont /ABCDEF+Embedded /FirstChar 32 \
                 /LastChar 255 /Widths [{}] /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>",
                widths.join(" ")
            ),
        ),
        obj(
            6,
            &format!(
                "<< /Type /FontDescriptor /FontName /ABCDEF+Embedded /Flags 32 /ItalicAngle 0 \
                 /Ascent {ascent:.0} /Descent {descent:.0} /CapHeight 716 /StemV 80 \
                 /FontBBox [{:.0} {:.0} {:.0} {:.0}] /FontFile2 7 0 R >>",
                units(bounds.x_min),
                units(bounds.y_min),
                units(bounds.x_max),
                units(bounds.y_max)
            ),
        ),
        (7, stream_object(7, &format!("/Length1 {}", program.len()), &program)),
    ];
    Font { name: "embedded", objects, ascent: ascent / 1000.0, descent: descent / 1000.0, ink }
}

/// Three lines from baseline 180, `leading` ems apart, moved as `how` says.
fn three_lines(font: &Font, leading: f32, how: &str) -> Vec<u8> {
    let step = leading * SIZE;
    let [top, middle, low] = LINES;
    let text = match how {
        "Td" => format!("20 180 Td ({top}) Tj 0 -{step} Td ({middle}) Tj 0 -{step} Td ({low}) Tj"),
        "T*" => format!("{step} TL 20 180 Td ({top}) Tj T* ({middle}) Tj T* ({low}) Tj"),
        _ => format!(
            "1 0 0 1 20 180 Tm ({top}) Tj 1 0 0 1 20 {} Tm ({middle}) Tj 1 0 0 1 20 {} Tm ({low}) Tj",
            180.0 - step,
            180.0 - 2.0 * step
        ),
    };
    page(font, &format!("BT /F1 {SIZE} Tf {text} ET\n"))
}

fn page(font: &Font, content: &str) -> Vec<u8> {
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

fn redact(source: &[u8], rect: [f32; 4]) -> (PdfDocument, usize) {
    let mut editor = open_editor_from_bytes(source, "redact_line_boxes");
    editor.add_redaction(0, rect, Some(RED)).unwrap();
    let report = editor.apply_redactions_destructive(Default::default()).unwrap();
    (PdfDocument::from_bytes(editor.save_to_bytes().unwrap()).unwrap(), report.glyphs_removed)
}

/// How many glyphs of each line are left when a box from `low` to `high`,
/// measured from the middle baseline, is redacted.
fn left_of_each_line(source: &[u8], leading: f32, low: f32, high: f32) -> [usize; 3] {
    let baseline = 180.0 - leading * SIZE;
    let (doc, _) = redact(source, [15.0, baseline + low, 150.0, baseline + high]);
    let chars = doc.extract_chars(0).unwrap();
    [0.0, 1.0, 2.0].map(|line| {
        let y = 180.0 - line * leading * SIZE;
        chars.iter().filter(|c| (c.origin_y - y).abs() < 0.5).count()
    })
}

/// The pass widens a box by half a point of its own.
const PAD: f32 = 0.5;

/// No Dart battery sees it: the leading and the way a producer moves from line to
/// line are the content stream's, which the package's builder does not choose.
#[test]
fn a_box_round_one_line_takes_that_line_alone() {
    let all = LINES.map(str::len);
    let mut wrong = 0;
    for font in &fonts() {
        println!("{}: ascent {}, descent {}, ink {:?}", font.name, font.ascent, font.descent, font.ink);
        for room in [0.0, 0.5] {
            let (low, high) = (font.descent * SIZE - room, font.ascent * SIZE + room);
            for hundredths in [100, 105, 110, 115, 120, 125, 130, 140, 150] {
                let leading = hundredths as f32 / 100.0;
                let left = ["Td", "T*", "Tm"]
                    .map(|how| left_of_each_line(&three_lines(font, leading, how), leading, low, high));
                let step = leading * SIZE;
                let apart = font.ink.1 * SIZE - step < low - PAD && step + font.ink.0 * SIZE > high + PAD;
                println!("  room {room} leading {leading:.2} apart {apart}: Td T* Tm leave {left:?}");
                assert!(left.iter().all(|l| l[1] == 0), "the middle line stays");
                assert!(left[0] == left[1] && left[1] == left[2], "the moves differ");
                assert!(apart || leading < 1.25, "the ink of two lines 1.25 em apart meets");
                wrong += usize::from(apart && left[0] != [all[0], 0, all[2]]);
            }
        }
    }
    assert_eq!(wrong, 0, "cases that take a glyph of a line whose ink is out of the box");
}

/// The rectangle of a line from the ink the extractor records on its spans,
/// as a search hit has it, takes that line alone at every ordinary leading.
#[test]
fn the_ink_of_a_span_is_a_box_that_takes_the_span_alone() {
    let all = LINES.map(str::len);
    for font in &fonts() {
        for leading in [1.1, 1.15, 1.2, 1.5] {
            let source = three_lines(font, leading, "Td");
            let spans = PdfDocument::from_bytes(source.clone()).unwrap().extract_spans(0).unwrap();
            let hit = spans.iter().find(|span| span.text.contains("SECRET")).unwrap();
            let ink = hit.ink.unwrap().extent();
            assert!(ink.top < 0.8 && ink.bottom > -0.3, "{}: {ink:?}", font.name);
            let (low, high) = (ink.bottom * hit.font_size, ink.top * hit.font_size);
            let left = left_of_each_line(&source, leading, low, high);
            assert_eq!(left, [all[0], 0, all[2]], "{}, leading {leading}, {ink:?}", font.name);
        }
    }
}

/// One line, cut into shows in every way a producer cuts it.
fn cuts(font: &Font) -> Vec<(&'static str, Vec<u8>)> {
    let line = "Shmoe jumps over them";
    let start = format!("BT /F1 {SIZE} Tf 1 0 0 1 20 180 Tm");
    let words = line.split_inclusive(' ').map(|word| format!("({word}) Tj")).collect::<Vec<_>>();
    let glyphs = line.chars().map(|c| format!("({c}) Tj")).collect::<Vec<_>>();
    let kerned = line.chars().map(|c| format!("({c})")).collect::<Vec<_>>();
    let objects = line
        .chars()
        .enumerate()
        .map(|(at, c)| format!("q BT /F1 {SIZE} Tf 1 0 0 1 {} 180 Tm ({c}) Tj ET Q", 20 + 7 * at))
        .collect::<Vec<_>>();
    [
        ("one Tj", format!("{start} ({line}) Tj ET\n")),
        ("a kerned TJ", format!("{start} [{}] TJ ET\n", kerned.join(" -12.5 "))),
        ("a Tj a word", format!("{start} {} ET\n", words.join(" "))),
        ("a Tj a glyph", format!("{start} {} ET\n", glyphs.join(" "))),
        ("a text object a glyph", format!("{}\n", objects.join("\n"))),
    ]
    .map(|(name, content)| (name, page(font, &content)))
    .to_vec()
}

/// Which glyphs a box takes does not depend on the cut: one over the top third
/// of a line takes the `m` with the `h`, one over its descenders the `h` with
/// the `j`, and one over the white space above it nothing, in every cut.
#[test]
fn how_a_line_is_cut_into_shows_changes_nothing() {
    for font in &fonts() {
        for (what, low, high, taken) in
            [("the top third", 7.5, 12.0, 21), ("the descenders", -2.2, -1.0, 21), ("white space", 10.2, 13.0, 0)]
        {
            for (cut, source) in cuts(font) {
                let (_, removed) = redact(&source, [15.0, 180.0 + low, 290.0, 180.0 + high]);
                assert_eq!(removed, taken, "{}, {cut}: {what}", font.name);
            }
        }
    }
}

/// Ink no stated metric covers is under a box over it: the accent of a capital
/// goes with its letter though it stands above the ascent and the letters.
#[test]
fn ink_above_the_stated_ascent_is_found() {
    for font in &fonts() {
        // 0xC5 is Aring in WinAnsiEncoding; the box starts above every letter.
        let source = page(font, &format!("BT /F1 {SIZE} Tf 1 0 0 1 20 180 Tm (H\\305H) Tj ET\n"));
        let (_, removed) = redact(&source, [15.0, 180.0 + 10.1, 60.0, 180.0 + 12.0]);
        assert_eq!(removed, 1, "{}", font.name);
    }
}
