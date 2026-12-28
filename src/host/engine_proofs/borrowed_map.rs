//! A composite font with no program and no `/ToUnicode` reads its codes through
//! the map of a font of its family on the same page. What a page reads as, and
//! how it is drawn, does not depend on what was read or drawn before it: not in
//! one document, and not in another one of the process that holds the same font
//! without the one that lends its map, which would show one file's characters in
//! another.
//!
//! No Dart battery sees it whole: the calls of one operation, and which document
//! filled a cache first, are the engine's own.
use super::support::{pdf_from_objects, stream_object};
use crate::converters::ConversionOptions;
use crate::document::PdfDocument;
use crate::host::engine_state::EngineState;
use crate::rendering::{render_page, ImageFormat, RenderOptions};
use crate::search::{SearchOptions, TextSearcher};
use std::sync::Barrier;

const FACE: &[u8] = include_bytes!("../../fonts/assets/DejaVuSans.ttf");
/// A shift no common face has, so that no reader's guess gives the characters.
const SHIFT: u16 = 23;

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

/// A page that shows `shown` by glyph numbers in a composite font without a
/// program, after `201` in a simple font of its family with one. With `lends`
/// false the page's resources leave the simple font out. `width` tells the fonts
/// of one case from those of another: every document shares equal fonts.
fn page(lends: bool, width: u32, shown: &str) -> Vec<u8> {
    let codes: String = shown.chars().map(|c| format!("{:04X}", c as u16 - SHIFT)).collect();
    let content = format!("BT /F1 24 Tf 40 100 Td (201) Tj /F2 24 Tf <{codes}> Tj ET");
    page_with(lends, width, &content, &small_face(SHIFT))
}

/// [`page`] with the content and the lending font's program given.
fn page_with(lends: bool, width: u32, content: &str, face: &[u8]) -> Vec<u8> {
    let lender = if lends { "/F1 5 0 R " } else { "" };
    let descriptor = |id: u32, program: &str| {
        format!("{id} 0 obj\n<< /Type /FontDescriptor /FontName /LentFace /Flags 32 /FontBBox [-1021 -463 1793 1232] /ItalicAngle 0 /Ascent 928 /Descent -236 /CapHeight 729 /StemV 80 {program}>>\nendobj\n").into_bytes()
    };
    pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        format!("3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1800 200] /Contents 4 0 R /Resources << /Font << {lender}/F2 7 0 R >> >> >>\nendobj\n").into_bytes(),
        stream_object(4, "", content.as_bytes()),
        b"5 0 obj\n<< /Type /Font /Subtype /TrueType /BaseFont /LentFace /Encoding /WinAnsiEncoding /FirstChar 48 /LastChar 50 /Widths [636 636 636] /FontDescriptor 6 0 R >>\nendobj\n".to_vec(),
        descriptor(6, "/FontFile2 10 0 R "),
        b"7 0 obj\n<< /Type /Font /Subtype /Type0 /BaseFont /LentFace /Encoding /Identity-H /DescendantFonts [8 0 R] >>\nendobj\n".to_vec(),
        format!("8 0 obj\n<< /Type /Font /Subtype /CIDFontType2 /BaseFont /LentFace /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /DW {width} /FontDescriptor 9 0 R >>\nendobj\n").into_bytes(),
        descriptor(9, ""),
        stream_object(10, &format!("/Length1 {}", face.len()), face),
    ])
}

fn open(pdf: Vec<u8>) -> PdfDocument {
    PdfDocument::from_bytes(pdf).expect("opens")
}

fn draw(doc: &PdfDocument) -> Vec<u8> {
    let mut options = RenderOptions::with_dpi(72);
    options.format = ImageFormat::RawRgba8;
    render_page(doc, 0, &options).expect("draws").data
}

/// Whether the page's text, its Markdown and a search each hold `7`; the three
/// must agree.
fn seven(doc: &PdfDocument) -> bool {
    let text = doc.extract_text(0).expect("reads").contains('7');
    let markdown = doc.to_markdown(0, &ConversionOptions::default()).expect("converts").contains('7');
    let found = !TextSearcher::search(doc, "7", &SearchOptions::default()).expect("searches").is_empty();
    assert_eq!((markdown, found), (text, text), "Markdown and search, against the text");
    text
}

/// Drawing a page asks its fonts for their characters before the page is read.
/// No Dart battery sees which of the two came first inside one document.
#[test]
fn a_page_reads_the_same_after_it_was_drawn() {
    let _lane = EngineState::new();
    assert!(seven(&open(page(true, 501, "7"))), "read alone");
    let doc = open(page(true, 502, "7"));
    draw(&doc);
    assert!(seven(&doc), "read after it was drawn");
}

/// And the other way round: a page draws the same picture once it was read.
/// No Dart battery compares the pixels of two orders in one executor.
#[test]
fn a_page_is_drawn_the_same_after_it_was_read() {
    let _lane = EngineState::new();
    let alone = draw(&open(page(true, 503, "7")));
    // The advance of the last glyph draws nothing, so the fonts may differ in it.
    let doc = open(page(true, 504, "7"));
    assert!(seven(&doc));
    assert!(draw(&doc) == alone, "drawn after it was read");
}

/// Two documents hold the same font, and one of them the font that lends its
/// map: neither shows the other's characters. No Dart battery decides which
/// document fills the executor's cache first.
#[test]
fn a_page_reads_the_same_whatever_document_came_before() {
    let _lane = EngineState::new();
    assert!(!seven(&open(page(false, 505, "7"))), "nothing lends a map");
    assert!(seven(&open(page(true, 505, "7"))), "after a document where nothing lends one");
    assert!(seven(&open(page(true, 506, "7"))));
    assert!(!seven(&open(page(false, 506, "7"))), "after a document where a font lends one");
}

/// Every character the font is asked for is read again, not the first alone.
#[test]
fn every_character_of_a_page_reads_after_it_was_drawn() {
    let _lane = EngineState::new();
    let shown: String = ('A'..='Z').chain('a'..='z').chain('3'..='9').collect();
    let doc = open(page(true, 507, &shown));
    draw(&doc);
    let text: String = doc.extract_text(0).expect("reads").chars().filter(|c| !c.is_whitespace()).collect();
    assert_eq!(text, format!("201{shown}"));
    let without = open(page(false, 507, &shown));
    // Without a map a code reads as the character of its number, a control one as none.
    let text: String = without.extract_text(0).expect("reads").chars().filter(|c| !c.is_whitespace()).collect();
    let by_number: String = shown.chars().map(|c| char::from(c as u8 - SHIFT as u8)).filter(|c| !c.is_whitespace() && !c.is_control()).collect();
    assert_eq!(text, format!("201{by_number}"), "not another document's characters");
}

/// Past a size, the fonts of a page are read when their text is shown. Such a
/// font borrows a map of a font read with the page as well, whatever was read
/// before.
#[test]
fn a_font_read_when_its_text_is_shown_borrows_a_map() {
    let _lane = EngineState::new();
    // The whole face, more than the page's fonts may take together: its glyph of
    // `7` is the one the small face gives by a shift of 29.
    let large = |width: u32| {
        let text = "BT /F1 24 Tf 40 100 Td (201) Tj /F2 24 Tf <001A> Tj ET";
        assert_eq!(ttf_parser::Face::parse(FACE, 0).expect("a face").glyph_index('7').expect("a glyph").0, 0x1A);
        assert!(FACE.len() > crate::host::font_budget::PAGE_FONT_BYTES);
        page_with(true, width, text, FACE)
    };
    assert!(seven(&open(large(520))), "read alone");
    let doc = open(large(521));
    draw(&doc);
    assert!(seven(&doc), "read after it was drawn");
}

/// Both documents are open and read at the same time, on two threads that share
/// the process's caches.
#[test]
fn two_documents_open_at_once_keep_their_own_characters() {
    for width in 508..516 {
        let (lending, without) = (page(true, width, "7"), page(false, width, "7"));
        let together = Barrier::new(2);
        let read = |pdf: Vec<u8>, holds: bool| {
            let doc = open(pdf);
            together.wait();
            for round in 0..4 {
                if round == 1 {
                    draw(&doc);
                }
                assert_eq!(seven(&doc), holds, "width {width}, round {round}, the lending document: {holds}");
            }
        };
        std::thread::scope(|scope| {
            scope.spawn(|| read(lending, true));
            scope.spawn(|| read(without, false));
        });
    }
}
