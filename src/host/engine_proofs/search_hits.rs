//! A search hit's rectangles are the characters of the match, in the page's
//! own user space: the frame `redact` takes, on a page of any `/Rotate` with
//! upright or rotated content. Beside them: the pages a search reads and how it
//! reads a whole word.

#[cfg(feature = "rendering")]
use super::redact_path_save::{assert_absent_everywhere, save};
#[cfg(feature = "rendering")]
use super::support::open_editor_from_bytes;
use super::support::{obj, stream, write_pdf};
use crate::cancel::CancelCheck;
use crate::document::PdfDocument;
use crate::error::Error;
use crate::geometry::Rect;
use crate::host::dispatch::{search_text, SearchHit, SearchMode};

/// One page of Helvetica showing `content`, with `page` added to its
/// dictionary.
fn page_with(content: &str, page: &str) -> Vec<u8> {
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [20 30 420 330] {page} \
                 /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>"
            ),
        ),
        stream(4, content.as_bytes()),
        obj(
            5,
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
        ),
    ])
}

fn search(source: &[u8], query: &str, mode: SearchMode) -> Vec<SearchHit> {
    let mut doc = PdfDocument::from_bytes(source.to_vec()).expect("the fixture parses");
    search_text(&mut doc, query, mode, None, &CancelCheck::none())
        .expect("search")
        .hits
}

fn hits(source: &[u8], query: &str) -> Vec<SearchHit> {
    search(source, query, SearchMode::default())
}

fn corners(rect: &Rect) -> [f32; 4] {
    [rect.x, rect.y, rect.x + rect.width, rect.y + rect.height]
}

/// Redacts each box of page 0 and returns the saved file.
#[cfg(feature = "rendering")]
fn redact(source: &[u8], boxes: &[[f32; 4]], tag: &str) -> Vec<u8> {
    let mut editor = open_editor_from_bytes(source, tag);
    for b in boxes {
        editor.add_redaction(0, *b, None).unwrap();
    }
    editor.apply_redactions_destructive(Default::default()).unwrap();
    save(&mut editor, true)
}

#[cfg(feature = "rendering")]
fn words_of(out: &[u8]) -> Vec<String> {
    let doc = PdfDocument::from_bytes(out.to_vec()).unwrap();
    doc.extract_text(0).unwrap().split_whitespace().map(String::from).collect()
}

/// The advance of `SECRET` in Helvetica at 12 pt.
const SECRET_WIDTH: f32 = 48.67;

/// The box of a match is the advance of its glyphs, not of the run.
#[test]
fn a_hit_is_as_wide_as_its_match_not_as_its_run() {
    let source = page_with("BT /F1 12 Tf 1 0 0 1 60 150 Tm (public SECRET public) Tj ET\n", "");
    let found = hits(&source, "SECRET");
    assert_eq!(found.len(), 1);
    let hit = &found[0];
    assert!((hit.bbox.width - SECRET_WIDTH).abs() < 1.0, "width {}", hit.bbox.width);
    assert!((hit.bbox.x - 94.68).abs() < 1.0, "x {}", hit.bbox.x);
    assert_eq!(hit.rects, [hit.bbox]);
}

#[cfg(feature = "rendering")]
/// A Dart battery cannot read the saved bytes for the redacted word on every
/// rotation with rotated content.
#[test]
fn a_hit_redacts_its_match_on_every_page_rotation() {
    let upright = "BT /F1 12 Tf 1 0 0 1 60 150 Tm (public SECRET public) Tj ET\n";
    let turned = "BT /F1 12 Tf 0 1 -1 0 200 60 Tm (public SECRET public) Tj ET\n";
    for rotate in [0, 90, 180, 270] {
        for (kind, content) in [("upright", upright), ("turned", turned)] {
            let source = page_with(content, &format!("/Rotate {rotate}"));
            let found = hits(&source, "SECRET");
            assert_eq!(found.len(), 1, "/Rotate {rotate} {kind}");
            let boxes: Vec<_> = found[0].rects.iter().map(corners).collect();
            let out = redact(&source, &boxes, "search_hits_rotate");
            assert_absent_everywhere(&out, b"SECRET", true);
            let words = words_of(&out);
            assert_eq!(
                words.iter().filter(|w| *w == "public").count(),
                2,
                "/Rotate {rotate} {kind}: {words:?} box {:?}",
                found[0].bbox
            );
        }
    }
}

#[cfg(feature = "rendering")]
/// A redaction of the hit takes nothing of the lines around it; a Dart
/// battery cannot set a leading this exactly.
#[test]
fn a_hit_leaves_the_lines_around_it_at_ordinary_leading() {
    let source = page_with(
        "BT /F1 12 Tf 1 0 0 1 60 180 Tm (above above above) Tj 1 0 0 1 60 165.6 Tm \
         (public SECRET public) Tj 1 0 0 1 60 151.2 Tm (below below below) Tj ET\n",
        "",
    );
    let found = hits(&source, "SECRET");
    assert_eq!(found.len(), 1);
    let out = redact(&source, &[corners(&found[0].bbox)], "search_hits_leading");
    let words = words_of(&out);
    for (word, count) in [("above", 3), ("public", 2), ("below", 3)] {
        assert_eq!(words.iter().filter(|w| *w == word).count(), count, "{words:?}");
    }
}

#[cfg(feature = "rendering")]
/// The same round trip at each leading from 1.1 to 1.5 em, on every page
/// rotation.
#[test]
fn a_hit_leaves_the_lines_around_it_at_every_leading_and_rotation() {
    round_trip_at_leadings(&[1.1, 1.2, 1.3, 1.4, 1.5]);
}

#[cfg(feature = "rendering")]
/// Text set solid: the ink of one line meets the ink of the next.
#[test]
#[ignore = "Helvetica's ink is one em tall, so at 1.0 em leading the boxes of two lines touch and \
            the redaction's 0.5 pt of padding takes the neighbour"]
fn a_hit_leaves_the_lines_around_it_when_they_are_set_solid() {
    round_trip_at_leadings(&[1.0]);
}

#[cfg(feature = "rendering")]
fn round_trip_at_leadings(leadings: &[f32]) {
    for rotate in [0, 90, 180, 270] {
        for &leading in leadings {
            let step = leading * 12.0;
            let (hit_at, below_at) = (180.0 - step, 180.0 - 2.0 * step);
            let source = page_with(
                &format!(
                    "BT /F1 12 Tf 1 0 0 1 60 180 Tm (above above above) Tj 1 0 0 1 60 {hit_at} \
                     Tm (public SECRET public) Tj 1 0 0 1 60 {below_at} Tm (below below below) \
                     Tj ET\n"
                ),
                &format!("/Rotate {rotate}"),
            );
            let found = hits(&source, "SECRET");
            assert_eq!(found.len(), 1, "/Rotate {rotate}, {leading} em");
            let boxes: Vec<_> = found[0].rects.iter().map(corners).collect();
            let words = words_of(&redact(&source, &boxes, "search_hits_leadings"));
            for (word, count) in [("above", 3), ("public", 2), ("below", 3), ("SECRET", 0)] {
                assert_eq!(
                    words.iter().filter(|w| *w == word).count(),
                    count,
                    "/Rotate {rotate}, {leading} em: {words:?}"
                );
            }
        }
    }
}

/// A rect is the line's ink: below the baseline for its descenders, and above
/// the x-height. Helvetica's x-height is 0.523 em.
#[test]
fn a_hit_reaches_from_the_descent_past_the_x_height() {
    let source = page_with("BT /F1 12 Tf 1 0 0 1 60 150 Tm (a gill b) Tj ET\n", "");
    let found = hits(&source, "gill");
    assert_eq!(found.len(), 1);
    let rect = found[0].bbox;
    assert!(rect.y < 150.0, "{rect:?}");
    assert!(rect.y + rect.height > 150.0 + 0.523 * 12.0, "{rect:?}");
    assert!(rect.height < 1.3 * 12.0, "{rect:?}");
}

/// The ink box rises with the glyphs of a run drawn turned or mirrored.
#[test]
fn a_hit_of_a_turned_or_mirrored_run_is_boxed_on_its_own_side() {
    // (text matrix, whether the glyphs rise along x, and toward plus or minus)
    for (matrix, along_x, up) in [
        ("1 0 0 1", false, 1.0_f32),
        ("1 0 0 -1", false, -1.0),
        ("0 1 -1 0", true, -1.0),
        ("0 -1 1 0", true, 1.0),
    ] {
        let source = page_with(&format!("BT /F1 12 Tf {matrix} 200 150 Tm (a gill b) Tj ET\\n"), "");
        let found = hits(&source, "gill");
        assert_eq!(found.len(), 1, "{matrix}");
        let rect = found[0].bbox;
        let (from, size, base) = if along_x {
            (rect.x, rect.width, 200.0)
        } else {
            (rect.y, rect.height, 150.0)
        };
        // How far the box reaches under and over the baseline, the glyphs' way up.
        let under = (from - base) * up;
        let over = (from + size - base) * up;
        let (under, over) = (under.min(over), under.max(over));
        assert!(under < -1.0 && over > 0.523 * 12.0 && over - under < 1.3 * 12.0, "{matrix}: {rect:?}");
    }
}

/// A match over two lines has a box on each, and nothing covers the text
/// between them.
#[test]
fn a_match_over_two_lines_has_one_box_for_each_line() {
    let source = page_with(
        "BT /F1 12 Tf 1 0 0 1 200 180 Tm (public SEC) Tj 1 0 0 1 60 160 Tm (RET public) Tj ET\n",
        "",
    );
    let found = hits(&source, "SEC RET");
    assert_eq!(found.len(), 1);
    let rects = &found[0].rects;
    assert_eq!(rects.len(), 2, "{rects:?}");
    for (rect, baseline) in rects.iter().zip([180.0, 160.0]) {
        assert!(rect.y < baseline && rect.y > baseline - 4.0, "{rects:?}");
    }
    assert!(rects[0].x > 230.0 && rects[0].width < 30.0, "{rects:?}");
    assert!((rects[1].x - 60.0).abs() < 0.1 && rects[1].width < 30.0, "{rects:?}");
    assert_eq!(found[0].bbox, rects[0].union(&rects[1]));
    #[cfg(feature = "rendering")]
    {
        let boxes: Vec<_> = rects.iter().map(corners).collect();
        let out = redact(&source, &boxes, "search_hits_two_lines");
        let words = words_of(&out);
        assert_eq!(words.iter().filter(|w| *w == "public").count(), 2, "{words:?}");
        assert!(!words.iter().any(|w| w.contains("SEC") || w.contains("RET")), "{words:?}");
    }
}

/// The space the index puts between two runs is no glyph, so a match of it
/// alone is no hit.
#[test]
fn a_match_of_separators_alone_is_no_hit() {
    let source = page_with(
        "BT /F1 12 Tf 1 0 0 1 60 150 Tm (one) Tj 1 0 0 1 200 150 Tm (two) Tj ET\n",
        "",
    );
    assert_eq!(hits(&source, " ").len(), 0);
    let mode = SearchMode { regex: true, ..SearchMode::default() };
    assert_eq!(search(&source, r"\s+", mode).len(), 0);
    assert_eq!(hits(&source, "one two").len(), 1);
}

/// Two cells of one row are two boxes, so nothing between them is covered.
#[test]
fn a_match_across_a_table_row_has_a_box_for_each_cell() {
    let source = page_with(
        "BT /F1 12 Tf 1 0 0 1 60 150 Tm (total) Tj 1 0 0 1 300 150 Tm (42) Tj ET\n",
        "",
    );
    let found = hits(&source, "total 42");
    assert_eq!(found.len(), 1);
    let rects = &found[0].rects;
    assert_eq!(rects.len(), 2, "{rects:?}");
    assert!(rects[0].x + rects[0].width < 100.0 && rects[1].x > 299.0, "{rects:?}");
}

/// A run with a kern in it and a word space is cut where its glyphs are.
#[test]
fn a_hit_after_a_kern_is_where_the_glyphs_are() {
    let source = page_with(
        "BT /F1 12 Tf 1 0 0 1 60 150 Tm [(pub) -500 (lic) -250 (SECRET)] TJ ET\n",
        "",
    );
    let found = hits(&source, "SECRET");
    assert_eq!(found.len(), 1);
    // `public` is 2890 units less its space, and the kerns add 750.
    let x = 60.0 + (2612.0 + 750.0) * 0.012;
    assert!((found[0].bbox.x - x).abs() < 1.0, "x {} not {x}", found[0].bbox.x);
    assert!((found[0].bbox.width - SECRET_WIDTH).abs() < 1.0, "{:?}", found[0].bbox);
}

/// A space glyph narrower than the gap after it does not pull the run that
/// follows back onto it.
#[test]
fn a_hit_after_a_gap_wider_than_its_space_is_where_the_glyphs_are() {
    // A second `Tm` on the line, and a matrix that scales the run.
    for content in [
        "BT /F1 12 Tf 1 0 0 1 60 150 Tm (public ) Tj 1 0 0 1 100 150 Tm (SECRET) Tj ET\n",
        "BT /F1 1 Tf 12 0 0 12 60 150 Tm (public ) Tj 12 0 0 12 100 150 Tm (SECRET) Tj ET\n",
    ] {
        let found = hits(&page_with(content, ""), "SECRET");
        assert_eq!(found.len(), 1, "{content}");
        assert!((found[0].bbox.x - 100.0).abs() < 0.5, "x {} of {content}", found[0].bbox.x);
    }
}

/// A hit in a field's value is the field's box.
#[test]
fn a_hit_in_a_field_value_is_the_fields_box() {
    let source = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Annots [4 0 R] >>"),
        obj(
            4,
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (f) /V (a SECRET value) \
             /Rect [20 150 220 170] /F 4 /DA (/Helv 12 Tf 0 g) >>",
        ),
    ]);
    let found = hits(&source, "SECRET");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].rects, [Rect::new(20.0, 150.0, 200.0, 20.0)]);
}

/// A document whose page `i` shows `contents[i]` in Helvetica.
fn pages_of_content(contents: &[String]) -> PdfDocument {
    let count = contents.len() as u32;
    let kids: String = (0..count).map(|i| format!("{} 0 R ", 10 + i)).collect();
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, &format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>")),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ];
    for (i, content) in (0..count).zip(contents) {
        objects.push(obj(
            10 + i,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 3000] \
                 /Resources << /Font << /F1 5 0 R >> >> /Contents {} 0 R >>",
                10 + count + i
            ),
        ));
        objects.push(stream(10 + count + i, content.as_bytes()));
    }
    PdfDocument::from_bytes(write_pdf(&objects)).unwrap()
}

fn limited(doc: &mut PdfDocument, query: &str, limit: Option<usize>) -> (usize, bool) {
    let mode = SearchMode { limit, ..SearchMode::default() };
    let found = search_text(doc, query, mode, None, &CancelCheck::none()).unwrap();
    (found.hits.len(), found.truncated)
}

/// The cut is said when, and only when, a match was left out. A Dart battery
/// cannot build pages of an exact number of matches as cheaply.
#[test]
fn a_search_says_that_it_cut_when_a_match_was_left_out() {
    let mut full = String::from("BT /F1 1 Tf 12 TL 1 0 0 1 0 2990 Tm ");
    for _ in 0..200 {
        full += "(eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee) ' ";
    }
    full += "ET\n";
    let one = "BT /F1 12 Tf 20 150 Td (e) Tj ET\n".to_string();

    let mut exactly = pages_of_content(std::slice::from_ref(&full));
    assert_eq!(limited(&mut exactly, "e", Some(10_000)), (10_000, false));
    let mut one_more = pages_of_content(&[full, one]);
    assert_eq!(limited(&mut one_more, "e", Some(10_000)), (10_000, true));
    assert_eq!(limited(&mut one_more, "e", None), (10_001, false));
}

/// No page is read once a match past the limit is found. The page indexes a
/// document holds are not on the wire.
#[test]
fn a_search_past_its_limit_reads_no_later_page() {
    let contents: Vec<String> =
        (0..10).map(|i| format!("BT /F1 12 Tf 20 150 Td (word {i}) Tj ET\n")).collect();
    let mut doc = pages_of_content(&contents);
    assert_eq!(limited(&mut doc, "word", Some(2)), (2, true));
    assert_eq!(doc.search_indexed_pages(), 3);
}

/// A search of some pages reads those pages alone, in one pass.
#[test]
fn a_search_of_some_pages_reads_only_them() {
    let contents: Vec<String> =
        (0..10).map(|i| format!("BT /F1 12 Tf 20 150 Td (word {i}) Tj ET\n")).collect();
    let mut doc = pages_of_content(&contents);
    let found = search_text(
        &mut doc,
        "word",
        SearchMode::default(),
        Some(&[2, 3, 7]),
        &CancelCheck::none(),
    )
    .unwrap()
    .hits;
    assert_eq!(found.iter().map(|h| h.page).collect::<Vec<_>>(), [2, 3, 7]);
    assert_eq!(doc.search_indexed_pages(), 3);
}

fn whole_words(content: &str, query: &str, regex: bool) -> usize {
    let mode = SearchMode { regex, whole_word: true, ..SearchMode::default() };
    search(&page_with(content, ""), query, mode).len()
}

/// Whole word asks what stands next to the match with one test, whatever the
/// match ends on.
#[test]
fn a_whole_word_ends_where_the_word_characters_do() {
    let area = "BT /F1 12 Tf 60 150 Td (5 m\\262 of) Tj ET\n";
    let run_on = "BT /F1 12 Tf 60 150 Td (5 m\\262x) Tj ET\n";
    assert_eq!(whole_words(area, "m\u{b2}", false), 1);
    assert_eq!(whole_words(run_on, "m\u{b2}", false), 0);
    assert_eq!(whole_words(area, "m\u{b2}", true), 1);
    let symbol = "BT /F1 12 Tf 60 150 Td (we use C++ daily) Tj ET\n";
    assert_eq!(whole_words(symbol, "C++", false), 1);
    assert_eq!(whole_words(symbol, r"C\+\+", true), 1);
}

/// A pattern too large to build once the options are on it is the caller's
/// mistake, as a pattern that does not parse is.
#[test]
fn a_pattern_too_large_to_build_is_the_callers_mistake() {
    let source = page_with("BT /F1 12 Tf 60 150 Td (kkk) Tj ET\n", "");
    let mut doc = PdfDocument::from_bytes(source).unwrap();
    let ci = |p: &str| regex::RegexBuilder::new(p).case_insensitive(true).build();
    let pattern = std::iter::successors(Some(1000_u32), |n| (*n < 1_000_000).then(|| n * 6 / 5))
        .map(|n| format!("(?:k){{{n}}}"))
        .find(|p| regex::Regex::new(p).is_ok() && ci(p).is_err())
        .expect("a pattern the option makes too large");
    let mode = SearchMode { regex: true, case_sensitive: false, ..SearchMode::default() };
    let refused = search_text(&mut doc, &pattern, mode, None, &CancelCheck::none());
    assert!(matches!(refused, Err(Error::InvalidOperation(_))), "{:?}", refused.err());
}

/// A word drawn in two fonts is the words `extract_text` gives.
#[test]
fn a_word_drawn_in_two_fonts_reads_in_search_as_in_text() {
    let source = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R \
             /Resources << /Font << /F1 5 0 R /F2 6 0 R >> >> >>",
        ),
        stream(4, b"BT /F1 12 Tf 20 150 Td (Hyper) Tj /F2 12 Tf (text) Tj ET"),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        obj(6, "<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman >>"),
    ]);
    let doc = PdfDocument::from_bytes(source.clone()).unwrap();
    let text = doc.extract_text(0).unwrap();
    let joined = text.split_whitespace().any(|w| w == "Hypertext");
    assert_eq!(hits(&source, "Hypertext").len(), usize::from(joined), "{text:?}");
}

/// The bytes the index of a page takes, which its cache holds at most
/// [`SEARCH_INDEX_BYTES`](crate::host::font_budget::SEARCH_INDEX_BYTES) of:
/// a page of 5,000 glyphs in 100 lines, and one of 600 short runs. No Dart
/// battery can observe the cache's entries.
#[test]
fn the_index_of_a_page_takes_its_declared_bytes() {
    let mut dense = String::from("BT /F1 6 Tf 7 TL 20 780 Td ");
    for _ in 0..100 {
        dense += "(lorem ipsum dolor sit amet consectetur adipiscing) ' ";
    }
    dense += "ET";
    let mut words = String::from("BT /F1 9 Tf ");
    for row in 0..60 {
        for column in 0..10 {
            words += &format!("1 0 0 1 {} {} Tm (word) Tj ", 20 + column * 55, 750 - row * 12);
        }
    }
    words += "ET";
    for (content, most) in [(dense, 28_295), (words, 34_295)] {
        let doc = pages_of_content(std::slice::from_ref(&content));
        let bytes = doc.search_page_index(0).unwrap().bytes();
        assert!(bytes <= most, "{bytes} bytes");
    }
}
