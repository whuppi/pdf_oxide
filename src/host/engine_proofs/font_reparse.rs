//! A font too large for the document's font budget is parsed once, not each
//! time a page selects it.

use super::filter_readers::HELD;
use super::own_process::alone;
use super::support::{pdf_from_objects, stream_object};
use crate::document::PdfDocument;
use std::io::Write as _;
use std::sync::atomic::Ordering;

/// The decompressed font program of each font, which with the rest of the font
/// is over the budget on its own.
const PROGRAM: usize = 1024 * 1024;

fn plain(id: usize, body: String) -> Vec<u8> {
    format!("{id} 0 obj\n{body}\nendobj\n").into_bytes()
}

/// The stream of font `i`'s program of `PROGRAM` bytes, zeros but for the
/// start, a few KiB in the file. The decoder stops weighing what a stream decodes to
/// once it has seen an operator, which keeps each of these parses cheap.
fn program(i: usize) -> Vec<u8> {
    let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    let mut plain = vec![0; PROGRAM];
    plain[..6].copy_from_slice(b"BT ET ");
    plain[6..14].copy_from_slice(&i.to_le_bytes());
    packed.write_all(&plain).unwrap();
    packed.finish().unwrap()
}

/// A file of `pages` pages, page `p` showing `fonts_of(p)` in turn, `uses`
/// times each. Font `i` is a subset of its own with a program of its own,
/// mapping `A` to a character of its own.
fn document(pages: usize, fonts: usize, uses: usize, fonts_of: impl Fn(usize) -> Vec<usize>) -> Vec<u8> {
    let font_at = |i: usize| 3 + 4 * i;
    let page_at = |p: usize| 3 + 4 * fonts + 2 * p;
    let kids: String = (0..pages).map(|p| format!("{} 0 R ", page_at(p))).collect();
    let mut objects = vec![
        plain(1, "<< /Type /Catalog /Pages 2 0 R >>".into()),
        plain(2, format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>")),
    ];
    for i in 0..fonts {
        let at = font_at(i);
        let widths = "600 ".repeat(95);
        objects.push(plain(
            at,
            format!(
                "<< /Type /Font /Subtype /TrueType /BaseFont /AAAAAA+Large{i} /FirstChar 32 /LastChar 126 \
                 /Widths [{widths}] /ToUnicode {} 0 R /FontDescriptor {} 0 R >>",
                at + 1,
                at + 2
            ),
        ));
        let cmap = format!(
            "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
             1 begincodespacerange\n<00> <FF>\nendcodespacerange\n\
             1 beginbfchar\n<41> <{:04X}>\nendbfchar\nendcmap end end\n",
            0x4E00 + i
        );
        objects.push(stream_object(at as u32 + 1, "", cmap.as_bytes()));
        objects.push(plain(
            at + 2,
            format!(
                "<< /Type /FontDescriptor /FontName /AAAAAA+Large{i} /Flags 32 /FontBBox [0 0 1000 1000] \
                 /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 {} 0 R >>",
                at + 3
            ),
        ));
        objects.push(stream_object(at as u32 + 3, "/Filter /FlateDecode", &program(i)));
    }
    for p in 0..pages {
        let shown = fonts_of(p);
        let names: String = shown.iter().map(|&i| format!("/F{i} {} 0 R ", font_at(i))).collect();
        let content: String = (0..uses)
            .flat_map(|use_of| shown.iter().map(move |i| (use_of, i)))
            .enumerate()
            .map(|(at, (_, i))| format!("BT /F{i} 10 Tf 10 {} Td (A) Tj ET\n", 780 - at % 700))
            .collect();
        objects.push(plain(
            page_at(p),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
                 /Resources << /Font << {names}>> >> /Contents {} 0 R >>",
                page_at(p) + 1
            ),
        ));
        objects.push(stream_object(page_at(p) as u32 + 1, "", content.as_bytes()));
    }
    pdf_from_objects(&objects)
}

/// The fonts parsed by extracting every page of `bytes`, each page's text
/// holding the characters of its own fonts.
fn parses(bytes: Vec<u8>, pages: usize, fonts_of: impl Fn(usize) -> Vec<usize>) -> usize {
    let doc = PdfDocument::from_bytes(bytes).unwrap();
    for p in 0..pages {
        let text = doc.extract_text(p).unwrap();
        for i in fonts_of(p) {
            let mapped = char::from_u32(0x4E00 + i as u32).unwrap();
            assert!(text.contains(mapped), "page {p}: {mapped:?} of font {i} is missing");
        }
    }
    doc.font_parses()
}

/// The fonts parsed by extracting one page that shows `n` fonts in turn,
/// `USES` times each.
fn parses_of_a_page_of(n: usize) -> usize {
    let all = move |_| (0..n).collect::<Vec<_>>();
    parses(document(1, n, USES, all), 1, all)
}

const USES: usize = 25;

/// One font over the budget, selected fifty times on each of three pages. No
/// Dart battery can observe this: the text is the same however often the font
/// is parsed.
#[test]
fn a_font_over_the_budget_is_parsed_once() {
    let one = |_| vec![0];
    assert_eq!(parses(document(3, 1, 50, one), 3, one), 1);
}

/// Two fonts each over the budget, selected in turn on three pages: the
/// document's caches keep both from page to page. No Dart battery can observe
/// this: the text is the same however often the fonts are parsed.
#[test]
fn two_fonts_over_the_budget_in_turn_are_parsed_once_each() {
    let two = |_| vec![0, 1];
    assert_eq!(parses(document(3, 2, USES, two), 3, two), 2);
}

/// Three to eight fonts of 1 MiB shown in turn on a page, as a page of a CJK
/// document with several faces does: the page holds each from its first use.
/// No Dart battery can observe this: the text is the same however often the
/// fonts are parsed.
#[test]
fn large_fonts_cycling_on_a_page_are_parsed_once_each() {
    // The page is read twice, for its text and for its glyphs' places, and
    // both reads share what it holds.
    for n in [3, 4, 5, 8] {
        assert_eq!(parses_of_a_page_of(n), n, "{n} fonts");
    }
}

/// Twenty fonts of 1 MiB in turn are more than a page holds, a stated limit:
/// 981 parses for 25 uses of each, since past the hold the document's caches
/// keep only the two used last. No Dart battery can observe
/// this: the text is the same however often the fonts are parsed.
#[test]
fn fonts_past_the_pages_hold_are_parsed_at_each_use() {
    let parses = parses_of_a_page_of(20);
    println!("20 fonts, {USES} uses each: {parses} parses");
    assert!((20 + 12 * (USES - 1)..=20 * USES * 4).contains(&parses), "{parses} parses");
}

/// A document of 200 pages, each in a different font over the budget, holds
/// after its last page no font for the pages before: the caches keep the two
/// used last, never one for each page. No Dart battery can observe this: the
/// allocator counter is the engine's own.
#[test]
fn a_font_over_the_budget_on_every_page_is_not_retained() {
    alone(module_path!(), "a_font_over_the_budget_on_every_page_is_not_retained", || {
        const PAGES: usize = 200;
        let own = |p: usize| vec![p];
        let doc = PdfDocument::from_bytes(document(PAGES, PAGES, 1, own)).unwrap();
        let base = HELD.load(Ordering::Relaxed);
        for p in 0..PAGES {
            doc.extract_text(p).unwrap();
        }
        // Two fonts take under 3 MiB; one kept for each page would take 200.
        let grew = HELD.load(Ordering::Relaxed).saturating_sub(base);
        println!("{PAGES} pages, a font each: left the process {grew} bytes larger");
        assert!(grew < 20 * 1024 * 1024, "extracting {PAGES} pages left the process {grew} bytes larger");
    });
}
