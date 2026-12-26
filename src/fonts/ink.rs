//! Where a glyph inks: how far above and below the baseline, the box a search hit
//! is drawn with, and with how far left and right the box a redaction tests a
//! glyph by.
//!
//! The extent is the outline's, never the font's stated metrics. An ascent is
//! the height of `d` or `H` and accented capitals ink a fifth of an em above
//! it; a `/FontBBox` is the tallest glyph of the whole typeface, and a file may
//! state either wrongly. The outline is what a reader draws.
//!
//! [`FontInfo::ink_of`] is one glyph's. [`FontInfo::glyph_band`], which a
//! redaction uses, joins it with the ink of the font's basic letters, so a box
//! over the top of a line takes `m` with `h`. It depends on the font and the
//! code alone: however a producer cuts a line into shows, the same glyphs go.
//! Along the line the box is the glyph's own ink joined with its advance, so the
//! hook of an italic `f` counts and no other letter's does.
//!
//! The outline cannot be read, and the box is [`InkExtent::EM`] by the advance, for
//! - a font with no embedded program that is not one of the standard 14: what a
//!   reader draws it with is not known;
//! - a code no rule leads from to a glyph of the program;
//! - a Type 3 font, whose glyph procedures the redaction boxes itself.
//!
//! An embedded program that cannot be read, or a glyph of one that fails, has
//! no box at all ([`Unreadable`]): readers draw what they can of it, and a
//! redaction refuses the page. Extraction takes the em, since a wrong box
//! there hides nothing.

use super::font_dict::{glyph_name_to_unicode, standard_encoding_lookup, CIDToGIDMap, Encoding, FontInfo};
use crate::fonts::unicode_decode::TextCharIter;
use crate::geometry::Rect;
use super::standard_overhang::overhang;
use super::type1_program::{Type1Program, Unreadable};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use ttf_parser::{Face, GlyphId};

/// The most codes read to find the band of a font that has no basic letters. A
/// font with more is taken to fill the em.
const BAND_CODES: usize = 512;

/// The lowest and highest ink, in ems from the baseline.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct InkExtent {
    /// The lowest ink: below zero where a glyph descends.
    pub bottom: f32,
    /// The highest ink.
    pub top: f32,
}

impl InkExtent {
    /// What is taken where no outline can be read: an envelope generous enough
    /// for the letters of any ordinary font.
    pub const EM: Self = Self { bottom: -0.30, top: 1.0 };

    const fn new(bottom: f32, top: f32) -> Self {
        Self { bottom, top }
    }

    /// The extent that covers both.
    #[must_use]
    pub fn join(self, other: Self) -> Self {
        Self { bottom: self.bottom.min(other.bottom), top: self.top.max(other.top) }
    }

    /// The ink of two runs together; a run that shows no glyph adds none.
    pub(crate) fn joined(one: Option<Self>, other: Option<Self>) -> Option<Self> {
        match (one, other) {
            (Some(one), Some(other)) => Some(one.join(other)),
            (one, other) => one.or(other),
        }
    }
}

impl Default for InkExtent {
    fn default() -> Self {
        Self::EM
    }
}

/// The ink of one glyph, in ems from its origin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphInk {
    /// How low and how high it reaches.
    pub across: InkExtent,
    /// Its left edge: below zero where a tail reaches under the glyph before.
    pub left: f32,
    /// Its right edge, past the advance where a hook reaches over the next.
    pub right: f32,
}

impl GlyphInk {
    /// What is taken where no outline can be read; [`Self::placed`] adds the
    /// advance.
    pub const EM: Self = Self::inside(InkExtent::EM);

    /// Ink that reaches `across` the line and stays inside the advance.
    const fn inside(across: InkExtent) -> Self {
        Self { across, left: 0.0, right: 0.0 }
    }

    /// The ink that covers both.
    fn join(self, other: Self) -> Self {
        Self {
            across: self.across.join(other.across),
            left: self.left.min(other.left),
            right: self.right.max(other.right),
        }
    }

    /// The box of the glyph when it advances `advance` ems: its ink and its
    /// advance.
    pub(crate) fn placed(self, advance: f32) -> Rect {
        Rect::from_points(
            self.left.min(advance).min(0.0),
            self.across.bottom,
            self.right.max(advance).max(0.0),
            self.across.top,
        )
    }
}

/// The vertical metrics of a standard font a file names without embedding it.
pub(crate) struct StandardVertical {
    name: &'static str,
    /// The AFM file's `Ascender`, or the top of its `FontBBox` where it has none.
    pub ascent: f32,
    /// The AFM file's `Descender`, or the bottom of its `FontBBox`.
    pub descent: f32,
    /// The ink of the printable ASCII characters.
    ascii: InkExtent,
    /// The ink of every character a PDF encoding can name.
    all: InkExtent,
}

const fn standard(
    name: &'static str,
    (ascent, descent): (f32, f32),
    (ascii_bottom, ascii_top): (f32, f32),
    (bottom, top): (f32, f32),
) -> StandardVertical {
    StandardVertical {
        name,
        ascent,
        descent,
        ascii: InkExtent::new(ascii_bottom, ascii_top),
        all: InkExtent::new(bottom, top),
    }
}

/// The standard 14, from Adobe's Core 14 AFM files: the `Ascender` and
/// `Descender` lines, the glyph boxes (`B`) of the printable ASCII characters,
/// and the `FontBBox` line. A reader draws these fonts with Adobe's outlines or
/// with a face of the same metrics, such as the bundled ones, so an extent is
/// the larger of the two where they differ. Constants, since on the web a
/// bundled face is a file to fetch, which reading text must not need.
static STANDARD: [StandardVertical; 14] = [
    standard("Courier", (0.629, -0.157), (-0.250, 0.750), (-0.250, 0.834)),
    standard("Courier-Bold", (0.629, -0.157), (-0.250, 0.750), (-0.250, 0.834)),
    standard("Courier-Oblique", (0.629, -0.157), (-0.250, 0.750), (-0.250, 0.834)),
    standard("Courier-BoldOblique", (0.629, -0.157), (-0.250, 0.750), (-0.250, 0.834)),
    standard("Helvetica", (0.718, -0.207), (-0.225, 0.775), (-0.225, 0.931)),
    standard("Helvetica-Bold", (0.718, -0.207), (-0.225, 0.775), (-0.228, 0.962)),
    standard("Helvetica-Oblique", (0.718, -0.207), (-0.225, 0.775), (-0.225, 0.931)),
    standard("Helvetica-BoldOblique", (0.718, -0.207), (-0.225, 0.775), (-0.228, 0.962)),
    standard("Times-Roman", (0.683, -0.217), (-0.218, 0.782), (-0.269, 0.898)),
    standard("Times-Bold", (0.683, -0.217), (-0.222, 0.782), (-0.269, 0.935)),
    standard("Times-Italic", (0.683, -0.217), (-0.217, 0.783), (-0.269, 0.883)),
    standard("Times-BoldItalic", (0.683, -0.217), (-0.218, 0.782), (-0.269, 0.921)),
    standard("Symbol", (1.010, -0.293), (-0.293, 1.010), (-0.293, 1.010)),
    standard("ZapfDingbats", (0.820, -0.143), (-0.143, 0.820), (-0.143, 0.820)),
];

/// The vertical metrics of the standard font `base_font` names, its subset tag
/// ignored.
pub(crate) fn standard_vertical(base_font: &str) -> Option<&'static StandardVertical> {
    let name = base_font.split_once('+').map_or(base_font, |(_, name)| name);
    let name = if name == "HelveticaOblique" { "Helvetica-Oblique" } else { name };
    STANDARD.iter().find(|font| font.name == name)
}

/// What the outlines of a code say: its ink, `None` when it inks nothing.
type Ink = Result<Option<GlyphInk>, Unreadable>;

/// The extents a font has been asked for, each worked out once.
#[derive(Debug, Default)]
pub struct InkMemo {
    /// By single-byte code.
    simple: OnceLock<Box<[OnceLock<Ink>; 256]>>,
    /// By CID.
    composite: Mutex<HashMap<u16, Ink>>,
    band: OnceLock<InkExtent>,
    /// The embedded program, when it is a Type 1 one.
    type1: OnceLock<Result<Type1Program, Unreadable>>,
    /// The file embeds a program that could not be loaded, so a standard name
    /// says nothing of the outlines.
    unread_program: bool,
}

impl InkMemo {
    /// The memo of a font; `unread_program` when it embeds one that could not be
    /// loaded.
    pub(crate) fn of(unread_program: bool) -> Self {
        Self { unread_program, ..Self::default() }
    }
}

impl Clone for InkMemo {
    fn clone(&self) -> Self {
        Self { unread_program: self.unread_program, ..Self::default() }
    }
}

impl FontInfo {
    /// The embedded Type 1 program, read once; `None` when the font embeds no
    /// program or another kind of one.
    pub(crate) fn type1_program(&self) -> Option<Result<&Type1Program, Unreadable>> {
        let data = self.embedded_font_data.as_ref().filter(|data| Type1Program::claims(data))?;
        Some(self.ink.type1.get_or_init(|| Type1Program::read(data)).as_ref().map_err(|e| *e))
    }

    /// The ink of the glyph `code` shows, or `None` when it inks nothing, as a
    /// space does. The em where it cannot be read.
    pub(crate) fn ink_of(&self, code: u16) -> Option<GlyphInk> {
        self.known_ink(code).unwrap_or(Some(GlyphInk::EM))
    }

    fn known_ink(&self, code: u16) -> Ink {
        match u8::try_from(code) {
            Ok(byte) if self.subtype != "Type0" => {
                let codes = self
                    .ink
                    .simple
                    .get_or_init(|| Box::new([const { OnceLock::new() }; 256]));
                *codes[usize::from(byte)].get_or_init(|| self.read_ink(code))
            },
            _ => {
                use crate::cache::MutexExt;
                if let Some(known) = self.ink.composite.lock_or_recover().get(&code) {
                    return *known;
                }
                let ink = self.read_ink(code);
                self.ink.composite.lock_or_recover().insert(code, ink);
                ink
            },
        }
    }

    /// The ink a redaction tests the glyph `code` by: its own and, across the
    /// line, the band of the font's basic letters.
    pub(crate) fn glyph_band(&self, code: u16) -> Result<GlyphInk, Unreadable> {
        let own = self.known_ink(code)?;
        let band = GlyphInk::inside(*self.ink.band.get_or_init(|| self.read_band()));
        Ok(own.map_or(band, |ink| ink.join(band)))
    }

    /// The ink of the string `text` as this font shows it, or `None` when it
    /// inks nothing.
    pub(crate) fn ink_of_text(&self, text: &[u8]) -> Option<InkExtent> {
        if self.subtype == "Type0" {
            return ink_extent(self, TextCharIter::new(text, Some(self)).map(|(code, _)| code));
        }
        ink_extent(self, text.iter().map(|byte| u16::from(*byte)))
    }

    /// The character `code` shows, when it shows one alone.
    fn one_char(&self, code: u16) -> Option<char> {
        let text = self.char_to_unicode(u32::from(code))?;
        let mut chars = text.chars();
        chars.next().filter(|_| chars.next().is_none())
    }

    fn read_ink(&self, code: u16) -> Ink {
        if self.subtype == "Type3" {
            return Ok(Some(GlyphInk::EM));
        }
        if let Some(program) = self.type1_program() {
            return self.type1_ink(program?, code);
        }
        if let Some(data) = &self.embedded_font_data {
            let face = Face::parse(data, 0).map_err(|_| Unreadable)?;
            return Ok(self.outlines(&face, code).unwrap_or(Some(GlyphInk::EM)));
        }
        if self.ink.unread_program {
            return Err(Unreadable);
        }
        Ok(self.standard_ink(code))
    }

    /// The ink of a glyph of a font the file does not embed.
    fn standard_ink(&self, code: u16) -> Option<GlyphInk> {
        let Some(font) = standard_vertical(&self.base_font) else { return Some(GlyphInk::EM) };
        let shown = self.one_char(code);
        if shown == Some(' ') {
            return None;
        }
        let across = match shown {
            Some(c) if c.is_ascii_graphic() => font.ascii,
            _ => font.all,
        };
        let built_in = u8::try_from(code).ok().filter(|byte| {
            font.name == "Symbol" && !self.diff_glyph_names.contains_key(byte)
        });
        let (left, right) = built_in.map(char::from).or(shown).map_or((0.0, 0.0), |c| overhang(font.name, c));
        Some(GlyphInk { across, left, right })
    }

    /// The ink of the glyph of `program` at `code`: the one `/Differences` names,
    /// or else each one a reader may take, by the character of the encoding the
    /// font states and by the program's own encoding.
    fn type1_ink(&self, program: &Type1Program, code: u16) -> Ink {
        let Ok(byte) = u8::try_from(code) else { return Ok(Some(GlyphInk::EM)) };
        let named = self.diff_glyph_names.get(&byte).and_then(|name| program.glyph_named(name));
        let glyphs = match named {
            Some(glyph) => [Some(glyph), None, None],
            None => [
                program.glyph_at(byte),
                self.one_char(code).and_then(|c| program.glyph_of_char(c)),
                self.encoded_char(byte).and_then(|c| program.glyph_of_char(c)),
            ],
        };
        if glyphs.iter().all(Option::is_none) {
            return Ok(Some(GlyphInk::EM));
        }
        let em = program.units_per_em();
        let mut ink: Option<GlyphInk> = None;
        for glyph in glyphs.into_iter().flatten() {
            if let Some([left, bottom, right, top]) = program.bounds(glyph)? {
                let own = GlyphInk {
                    across: InkExtent::new(bottom / em, top / em),
                    left: left / em,
                    right: right / em,
                };
                ink = Some(ink.map_or(own, |ink| ink.join(own)));
            }
        }
        Ok(ink)
    }

    /// The character the font's stated encoding has at `byte`.
    fn encoded_char(&self, byte: u8) -> Option<char> {
        match &self.encoding {
            Encoding::Standard(name) => {
                standard_encoding_lookup(name, byte).and_then(|text| text.chars().next())
            },
            Encoding::Custom(map) => map.get(&byte).copied(),
            Encoding::Identity => None,
        }
    }

    /// The band of a Type 1 program: the ink of its letters, by name or, when it
    /// has none, of every glyph its codes lead to. A glyph that fails is left
    /// out: a page that shows it is refused.
    fn type1_band(&self, program: &Type1Program) -> InkExtent {
        let em = program.units_per_em();
        let letters = ('A'..='Z').chain('a'..='z').filter_map(|c| {
            let glyph = program.glyph_named(c.encode_utf8(&mut [0; 4]))?;
            let [_, bottom, _, top] = program.bounds(glyph).ok()??;
            Some(InkExtent::new(bottom / em, top / em))
        });
        letters
            .reduce(InkExtent::join)
            .or_else(|| {
                (0u16..256)
                    .filter_map(|code| Some(self.known_ink(code).ok()??.across))
                    .filter(|ink| *ink != InkExtent::EM)
                    .reduce(InkExtent::join)
            })
            .unwrap_or(InkExtent::EM)
    }

    /// The ink of the ASCII letters the font has or, with none, of every glyph
    /// its codes lead to.
    fn read_band(&self) -> InkExtent {
        if let Some(program) = self.type1_program() {
            return program.map_or(InkExtent::EM, |program| self.type1_band(program));
        }
        if self.embedded_font_data.is_none() {
            return match standard_vertical(&self.base_font) {
                Some(font) if !self.ink.unread_program && self.subtype != "Type3" => font.ascii,
                _ => InkExtent::EM,
            };
        }
        let codes: Vec<u16> = if self.subtype == "Type0" {
            let Some(cmap) = self.to_unicode.as_ref().and_then(|cmap| cmap.get()) else {
                return InkExtent::EM;
            };
            cmap.mappings().into_iter().filter_map(|(code, _)| u16::try_from(code).ok()).collect()
        } else {
            (0..256).collect()
        };
        let face = self.embedded_font_data.as_ref().and_then(|data| Face::parse(data, 0).ok());
        let Some(face) = face else { return InkExtent::EM };
        let joined = |codes: &mut dyn Iterator<Item = u16>| {
            codes.filter_map(|code| Some(self.outlines(&face, code)??.across)).reduce(InkExtent::join)
        };
        let is_letter =
            |code: &u16| self.one_char(*code).is_some_and(|c| c.is_ascii_alphabetic());
        // A CMap may map any number of codes to one letter; an alphabet is
        // enough of them.
        if let Some(letters) = joined(&mut codes.iter().copied().filter(is_letter).take(BAND_CODES)) {
            return letters;
        }
        if codes.len() > BAND_CODES {
            return InkExtent::EM;
        }
        joined(&mut codes.iter().copied()).unwrap_or(InkExtent::EM)
    }

    /// The ink of every glyph of the program `face` a reader may draw for
    /// `code`: readers follow different rules to the glyph, and the extent holds
    /// whichever this one follows. `Some(None)` when those glyphs ink nothing,
    /// `None` when no rule leads to a glyph.
    fn outlines(&self, face: &Face<'_>, code: u16) -> Option<Option<GlyphInk>> {
        let em = f32::from(face.units_per_em()).max(1.0);
        let mut ink: Option<GlyphInk> = None;
        let mut found = false;
        let mut seen: smallvec::SmallVec<[u16; 8]> = smallvec::SmallVec::new();
        let mut draw = |glyph: Option<u16>| {
            let Some(glyph) = glyph.filter(|glyph| *glyph != 0 && !seen.contains(glyph)) else { return };
            seen.push(glyph);
            if glyph >= face.number_of_glyphs() {
                return;
            }
            found = true;
            if let Some(bounds) = face.glyph_bounding_box(GlyphId(glyph)) {
                let ems = |units: i16| f32::from(units) / em;
                let own = GlyphInk {
                    across: InkExtent::new(ems(bounds.y_min), ems(bounds.y_max)),
                    left: ems(bounds.x_min),
                    right: ems(bounds.x_max),
                };
                ink = Some(ink.map_or(own, |ink| ink.join(own)));
            }
        };
        let by_char = |c: char| face.glyph_index(c).map(|glyph| glyph.0);
        if self.subtype == "Type0" {
            draw(match (&self.cid_to_gid_map, &self.cff_cid_to_gid) {
                (Some(map @ CIDToGIDMap::Explicit(_)), _) => Some(map.get_gid(code)),
                (_, Some(map)) => map.get(&code).copied(),
                _ => Some(code),
            });
            draw(self.one_char(code).and_then(by_char));
        } else {
            let byte = u8::try_from(code).ok()?;
            for table in face.tables().cmap.into_iter().flat_map(|cmap| cmap.subtables) {
                for c in [u32::from(code), 0xF000 | u32::from(code)] {
                    draw(table.glyph_index(c).map(|glyph| glyph.0));
                }
            }
            draw(self.one_char(code).and_then(by_char));
            draw(self.encoded_char(byte).and_then(by_char));
            if let Some(name) = self.diff_glyph_names.get(&byte) {
                draw(face.glyph_index_by_name(name).map(|glyph| glyph.0));
                draw(glyph_name_to_unicode(name).and_then(by_char));
            }
            draw(self.cff_gid_map.as_ref().and_then(|map| map.get(&byte)).copied());
            if let Some(cff) = &face.tables().cff {
                draw(cff.glyph_index(byte).map(|glyph| glyph.0));
            }
        }
        found.then_some(ink)
    }
}

/// The lowest and highest ink of the glyphs `codes` show in `font`, or `None`
/// when they ink nothing.
pub(crate) fn ink_extent(font: &FontInfo, codes: impl Iterator<Item = u16>) -> Option<InkExtent> {
    codes.filter_map(|code| Some(font.ink_of(code)?.across)).reduce(InkExtent::join)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Adobe's Core 14 AFM files, by face: `Ascender`, `Descender` (none in the
    /// two symbol fonts), and the second and fourth numbers of `FontBBox`.
    const AFM: [(&str, Option<(f32, f32)>, (f32, f32)); 14] = [
        ("Courier", Some((629.0, -157.0)), (-250.0, 805.0)),
        ("Courier-Bold", Some((629.0, -157.0)), (-250.0, 801.0)),
        ("Courier-Oblique", Some((629.0, -157.0)), (-250.0, 805.0)),
        ("Courier-BoldOblique", Some((629.0, -157.0)), (-250.0, 801.0)),
        ("Helvetica", Some((718.0, -207.0)), (-225.0, 931.0)),
        ("Helvetica-Bold", Some((718.0, -207.0)), (-228.0, 962.0)),
        ("Helvetica-Oblique", Some((718.0, -207.0)), (-225.0, 931.0)),
        ("Helvetica-BoldOblique", Some((718.0, -207.0)), (-228.0, 962.0)),
        ("Times-Roman", Some((683.0, -217.0)), (-218.0, 898.0)),
        ("Times-Bold", Some((683.0, -217.0)), (-218.0, 935.0)),
        ("Times-Italic", Some((683.0, -217.0)), (-217.0, 883.0)),
        ("Times-BoldItalic", Some((683.0, -217.0)), (-218.0, 921.0)),
        ("Symbol", None, (-293.0, 1010.0)),
        ("ZapfDingbats", None, (-143.0, 820.0)),
    ];

    #[test]
    fn the_standard_fonts_have_the_vertical_metrics_of_their_afm_files() {
        for (name, stated, (bottom, top)) in AFM {
            let font = standard_vertical(name).unwrap();
            let (ascent, descent) = stated.unwrap_or((top, bottom));
            assert_eq!((font.ascent, font.descent), (ascent / 1000.0, descent / 1000.0), "{name}");
            assert!(font.all.bottom <= bottom / 1000.0 && font.all.top >= top / 1000.0, "{name}");
            assert!(font.ascii.join(font.all) == font.all, "{name}: ASCII reaches out of the box");
        }
    }

    /// The bundled face that stands in for each font inks inside its extents,
    /// over every character the PDF encodings name.
    #[cfg(feature = "rendering")]
    #[test]
    fn the_bundled_faces_ink_inside_the_standard_extents() {
        let mut outside = Vec::new();
        for font in STANDARD.iter().filter(|font| font.name != "Symbol") {
            let program = crate::host::font_embed::standard_text_face(font.name).unwrap();
            let face = Face::parse(&program, 0).unwrap();
            let em = f32::from(face.units_per_em());
            let mut chars = std::collections::BTreeSet::new();
            for encoding in ["WinAnsiEncoding", "MacRomanEncoding", "StandardEncoding"] {
                for code in 0..=255 {
                    chars.extend(standard_encoding_lookup(encoding, code).iter().flat_map(|s| s.chars()));
                }
            }
            if font.name == "ZapfDingbats" {
                chars = ('\u{2701}'..='\u{27BE}').collect();
            }
            for c in chars {
                let Some(ink) = face.glyph_index(c).and_then(|glyph| face.glyph_bounding_box(glyph)) else {
                    continue;
                };
                let ink = InkExtent::new(f32::from(ink.y_min) / em, f32::from(ink.y_max) / em);
                let box_of = if c.is_ascii_graphic() { font.ascii } else { font.all };
                if box_of.join(ink) != box_of {
                    outside.push((font.name, c, ink));
                }
            }
        }
        assert!(outside.is_empty(), "{outside:?}");
    }

    /// Glyphs of each kind from the AFM files, by face: the first and third
    /// numbers of `B`. The table holds at least that, and not much more.
    #[test]
    fn the_standard_overhangs_are_those_of_the_afm_files() {
        for (name, c, (left, right)) in [
            ("Times-Italic", 'f', (-147.0, 424.0)),
            ("Times-Italic", 'j', (-124.0, 276.0)),
            ("Times-Italic", 'n', (0.0, 0.0)),
            ("Times-Roman", 'f', (0.0, 383.0)),
            ("Times-BoldItalic", 'f', (-169.0, 446.0)),
            ("Helvetica-Oblique", 'f', (0.0, 416.0)),
            ("Helvetica-BoldOblique", 'f', (0.0, 469.0)),
            ("Helvetica", 'n', (0.0, 0.0)),
            ("Helvetica", '\u{2044}', (-166.0, 333.0)),
            ("Courier-Oblique", 'f', (0.0, 662.0)),
            ("Symbol", '\u{2044}', (-180.0, 340.0)),
            ("ZapfDingbats", '\u{2701}', (0.0, 0.0)),
        ] {
            let (got_left, got_right) = overhang(name, c);
            let (got_left, got_right) = (got_left * 1000.0, got_right * 1000.0);
            assert!(got_left <= left + 0.01 && got_left > left - 40.0, "{name} {c}: left {got_left}");
            assert!(got_right >= right - 0.01 && got_right < right + 40.0, "{name} {c}: right {got_right}");
        }
    }

    /// Along the line too, the bundled face inks inside the table or inside its
    /// advance, to a unit of rounding.
    #[cfg(feature = "rendering")]
    #[test]
    fn the_bundled_faces_ink_inside_the_standard_overhangs() {
        let mut outside = Vec::new();
        for font in STANDARD.iter().filter(|font| !matches!(font.name, "Symbol" | "ZapfDingbats")) {
            let program = crate::host::font_embed::standard_text_face(font.name).unwrap();
            let face = Face::parse(&program, 0).unwrap();
            let em = f32::from(face.units_per_em());
            for c in ('!'..='\u{17F}').chain('\u{2010}'..='\u{2044}') {
                let Some(glyph) = face.glyph_index(c) else { continue };
                let Some(ink) = face.glyph_bounding_box(glyph) else { continue };
                // The characters no standard font has take no glyph of it.
                if super::super::standard_widths::above_ascii("Helvetica", c).is_none() && !c.is_ascii() {
                    continue;
                }
                let advance = f32::from(face.glyph_hor_advance(glyph).unwrap()) / em;
                let (left, right) = overhang(font.name, c);
                let inked = (f32::from(ink.x_min) / em, f32::from(ink.x_max) / em);
                if inked.0 < left - 0.002 || inked.1 > right.max(advance) + 0.002 {
                    outside.push((font.name, c, inked, (left, right), advance));
                }
            }
        }
        assert!(outside.is_empty(), "{outside:?}");
    }

    /// Every glyph of Symbol that passes its advance, by its code: the first and
    /// third numbers of `B`.
    #[test]
    fn the_codes_of_symbol_find_their_overhang() {
        #[rustfmt::skip]
        let afm: [(u8, i16, i16); 23] = [
            (67, -9, 704), (69, 0, 617), (71, 0, 609), (72, 0, 729), (82, 0, 563),
            (85, -8, 694), (90, 0, 636), (95, -2, 502), (96, 0, 1090), (103, 0, 484),
            (107, 0, 558), (110, -9, 475), (121, 0, 701), (161, -2, 610), (164, -180, 340),
            (178, 0, 413), (190, -60, 1050), (230, 0, 436), (232, 0, 436), (242, 0, 291),
            (246, 0, 466), (247, 0, 466), (248, 0, 466),
        ];
        let lost: Vec<_> = afm
            .iter()
            .filter(|(code, left, right)| {
                let want = (f32::from(*left) / 1000.0, f32::from(*right) / 1000.0);
                overhang("Symbol", char::from(*code)) != want
            })
            .collect();
        assert!(lost.is_empty(), "{lost:?}");
    }
}
