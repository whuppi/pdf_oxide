//! Text search implementation with regex support.
//!
//! Provides text search functionality that tracks positions, allowing
//! matches to be highlighted or processed with their bounding boxes.

use crate::document::PdfDocument;
use crate::error::{Error, Result};
use crate::geometry::Rect;
use crate::layout::TextSpan;
use regex::{Regex, RegexBuilder};

/// A search result with position information.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SearchResult {
    /// Page number (0-indexed) where the match was found
    pub page: usize,
    /// The matched text
    pub text: String,
    /// The smallest box that holds every one of [`Self::span_boxes`], in the
    /// page's user space.
    pub bbox: Rect,
    /// Start index in the extracted text
    pub start_index: usize,
    /// End index in the extracted text
    pub end_index: usize,
    /// One box for each line the match touches, from its first character on
    /// the line to its last, in the page's user space whatever its `/Rotate`.
    pub span_boxes: Vec<Rect>,
}

/// Options for text search.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct SearchOptions {
    /// Case insensitive search
    pub case_insensitive: bool,
    /// Treat pattern as literal text (not regex)
    pub literal: bool,
    /// Match whole words only
    pub whole_word: bool,
    /// Maximum number of results (0 = unlimited)
    pub max_results: usize,
    /// Page range to search (None = all pages)
    pub page_range: Option<(usize, usize)>,
}

impl SearchOptions {
    /// Create new default search options.
    pub fn new() -> Self {
        Self::default()
    }

    /// Enable case-insensitive search.
    pub fn case_insensitive() -> Self {
        Self {
            case_insensitive: true,
            ..Default::default()
        }
    }

    /// Set case sensitivity.
    pub fn with_case_insensitive(mut self, value: bool) -> Self {
        self.case_insensitive = value;
        self
    }

    /// Treat pattern as literal text (escape regex special characters).
    pub fn with_literal(mut self, value: bool) -> Self {
        self.literal = value;
        self
    }

    /// Match whole words only.
    pub fn with_whole_word(mut self, value: bool) -> Self {
        self.whole_word = value;
        self
    }

    /// Limit the number of results.
    pub fn with_max_results(mut self, max: usize) -> Self {
        self.max_results = max;
        self
    }

    /// Search only within a page range (inclusive).
    pub fn with_page_range(mut self, start: usize, end: usize) -> Self {
        self.page_range = Some((start, end));
        self
    }
}

/// Lightweight per-page search index: the page text, the run of each stretch
/// of it and where along its run each character starts and ends.
///
/// Caching this projection instead of the full spans is cheap enough to retain
/// for every page across repeated `search()` calls on the same document (see
/// `PdfDocument::search_index`).
pub(crate) struct SearchPageIndex {
    full_text: String,
    /// `(start, end)` in `full_text` of each run, in order.
    span_positions: Vec<(u32, u32)>,
    runs: Vec<Run>,
    /// Where the glyph of each character of a run that keeps advances ends,
    /// along the run's writing axis from its origin; it starts where the one
    /// before ends, the first at 0.
    ends: Vec<f32>,
}

/// Where a run of text sits in the page's user space: its box starts at
/// `origin`, the glyphs run along `degrees` and the box rises `height` across
/// them (on the other side for a mirrored run).
struct Run {
    origin: (f32, f32),
    height: f32,
    degrees: f32,
    mirrored: bool,
    /// Where the run's characters start in the index's `ends`; [`WHOLE`] for
    /// a run that is one box, its `width` wide.
    first: u32,
    width: f32,
}

/// The `first` of a run that keeps no advances.
const WHOLE: u32 = u32::MAX;

impl SearchPageIndex {
    // ── pdf_manipulator patch: the cache that keeps the index is bounded by the bytes it takes ──
    /// The bytes the index takes.
    pub(crate) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.full_text.capacity()
            + self.span_positions.capacity() * std::mem::size_of::<(u32, u32)>()
            + self.runs.capacity() * std::mem::size_of::<Run>()
            + self.ends.capacity() * std::mem::size_of::<f32>()
    }
    // ── end pdf_manipulator patch ──

    /// The index of spans whose boxes are in the page's user space.
    pub(crate) fn from_spans(spans: &[TextSpan]) -> Self {
        let (mut full_text, positions) = TextSearcher::build_text_with_positions(spans);
        full_text.shrink_to_fit();
        let span_positions = positions
            .iter()
            .map(|&(start, end, _)| (start as u32, end as u32))
            .collect();
        let mut ends = Vec::new();
        let runs = spans
            .iter()
            .map(|s| {
                let first = push_ends(s, &mut ends);
                let (origin, height) = ink_box(s);
                Run {
                    origin,
                    height,
                    degrees: s.rotation_degrees,
                    mirrored: s.mirrored,
                    first,
                    width: s.bbox.width,
                }
            })
            .collect();
        ends.shrink_to_fit();
        Self {
            full_text,
            span_positions,
            runs,
            ends,
        }
    }

    /// The boxes of the match at `full_text[start..end]`, one for each line it
    /// touches.
    fn line_boxes(&self, start: usize, end: usize) -> Vec<Rect> {
        let mut lines: Vec<Line> = Vec::new();
        let first = self
            .span_positions
            .partition_point(|&(_, span_end)| span_end as usize <= start);
        for (run, &(span_start, span_end)) in self.span_positions.iter().enumerate().skip(first) {
            let (span_start, span_end) = (span_start as usize, span_end as usize);
            if span_start >= end {
                break;
            }
            let (from, to) = (start.max(span_start), end.min(span_end));
            let taken = self.full_text[from..to].chars().count();
            if taken == 0 {
                continue;
            }
            let run = &self.runs[run];
            let (x0, x1) = if run.first == WHOLE {
                (0.0, run.width)
            } else {
                let skipped = self.full_text[span_start..from].chars().count();
                let at = run.first as usize + skipped;
                let mut before = if skipped == 0 { 0.0 } else { self.ends[at - 1] };
                let (mut x0, mut x1) = (f32::MAX, f32::MIN);
                for &to_here in &self.ends[at..at + taken] {
                    x0 = x0.min(before).min(to_here);
                    x1 = x1.max(before).max(to_here);
                    before = to_here;
                }
                (x0, x1)
            };
            let piece = Line::of(run, x0, x1);
            match lines.last_mut() {
                Some(line) if line.holds(&piece) => line.join(&piece),
                _ => lines.push(piece),
            }
        }
        lines.iter().map(Line::rect).collect()
    }
}

/// The box of `span` across its line, as where it starts and how high it is:
/// the ink of its fonts, or the whole box for text with no advances (a field,
/// an annotation). The start moves from the baseline along the line's normal.
fn ink_box(span: &TextSpan) -> ((f32, f32), f32) {
    let (x, y, height) = (span.bbox.x, span.bbox.y, span.bbox.height);
    if span.char_widths.is_empty() {
        return ((x, y), height);
    }
    let ink = span.ink.map_or(crate::fonts::ink::InkExtent::EM, crate::fonts::ink::SpanInk::extent);
    let below = (span.text_rise + ink.bottom) * height;
    let below = if span.mirrored { -below } else { below };
    let (sin, cos) = span.rotation_degrees.to_radians().sin_cos();
    ((x - below * sin, y + below * cos), (ink.top - ink.bottom) * height)
}

/// Appends where each character the index holds for `span` ends, and says
/// where they start: a glyph's own where the span keeps its advances, or
/// [`WHOLE`] for text whose characters do not stand in the order of their
/// glyphs (right to left), vertical text, and text that has no advances (a
/// field, an annotation). The letters of a ligature share its width.
fn push_ends(span: &TextSpan, ends: &mut Vec<f32>) -> u32 {
    let per_glyph = span.wmode == 0
        && !span.rtl_draw_logical
        && span.char_widths.len() == span.text.chars().count()
        && (span.text.is_ascii()
            || !span
                .text
                .chars()
                .any(|c| crate::text::rtl_detector::is_rtl_text(c as u32)));
    if !per_glyph {
        return WHOLE;
    }
    let first = ends.len() as u32;
    let mut x = 0.0;
    for (i, c) in span.text.chars().enumerate() {
        let letters = if c.is_ascii() {
            1
        } else {
            crate::text::ligature_processor::get_ligature_components(c)
                .map_or(1, |l| l.chars().count())
        };
        for letter in 1..=letters {
            ends.push(x + span.char_widths[i] * letter as f32 / letters as f32);
        }
        x += span.char_widths[i];
    }
    first
}

/// A match's piece of one line, in a frame turned by `degrees` so that the
/// line runs along `u` and rises along `v`.
struct Line {
    degrees: f32,
    mirrored: bool,
    u: (f32, f32),
    v: (f32, f32),
}

impl Line {
    fn of(run: &Run, x0: f32, x1: f32) -> Self {
        let (sin, cos) = run.degrees.to_radians().sin_cos();
        let (ox, oy) = run.origin;
        let (u, v) = (ox * cos + oy * sin, oy * cos - ox * sin);
        let across = if run.mirrored {
            (v - run.height, v)
        } else {
            (v, v + run.height)
        };
        Self {
            degrees: run.degrees,
            mirrored: run.mirrored,
            u: (u + x0, u + x1),
            v: across,
        }
    }

    /// Whether `piece` is on this line: the same direction, more than half of
    /// the lower of the two heights shared, and no wider a gap between them
    /// than that height, so that two cells of a table row stay two boxes.
    fn holds(&self, piece: &Line) -> bool {
        let shared = self.v.1.min(piece.v.1) - self.v.0.max(piece.v.0);
        let lower = (self.v.1 - self.v.0).min(piece.v.1 - piece.v.0);
        let gap = (piece.u.0 - self.u.1).max(self.u.0 - piece.u.1);
        self.degrees == piece.degrees
            && self.mirrored == piece.mirrored
            && shared > lower * 0.5
            && gap <= lower
    }

    fn join(&mut self, piece: &Line) {
        self.u = (self.u.0.min(piece.u.0), self.u.1.max(piece.u.1));
        self.v = (self.v.0.min(piece.v.0), self.v.1.max(piece.v.1));
    }

    /// The upright box that holds the line's corners in user space.
    fn rect(&self) -> Rect {
        let (sin, cos) = self.degrees.to_radians().sin_cos();
        let corners = [
            (self.u.0, self.v.0),
            (self.u.1, self.v.0),
            (self.u.0, self.v.1),
            (self.u.1, self.v.1),
        ]
        .map(|(u, v)| (u * cos - v * sin, u * sin + v * cos));
        let (x0, y0) = corners
            .iter()
            .fold((f32::MAX, f32::MAX), |(x, y), c| (x.min(c.0), y.min(c.1)));
        let (x1, y1) = corners
            .iter()
            .fold((f32::MIN, f32::MIN), |(x, y), c| (x.max(c.0), y.max(c.1)));
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }
}

/// Text searcher for PDF documents.
pub struct TextSearcher;

impl TextSearcher {
    /// Search for text in a PDF document.
    ///
    /// # Arguments
    ///
    /// * `doc` - The PDF document to search
    /// * `pattern` - The regex pattern to search for
    /// * `options` - Search options
    ///
    /// # Returns
    ///
    /// Vector of search results with positions.
    pub fn search(
        doc: &PdfDocument,
        pattern: &str,
        options: &SearchOptions,
    ) -> Result<Vec<SearchResult>> {
        Self::search_cancellable(doc, pattern, options, &crate::cancel::CancelCheck::none())
    }

    // ── pdf_manipulator patch: cancel between pages ──
    /// Like [`search`](Self::search), but stops with the cancelled error
    /// before each page once `cancel` reports cancelled.
    pub fn search_cancellable(
        doc: &PdfDocument,
        pattern: &str,
        options: &SearchOptions,
        cancel: &crate::cancel::CancelCheck,
    ) -> Result<Vec<SearchResult>> {
        // Determine page range
        let page_count = doc.page_count()?;
        let (start_page, end_page) = options
            .page_range
            .unwrap_or((0, page_count.saturating_sub(1)));

        let end_page = end_page.min(page_count.saturating_sub(1));

        Self::search_pages_cancellable(doc, pattern, options, start_page..=end_page, cancel)
    }

    /// Like [`search_cancellable`](Self::search_cancellable) over `pages` in
    /// their order, whatever [`SearchOptions::page_range`] says.
    pub fn search_pages_cancellable(
        doc: &PdfDocument,
        pattern: &str,
        options: &SearchOptions,
        pages: impl IntoIterator<Item = usize>,
        cancel: &crate::cancel::CancelCheck,
    ) -> Result<Vec<SearchResult>> {
        let regex = Self::build_regex(pattern, options)?;
        let mut results = Vec::new();

        for page in pages {
            cancel.check()?;
            let page_results = Self::search_page_cancellable(doc, page, &regex, options, cancel)?;
            results.extend(page_results);

            // Check result limit
            if options.max_results > 0 && results.len() >= options.max_results {
                results.truncate(options.max_results);
                break;
            }
        }

        Ok(results)
    }
    // ── end pdf_manipulator patch ──

    /// Search for text on a specific page.
    pub fn search_page(
        doc: &PdfDocument,
        page: usize,
        regex: &Regex,
        options: &SearchOptions,
    ) -> Result<Vec<SearchResult>> {
        // ── pdf_manipulator patch: the cancellable twin does the work ──
        Self::search_page_cancellable(doc, page, regex, options, &crate::cancel::CancelCheck::none())
        // ── end pdf_manipulator patch ──
    }

    // ── pdf_manipulator patch: a cancel stops the page's extraction ──
    /// [`search_page`](Self::search_page) that stops with the cancelled error
    /// once `cancel` reports cancelled.
    pub fn search_page_cancellable(
        doc: &PdfDocument,
        page: usize,
        regex: &Regex,
        options: &SearchOptions,
        cancel: &crate::cancel::CancelCheck,
    ) -> Result<Vec<SearchResult>> {
        // ── end pdf_manipulator patch ──
        // Reuse the page's cached search index (page text + span boxes) if a
        // prior search() built it, instead of re-extracting the page.
        // ── pdf_manipulator patch: the page's operators poll the cancel check ──
        let index = doc.search_page_index_cancellable(page, cancel)?;
        // ── end pdf_manipulator patch ──

        let mut results = Vec::new();

        for mat in regex.find_iter(&index.full_text) {
            let start = mat.start();
            let end = mat.end();
            // A match of no characters is no hit.
            if start == end {
                continue;
            }
            let matched_text = mat.as_str().to_string();

            // A page can hold thousands of matches.
            if results.len() % 1024 == 1023 {
                cancel.check()?;
            }
            let span_boxes = index.line_boxes(start, end);
            // A match of the spaces the index put between runs alone touches
            // no glyph, so it is no hit.
            if span_boxes.is_empty() {
                continue;
            }
            let bbox = span_boxes
                .iter()
                .copied()
                .reduce(|a, b| a.union(&b))
                .unwrap_or_else(|| Rect::new(0.0, 0.0, 0.0, 0.0));

            results.push(SearchResult {
                page,
                text: matched_text,
                bbox,
                start_index: start,
                end_index: end,
                span_boxes,
            });

            // Check result limit
            if options.max_results > 0 && results.len() >= options.max_results {
                break;
            }
        }

        Ok(results)
    }

    /// Build regex from pattern and options.
    fn build_regex(pattern: &str, options: &SearchOptions) -> Result<Regex> {
        let mut pattern_str = if options.literal {
            regex::escape(pattern)
        } else {
            pattern.to_string()
        };

        if options.whole_word {
            // A boundary asked of the whole expression needs a group, or an
            // alternation puts it on the first branch and the last alone. A
            // comment of an `x` expression eats the `)` unless a line ends it.
            if !options.literal {
                pattern_str = if Regex::new(&format!("(?:{pattern_str})")).is_ok() {
                    format!("(?:{pattern_str})")
                } else {
                    format!("(?:{pattern_str}\n)")
                };
            }
            // ── pdf_manipulator patch: a match does not run into a word character ──
            // A half boundary asks only what stands outside the match, so a
            // query that ends on a symbol or a number is found at a space. A
            // literal that starts or ends on a symbol has no word edge there:
            // `C++` matches `C++x`.
            let is_word = |c: char| {
                static WORD: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
                let word = WORD.get_or_init(|| Regex::new(r"^\w$").expect("a fixed pattern"));
                c.is_alphanumeric() || word.is_match(c.encode_utf8(&mut [0; 4]))
            };
            let (lead, trail) = if options.literal {
                (
                    pattern.chars().next().is_some_and(is_word),
                    pattern.chars().next_back().is_some_and(is_word),
                )
            } else {
                (true, true)
            };
            pattern_str = format!(
                "{}{}{}",
                if lead { r"\b{start-half}" } else { "" },
                pattern_str,
                if trail { r"\b{end-half}" } else { "" }
            );
            // ── end pdf_manipulator patch ──
        }

        RegexBuilder::new(&pattern_str)
            .case_insensitive(options.case_insensitive)
            .build()
            // ── pdf_manipulator patch: an expression that does not build is the caller's mistake ──
            .map_err(|e| {
                Error::InvalidOperation(format!(
                    "search query {pattern:?} is not a valid regular expression: {e}"
                ))
            })
            // ── end pdf_manipulator patch ──
    }

    /// Build concatenated text with position tracking.
    ///
    /// Returns the full text and a vector of (start_pos, end_pos, span_index)
    /// for each span.
    fn build_text_with_positions(spans: &[TextSpan]) -> (String, Vec<(usize, usize, usize)>) {
        let mut full_text = String::new();
        let mut positions = Vec::new();

        for (idx, span) in spans.iter().enumerate() {
            let start = full_text.len();
            // ── pdf_manipulator patch: a ligature is its letters, as the page's text reads ──
            for c in span.text.chars() {
                match crate::text::ligature_processor::get_ligature_components(c) {
                    Some(letters) => full_text.push_str(letters),
                    None => full_text.push(c),
                }
            }
            // ── end pdf_manipulator patch ──
            let end = full_text.len();
            positions.push((start, end, idx));

            // Add space between spans if needed
            if separator_follows(spans, idx) {
                full_text.push(' ');
            }
        }

        (full_text, positions)
    }
}

/// Whether the page text holds a space after span `i`.
fn separator_follows(spans: &[TextSpan], i: usize) -> bool {
    i + 1 < spans.len()
        && !spans[i].text.ends_with(' ')
        && !PdfDocument::runs_join(&spans[i], &spans[i + 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_search_options_default() {
        let opts = SearchOptions::default();
        assert!(!opts.case_insensitive);
        assert!(!opts.literal);
        assert!(!opts.whole_word);
        assert_eq!(opts.max_results, 0);
        assert!(opts.page_range.is_none());
    }

    #[test]
    fn test_search_options_builder() {
        let opts = SearchOptions::new()
            .with_case_insensitive(true)
            .with_literal(true)
            .with_whole_word(true)
            .with_max_results(10)
            .with_page_range(0, 5);

        assert!(opts.case_insensitive);
        assert!(opts.literal);
        assert!(opts.whole_word);
        assert_eq!(opts.max_results, 10);
        assert_eq!(opts.page_range, Some((0, 5)));
    }

    #[test]
    fn test_build_regex_simple() {
        let opts = SearchOptions::default();
        let regex = TextSearcher::build_regex("hello", &opts).unwrap();
        assert!(regex.is_match("hello world"));
        assert!(!regex.is_match("HELLO world"));
    }

    #[test]
    fn test_build_regex_case_insensitive() {
        let opts = SearchOptions::case_insensitive();
        let regex = TextSearcher::build_regex("hello", &opts).unwrap();
        assert!(regex.is_match("hello world"));
        assert!(regex.is_match("HELLO world"));
        assert!(regex.is_match("HeLLo world"));
    }

    #[test]
    fn test_build_regex_literal() {
        let opts = SearchOptions::new().with_literal(true);
        let regex = TextSearcher::build_regex("a.b", &opts).unwrap();
        assert!(regex.is_match("a.b"));
        assert!(!regex.is_match("axb")); // Without literal, . would match any char
    }

    #[test]
    fn test_build_regex_whole_word() {
        let opts = SearchOptions::new().with_whole_word(true);
        let regex = TextSearcher::build_regex("cat", &opts).unwrap();
        assert!(regex.is_match("the cat sat"));
        assert!(!regex.is_match("category"));
        assert!(!regex.is_match("concatenate"));
    }

    #[test]
    fn test_build_text_with_positions() {
        let spans = vec![
            TextSpan {
                provenance: None,
                text_rise: 0.0,
                artifact_type: None,
                text: "Hello".to_string(),
                bbox: Rect::new(0.0, 0.0, 50.0, 12.0),
                // ── pdf_manipulator patch: the name of a span's font is shared ──
                font_name: "Arial".into(),
                // ── end pdf_manipulator patch ──
                font_size: 12.0,
                font_weight: crate::layout::FontWeight::Normal,
                is_italic: false,
                is_monospace: false,
                color: crate::layout::Color {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                },
                mcid: None,
                mcid_scope: None,
                sequence: 0,
                split_boundary_before: false,
                offset_semantic: false,
                char_spacing: 0.0,
                word_spacing: 0.0,
                horizontal_scaling: 100.0,
                primary_detected: false,
                char_widths: vec![],
                char_x_offsets: Vec::new(),
                heading_level: None,
                rotation_degrees: 0.0,
                wmode: 0,
                rtl_draw_logical: false,
                mirrored: false,
                page_rotation_applied: 0,
                ink: None,
            },
            TextSpan {
                provenance: None,
                text_rise: 0.0,
                artifact_type: None,
                text: "World".to_string(),
                bbox: Rect::new(55.0, 0.0, 105.0, 12.0),
                // ── pdf_manipulator patch: the name of a span's font is shared ──
                font_name: "Arial".into(),
                // ── end pdf_manipulator patch ──
                font_size: 12.0,
                font_weight: crate::layout::FontWeight::Normal,
                is_italic: false,
                is_monospace: false,
                color: crate::layout::Color {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                },
                mcid: None,
                mcid_scope: None,
                sequence: 1,
                split_boundary_before: false,
                offset_semantic: false,
                char_spacing: 0.0,
                word_spacing: 0.0,
                horizontal_scaling: 100.0,
                primary_detected: false,
                char_widths: vec![],
                char_x_offsets: Vec::new(),
                heading_level: None,
                rotation_degrees: 0.0,
                wmode: 0,
                rtl_draw_logical: false,
                mirrored: false,
                page_rotation_applied: 0,
                ink: None,
            },
        ];

        let (text, positions) = TextSearcher::build_text_with_positions(&spans);

        assert_eq!(text, "Hello World");
        assert_eq!(positions.len(), 2);
        assert_eq!(positions[0], (0, 5, 0)); // "Hello" at 0-5
        assert_eq!(positions[1], (6, 11, 1)); // "World" at 6-11 (after space)
    }
}
