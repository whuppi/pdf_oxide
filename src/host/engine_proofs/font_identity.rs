//! A cached font is only ever served for a font with the same content. Its key is
//! the digest of everything the font is built from, each reference followed: the
//! key once missed the descriptor's values and what stands behind a reference,
//! and one document's text was read, placed and drawn with another's font.
//!
//! No Dart battery sees it whole: which font a cache answers with is the engine's
//! own, and a wrong width is a wrong place, not an error.
use super::support::{pdf_from_objects, stream_object};
use crate::document::PdfDocument;
use crate::fonts::global_cache::{clear_global_font_cache, FontDigest};
use crate::host::engine_state::EngineState;
use crate::object::{Object, ObjectRef};
use crate::rendering::{render_page, ImageFormat, RenderOptions};

const FACE: &[u8] = include_bytes!("../../fonts/assets/DejaVuSans.ttf");

/// A face of a few KiB whose glyph of a letter, digit or sign is its code less
/// `shift`: the tables a reader needs to accept it, and a map of its own.
fn small_face(shift: u16) -> Vec<u8> {
    let table = |tag: &[u8]| {
        let count = usize::from(u16::from_be_bytes([FACE[4], FACE[5]]));
        let row = (0..count).map(|i| &FACE[12 + 16 * i..28 + 16 * i]).find(|row| &row[..4] == tag).expect("the table");
        let at = |i: usize| u32::from_be_bytes(row[i..i + 4].try_into().expect("four bytes")) as usize;
        FACE[at(8)..at(8) + at(12)].to_vec()
    };
    let words = |words: &[u16]| words.iter().flat_map(|w| w.to_be_bytes()).collect::<Vec<u8>>();
    // One subtable (3, 1) of format 4: the codes 0x20 to 0x7E, and the end.
    let mut cmap = words(&[0, 1, 3, 1, 0, 12]);
    cmap.extend(words(&[4, 32, 0, 4, 4, 1, 0, 0x7E, 0xFFFF, 0, 0x20, 0xFFFF, 0u16.wrapping_sub(shift), 1, 0, 0]));
    let tables = [(b"cmap", cmap), (b"head", table(b"head")), (b"hhea", table(b"hhea")), (b"hmtx", table(b"hmtx")), (b"maxp", table(b"maxp"))];
    let mut face = [0x0001_0000u32.to_be_bytes().to_vec(), words(&[tables.len() as u16, 64, 2, 16])].concat();
    let mut data = Vec::new();
    for (tag, bytes) in &tables {
        let at = 12 + 16 * tables.len() + data.len();
        face.extend_from_slice(*tag);
        face.extend([0u32, at as u32, bytes.len() as u32].iter().flat_map(|n| n.to_be_bytes()));
        data.extend_from_slice(bytes);
        data.resize(data.len().next_multiple_of(4), 0);
    }
    face.extend(data);
    face
}

type Body = Vec<u8>;

/// A page that shows `shown` in font 5; `fonts` are the objects from 5 on.
fn file(shown: &str, fonts: &[Body]) -> Vec<u8> {
    let mut objects = vec![
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 200] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n".to_vec(),
        stream_object(4, "", format!("BT /F1 24 Tf 40 100 Td {shown} Tj ET").as_bytes()),
    ];
    for (i, body) in fonts.iter().enumerate() {
        objects.push([format!("{} 0 obj\n", i + 5).as_bytes(), body, b"\nendobj\n"].concat());
    }
    pdf_from_objects(&objects)
}

fn plain(body: impl Into<String>) -> Body {
    body.into().into_bytes()
}

fn stream(entries: &str, data: &[u8]) -> Body {
    [format!("<< {entries} /Length {} >>\nstream\n", data.len()).as_bytes(), data, b"\nendstream"].concat()
}

/// The key of font 5.
fn key(fonts: &[Body]) -> Option<FontDigest> {
    let doc = PdfDocument::from_bytes(file("()", fonts)).expect("opens");
    doc.font_identity_digest(&Object::Reference(ObjectRef::new(5, 0)))
}

const CMAP: &[u8] = b"begincmap\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n1 begincidchar\n<0041> 77\nendcidchar\nendcmap\n";

/// A simple font, a composite one and a Type 3 one with every entry that ISO
/// 32000-1 9.6 to 9.8 gives them, the values behind references where they may be.
fn full_fonts() -> [(&'static str, Vec<Body>); 3] {
    let descriptor = "<< /Type /FontDescriptor /FontName /Face /FontFamily (Face) /FontStretch /Normal /FontWeight 400 /Flags 32 /FontBBox [-10 -20 1000 900] /ItalicAngle -12 /Ascent 901 /Descent -207 /Leading 33 /CapHeight 701 /XHeight 502 /StemV 81 /StemH 72 /AvgWidth 503 /MaxWidth 1004 /MissingWidth 255";
    [
        ("simple", vec![
            plain("<< /Type /Font /Subtype /TrueType /BaseFont /Face /Name /F1 /FirstChar 65 /LastChar 67 /Widths 6 0 R /FontDescriptor 7 0 R /Encoding 8 0 R /ToUnicode 9 0 R >>"),
            plain("[600 610.5 620]"),
            plain(format!("{descriptor} /CharSet (/A/B) /FontFile2 10 0 R >>")),
            plain("<< /Type /Encoding /BaseEncoding /WinAnsiEncoding /Differences [65 /x 67 /z] >>"),
            stream("/Kind /ToUnicode", b"1 beginbfchar\n<41> <0078>\nendbfchar"),
            stream("/Length1 4", b"face"),
        ]),
        ("composite", vec![
            plain("<< /Type /Font /Subtype /Type0 /BaseFont /Face /Encoding 6 0 R /DescendantFonts 7 0 R /ToUnicode 14 0 R >>"),
            stream("/Type /CMap /CMapName /Own /WMode 0 /UseCMap /H /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>", CMAP),
            plain("[8 0 R]"),
            plain("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Face /CIDSystemInfo 9 0 R /DW 640 /W 10 0 R /DW2 [880 -1000] /W2 [65 [-900 250 772]] /FontDescriptor 11 0 R /CIDToGIDMap 12 0 R >>"),
            plain("<< /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>"),
            plain("[65 [500 501] 70 72 503]"),
            plain(format!("{descriptor} /Style << /Panose (panose12) >> /Lang /ja /FD << /Kana 15 0 R >> /FontFile2 13 0 R >>")),
            stream("/Kind /Map", b"\x00\x01\x00\x02"),
            stream("/Length1 4", b"face"),
            stream("/Kind /ToUnicode", b"1 beginbfchar\n<0041> <0078>\nendbfchar"),
            plain("<< /Type /FontDescriptor /Flags 5 >>"),
        ]),
        ("Type 3", vec![
            plain("<< /Type /Font /Subtype /Type3 /Name /F1 /FontBBox [0 0 750 750] /FontMatrix [0.001 0 0 0.001 0 0] /Encoding << /Type /Encoding /Differences [97 /square] >> /FirstChar 97 /LastChar 97 /Widths [1000] /ToUnicode 6 0 R >>"),
            stream("/Kind /ToUnicode", b"1 beginbfchar\n<61> <0078>\nendbfchar"),
        ]),
    ]
}

/// The places of the values and names of `body` to change, with a change for
/// each: a number, a name, a string's first byte, a stream's first byte. A
/// reference's numbers are none: the same object at another number is the same.
fn changes(body: &[u8]) -> Vec<Body> {
    let head = body.windows(7).position(|w| w == b"\nstream").unwrap_or(body.len());
    let mut out = Vec::new();
    let mut change = |from: usize, to: usize, new: &[u8]| out.push([&body[..from], new, &body[to..]].concat());
    let is_reference = |at: usize| {
        let mut rest = body[at..].split(|b| *b == b' ');
        rest.next();
        rest.next() == Some(b"0") && rest.next().is_some_and(|r| r.starts_with(b"R"))
    };
    let mut i = 0;
    while i < head {
        let end = |of: &dyn Fn(u8) -> bool| (i + 1..head).find(|&j| !of(body[j])).unwrap_or(head);
        match body[i] {
            b'/' => {
                let to = end(&|b| b.is_ascii_alphanumeric());
                // `/Length` belongs to the file, not to the font.
                if &body[i..to] != b"/Length" {
                    change(to, to, b"x");
                } else {
                    i = body[to..head].iter().position(|b| *b == b'>').map_or(head, |n| to + n);
                    continue;
                }
                i = to;
            },
            b'(' => {
                change(i + 1, i + 2, b"~");
                i = end(&|b| b != b')');
            },
            b'0'..=b'9' | b'-' => {
                let to = end(&|b| b.is_ascii_digit() || b == b'.');
                if is_reference(i) {
                    i = to + 4;
                } else {
                    change(to - 1, to, if body[to - 1] == b'7' { b"8" } else { b"7" });
                    i = to;
                }
            },
            _ => i += 1,
        }
    }
    if head < body.len() {
        change(head + 8, head + 9, b"#");
    }
    out
}

/// The wall: whatever of a font changes, its key changes. A value the loader
/// begins to read is in the key already, since the key leaves nothing out but
/// the entries of `FONT_UNREAD`, which the loader does not name.
#[test]
fn every_value_of_a_font_is_in_its_key() {
    let _lane = EngineState::new();
    for (kind, fonts) in full_fonts() {
        let whole = key(&fonts).expect("a key");
        assert_eq!(key(&fonts), Some(whole), "{kind}: the same font");
        let mut tried = 0;
        for (i, body) in fonts.iter().enumerate() {
            for changed in changes(body) {
                let mut other = fonts.clone();
                other[i] = changed;
                assert_ne!(key(&other), Some(whole), "{kind}, object {}: {:?}", i + 5, String::from_utf8_lossy(&other[i]));
                tried += 1;
            }
        }
        assert!(tried > 20, "{kind}: {tried} changes");
    }
    let loader = include_str!("../../fonts/font_dict.rs");
    for entry in PdfDocument::FONT_UNREAD {
        assert!(!loader.contains(&format!("\"{entry}\"")), "the loader reads /{entry}, which the key leaves out");
    }
}

/// What is left out of the key: the drawings of a Type 3 font, which may be most
/// of a document, are not read for it.
#[test]
fn the_drawings_of_a_font_are_not_read_for_its_key() {
    let _lane = EngineState::new();
    let font = |draws: &[u8]| {
        vec![plain("<< /Type /Font /Subtype /Type3 /FontMatrix [1 0 0 1 0 0] /CharProcs << /a 6 0 R >> /Resources << /XObject << /X 6 0 R >> >> >>"), stream("", draws)]
    };
    assert_eq!(key(&font(b"0 0 m")).expect("a key"), key(&font(b"1 1 m")).expect("a key"));
}

/// The same font at other object numbers is the same font; a cycle ends.
#[test]
fn a_font_is_known_by_its_content_not_its_numbers() {
    let _lane = EngineState::new();
    let at = |widths: u32, objects: [&str; 2]| {
        key(&[plain(format!("<< /Type /Font /Subtype /Type1 /BaseFont /Face /Widths {widths} 0 R >>")), plain(objects[0]), plain(objects[1])]).expect("a key")
    };
    assert_eq!(at(6, ["[500]", "[900]"]), at(7, ["[900]", "[500]"]));
    assert_ne!(at(6, ["[500]", "[900]"]), at(7, ["[500]", "[900]"]));
    // Which object a repeat names is part of the font.
    let listed = |last: u32| {
        key(&[plain(format!("<< /Type /Font /Subtype /Type1 /All [6 0 R 7 0 R {last} 0 R] >>")), plain("[500]"), plain("[900]")]).expect("a key")
    };
    assert_ne!(listed(6), listed(7));
    let looped = [plain("<< /Type /Font /Subtype /Type1 /FontDescriptor 6 0 R >>"), plain("<< /Type /FontDescriptor /Own 6 0 R /Font 5 0 R >>")];
    assert!(key(&looped).is_some(), "a font that leads back to itself");
}

/// A font with a part that cannot be read, or one too deep or too wide to be
/// followed, has no key: it is built each time and never taken for another.
#[test]
fn a_font_that_cannot_be_read_whole_has_no_key() {
    let _lane = EngineState::new();
    let font = |descriptor: &str| [plain("<< /Type /Font /Subtype /Type1 /BaseFont /Face /FontDescriptor 6 0 R >>"), plain(descriptor)];
    assert!(key(&font("<< /Flags 32 >>")).is_some());
    assert!(key(&font("<< /Flags [32")).is_none(), "a descriptor that does not parse");
    assert!(key(&font("<< /Flags 32 /FontFile2 5000 0 R >>")).is_some(), "an object that is not there is null");

    let chain = |links: u32| {
        let mut fonts = vec![plain("<< /Type /Font /Subtype /Type1 /Next 6 0 R >>")];
        fonts.extend((0..links).map(|i| plain(format!("<< /Next {} 0 R >>", i + 7))));
        fonts.push(plain("<< >>"));
        key(&fonts)
    };
    assert!(chain(4).is_some());
    assert!(chain(200).is_none(), "a chain without an end in sight");
    let wide = |count: u32| {
        let mut fonts = vec![plain(format!("<< /Type /Font /Subtype /Type1 /All [{}] >>", (0..count).map(|i| format!("{} 0 R ", i + 6)).collect::<String>()))];
        fonts.extend((0..count).map(|i| plain(format!("{i}"))));
        key(&fonts)
    };
    assert!(wide(100).is_some());
    assert!(wide(300).is_none(), "a font that leads into the rest of the document");
}

/// A program that many fonts share is read once for their keys, however many
/// objects name it, and a key costs one read of what it covers.
#[test]
fn a_program_is_read_once_for_the_keys_of_a_document() {
    use std::io::{Read, Seek, SeekFrom};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    struct Counted(std::io::Cursor<Vec<u8>>, Arc<AtomicUsize>);
    impl Read for Counted {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1.fetch_add(n, Ordering::Relaxed);
            Ok(n)
        }
    }
    impl Seek for Counted {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            self.0.seek(to)
        }
    }
    let _lane = EngineState::new();
    let count = 20;
    let mut fonts: Vec<Body> = Vec::new();
    for i in 0..count {
        fonts.push(plain(format!("<< /Type /Font /Subtype /TrueType /BaseFont /Face{i} /FontDescriptor {} 0 R >>", 6 + 2 * i)));
        fonts.push(plain(format!("<< /Type /FontDescriptor /Flags 32 /FontFile2 {} 0 R >>", 5 + 2 * count)));
    }
    fonts.push(stream(&format!("/Length1 {}", FACE.len()), FACE));
    let read = Arc::new(AtomicUsize::new(0));
    let doc = PdfDocument::from_external_reader(Box::new(Counted(std::io::Cursor::new(file("()", &fonts)), Arc::clone(&read)))).expect("opens");
    let before = read.load(Ordering::Relaxed);
    let keys: std::collections::HashSet<_> = (0..count)
        .map(|i| doc.font_identity_digest(&Object::Reference(ObjectRef::new(5 + 2 * i, 0))).expect("a key").0)
        .collect();
    assert_eq!(keys.len(), count as usize);
    let asked = read.load(Ordering::Relaxed) - before;
    assert!(asked < 3 * FACE.len(), "{asked} bytes read for a program of {}", FACE.len());
}

/// What a page shows: its text with the place and weight of each run, and its
/// picture.
fn seen(pdf: &[u8]) -> (String, Vec<u8>) {
    let open = || PdfDocument::from_bytes(pdf.to_vec()).expect("opens");
    let spans = open().extract_spans(0).expect("reads");
    let runs: Vec<String> = spans.iter().map(|s| format!("{:?} {:?} {:?}", s.text, s.bbox, s.font_weight)).collect();
    let mut options = RenderOptions::with_dpi(36);
    options.format = ImageFormat::RawRgba8;
    (runs.join("\n"), render_page(&open(), 0, &options).expect("draws").data)
}

/// Pairs of files that differ in one value of their font. The second shows the
/// same whether or not the first was open before it.
#[test]
fn one_documents_font_is_never_taken_for_anothers() {
    let _lane = EngineState::new();
    let descriptor = |entries: &str| format!("<< /Type /FontDescriptor /FontName /Face /FontBBox [0 0 1000 1000] /ItalicAngle 0 {entries} >>");
    let simple = |entries: &str, more: Vec<Body>| {
        let mut fonts = vec![plain(format!("<< /Type /Font /Subtype /Type1 /BaseFont /Face {entries} >>"))];
        fonts.extend(more);
        file("(AaAb)", &fonts)
    };
    let described = |entries: &str| simple("/FontDescriptor 6 0 R", vec![plain(descriptor(entries))]);
    let composite = |encoding: &str, descendants: &str, cid: &str, more: Vec<Body>| {
        let mut fonts = vec![
            plain(format!("<< /Type /Font /Subtype /Type0 /BaseFont /Face /Encoding {encoding} /DescendantFonts {descendants} >>")),
            plain(format!("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Face /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> {cid} >>")),
        ];
        fonts.extend(more);
        file("<00410041>", &fonts)
    };
    let program = |shift: u16| {
        let face = small_face(shift);
        stream(&format!("/Length1 {}", face.len()), &face)
    };
    let with_program = descriptor("/Flags 4 /Ascent 900 /Descent -200 /StemV 80 /FontFile2 8 0 R");
    let pairs = [
        ("weight", described("/Flags 32 /FontWeight 700"), described("/Flags 32 /FontWeight 400")),
        ("stem", described("/Flags 32 /StemV 200"), described("/Flags 32 /StemV 80")),
        ("widths by reference", simple("/FirstChar 65 /LastChar 65 /Widths 6 0 R", vec![plain("[200]")]), simple("/FirstChar 65 /LastChar 65 /Widths 6 0 R", vec![plain("[900]")])),
        ("a composite font's widths by reference", composite("/Identity-H", "[6 0 R]", "/W 7 0 R", vec![plain("[65 [200]]")]), composite("/Identity-H", "[6 0 R]", "/W 7 0 R", vec![plain("[65 [900]]")])),
        ("a descendant by a referenced list", composite("/Identity-H", "7 0 R", "/DW 200", vec![plain("[6 0 R]")]), composite("/Identity-H", "7 0 R", "/DW 900", vec![plain("[6 0 R]")])),
        ("a program by a referenced list", composite("/Identity-H", "9 0 R", "/DW 600 /FontDescriptor 7 0 R", vec![plain(&*with_program), program(23), plain("[6 0 R]")]),
            composite("/Identity-H", "9 0 R", "/DW 600 /FontDescriptor 7 0 R", vec![plain(&*with_program), program(24), plain("[6 0 R]")])),
    ];
    let mut wrong = Vec::new();
    for (value, first, second) in &pairs {
        clear_global_font_cache();
        let alone = seen(second);
        clear_global_font_cache();
        assert!(seen(first) != alone, "{value}: the two files look the same, and prove nothing");
        let after = seen(second);
        if after != alone {
            wrong.push(format!("{value}: {} alone, {} after the other", alone.0, after.0));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}
