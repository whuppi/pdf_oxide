//! Text in an embedded Type 1 program: a glyph is where the program draws it,
//! the hook of an `f` past its width included, and a page whose program cannot
//! be read, or whose glyph never finishes, is refused and left as it was.

use super::redact_path_save::{save, RED};
use super::redact_save::{obj, write_pdf};
use super::support::{open_editor_from_bytes, stream_object};
use crate::PdfDocument;

/// Bytes encrypted as Type 1 does it (Adobe Type 1 Font Format, chapter 7),
/// after four bytes that a reader drops.
fn encrypted(plain: &[u8], seed: u16) -> Vec<u8> {
    let mut key = seed;
    [0u8; 4]
        .iter()
        .chain(plain)
        .map(|byte| {
            let cipher = byte ^ (key >> 8) as u8;
            key = u16::from(cipher).wrapping_add(key).wrapping_mul(52845).wrapping_add(22719);
            cipher
        })
        .collect()
}

/// A number and operators of a charstring.
pub(super) enum Op {
    Num(i32),
    Do(u8),
}
use Op::{Do, Num};

const HLINETO: u8 = 6;
const VLINETO: u8 = 7;
const CLOSEPATH: u8 = 9;
const CALLSUBR: u8 = 10;
const RETURN: u8 = 11;
const HSBW: u8 = 13;
const ENDCHAR: u8 = 14;
const RMOVETO: u8 = 21;

pub(super) fn charstring(ops: &[Op]) -> Vec<u8> {
    let mut out = Vec::new();
    for op in ops {
        match op {
            Num(n) if (-107..=107).contains(n) => out.push((n + 139) as u8),
            Num(n) => {
                out.push(255);
                out.extend(n.to_be_bytes());
            },
            Do(code) => out.push(*code),
        }
    }
    out
}

/// A glyph `width` wide that inks the rectangle `[left, bottom, right, top]`.
pub(super) fn block(width: i32, [left, bottom, right, top]: [i32; 4]) -> Vec<u8> {
    charstring(&[
        Num(0),
        Num(width),
        Do(HSBW),
        Num(left),
        Num(bottom),
        Do(RMOVETO),
        Num(right - left),
        Do(HLINETO),
        Num(top - bottom),
        Do(VLINETO),
        Num(left - right),
        Do(HLINETO),
        Do(CLOSEPATH),
        Do(ENDCHAR),
    ])
}

/// A program of `glyphs`, whose own encoding is `encoding`.
pub(super) fn program(encoding: &[(u8, &str)], subrs: &[Vec<u8>], glyphs: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut out = b"%!PS-AdobeFont-1.0: Proof\n11 dict begin\n/FontName /Proof def\n/PaintType 0 def\n\
        /FontType 1 def\n/FontMatrix [0.001 0 0 0.001 0 0] readonly def\n/Encoding 256 array\n\
        0 1 255 {1 index exch /.notdef put} for\n"
        .to_vec();
    for (code, name) in encoding {
        out.extend(format!("dup {code} /{name} put\n").as_bytes());
    }
    out.extend(b"readonly def\n/FontBBox {-200 -300 1200 1000} readonly def\ncurrentdict end\ncurrentfile eexec\n");
    let mut private = b"dup /Private 8 dict dup begin\n/RD {string currentfile exch readstring pop} def\n\
        /ND {def} def\n/NP {put} def\n/lenIV 4 def\n"
        .to_vec();
    let mut binary = |head: String, data: &[u8], tail: &str| {
        let data = encrypted(data, 4330);
        private.extend(format!("{head} {} RD ", data.len()).as_bytes());
        private.extend(data);
        private.extend(tail.as_bytes());
    };
    if !subrs.is_empty() {
        // The array's head goes with the first entry, since both are one text.
        for (at, subr) in subrs.iter().enumerate() {
            let head = if at == 0 { format!("/Subrs {} array\n", subrs.len()) } else { String::new() };
            binary(format!("{head}dup {at}"), subr, " NP\n");
        }
    }
    for (at, (name, glyph)) in glyphs.iter().enumerate() {
        let head = match at {
            0 if subrs.is_empty() => format!("2 index /CharStrings {} dict dup begin\n", glyphs.len()),
            0 => format!("ND\n2 index /CharStrings {} dict dup begin\n", glyphs.len()),
            _ => String::new(),
        };
        binary(format!("{head}/{name}"), glyph, " ND\n");
    }
    private.extend(b"end\nend\nreadonly put\nnoaccess put\ndup /FontName get exch definefont pop\nmark currentfile closefile\n");
    out.extend(encrypted(&private, 55665));
    out.extend("0".repeat(64).as_bytes());
    out.extend(b"\ncleartomark\n");
    out
}

/// The font objects of an embedded `program`: the font is object 5.
pub(super) fn font_objects(program: &[u8], encoding: &str, widths: &[(u8, i32)]) -> Vec<(u32, Vec<u8>)> {
    let list: Vec<String> = (0u8..=255)
        .map(|code| widths.iter().find(|w| w.0 == code).map_or(0, |w| w.1).to_string())
        .collect();
    vec![
        obj(
            5,
            &format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /ABCDEF+Proof /FirstChar 0 /LastChar 255 \
                 /Widths [{}] {encoding} /FontDescriptor 6 0 R >>",
                list.join(" ")
            ),
        ),
        obj(
            6,
            "<< /Type /FontDescriptor /FontName /ABCDEF+Proof /Flags 32 /ItalicAngle 0 /Ascent 700 \
             /Descent -200 /CapHeight 700 /StemV 80 /FontBBox [-200 -300 1200 1000] /FontFile 7 0 R >>",
        ),
        (7, stream_object(7, &format!("/Length1 {}", program.len()), program)),
    ]
}

const SIZE: f32 = 40.0;

/// `text` at x 100, y 150, 40 units large.
fn page(font: Vec<(u32, Vec<u8>)>, text: &str) -> Vec<u8> {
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
    objects.extend(font);
    write_pdf(&objects)
}

fn removed(source: &[u8], page: usize, rect: [f32; 4]) -> crate::error::Result<usize> {
    let mut editor = open_editor_from_bytes(source, "redact_type1");
    editor.add_redaction(page, rect, Some(RED)).unwrap();
    let report = editor.apply_redactions_destructive(Default::default())?;
    save(&mut editor, true);
    Ok(report.glyphs_removed)
}

/// The paper's own letters: a box over the tip of an italic `f` of CMTI10, or of
/// an upright one of CMBX10, takes the letter, and a box past the tip does not.
#[test]
fn a_box_over_the_tip_of_a_letter_of_a_tex_paper_takes_the_letter() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/1008.3918v2.pdf");
    let source = std::fs::read(path).unwrap();
    let doc = PdfDocument::from_bytes(source.clone()).unwrap();
    // The hooks are 0.146 and 0.086 em long (fontTools reads them in the file).
    for (font, hook, want) in [("CMTI10", 0.146, 5), ("CMBX10", 0.086, 1)] {
        let mut tried = 0;
        for page in 0..doc.page_count().unwrap() {
            let glyphs = doc.extract_chars(page).unwrap();
            for f in glyphs.iter().filter(|g| g.char == 'f' && g.font_name.contains(font)) {
                let (end, y, size) = (f.origin_x + f.advance_width, f.origin_y, f.font_size);
                let clear = !glyphs.iter().any(|g| {
                    (g.origin_y - y).abs() < size && g.origin_x > end - 0.1 && g.origin_x < end + 0.4 * size
                });
                if !clear || tried == want {
                    continue;
                }
                tried += 1;
                // The pass widens a box by half a point of its own.
                let tip = [end + 0.7, y + 0.5 * size, end + 0.14 * size, y + 0.68 * size];
                assert_eq!(removed(&source, page, tip).unwrap(), 1, "{font}, page {page}, {tip:?}");
                let past = end + hook * size + 0.7;
                let past = [past, y + 0.3 * size, past + 0.05 * size, y + 0.6 * size];
                assert_eq!(removed(&source, page, past).unwrap(), 0, "{font}, page {page}, {past:?}");
            }
        }
        assert_eq!(tried, want, "{font}");
    }
}

/// An upright letter whose ink passes its width by 0.09 em on the right and
/// 0.08 on the left, reached by the program's own encoding or by a glyph name in
/// `/Differences`, which wins over the glyph the program has at the code.
#[test]
fn an_upright_overhang_counts_by_the_programs_encoding_and_by_name() {
    let glyphs = [
        ("f", block(300, [-80, 0, 390, 700])),
        ("n", block(500, [40, 0, 460, 450])),
    ];
    let program = program(&[(b'f', "f"), (b'A', "n")], &[], &glyphs);
    let widths = [(b'f', 300), (b'A', 300)];
    let named = "/Encoding << /Type /Encoding /Differences [65 /f] >>";
    for (encoding, text) in [("", "f"), (named, "A")] {
        let source = page(font_objects(&program, encoding, &widths), text);
        let end = 100.0 + 0.3 * SIZE;
        for (what, rect, taken) in [
            ("right", [end + 0.8, 160.0, end + 20.0, 170.0], 1),
            ("past it", [end + 0.09 * SIZE + 1.0, 140.0, end + 40.0, 190.0], 0),
            ("left", [80.0, 160.0, 100.0 - 0.8, 170.0], 1),
            ("before it", [60.0, 140.0, 100.0 - 0.08 * SIZE - 1.0, 190.0], 0),
        ] {
            assert_eq!(removed(&source, 0, rect).unwrap(), taken, "{text}: {what}");
        }
    }
}

/// The error of a redaction of `text`, far from every letter, and the proof
/// that nothing changed and that the text is still read.
fn refusal(program: &[u8], text: &str) -> String {
    let source = page(font_objects(program, "", &[(b'f', 300), (b'n', 500)]), text);
    let mut editor = open_editor_from_bytes(&source, "redact_type1");
    editor.add_redaction(0, [10.0, 10.0, 20.0, 20.0], Some(RED)).unwrap();
    let error = editor.apply_redactions_destructive(Default::default()).unwrap_err();
    assert!(matches!(error, crate::Error::Unsupported(_)), "{error:?}");
    let doc = PdfDocument::from_bytes(source).unwrap();
    assert_eq!(doc.extract_text(0).unwrap().trim(), text);
    error.to_string()
}

/// A glyph that calls itself, one of more operands than an interpreter holds,
/// and one that runs a billion operators each end in a refusal.
#[test]
fn a_glyph_that_never_ends_refuses_the_page() {
    let n = ("n", block(500, [40, 0, 460, 450]));
    let glyph = |body: Vec<Op>| {
        let mut ops = vec![Num(0), Num(300), Do(HSBW)];
        ops.extend(body);
        ops.push(Do(ENDCHAR));
        charstring(&ops)
    };
    let itself = vec![charstring(&[Num(0), Do(CALLSUBR), Do(RETURN)])];
    // Subroutine k calls subroutine k + 1 ten times, nine deep.
    let fan: Vec<Vec<u8>> = (0..9)
        .map(|at| {
            let mut ops = Vec::new();
            for _ in 0..10 {
                ops.extend(if at < 8 { vec![Num(at + 1), Do(CALLSUBR)] } else { vec![Num(1), Do(HLINETO)] });
            }
            ops.push(Do(RETURN));
            charstring(&ops)
        })
        .collect();
    for (what, subrs, f) in [
        ("a subroutine that calls itself", itself, glyph(vec![Num(0), Do(CALLSUBR)])),
        ("six hundred operands", vec![], glyph((0..600).map(Num).collect())),
        ("a billion operators", fan, glyph(vec![Num(0), Do(CALLSUBR)])),
    ] {
        let program = program(&[(b'f', "f"), (b'n', "n")], &subrs, &[("f", f), n.clone()]);
        println!("{what}: {}", refusal(&program, "fn"));
        // A page that does not show the glyph has nothing it cannot place.
        let source = page(font_objects(&program, "", &[(b'f', 300), (b'n', 500)]), "n");
        assert_eq!(removed(&source, 0, [105.0, 155.0, 115.0, 160.0]).unwrap(), 1, "{what}");
    }
}

/// What a reader draws for a program that cannot be read is not known, so the
/// page is refused: a cut program, bytes that are no program, and the
/// CID-keyed form of Type 1, which PDF does not take in `/FontFile`.
#[test]
fn a_program_that_cannot_be_read_refuses_the_page() {
    let whole = program(&[(b'f', "f")], &[], &[("f", block(300, [0, 0, 300, 700]))]);
    let clear = whole.windows(5).position(|w| w == b"eexec").unwrap();
    let keyed = b"%!PS-Adobe-3.0 Resource-CIDFont\n/CIDFontName /Proof def\n/CIDFontType 0 def\n(Binary) 4 StartData abcd";
    for (what, program) in [
        ("cut", &whole[..clear]),
        ("no program", &b"these are no glyphs"[..]),
        ("CID-keyed", &keyed[..]),
    ] {
        println!("{what}: {}", refusal(program, "f"));
    }
}

/// A `/FontFile` that points at no object embeds nothing: the font is one a
/// reader draws with a face of its own, and the page is redacted by the em.
#[test]
fn a_program_that_is_not_in_the_file_is_no_program() {
    let mut font = font_objects(b"", "/Encoding /WinAnsiEncoding", &[(b'f', 300)]);
    font.pop();
    assert_eq!(removed(&page(font, "f"), 0, [102.0, 155.0, 108.0, 160.0]).unwrap(), 1);
}

/// A program whose first line is not the one Adobe's format asks for is read
/// all the same, as readers do.
#[test]
fn a_program_with_another_first_line_is_read() {
    let whole = program(&[(b'f', "f")], &[], &[("f", block(300, [0, 0, 390, 700]))]);
    let rest = whole.iter().position(|b| *b == b'\n').unwrap();
    let end = 100.0 + 0.3 * SIZE;
    for first in [&b"%!PS-Adobe-3.0 Resource-Font"[..], b"\n%!PS-AdobeFont-1.0: Proof"] {
        let program = [first, &whole[rest..]].concat();
        let source = page(font_objects(&program, "", &[(b'f', 300)]), "f");
        assert_eq!(removed(&source, 0, [end + 0.8, 160.0, end + 20.0, 170.0]).unwrap(), 1);
    }
}
