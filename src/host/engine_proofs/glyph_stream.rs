//! The glyphs the stamping pass keeps of a page, after the overlap filter has
//! dropped the ones drawn twice.

use super::mem_page_text::tagged_page;
use super::support::{pdf_from_objects, stream_object};
use crate::cancel::CancelCheck;
use crate::document::PdfDocument;
use crate::extractors::text::AlignedChar;

fn xorshift(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

fn page_of(content: &str) -> Vec<u8> {
    pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
          /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>\nendobj\n"
            .to_vec(),
        stream_object(4, "", content.as_bytes()),
        b"5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_vec(),
    ])
}

/// A line of words at `(x, y)`.
fn line(x: f32, y: f32, text: &str) -> String {
    format!("BT /F1 10 Tf {x} {y} Td ({text}) Tj ET\n")
}

/// The lines of a page of `n` lines, each at a place of its own.
fn lines(seed: u64, n: usize) -> Vec<(f32, f32, String)> {
    const WORDS: [&str; 6] = ["north", "reading", "order", "paper", "glyph", "columns"];
    let mut state = seed;
    (0..n)
        .map(|i| {
            let x = 30.0 + (xorshift(&mut state) % 300) as f32 / 10.0;
            let y = 760.0 - 3.1 * i as f32;
            let words: Vec<&str> = (0..3).map(|_| WORDS[(xorshift(&mut state) % 6) as usize]).collect();
            (x, y, words.join(" "))
        })
        .collect()
}

/// A page with every line drawn once.
fn page_none() -> Vec<u8> {
    page_of(&lines(1, 200).iter().map(|(x, y, t)| line(*x, *y, t)).collect::<String>())
}

/// A page with every line drawn twice at once, the way a producer fakes bold.
fn page_doubled() -> Vec<u8> {
    page_of(&lines(2, 200).iter().map(|(x, y, t)| line(*x, *y, t) + &line(*x, *y, t)).collect::<String>())
}

/// A page with every line drawn, and then the whole page drawn again.
fn page_twice() -> Vec<u8> {
    let all = lines(3, 200);
    let once: String = all.iter().map(|(x, y, t)| line(*x, *y, t)).collect();
    page_of(&format!("{once}{once}"))
}

/// A page with every line drawn, and again a hair to the right and above: the
/// glyphs sit within a third of their advance of each other.
fn page_nearly_twice() -> Vec<u8> {
    page_of(&lines(4, 200).iter().map(|(x, y, t)| line(*x, *y, t) + &line(x + 0.4, y + 0.2, t)).collect::<String>())
}

/// Places where an `A`, then a `B`, then an `A` are drawn on one spot: the
/// second `A` is not next to the first once the glyphs are in reading order.
fn page_between() -> Vec<u8> {
    let mut content = String::new();
    for i in 0..60 {
        let (x, y) = (40.0 + 7.0 * (i % 20) as f32, 700.0 - 11.0 * (i / 20) as f32);
        content.push_str(&line(x, y, "A"));
        content.push_str(&line(x, y, "B"));
        content.push_str(&line(x, y, "A"));
        content.push_str(&line(x, y, "A"));
    }
    page_of(&content)
}

/// FNV-1a over a list of numbers.
fn fnv(parts: impl IntoIterator<Item = u64>) -> u64 {
    parts.into_iter().fold(0xcbf2_9ce4_8422_2325u64, |h, p| (h ^ p).wrapping_mul(0x0000_0100_0000_01b3))
}

fn digest_glyphs(glyphs: &[AlignedChar]) -> u64 {
    fnv(glyphs.iter().flat_map(|g| {
        [
            u64::from(g.char as u32),
            u64::from(g.origin_x.to_bits()),
            u64::from(g.origin_y.to_bits()),
            u64::from(g.width.to_bits()),
            u64::from(g.height.to_bits()),
            u64::from(g.advance_width.to_bits()),
        ]
    }))
}

/// The digest of the glyphs the stamping pass keeps of each page, and of the
/// text its spans read, recorded before the glyphs were filtered as they were
/// read.
const GOLDEN_PAGES: [[u64; 2]; 6] = [
    [2021507422260537375, 1672263110646301238],
    [16174195877351203861, 2399343623434970723],
    [13504000038938136272, 4386411284779778952],
    [5491881729425466516, 16333240176519412433],
    [9175583114617241989, 7752980738828606293],
    [6527106682729105040, 1784961315018044615],
];

/// Pages with no glyph drawn twice, glyphs drawn twice at once and a page
/// apart, glyphs a hair apart, and a glyph that comes back after another on
/// the same spot, keep the glyphs they always kept, and read the text they
/// always read. No Dart battery can observe the glyphs: it sees the text.
#[test]
fn the_glyphs_the_stamping_pass_keeps_of_a_page_are_the_ones_it_always_kept() {
    let pages =
        [page_none(), page_doubled(), page_twice(), page_nearly_twice(), page_between(), tagged_page(2_000)];
    let got: Vec<[u64; 2]> = pages
        .into_iter()
        .map(|bytes| {
            let doc = PdfDocument::from_bytes(bytes).unwrap();
            let glyphs = doc.extract_aligned_impl(0, &CancelCheck::none()).unwrap();
            let text = doc.extract_text(0).unwrap();
            [digest_glyphs(&glyphs), fnv(text.bytes().map(u64::from))]
        })
        .collect();
    println!("glyphs {got:?}");
    assert_eq!(got, GOLDEN_PAGES.to_vec());
}
