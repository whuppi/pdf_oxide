//! Font metrics for the redaction pass: glyph widths and encodings come from
//! the page's own `FontInfo`, the same source the text extractor reads, and
//! the text state and advances from the graphics state both keep, so the
//! redactor's geometry cannot diverge from extraction. They part in one place:
//! where the file states no width the extractor guesses one, and the redactor
//! says it does not know.

use super::text_engine::FontMetrics;
use crate::content::graphics_state::Matrix;
use crate::fonts::ink::GlyphInk;
use crate::fonts::{Encoding, FontInfo};
use crate::geometry::Rect;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

// ── pdf_manipulator patch: the font metrics the redaction pass reads ──

/// The width of a code that a font's `/Widths` leaves out. A pass that takes a
/// guess for it judges every later glyph of the string at the wrong place, so
/// this is decided from the font's dictionary alone, never from what an
/// extractor or a renderer takes for a font of that name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UnlistedWidth {
    /// The descriptor's `/MissingWidth`.
    Stated(f32),
    /// The published metrics of the standard font this is: one of the fourteen
    /// by its exact name, neither embedded nor with widths of its own.
    Standard,
    /// Nothing says it.
    Unknown,
}

/// A font as the redaction pass places its glyphs.
#[derive(Clone)]
pub struct ShownFont {
    /// The font the text extractor reads.
    pub info: Arc<FontInfo>,
    /// Where the width of a code the font does not list comes from.
    pub unlisted: UnlistedWidth,
    /// The glyph geometry of a Type 3 font.
    pub type3: Option<Type3Glyphs>,
    /// The width and the ink of each single-byte code, worked out when the
    /// code is first shown.
    codes: OnceLock<Box<[OnceLock<(Option<f32>, Option<GlyphInk>)>; 256]>>,
}

impl ShownFont {
    /// A font of the metrics `info`, with what the pass reads beside them.
    pub fn new(info: FontInfo, unlisted: UnlistedWidth, type3: Option<Type3Glyphs>) -> Self {
        Self { info: Arc::new(info), unlisted, type3, codes: OnceLock::new() }
    }

    /// The width the file states for `code`, and the ink of its glyph: `None`
    /// when the embedded program cannot be read, and in a Type 3 font.
    fn glyph(&self, code: u32) -> (Option<f32>, Option<GlyphInk>) {
        match u8::try_from(code) {
            Ok(byte) if self.info.subtype != "Type0" => {
                let codes = self.codes.get_or_init(|| Box::new([const { OnceLock::new() }; 256]));
                *codes[usize::from(byte)].get_or_init(|| self.read_glyph(code))
            },
            _ => self.read_glyph(code),
        }
    }

    fn read_glyph(&self, code: u32) -> (Option<f32>, Option<GlyphInk>) {
        let Ok(code) = u16::try_from(code) else { return (None, Some(GlyphInk::EM)) };
        let ink = match self.type3 {
            Some(_) => None,
            None => self.info.glyph_band(code).ok(),
        };
        // A composite font that writes no /DW has the 1000 of Table 117.
        let width = self
            .info
            .width_the_file_states(code)
            .or_else(|| (self.info.subtype == "Type0").then_some(self.info.cid_default_width))
            .or_else(|| match self.unlisted {
                UnlistedWidth::Stated(width) => Some(width),
                UnlistedWidth::Standard => self.info.width_assumed_from_name(code),
                UnlistedWidth::Unknown => None,
            });
        (width, ink)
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
    /// The codes no box covers whose glyph paints nothing, such as a space.
    pub blank: std::collections::HashSet<u8>,
    /// The codes whose glyph states no box and draws what cannot be measured.
    pub unmeasured: std::collections::HashSet<u8>,
}

impl Type3Glyphs {
    /// The box of `code` in glyph space. Along the baseline it is the glyph's
    /// own, since the font's box would take in the neighbours of every glyph;
    /// across it the font's box joins it, so a declared box that is too low
    /// hides no ink.
    fn glyph_box(&self, code: u32) -> Option<Rect> {
        let byte = u8::try_from(code).ok();
        if byte.is_some_and(|code| self.unmeasured.contains(&code)) {
            return None;
        }
        let own = byte.and_then(|code| self.code_boxes.get(&code));
        if own.is_none() && byte.is_some_and(|code| self.blank.contains(&code)) {
            // No ink, so it goes or stays with the letters around it.
            let band = self.code_boxes.values().fold((0.0f32, 0.0f32), |(low, high), b| {
                (low.min(b.top()), high.max(b.bottom()))
            });
            return Some(Rect::from_points(0.0, band.0, 0.0, band.1));
        }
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
        self.fonts.get(font)?.glyph(code).0
    }

    fn measure(
        &self,
        font: &str,
        codes: &[(u32, Vec<u8>)],
        each: &mut dyn FnMut(Option<f32>, Option<GlyphInk>),
    ) {
        let font = self.fonts.get(font);
        for (code, _) in codes {
            match font {
                Some(font) => {
                    let (width, ink) = font.glyph(*code);
                    each(width, ink);
                },
                None => each(None, None),
            }
        }
    }

    fn glyph_to_text(&self, font: &str) -> f32 {
        self.fonts
            .get(font)
            .and_then(|font| font.type3.as_ref())
            .map_or(0.001, |glyphs| glyphs.matrix.a)
    }

    fn glyph_box(&self, font: &str, code: u32, advance: f32) -> Option<Rect> {
        let font = self.fonts.get(font)?;
        let Some(glyphs) = &font.type3 else {
            return Some(font.glyph(code).1?.placed(advance));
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
