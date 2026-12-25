//! Font metrics for the redaction pass: glyph widths and encodings come from
//! the page's own `FontInfo`, the same source the text extractor reads, and
//! the text state and advances from the graphics state both keep, so the
//! redactor's geometry cannot diverge from extraction. They part in one place:
//! where the file states no width the extractor guesses one, and the redactor
//! says it does not know.

use super::text_engine::FontMetrics;
use crate::content::graphics_state::Matrix;
use crate::fonts::{Encoding, FontInfo};
use crate::geometry::Rect;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

// ── pdf_manipulator patch: the font metrics the redaction pass reads ──

/// A font as the redaction pass places its glyphs.
#[derive(Clone)]
pub struct ShownFont {
    /// The font the text extractor reads.
    pub info: Arc<FontInfo>,
    /// The descriptor's `/MissingWidth`, when it states one.
    pub missing_width: Option<f32>,
    /// The glyph geometry of a Type 3 font.
    pub type3: Option<Type3Glyphs>,
    /// The width of each single-byte code, worked out at the first show.
    widths: OnceLock<Box<[Option<f32>; 256]>>,
}

impl ShownFont {
    /// A font of the metrics `info`, with what the pass reads beside them.
    pub fn new(info: FontInfo, missing_width: Option<f32>, type3: Option<Type3Glyphs>) -> Self {
        Self { info: Arc::new(info), missing_width, type3, widths: OnceLock::new() }
    }

    /// The width the file states for `code`.
    fn width(&self, code: u32) -> Option<f32> {
        if self.info.subtype != "Type0" {
            if let Ok(byte) = u8::try_from(code) {
                let widths = self
                    .widths
                    .get_or_init(|| Box::new(std::array::from_fn(|code| self.stated(code as u16))));
                return widths[usize::from(byte)];
            }
        }
        self.stated(u16::try_from(code).ok()?)
    }

    fn stated(&self, code: u16) -> Option<f32> {
        self.info.stated_width(code).or(self.missing_width)
    }
}

/// The glyph geometry of a Type 3 font, whose glyph space is its own.
#[derive(Clone)]
pub struct Type3Glyphs {
    /// The font's `/FontMatrix`: glyph space to text space.
    pub matrix: Matrix,
    /// The font's `/FontBBox` in glyph space, `None` when it states no area.
    pub font_box: Option<Rect>,
    /// By code, the box in glyph space the glyph's `d1` declares.
    pub code_boxes: HashMap<u8, Rect>,
}

impl Type3Glyphs {
    /// The box of `code` in glyph space. Along the baseline it is the glyph's
    /// own, since the font's box would take in the neighbours of every glyph;
    /// across it the font's box joins it, so a declared box that is too low
    /// hides no ink.
    fn glyph_box(&self, code: u32) -> Option<Rect> {
        let own = u8::try_from(code).ok().and_then(|code| self.code_boxes.get(&code));
        match (own, &self.font_box) {
            (Some(own), Some(font)) => Some(Rect::from_points(
                own.left(),
                own.top().min(font.top()),
                own.right(),
                own.bottom().max(font.bottom()),
            )),
            (Some(only), None) | (None, Some(only)) => Some(*only),
            (None, None) => None,
        }
    }
}

/// [`FontMetrics`] over a page's fonts (resource name → font). An unknown
/// font, or any composite/Type0 font but the horizontal identity one, is
/// reported non-simple so the engine refuses rather than under-redacts.
#[derive(Clone)]
pub struct FontInfoMetrics {
    fonts: HashMap<String, ShownFont>,
}

impl FontInfoMetrics {
    /// Build from the fonts of a content stream's resources, by resource name.
    pub fn new(fonts: HashMap<String, ShownFont>) -> Self {
        Self { fonts }
    }

    /// `true` only for a Type0 font whose encoding is the **horizontal**
    /// identity CMap (Identity-H). Per ISO 32000-1 §9.7.5.2 Identity-H maps
    /// each 2-byte code, high-order byte first, to the CID of the same
    /// value, so the engine can decode the show string into CIDs and look
    /// up each CID's width via `/W`+`/DW` exactly as the text extractor
    /// does. Identity-V (vertical, `wmode == 1`) is deliberately excluded —
    /// its glyphs advance down the page, which the horizontal advance/box
    /// model here does not handle — as are all non-identity predefined and
    /// custom CMaps (their code lengths and code→CID mapping are not
    /// reconstructable here), so those stay fail-closed.
    fn is_identity_h(&self, font: &str) -> bool {
        self.fonts.get(font).is_some_and(|font| {
            font.info.subtype == "Type0"
                && matches!(font.info.encoding, Encoding::Identity)
                && font.info.wmode == 0
        })
    }
}

impl FontMetrics for FontInfoMetrics {
    fn width(&self, font: &str, code: u32) -> Option<f32> {
        self.fonts.get(font)?.width(code)
    }

    fn glyph_to_text(&self, font: &str) -> f32 {
        self.fonts
            .get(font)
            .and_then(|font| font.type3.as_ref())
            .map_or(0.001, |glyphs| glyphs.matrix.a)
    }

    fn has_em_boxes(&self, font: &str) -> bool {
        self.fonts.get(font).is_none_or(|font| font.type3.is_none())
    }

    fn glyph_box(&self, font: &str, code: u32, advance: f32) -> Option<Rect> {
        let Some(glyphs) = self.fonts.get(font).and_then(|font| font.type3.as_ref()) else {
            return Some(super::text_engine::em_box(advance));
        };
        let ink = super::classify::transform_bbox(&glyphs.glyph_box(code)?, &glyphs.matrix);
        Some(Rect::from_points(
            ink.left().min(advance).min(0.0),
            ink.top(),
            ink.right().max(advance).max(0.0),
            ink.bottom(),
        ))
    }

    fn is_simple(&self, font: &str) -> bool {
        // Only single-byte simple fonts have a reliable byte→code→width
        // path here. Type0/CID and unknown ⇒ refuse (fail closed).
        match self.fonts.get(font) {
            Some(font) => font.info.subtype != "Type0",
            None => false,
        }
    }

    fn can_prune(&self, font: &str) -> bool {
        // Single-byte simple fonts, plus Identity-H Type0 (2-byte CID =
        // code). Everything else — Identity-V, legacy/custom CMaps, unknown
        // fonts — stays fail-closed.
        self.is_simple(font) || self.is_identity_h(font)
    }

    fn decode(&self, font: &str, s: &[u8]) -> Vec<(u32, Vec<u8>)> {
        if self.is_identity_h(font) {
            // Identity-H: every two bytes are one code, high-order byte
            // first, and that code IS the CID (§9.7.5.2). A trailing odd
            // byte is malformed; `redaction_safe_show` refuses such a show
            // before it reaches here, so emit only whole 2-byte codes.
            return s
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| (u32::from(u16::from_be_bytes([pair[0], pair[1]])), pair.to_vec()))
                .collect();
        }
        // Simple fonts: one byte, one code.
        s.iter().map(|&b| (b as u32, vec![b])).collect()
    }

    fn is_word_space(&self, font: &str, code: u32) -> bool {
        // ISO 32000-1 §9.3.3: word spacing (Tw) applies only to a
        // single-byte code 32. It never applies to a byte value of 32 that
        // is part of a multi-byte code, so Identity-H glyphs never trigger
        // it. Simple fonts keep the single-byte-32 rule.
        code == 32 && !self.is_identity_h(font)
    }

    fn redaction_safe_show(&self, font: &str, bytes: &[u8]) -> bool {
        // Identity-H codes are exactly two bytes; an odd-length show string
        // cannot be split into whole codes without guessing a boundary, so
        // refuse rather than risk mis-aligning the prune (fail closed).
        !self.is_identity_h(font) || bytes.len().is_multiple_of(2)
    }
}
// ── end pdf_manipulator patch ──
