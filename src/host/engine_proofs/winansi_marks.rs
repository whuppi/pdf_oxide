//! A code from 128 to 159 that a font copies into Unicode as if it were
//! Latin-1, or maps to nothing, is a WinAnsi code (ISO 32000-1 Annex D.2:
//! quotation marks, dashes): the extraction and search calls give that
//! character, and none gives a C1 control or drops it.

use super::support::{obj, stream_object, write_pdf};
use crate::cancel::CancelCheck;
use crate::host::dispatch::{extract_text, search_text, SearchMode};
use crate::PdfDocument;

/// The page's text as `It’s “so” 1–2`, in the codes of WinAnsiEncoding.
const CODES: &str = "4974927320 93736F9420 319632";
const READ: &str = "It\u{2019}s \u{201c}so\u{201d} 1\u{2013}2";

/// A page showing `codes` in a font named `base` with the dictionary entries
/// `entries` and, when not empty, the `/ToUnicode` CMap `cmap`.
fn page(codes: &str, base: &str, entries: &str, cmap: &str) -> PdfDocument {
    let content = format!("BT /F1 12 Tf 72 700 Td <{codes}> Tj ET");
    let to_unicode = if cmap.is_empty() { "" } else { "/ToUnicode 6 0 R" };
    let widths = ["600"; 256].join(" ");
    let pdf = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>"),
        (4, stream_object(4, "", content.as_bytes())),
        obj(5, &format!("<< /Type /Font /Subtype /TrueType /BaseFont /{base} /FirstChar 0 /LastChar 255 /Widths [{widths}] {entries} {to_unicode} /FontDescriptor 7 0 R >>")),
        (6, stream_object(6, "", cmap.as_bytes())),
        obj(7, &format!("<< /Type /FontDescriptor /FontName /{base} /Flags 4 /ItalicAngle 0 /FontBBox [0 -200 1000 900] /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 >>")),
    ]);
    PdfDocument::from_bytes(pdf).expect("a well-formed page")
}

/// A `/ToUnicode` CMap mapping the range `range` to itself.
fn identity(range: &str) -> String {
    format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /X def \
         /CMapType 2 def 1 begincodespacerange <00> <FF> endcodespacerange \
         1 beginbfrange {range} endbfrange endcmap end end"
    )
}

/// The text each format of the package's extraction gives.
fn read(document: &mut PdfDocument, format: &str) -> String {
    extract_text(document, Some(0), format, &CancelCheck::none()).expect("extracts").text
}

/// The plain text of the page, and whether a search for it finds it.
fn assert_reads(document: &mut PdfDocument, expected: &str, what: &str) {
    assert_reads_in(document, &["plainText", "text", "markdown", "html"], expected, what);
}

fn assert_reads_in(document: &mut PdfDocument, formats: &[&str], expected: &str, what: &str) {
    for &format in formats {
        let text = read(document, format);
        assert!(text.contains(expected), "{what}, {format}: {text:?}");
        assert!(!text.chars().any(|c| ('\u{80}'..='\u{9F}').contains(&c)), "{what}, {format}: {text:?}");
    }
    let found = search_text(document, expected, SearchMode::default(), None, &CancelCheck::none()).expect("searches");
    assert_eq!(found.hits.len(), 1, "{what}: a search for {expected:?}");
}

/// No Dart battery can hand the engine a font with these broken maps.
#[test]
fn a_cmap_that_maps_each_code_to_itself_gives_the_marks() {
    let mut document = page(CODES, "ABCDEF+Body", "/Encoding /WinAnsiEncoding", &identity("<00> <FF> <0000>"));
    assert_reads(&mut document, READ, "identity map");
}

/// No Dart battery can hand the engine a font that names no encoding.
#[test]
fn a_font_that_names_no_encoding_gives_the_marks() {
    assert_reads(&mut page(CODES, "ABCDEF+Body", "", ""), READ, "no encoding, no map");
    assert_reads(&mut page(CODES, "ABCDEF+Body", "", &identity("<20> <7E> <0020>")), READ, "map of ASCII alone");
}

/// Annex D.2, note 3: the unused codes of WinAnsiEncoding are its bullet. No
/// Dart battery can hand the engine such a code.
#[test]
fn a_code_win_ansi_leaves_unused_is_a_bullet() {
    let mut document = page("8120 6974656D", "Helvetica", "/Encoding /WinAnsiEncoding", "");
    // Markdown and HTML write a bullet that opens a line as a list.
    assert_reads_in(&mut document, &["plainText", "text"], "\u{2022} item", "unused code");
}

/// The name `/Differences` puts at a code replaces the encoding's character
/// (9.6.6.1): a picture's name gives none, a glyph's number leaves the code,
/// and a `/ToUnicode` entry comes first (9.10.2). No Dart battery can hand the
/// engine such a font.
#[test]
fn a_code_named_for_a_picture_is_no_win_ansi_mark() {
    let at = |code: u8, name: &str| {
        let encoding = format!("/Encoding << /Differences [{code} /{name}] >>");
        read(&mut page(&format!("4120{code:02X}2042"), "ABCDEF+Icons", &encoding, ""), "plainText")
    };
    let picture = at(139, "teapot");
    assert!(!picture.contains(['\u{2039}', '\u{8b}']), "{picture:?}");
    assert!(picture.contains('A') && picture.contains('B'), "{picture:?}");
    let numbered = at(139, "g139");
    assert!(numbered.contains('\u{2039}'), "{numbered:?}");
    let unused = at(129, "g129");
    assert!(!unused.contains('\u{2022}'), "{unused:?}");
    let encoding = "/Encoding << /Differences [129 /g129] >>";
    let copied = read(&mut page("4981", "ABCDEF+Icons", encoding, &identity("<00> <FF> <0000>")), "plainText");
    assert!(!copied.contains('\u{2022}'), "{copied:?}");
    let encoding = "/Encoding << /Differences [146 /apostrophe] >>";
    let mapped = read(&mut page("4992", "ABCDEF+Body", encoding, &identity("<00> <FF> <0000>")), "plainText");
    assert!(mapped.contains("I\u{2019}"), "{mapped:?}");
}

/// The codes of a font of symbols are not WinAnsi's (9.6.6.1). No Dart battery
/// can hand the engine such a font without a program.
#[test]
fn a_font_of_symbols_shows_no_win_ansi_marks() {
    for base in ["Symbol", "ZapfDingbats", "ABCDEF+FF1_0_Symbol_00"] {
        let text = read(&mut page("41 93 95", base, "", ""), "plainText");
        assert!(!text.contains(['\u{201c}', '\u{2022}', '\u{93}', '\u{95}']), "{base}: {text:?}");
    }
}

/// The same for the other ways a simple font says what its codes are: the high
/// range of MacRomanEncoding, `/Differences` over a base encoding or over none,
/// and a code a MacRomanEncoding font copies into Unicode, which is a code of
/// MacRomanEncoding. No Dart battery can hand the engine these maps.
#[test]
fn every_way_of_naming_the_codes_gives_its_marks() {
    let text = |codes: &str, entries: &str, cmap: &str| {
        read(&mut page(codes, "ABCDEF+Body", entries, cmap), "plainText").trim().to_string()
    };
    let mac = "/Encoding /MacRomanEncoding";
    assert_eq!(text("809FD2D3D4D5D0D1", mac, ""), "\u{c4}\u{fc}\u{201c}\u{201d}\u{2018}\u{2019}\u{2013}\u{2014}");
    assert_eq!(text("809F", mac, &identity("<00> <FF> <0000>")), "\u{c4}\u{fc}");
    let over = "/Encoding << /BaseEncoding /WinAnsiEncoding /Differences [65 /B] >>";
    assert_eq!(text("419296", over, ""), "B\u{2019}\u{2013}");
    assert_eq!(text("419296", "/Encoding << /Differences [65 /B] >>", ""), "B\u{2019}\u{2013}");
    assert_eq!(text("419296", over, &identity("<00> <FF> <0000>")), "A\u{2019}\u{2013}");
}

/// The pictures of the Wingdings faces are their own. No Dart battery can hand
/// the engine a Wingdings font without its program.
#[test]
fn a_wingdings_code_copied_into_unicode_is_the_font_s_character() {
    let identity = identity("<00> <FF> <0000>");
    let shows = |base: &str| read(&mut page("939495", base, "", &identity), "plainText").trim().to_string();
    assert_eq!(read(&mut page("9F", "ABCDEF+Wingdings-Regular", "", &identity), "plainText").trim(), "\u{2022}");
    assert_eq!(shows("ABCDEF+Wingdings3"), "\u{1F819}\u{1F81B}\u{1F81C}");
    assert_eq!(shows("ABCDEF+Wingdings2"), "\u{1F668}\u{1F669}\u{22C5}");
    assert_eq!(shows("Wingdings#203"), shows("Wingdings3"));
    assert_eq!(shows("Webdings"), "\u{1F4B3}\u{1F46A}\u{1F5E1}");
    let encoding = "/Encoding << /Differences [129 /g129 147 /g147] >>";
    let numbered = read(&mut page("8193", "ABCDEF+Wingdings3", encoding, ""), "plainText");
    assert!(!numbered.contains('\u{FFFD}') && numbered.contains('\u{1F819}'), "{numbered:?}");
    assert_eq!(numbered.trim().chars().count(), 2, "{numbered:?}");
}

/// A composite font's codes are its own maps', whatever they give: none is read
/// through WinAnsiEncoding. No Dart battery can hand the engine such a font.
#[test]
fn a_composite_font_s_text_is_what_its_map_says() {
    let cmap = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /X def \
                /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange \
                3 beginbfchar <0041> <0041> <0042> <0081> <0043> <0092> endbfchar endcmap end end";
    let pdf = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>"),
        (4, stream_object(4, "", b"BT /F1 12 Tf 72 700 Td <004100420043> Tj ET")),
        obj(5, "<< /Type /Font /Subtype /Type0 /BaseFont /ABCDEF+Body /Encoding /Identity-H /DescendantFonts [7 0 R] /ToUnicode 6 0 R >>"),
        (6, stream_object(6, "", cmap.as_bytes())),
        obj(7, "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /ABCDEF+Body /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /DW 600 >>"),
    ]);
    let text = read(&mut PdfDocument::from_bytes(pdf).expect("opens"), "plainText");
    assert_eq!(text.trim(), "A\u{81}\u{92}");
}
