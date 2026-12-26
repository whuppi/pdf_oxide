//! Text the standard fonts cannot encode, drawn with the instance's fallbacks.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! A builder page draws text in a standard font, whose WinAnsi encoding has
//! no glyph for Greek, Cyrillic, Han, Hangul, emoji and most of the rest, and
//! upstream wrote `?` for each. Three steps replace that:
//!
//! 1. **At the call that writes the text** ([`check_text`]), a character the
//!    standard font cannot encode needs a face of the executor's font env
//!    whose character map covers it and whose licence allows embedding a
//!    subset: a fallback in the order the caller listed them, then the
//!    standard sans (Liberation Sans, which covers Greek, Cyrillic and Latin
//!    Extended). A character no fallback covers fails the call with
//!    `FontMissing`, naming the font and the characters; a character of a
//!    script that needs shaping fails it with `Unsupported`, naming the
//!    script, since a naive glyph per character would be wrong text.
//! 2. **When a paragraph is laid out** ([`wrap_paragraph`]), lines are broken
//!    with the width of each character in the face that draws it, and between
//!    Han, kana and Hangul characters, which have no spaces. The standard
//!    layout measures every character in the standard font and breaks only at
//!    whitespace, so a line of Japanese would never wrap.
//! 3. **When the document is built** ([`Router`]), every `ShowText` a content
//!    stream holds whose font cannot encode a character splits into runs, each
//!    shown from the face that draws it. A fallback is embedded once, as a
//!    subset the writer names by the face's own PostScript name.
//!
//! Runs are laid out left to right, one glyph per character.

use crate::error::{Error, Result};
use crate::fonts::encoding::{math_alphanumeric_base, unicode_to_winansi};
use crate::host::font_env;
use crate::writer::{ContentStreamOp, FontManager, FontWeight};
use std::borrow::Cow;
use std::sync::Arc;

/// Whether the standard fonts' encoding has a glyph for `c`.
pub(crate) fn encodable(c: char) -> bool {
    let cp = math_alphanumeric_base(c as u32).unwrap_or(c as u32);
    unicode_to_winansi(cp).is_some()
}

/// Whether `text` holds a character the standard fonts cannot encode.
pub(crate) fn needs_fallback(text: &str) -> bool {
    !text.chars().all(encodable)
}

/// Whether `c` draws nothing of itself, so no font has to hold it: the code
/// points Unicode marks default-ignorable that text carries, such as joiners,
/// the zero-width space, the byte-order mark, direction marks and variation
/// selectors.
pub(crate) fn ignorable(c: char) -> bool {
    matches!(c as u32,
        0x034F | 0x180B..=0x180E | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064
        | 0x2066..=0x206F | 0xFE00..=0xFE0F | 0xFEFF | 0xE0000..=0xE0FFF)
}

/// `text` as it is drawn: a letter and the mark after it put together where a
/// font holds them as one, without the characters that draw nothing. No
/// character is replaced by another: NFC would turn a compatibility ideograph
/// into the unified one, a different glyph.
fn composed(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars().filter(|&c| !ignorable(c)) {
        match out.pop() {
            Some(last) => match unicode_normalization::char::compose(last, c) {
                Some(one) => out.push(one),
                None => {
                    out.push(last);
                    out.push(c);
                },
            },
            None => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// Whether a zero-width joiner makes one picture of emoji on both sides of it.
fn joins_emoji(text: &str) -> bool {
    let pictograph = |c: char| matches!(c as u32, 0x2600..=0x27BF | 0x1F000..=0x1FAFF);
    let mut before = false;
    let mut joined = false;
    for c in text.chars() {
        match c {
            '\u{200d}' => joined = before,
            // A selector or a skin tone belongs to the emoji before it.
            '\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}' => {},
            c => {
                if joined && pictograph(c) {
                    return true;
                }
                joined = false;
                before = pictograph(c);
            },
        }
    }
    false
}

/// The script of `c` when its text needs shaping to be right: joining and
/// reordering (Arabic, Hebrew and their kin), vowel signs and conjuncts
/// (the Indic scripts), stacked marks (Thai, Lao, Tibetan, Myanmar, Khmer).
pub(crate) fn script_needing_shaping(c: char) -> Option<&'static str> {
    let cp = c as u32;
    Some(match cp {
        0x0590..=0x05FF | 0xFB1D..=0xFB4F => "Hebrew",
        0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => "Arabic",
        0x0700..=0x074F => "Syriac",
        0x0780..=0x07BF => "Thaana",
        0x07C0..=0x07FF => "NKo",
        0x0900..=0x097F => "Devanagari",
        0x0980..=0x09FF => "Bengali",
        0x0A00..=0x0A7F => "Gurmukhi",
        0x0A80..=0x0AFF => "Gujarati",
        0x0B00..=0x0B7F => "Oriya",
        0x0B80..=0x0BFF => "Tamil",
        0x0C00..=0x0C7F => "Telugu",
        0x0C80..=0x0CFF => "Kannada",
        0x0D00..=0x0D7F => "Malayalam",
        0x0D80..=0x0DFF => "Sinhala",
        0x0E00..=0x0E7F => "Thai",
        0x0E80..=0x0EFF => "Lao",
        0x0F00..=0x0FFF => "Tibetan",
        0x1000..=0x109F => "Myanmar",
        0x1780..=0x17FF | 0x19E0..=0x19FF => "Khmer",
        0x1800..=0x18AF => "Mongolian",
        _ => return None,
    })
}

/// Whether a line may break before or after `c` without a space: a Han,
/// kana or Hangul character, or a fullwidth form.
fn breaks_freely(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF
        | 0xFF00..=0xFFEF | 0x20000..=0x2FFFF)
}

/// Bold and italic of a standard font by its name, from the engine's own
/// table of the standard fonts. A name the table does not hold is plain.
fn style_of(metrics: &FontManager, font_name: &str) -> (bool, bool) {
    metrics
        .get_font(font_name)
        .map(|f| (f.weight == FontWeight::Bold, f.italic))
        .unwrap_or((false, false))
}

/// A face that may draw text the standard fonts cannot encode: a fallback of
/// the env, or, after them, its standard sans.
enum Candidate {
    Fallback(Arc<[u8]>),
    Sans(font_env::FaceBytes),
}

impl Candidate {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Fallback(face) => face,
            Self::Sans(face) => face,
        }
    }
}

/// The candidates of an env, in the order they are tried: its fallbacks as the
/// caller listed them, then its standard sans.
fn candidates(env: &font_env::FontEnv) -> Vec<Candidate> {
    env.fallbacks()
        .iter()
        .cloned()
        .map(Candidate::Fallback)
        .chain(env.standard_sans().map(Candidate::Sans))
        .collect()
}

/// Whether the face draws `c`: a cmap that maps it to glyph 0 (the format 4
/// table's closing segment maps U+FFFF there) maps it to `.notdef`, which draws
/// a box, so it is no glyph.
fn has_glyph(face: &ttf_parser::Face<'_>, c: char) -> bool {
    face.glyph_index(c).is_some_and(|g| g.0 != 0)
}

/// The candidates, parsed once for a pass.
struct Faces<'a> {
    parsed: Vec<Option<ttf_parser::Face<'a>>>,
    /// Whether a licence flag lets a subset of the face be embedded.
    allowed: Vec<bool>,
}

impl<'a> Faces<'a> {
    fn new(candidates: &'a [Candidate]) -> Self {
        Self {
            parsed: candidates.iter().map(|c| ttf_parser::Face::parse(c.bytes(), 0).ok()).collect(),
            allowed: candidates.iter().map(|c| font_env::embedding_refusal(c.bytes(), true).is_none()).collect(),
        }
    }

    /// The first face that may be embedded and has a glyph for `c`.
    fn covering(&self, c: char) -> Option<usize> {
        (0..self.parsed.len()).find(|&i| {
            self.allowed[i] && self.parsed[i].as_ref().is_some_and(|f| has_glyph(f, c))
        })
    }

    /// The advance of `c` in face `i` at `size`, in points.
    fn advance(&self, i: usize, c: char, size: f32) -> f32 {
        let Some(face) = self.parsed[i].as_ref() else { return 0.5 * size };
        let units = f32::from(face.units_per_em().max(1));
        face.glyph_index(c)
            .and_then(|g| face.glyph_hor_advance(g))
            .map_or(0.5 * size, |a| f32::from(a) / units * size)
    }
}

/// The width of `c` in the face that draws it, in points.
fn char_width(faces: &Faces<'_>, metrics: &FontManager, c: char, font_name: &str, size: f32) -> f32 {
    if encodable(c) {
        metrics.char_width(c, font_name, size)
    } else {
        faces.covering(c).map_or(0.0, |i| faces.advance(i, c, size))
    }
}

/// Fails unless every character of `text` can be drawn: the font the text is
/// written in must encode it, or a fallback must cover it. `op` names the
/// call that writes the text.
pub(crate) fn check_text(text: &str, font_name: &str, op: &str) -> Result<()> {
    if joins_emoji(text) {
        return Err(Error::Unsupported(format!(
            "{op}: an emoji sequence joined into one picture needs shaping, which the builder does not do; \
             nothing was written"
        )));
    }
    let text = composed(text);
    let text = text.as_ref();
    if !needs_fallback(text) {
        return Ok(());
    }
    if let Some((c, script)) = text.chars().find_map(|c| script_needing_shaping(c).map(|s| (c, s))) {
        return Err(Error::Unsupported(format!(
            "{op}: text in {script} (U+{:04X}) needs shaping, which the builder does not do; \
             nothing was written",
            c as u32
        )));
    }
    let env = font_env::current();
    let candidates = candidates(&env);
    let faces = Faces::new(&candidates);
    let mut missing: Vec<char> = Vec::new();
    for c in text.chars().filter(|&c| !encodable(c)) {
        if faces.covering(c).is_none() && !missing.contains(&c) {
            missing.push(c);
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let (bold, italic) = style_of(&FontManager::new(), font_name);
    Err(Error::FontMissing {
        op: op.to_string(),
        font_name: font_name.to_string(),
        bold,
        italic,
        sample_text: missing.into_iter().collect(),
    })
}

/// The width of `text` at `size` with each character in the face that draws it.
/// Text the standard font encodes whole is measured in it alone, so no face is
/// decoded or fetched for it.
pub(crate) fn text_width(text: &str, font_name: &str, size: f32) -> f32 {
    let text = composed(text);
    if !needs_fallback(&text) {
        let metrics = FontManager::new();
        return text.chars().map(|c| metrics.char_width(c, font_name, size)).sum();
    }
    let env = font_env::current();
    let candidates = candidates(&env);
    let faces = Faces::new(&candidates);
    let metrics = FontManager::new();
    text.chars().map(|c| char_width(&faces, &metrics, c, font_name, size)).sum()
}

/// Breaks `text` into lines no wider than `max_width` at `size`, each with its
/// width. A break falls at whitespace, and between Han, kana and Hangul
/// characters; a piece wider than a line stands alone on one, as the standard
/// layout does.
pub(crate) fn wrap_paragraph(text: &str, font_name: &str, size: f32, max_width: f32) -> Vec<(String, f32)> {
    let text = composed(text);
    let text = text.as_ref();
    let env = font_env::current();
    let candidates = candidates(&env);
    let faces = Faces::new(&candidates);
    let metrics = FontManager::new();
    let width = |s: &str| -> f32 { s.chars().map(|c| char_width(&faces, &metrics, c, font_name, size)).sum() };
    let space = metrics.char_width(' ', font_name, size);

    // The pieces a line is made of, each with whether a space stands before
    // it: a word, split further at every free-breaking character.
    let mut pieces: Vec<(String, bool)> = Vec::new();
    for word in text.split_whitespace() {
        let mut piece = String::new();
        let mut first = true;
        let flush = |piece: &mut String, first: &mut bool, pieces: &mut Vec<(String, bool)>| {
            if !piece.is_empty() {
                pieces.push((std::mem::take(piece), *first));
                *first = false;
            }
        };
        for c in word.chars() {
            if breaks_freely(c) {
                flush(&mut piece, &mut first, &mut pieces);
                piece.push(c);
                flush(&mut piece, &mut first, &mut pieces);
            } else {
                piece.push(c);
            }
        }
        flush(&mut piece, &mut first, &mut pieces);
    }

    let mut lines: Vec<(String, f32)> = Vec::new();
    let mut line = String::new();
    let mut line_width = 0.0f32;
    for (piece, spaced) in pieces {
        let w = width(&piece);
        let gap = if spaced && !line.is_empty() { space } else { 0.0 };
        if line.is_empty() {
            line = piece;
            line_width = w;
        } else if line_width + gap + w <= max_width {
            if gap > 0.0 {
                line.push(' ');
            }
            line.push_str(&piece);
            line_width += gap + w;
        } else {
            lines.push((std::mem::take(&mut line), line_width));
            line = piece;
            line_width = w;
        }
    }
    if !line.is_empty() {
        if text.ends_with(char::is_whitespace) && !line.ends_with(' ') {
            line.push(' ');
            line_width += space;
        }
        lines.push((line, line_width));
    }
    if lines.is_empty() {
        lines.push((String::new(), 0.0));
    }
    lines
}

thread_local! {
    /// The op whose build is running, which a text the build refuses names.
    static BUILDING: std::cell::Cell<&'static str> = const { std::cell::Cell::new("save") };
    /// The advances of the characters the standard fonts cannot encode, in em,
    /// for the env they were measured in.
    static ADVANCES: std::cell::RefCell<Option<(Arc<font_env::FontEnv>, std::collections::HashMap<char, f32>)>> =
        const { std::cell::RefCell::new(None) };
}

/// The run `register` takes to embed a candidate whole instead of as a subset:
/// the face a form field names in its `DA`, which a viewer draws from when the
/// user types a character the field did not hold.
pub(crate) const WHOLE_FACE: &str = "\u{1}whole face";

/// The op whose build is running.
pub(crate) fn building() -> &'static str {
    BUILDING.with(std::cell::Cell::get)
}

/// Names the op whose build starts: `save` for the builder, `convertToPdf` for
/// an office import.
pub(crate) fn set_building(op: &'static str) {
    BUILDING.with(|b| b.set(op));
}

/// Lets go of the env the advances were measured in, when the executor that
/// measured them drops.
pub(crate) fn forget_advances() {
    ADVANCES.with(|cell| cell.borrow_mut().take());
}

/// The advance of `c` in em, in the face that draws it: the first candidate of
/// the executor's env that covers it and may be embedded. Half an em when none
/// does, which the build refuses. Layout measures text with this, so a line
/// of Han wraps and aligns by the width of its glyphs, not by the 500 units
/// the standard font's table gives a character it has no glyph for.
pub(crate) fn advance_em(c: char) -> f32 {
    if ignorable(c) {
        return 0.0;
    }
    let env = font_env::current();
    ADVANCES.with(|cell| {
        let mut cell = cell.borrow_mut();
        let stale = !matches!(&*cell, Some((held, _)) if Arc::ptr_eq(held, &env));
        if stale {
            *cell = Some((env.clone(), std::collections::HashMap::new()));
        }
        let (_, known) = cell.as_mut().expect("set above");
        *known.entry(c).or_insert_with(|| {
            let candidates = candidates(&env);
            let faces = Faces::new(&candidates);
            faces.covering(c).map_or(0.5, |i| faces.advance(i, c, 1.0))
        })
    })
}

/// Rewrites the text a page's content stream shows. A `ShowText` whose font
/// cannot encode a character is split into runs: each run the font encodes
/// stays a `ShowText`; each other run is shown from the first candidate that
/// covers it, embedded as a subset, with the font set before it and put back
/// after. Text positions itself by the advance of what it shows, so the runs
/// follow one another and every layout that emits a `ShowText` (a paragraph, a
/// table cell, a footnote, a header, a structure's children) is routed the same
/// way.
///
/// `register(candidate, face, run)` embeds the candidate once and returns the
/// resource name of its font and the glyph ids of `run` in it. A character no
/// candidate covers, and a script that needs shaping, refuse the build with the
/// op that is building.
pub(crate) struct Router {
    /// The candidates of the env, found the first time a text needs one, so a
    /// document of plain text decodes and fetches no face.
    candidates: std::cell::OnceCell<Vec<Candidate>>,
}

impl Router {
    /// A router for the executor's env as it is when the first text needs it.
    pub(crate) fn new() -> Self {
        Self { candidates: std::cell::OnceCell::new() }
    }

    fn candidates(&self) -> &[Candidate] {
        self.candidates.get_or_init(|| candidates(&font_env::current()))
    }

    /// The bytes of candidate `i`.
    pub(crate) fn face(&self, i: usize) -> &[u8] {
        self.candidates()[i].bytes()
    }

    /// `ops` with every `ShowText` the font cannot encode routed.
    pub(crate) fn route(
        &self,
        ops: Vec<ContentStreamOp>,
        register: &mut dyn FnMut(usize, &str) -> Result<(String, Vec<u16>)>,
    ) -> Result<Vec<ContentStreamOp>> {
        let mut faces: Option<Faces<'_>> = None;
        let op = BUILDING.with(std::cell::Cell::get);
        let mut routed = Vec::with_capacity(ops.len());
        // The font and size a stream selected, with the graphics state's
        // save and restore, which put an earlier one back.
        let mut font: (String, f32) = (String::from("Helvetica"), 12.0);
        let mut saved: Vec<(String, f32)> = Vec::new();
        for item in ops {
            crate::cancel::poll()?;
            match &item {
                ContentStreamOp::SaveState => saved.push(font.clone()),
                ContentStreamOp::RestoreState => {
                    if let Some(earlier) = saved.pop() {
                        font = earlier;
                    }
                },
                ContentStreamOp::SetFont(name, size) => font = (name.clone(), *size),
                ContentStreamOp::ShowText(text) if needs_fallback(text) => {
                    check_text(text, &font.0, op)?;
                    let text = composed(text);
                    if !needs_fallback(&text) {
                        routed.push(ContentStreamOp::ShowText(text.into_owned()));
                        continue;
                    }
                    let faces = faces.get_or_insert_with(|| Faces::new(self.candidates()));
                    let mut runs: Vec<(Option<usize>, String)> = Vec::new();
                    for c in text.chars() {
                        let draws = if encodable(c) { None } else { faces.covering(c) };
                        match runs.last_mut() {
                            Some((last, run)) if *last == draws => run.push(c),
                            _ => runs.push((draws, c.to_string())),
                        }
                    }
                    for (draws, run) in runs {
                        match draws {
                            None => routed.push(ContentStreamOp::ShowText(run)),
                            Some(i) => {
                                let (resource, glyph_ids) = register(i, &run)?;
                                routed.push(ContentStreamOp::SetFont(resource.clone(), font.1));
                                routed.push(ContentStreamOp::ShowEmbeddedText { font_name: resource, glyph_ids });
                                routed.push(ContentStreamOp::SetFont(font.0.clone(), font.1));
                            },
                        }
                    }
                    continue;
                },
                _ => {},
            }
            routed.push(item);
        }
        Ok(routed)
    }

    /// For each of `chars`, the first candidate that may be embedded and has a
    /// glyph for it, in the order [`Self::route`] takes them.
    pub(crate) fn covering(&self, chars: &[char]) -> Vec<Option<usize>> {
        let faces = Faces::new(self.candidates());
        chars.iter().map(|&c| faces.covering(c)).collect()
    }

    /// The first candidate that may be embedded and has a glyph for every
    /// character of `text`, for a text one font must draw whole (a form field's
    /// value, which a viewer redraws from its `/DA` font). Fails with the font
    /// and the characters no candidate covers, and with `Unsupported` when each
    /// character has a face but no one face has them all.
    pub(crate) fn single_face(&self, text: &str, font_name: &str, op: &str) -> Result<usize> {
        check_text(text, font_name, op)?;
        let faces = Faces::new(self.candidates());
        (0..self.candidates().len())
            .find(|&i| {
                text.chars().filter(|&c| !c.is_control() && !ignorable(c)).all(|c| {
                    faces.allowed[i] && faces.parsed[i].as_ref().is_some_and(|f| has_glyph(f, c))
                })
            })
            .ok_or_else(|| {
                Error::Unsupported(format!(
                    "{op}: a field or note holds characters no single font has, and it can show one font only"
                ))
            })
    }

    /// The PostScript name of candidate `i`, which the writer names its subset by.
    pub(crate) fn name_of(&self, i: usize) -> Option<String> {
        font_env::postscript_name(self.candidates()[i].bytes(), 0)
    }
}

/// Fails with the font and the characters when a content stream wrote a `?` for
/// a character its font cannot encode since the losses were last cleared: the
/// text a call that [`check_text`] does not see (a table cell, the text of a
/// stamp or a watermark) reaches the same refusal at the build, and no file is
/// delivered with a `?` in the place of text.
pub(crate) fn fail_on_lost_text(op: &str) -> Result<()> {
    let lost = crate::writer::take_lost_chars();
    let Some((font, _)) = lost.first().cloned() else { return Ok(()) };
    let mut chars: Vec<char> = Vec::new();
    for (_, c) in &lost {
        if !chars.contains(c) {
            chars.push(*c);
        }
    }
    let (bold, italic) = style_of(&FontManager::new(), &font);
    Err(Error::FontMissing { op: op.to_string(), font_name: font, bold, italic, sample_text: chars.into_iter().collect() })
}
