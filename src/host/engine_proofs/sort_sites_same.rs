//! The paths that read a page's characters, words, lines and spans, and the
//! reading-order strategies and converters that sort them, give the order and
//! the content they always gave, now that none of them sorts a list of large
//! records by holding a second copy of it.
//!
//! Each digest is FNV-1a, written out in `span_merge_same`, over an explicit
//! byte encoding, of what the path returns for pages built to make ties and
//! columns happen. The goldens were recorded with the sorts and the gathers as
//! they were before they moved to `sort_in_place`.

use super::span_merge_same::{digest, page};
use super::support::{pdf_from_objects, stream_object};
use crate::converters::ConversionOptions;
#[cfg(feature = "office")]
use crate::config::ExtractionProfile;
#[cfg(feature = "office")]
use crate::converters::{HtmlConverter, MarkdownConverter};
use crate::document::{PdfDocument, ReadingOrder};
use crate::layout::{TextBlock, TextChar, TextLine};
use crate::pipeline::reading_order::{GeometricStrategy, ReadingOrderContext, ReadingOrderStrategy, SimpleStrategy};
use crate::pipeline::OrderedTextSpan;

fn xorshift(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
    fn bytes(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 ^= u64::from(*b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
    fn number(&mut self, n: u64) {
        self.bytes(&n.to_le_bytes());
    }
    fn float(&mut self, f: f32) {
        self.bytes(&f.to_bits().to_le_bytes());
    }
    fn text(&mut self, s: &str) {
        self.number(s.len() as u64);
        self.bytes(s.as_bytes());
    }
    fn rect(&mut self, r: &crate::geometry::Rect) {
        for v in [r.x, r.y, r.width, r.height] {
            self.float(v);
        }
    }
}

fn digest_chars(chars: &[TextChar]) -> u64 {
    let mut h = Fnv::new();
    h.number(chars.len() as u64);
    for c in chars {
        h.number(u64::from(c.char as u32));
        h.rect(&c.bbox);
        h.float(c.font_size);
        h.float(c.origin_x);
        h.float(c.origin_y);
        h.number(u64::from(c.mcid.unwrap_or(0)));
    }
    h.0
}

fn digest_word(h: &mut Fnv, w: &TextBlock) {
    h.text(&w.text);
    h.rect(&w.bbox);
    h.number(w.sequence as u64);
    h.float(w.avg_font_size);
    h.number(w.chars.len() as u64);
    for c in &w.chars {
        h.number(u64::from(c.char as u32));
        h.rect(&c.bbox);
    }
}

fn digest_words(words: &[TextBlock]) -> u64 {
    let mut h = Fnv::new();
    h.number(words.len() as u64);
    words.iter().for_each(|w| digest_word(&mut h, w));
    h.0
}

fn digest_lines(lines: &[TextLine]) -> u64 {
    let mut h = Fnv::new();
    h.number(lines.len() as u64);
    for l in lines {
        h.text(&l.text);
        h.rect(&l.bbox);
        h.number(l.words.len() as u64);
        l.words.iter().for_each(|w| digest_word(&mut h, w));
    }
    h.0
}

fn digest_ordered(spans: &[OrderedTextSpan]) -> u64 {
    let mut h = Fnv::new();
    h.number(spans.len() as u64);
    for o in spans {
        h.text(&o.span.text);
        h.rect(&o.span.bbox);
        h.number(o.span.sequence as u64);
        h.number(o.reading_order as u64);
        h.number(o.group_id.map_or(u64::MAX, |g| g as u64));
    }
    h.0
}

fn digest_string(s: &str) -> u64 {
    let mut h = Fnv::new();
    h.text(s);
    h.0
}

/// A page with a title across it and two columns of lines under it, the right
/// column on the left one's baselines or half a line off them, so that many
/// spans tie on y and the columns have to be told apart by x.
fn columns_page(seed: u64, lines: usize) -> Vec<u8> {
    let mut state = seed;
    const WORDS: [&str; 6] = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta"];
    let offset = if seed % 2 == 0 { 0.0 } else { 6.0 };
    let mut content = String::from("BT /F2 18 Tf 50 760 Td (A Study Of Columns) Tj ET\n");
    for i in 0..lines {
        let y = 720.0 - 12.0 * i as f32;
        for (x, dy) in [(50.0, 0.0), (330.0, offset)] {
            let n = 2 + xorshift(&mut state) % 3;
            let words: Vec<&str> = (0..n).map(|_| WORDS[(xorshift(&mut state) % 6) as usize]).collect();
            content.push_str(&format!("BT /F1 10 Tf {x} {} Td ({}) Tj ET\n", y - dy, words.join(" ")));
        }
    }
    let objects = vec![
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
          /Resources << /Font << /F1 5 0 R /F2 6 0 R >> >> /Contents 4 0 R >>\nendobj\n"
            .to_vec(),
        stream_object(4, "", content.as_bytes()),
        b"5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_vec(),
        b"6 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>\nendobj\n".to_vec(),
    ];
    pdf_from_objects(&objects)
}

/// What every public path that reads a page gives for it, as digests.
fn digests_of(bytes: Vec<u8>) -> [u64; 9] {
    let doc = PdfDocument::from_bytes(bytes).unwrap();
    let options = ConversionOptions::default();
    [
        digest_chars(&doc.extract_chars(0).unwrap()),
        digest_words(&doc.extract_words(0).unwrap()),
        digest_lines(&doc.extract_text_lines(0).unwrap()),
        digest(&doc.extract_spans(0).unwrap()),
        digest(&doc.extract_spans_with_reading_order(0, ReadingOrder::TopToBottom).unwrap()),
        digest(&doc.extract_spans_with_reading_order(0, ReadingOrder::ColumnAware).unwrap()),
        digest_string(&doc.extract_text(0).unwrap()),
        digest_string(&doc.to_markdown(0, &options).unwrap()),
        digest_string(&doc.to_html(0, &options).unwrap()),
    ]
}

const PATHS: [&str; 9] = [
    "extract_chars",
    "extract_words",
    "extract_text_lines",
    "extract_spans",
    "spans top to bottom",
    "spans column aware",
    "extract_text",
    "to_markdown",
    "to_html",
];

/// Spans of a tie-heavy page, as the strategies are given them: many on one
/// row and at one place, some at the same place twice.
fn strategy_spans(seed: u64, len: usize, rows: u64, places: u64) -> Vec<crate::layout::TextSpan> {
    let mut state = seed;
    (0..len)
        .map(|i| {
            let y = 700.0 - 12.0 * (xorshift(&mut state) % rows) as f32 + (xorshift(&mut state) % 3) as f32 * 0.2;
            let x = 40.0 + 5.0 * (xorshift(&mut state) % places) as f32;
            crate::layout::TextSpan {
                text: format!("s{i}"),
                bbox: crate::geometry::Rect::new(x, y, 20.0, 10.0),
                sequence: i,
                ..crate::layout::TextSpan::default()
            }
        })
        .collect()
}

/// The digests of the pages, recorded before the sorts moved.
const GOLDEN_PAGES: [[u64; 9]; 5] = [
    [3089115438644614625, 4272081339762591393, 14999719734451496674, 54142231223406544, 2632754183284984154, 2276823672466538316, 8467778814886860618, 1878588610826331075, 11305022930988263077],
    [11972374334779074692, 5371510126268417003, 11055925551743214465, 15546302535563349806, 5291974764958471301, 5291974764958471301, 15166494435730568905, 741519415393074276, 2024152081644904213],
    [749379190096118310, 16911271273061087817, 14066714907789147816, 18390028818567890288, 18082924586395846059, 15307141841295804565, 17269278529677234553, 1459928855076906474, 15797652221737617085],
    [14366575329261734975, 1294674757067281013, 3259538821701084635, 15428748447802339463, 11584581994014984786, 6744137351906138370, 4593057806299144091, 11694732018556758868, 8982758154046115143],
    [10787169348689935370, 10595331557564716432, 6418788180159365456, 10213260608004111409, 12147661433302371618, 194076292750159170, 15906628553265655474, 5040580737904357599, 1191397654888153192],
];
/// The digests of the strategies on the span lists, recorded the same way.
const GOLDEN_STRATEGIES: [u64; 8] = [16949613634061647346, 9522031100392983346, 16544333000584928702, 15589673244228636662, 9527638726136096937, 15498643293452329905, 12133197562716780301, 13997490008313597725];

/// Every public path that reads a page gives, for each of five pages, the
/// order and the content it gave before. No Dart battery can observe this: it
/// sees the text of a page, not the characters, words, lines and spans, and
/// not a sort's order among spans that tie.
#[test]
fn the_paths_that_read_a_page_give_the_order_they_always_gave() {
    let pages = [page(5, 200).0, page(6, 300).0, columns_page(1, 60), columns_page(2, 60), columns_page(3, 150)];
    let got: Vec<[u64; 9]> = pages.into_iter().map(digests_of).collect();
    println!("pages {got:?}");
    for (i, (g, want)) in got.iter().zip(GOLDEN_PAGES).enumerate() {
        for (k, name) in PATHS.iter().enumerate() {
            assert_eq!(g[k], want[k], "page {i}, {name}");
        }
    }
}

/// The reading-order strategies give the spans of a tie-heavy list the order
/// and the order numbers they gave before.
#[test]
fn the_reading_order_strategies_give_the_order_they_always_gave() {
    let context = ReadingOrderContext::new().with_page(0);
    let mut got = Vec::new();
    for (seed, len, rows, places) in [(1, 2_000, 40, 40), (2, 2_000, 3, 30), (3, 400, 200, 2), (4, 5_000, 700, 60)] {
        let spans = strategy_spans(seed, len, rows, places);
        got.push(digest_ordered(&SimpleStrategy.apply(spans.clone(), &context).unwrap()));
        got.push(digest_ordered(&GeometricStrategy::new().apply(spans, &context).unwrap()));
    }
    println!("strategies {got:?}");
    assert_eq!(got, GOLDEN_STRATEGIES);
}

/// The digests of the converters, the line grouping and the words and lines of
/// the profile paths for each of three pages, recorded before the sorts moved.
#[cfg(feature = "office")]
const GOLDEN_CONVERTERS: [[u64; 9]; 3] = [
    [8644557097361746761, 6718687895044417307, 1076229438342350767, 5589773721752000297, 2497803746388335755, 1828659215393294088, 5868089197426955252, 18408006613188363252, 5868089197426955252],
    [5622645744528978285, 9468083829061853308, 15627221186175125327, 10018510691965559956, 5905813267607839663, 1330286230739500632, 11254920719723704407, 13446124598464004124, 11254920719723704407],
    [12845333900613881079, 5661638544413241081, 7342067911072821786, 13301245424500434294, 17517383185660663432, 16145151521129320456, 12639219559256463209, 4433107568158662121, 12639219559256463209],
];

#[cfg(feature = "office")]
fn converter_digests(bytes: Vec<u8>) -> [u64; 9] {
    let doc = PdfDocument::from_bytes(bytes).unwrap();
    let options = ConversionOptions::default();
    let layout = ConversionOptions { preserve_layout: true, ..ConversionOptions::default() };
    let spans = doc.extract_spans(0).unwrap();
    let chars = doc.extract_chars(0).unwrap();
    let (markdown, html) = (MarkdownConverter::new(), HtmlConverter::new());
    let lines = crate::converters::layout_lines::group_spans_into_lines(spans.clone());
    let mut grouped = Fnv::new();
    grouped.number(lines.len() as u64);
    for line in &lines {
        grouped.number(digest(&line.spans));
        for v in [line.x_pt, line.y_pt, line.height_pt, line.width_pt] {
            grouped.float(v);
        }
    }
    [
        digest_string(&markdown.convert_page_from_spans(&spans, &options).unwrap()),
        digest_string(&html.convert_page_from_spans(&spans, &options).unwrap()),
        digest_string(&html.convert_page_from_spans(&spans, &layout).unwrap()),
        digest_string(&markdown.convert_page(&chars, &options).unwrap()),
        digest_string(&html.convert_page(&chars, &options).unwrap()),
        grouped.0,
        digest_words(&doc.extract_words_with_thresholds(0, None, Some(ExtractionProfile::ACADEMIC)).unwrap()),
        digest_lines(&doc.extract_text_lines_with_thresholds(0, None, None, Some(ExtractionProfile::ACADEMIC)).unwrap()),
        digest_words(&doc.extract_words_with_thresholds(0, Some(3.0), Some(ExtractionProfile::CONSERVATIVE)).unwrap()),
    ]
}

#[cfg(feature = "office")]
const CONVERTER_PATHS: [&str; 9] = [
    "markdown from spans",
    "html from spans",
    "html preserving layout",
    "markdown from chars",
    "html from chars",
    "lines of spans",
    "words by profile",
    "lines by profile",
    "words by profile and gap",
];

#[cfg(feature = "office")]
/// The legacy converters, the grouping of spans into lines and the words and
/// lines of the profile paths give the order and the content they gave before.
/// No Dart battery can observe this: none of them is reached by an operation of
/// the package, and a sort's order among spans that tie is not in its output.
#[test]
fn the_converters_and_the_profile_paths_give_the_order_they_always_gave() {
    let pages = [page(7, 300).0, columns_page(2, 120), columns_page(5, 200)];
    let got: Vec<[u64; 9]> = pages.into_iter().map(converter_digests).collect();
    println!("converters {got:?}");
    for (i, (g, want)) in got.iter().zip(GOLDEN_CONVERTERS).enumerate() {
        for (k, name) in CONVERTER_PATHS.iter().enumerate() {
            assert_eq!(g[k], want[k], "page {i}, {name}");
        }
    }
}

/// A ruled table of `rows` rows and `cols` columns under a few lines of flow
/// text, so that the spans in its cells are the ones the table takes over and
/// the flow spans stay. The cells are the size of the ones the table proofs
/// use, and a number in each.
pub(super) fn ruled_table_page(seed: u64, rows: usize, cols: usize) -> Vec<u8> {
    let (x0, col_w, row_h, y0) = (50.0f32, 70.0f32, 12.0f32, 60.0f32);
    let (x1, top) = (x0 + col_w * cols as f32, y0 + row_h * rows as f32);
    let mut content = String::from("0.5 w\n");
    for r in 0..=rows {
        let y = y0 + row_h * r as f32;
        content.push_str(&format!("{x0} {y} m {x1} {y} l S\n"));
    }
    for c in 0..=cols {
        let x = x0 + col_w * c as f32;
        content.push_str(&format!("{x} {y0} m {x} {top} l S\n"));
    }
    for i in 0..4 {
        content.push_str(&format!(
            "BT /F1 10 Tf 50 {} Td (This flow text line {i} sits above the table and stays) Tj ET\n",
            top as u32 + 30 + 12 * i
        ));
    }
    let mut state = seed;
    for r in 0..rows {
        for c in 0..cols {
            let value = xorshift(&mut state) % 10_000;
            content.push_str(&format!(
                "BT /F1 6 Tf {} {} Td ({value}.5) Tj ET\n",
                x0 + col_w * c as f32 + 3.0,
                y0 + row_h * r as f32 + 3.0
            ));
        }
    }
    simple_page(&content, 700, top as u32 + 120)
}

/// A manuscript: every line of the body at one place, and a rail of line
/// numbers at the left edge, one beside each line, the strip the page's spans
/// are searched for and lifted out of the body.
pub(super) fn manuscript_page(seed: u64, lines: usize) -> Vec<u8> {
    const WORDS: [&str; 6] = ["the", "paper", "shows", "that", "columns", "read"];
    let mut state = seed;
    let mut content = String::new();
    for i in 0..lines {
        let y = 750.0 - 11.0 * i as f32;
        content.push_str(&format!("BT /F1 8 Tf 24 {y} Td ({}) Tj ET\n", i + 1));
        let n = 5 + xorshift(&mut state) % 4;
        let words: Vec<&str> = (0..n).map(|_| WORDS[(xorshift(&mut state) % 6) as usize]).collect();
        content.push_str(&format!("BT /F1 10 Tf 80 {y} Td ({}) Tj ET\n", words.join(" ")));
    }
    simple_page(&content, 612, 792)
}

fn simple_page(content: &str, width: u32, height: u32) -> Vec<u8> {
    let objects = vec![
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        format!(
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] \
             /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>\nendobj\n"
        )
        .into_bytes(),
        stream_object(4, "", content.as_bytes()),
        b"5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_vec(),
    ];
    pdf_from_objects(&objects)
}

/// The digests of the text, the spans and the markdown of the three filtered
/// pages, recorded before the filters stopped building a second list.
const GOLDEN_FILTERS: [[u64; 3]; 3] = [
    [4285331407066312732, 16229039089177891216, 17360028120310355374],
    [6336892929786772468, 5093217542878732324, 4041784275430421559],
    [9666463156911077871, 17566778105477239198, 15438800625267821906],
];

/// A page whose table takes over the spans in its cells, and a page whose
/// marginal rail is lifted out of its body, give the spans and the text they
/// always gave. No Dart battery can observe this: it sees the text of a page,
/// not the spans a filter built it from.
#[test]
fn the_filters_of_a_pages_spans_give_the_spans_they_always_gave() {
    let pages = [ruled_table_page(1, 100, 6), ruled_table_page(2, 60, 5), manuscript_page(3, 70)];
    let got: Vec<[u64; 3]> = pages
        .into_iter()
        .map(|bytes| {
            let doc = PdfDocument::from_bytes(bytes).unwrap();
            [
                digest_string(&doc.extract_text(0).unwrap()),
                digest(&doc.extract_spans(0).unwrap()),
                digest_string(&doc.to_markdown(0, &ConversionOptions::default()).unwrap()),
            ]
        })
        .collect();
    println!("filters {got:?}");
    for (i, (g, want)) in got.iter().zip(GOLDEN_FILTERS).enumerate() {
        for (k, name) in ["extract_text", "extract_spans", "to_markdown"].iter().enumerate() {
            assert_eq!(g[k], want[k], "page {i}, {name}");
        }
    }
}
