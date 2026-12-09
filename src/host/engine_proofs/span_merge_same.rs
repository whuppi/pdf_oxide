//! The pass that joins the runs of one word gives the spans it always gave,
//! and the read pass of a page does not hold a second list of its spans while
//! it runs.
//!
//! The first is a digest of every field of every span of pages built to make
//! each kind of join happen, recorded with the pass as it was before it wrote
//! its result into the list it read from; the second is a bound on the peak of
//! the whole read pass.

use super::own_process::alone;
use crate::document::PdfDocument;
use crate::host::heap;
use crate::layout::TextSpan;
use super::support::{pdf_from_objects, stream_object};

fn xorshift(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// A page of `lines` lines, each one of the shapes the join looks at: the
/// fragments of a word drawn one after the other, a word, a space and a word,
/// two digits and a digit after a gap, a bold capital before a regular word,
/// and two pieces too far apart to join. Returns the page and how many pieces
/// of text it draws.
pub(super) fn page(seed: u64, lines: usize) -> (Vec<u8>, usize) {
    let mut state = seed;
    let mut content = String::new();
    let mut pieces = 0;
    for i in 0..lines {
        let x = 40.0 + 70.0 * (i / 50) as f32 + (xorshift(&mut state) % 5) as f32 * 0.25;
        let y = 750.0 - 14.0 * (i % 50) as f32;
        match xorshift(&mut state) % 6 {
            0 => {
                content.push_str(&format!("BT /F1 10 Tf {x} {y} Td (Hel) Tj (lo) Tj (wor) Tj (ld) Tj ET\n"));
                pieces += 4;
            },
            1 => {
                content.push_str(&format!("BT /F1 10 Tf {x} {y} Td (foo) Tj ( ) Tj (bar) Tj ET\n"));
                pieces += 3;
            },
            2 => {
                content.push_str(&format!(
                    "BT /F1 10 Tf 1 0 0 1 {x} {y} Tm (12) Tj 1 0 0 1 {} {y} Tm (5) Tj ET\n",
                    x + 11.12 + 6.0
                ));
                pieces += 2;
            },
            3 => {
                content.push_str(&format!("BT /F2 10 Tf {x} {y} Td (B) Tj /F1 10 Tf (old) Tj ET\n"));
                pieces += 2;
            },
            4 => {
                content.push_str(&format!(
                    "BT /F1 10 Tf 1 0 0 1 {x} {y} Tm (left) Tj 1 0 0 1 {} {y} Tm (right) Tj ET\n",
                    x + 200.0
                ));
                pieces += 2;
            },
            _ => {
                content.push_str(&format!("BT /F1 10 Tf {x} {y} Td (a) Tj (b) Tj (c) Tj (d) Tj (e) Tj ET\n"));
                pieces += 5;
            },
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
    (pdf_from_objects(&objects), pieces)
}

/// FNV-1a, written out here so its algorithm cannot change under the proof,
/// over a byte encoding this file defines: every field the join reads or
/// writes, in a fixed order, numbers as little-endian bytes and floats as their
/// bit patterns, a string or a list by its length and then its items. A field
/// the pass never touches (an enum a page of this kind does not set) is
/// encoded as whether it is set.
pub(super) fn digest(spans: &[TextSpan]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut feed = |bytes: &[u8]| {
        for b in bytes {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    feed(&(spans.len() as u64).to_le_bytes());
    for span in spans {
        feed(&(span.text.len() as u64).to_le_bytes());
        feed(span.text.as_bytes());
        for v in [span.bbox.x, span.bbox.y, span.bbox.width, span.bbox.height] {
            feed(&v.to_bits().to_le_bytes());
        }
        feed(&(span.font_name.as_str().len() as u64).to_le_bytes());
        feed(span.font_name.as_str().as_bytes());
        feed(&span.font_size.to_bits().to_le_bytes());
        feed(&(span.font_weight as u16).to_le_bytes());
        feed(&[
            span.is_italic as u8,
            span.is_monospace as u8,
            span.split_boundary_before as u8,
            span.offset_semantic as u8,
            span.primary_detected as u8,
            span.rtl_draw_logical as u8,
            span.mirrored as u8,
            span.mcid.is_some() as u8,
            span.mcid_scope.is_some() as u8,
            span.artifact_type.is_some() as u8,
            span.provenance.is_some() as u8,
            span.heading_level.unwrap_or(0),
            span.wmode,
        ]);
        feed(&span.mcid.unwrap_or(0).to_le_bytes());
        feed(&(span.sequence as u64).to_le_bytes());
        feed(&span.page_rotation_applied.to_le_bytes());
        for v in [
            span.color.r,
            span.color.g,
            span.color.b,
            span.char_spacing,
            span.word_spacing,
            span.horizontal_scaling,
            span.rotation_degrees,
            span.text_rise,
        ] {
            feed(&v.to_bits().to_le_bytes());
        }
        for list in [&span.char_widths, &span.char_x_offsets] {
            feed(&(list.len() as u64).to_le_bytes());
            for v in list.iter() {
                feed(&v.to_bits().to_le_bytes());
            }
        }
    }
    hash
}

/// The digests of the pages, taken with the pass before it wrote its result
/// into the list it read from.
const GOLDEN: [u64; 4] =
    [14096347697882409280, 3201835948002221617, 2280582709117008330, 1074361214356824419];

/// Pages that make every join happen give the spans they gave before: every
/// field of every span, in the order of the page. Each page draws more pieces
/// of text than it has spans, so the joins did happen. No Dart battery can
/// observe this: it sees the text, not the spans' glyph widths and offsets.
#[test]
fn joining_adjacent_spans_gives_the_spans_it_always_gave() {
    let mut got = [0u64; 4];
    for (i, seed) in [11u64, 22, 33, 44].into_iter().enumerate() {
        let (bytes, pieces) = page(seed, 300);
        let doc = PdfDocument::from_bytes(bytes).unwrap();
        let spans = doc.extract_spans(0).unwrap();
        assert!(spans.len() < pieces, "page {i}: {} spans for {pieces} pieces: nothing was joined", spans.len());
        assert!(spans.len() > 150, "page {i}: {} spans", spans.len());
        got[i] = digest(&spans);
    }
    println!("digests {got:?}");
    assert_eq!(got, GOLDEN);
}

/// The read pass of a page of 20,000 runs peaks at no more than
/// `BYTES_A_RUN` bytes a run and 256 KiB over where it began: the spans it
/// builds, the index of their ink, and nothing the size of the list again. No
/// Dart battery can observe this: the spans are the same, and only the
/// allocator counter of the engine sees the list held beside them.
#[test]
fn the_read_pass_holds_no_second_list_of_the_spans() {
    alone(module_path!(), "the_read_pass_holds_no_second_list_of_the_spans", || {
        const RUNS: usize = 20_000;
        const BYTES_A_RUN: usize = 480;
        const C: usize = 256 * 1024;
        let doc = PdfDocument::from_bytes(super::mem_page_text::tagged_page(RUNS)).unwrap();
        let cancel = crate::cancel::CancelCheck::none();
        let (spans, peak) = heap::growth(|| {
            doc.extract_spans_impl(
                0,
                crate::extractors::TextExtractionConfig::default(),
                std::collections::HashSet::new(),
                std::collections::HashSet::new(),
                &cancel,
            )
            .unwrap()
        });
        println!("{RUNS} runs: the read pass peaked at {peak} bytes, {:.1} a run", peak as f64 / RUNS as f64);
        assert_eq!(spans.len(), RUNS);
        // The list the pass hands over holds the room of its spans and not the
        // room its growth by doubling left: a spare 12,768 places is 2.4 MB the
        // page's later passes would carry.
        assert!(spans.capacity() * 20 <= spans.len() * 21, "the list has room for {} spans, holds {}", spans.capacity(), spans.len());
        assert!(peak <= RUNS * BYTES_A_RUN + C, "{peak} bytes, over {BYTES_A_RUN} a run and {C}");
    });
}
