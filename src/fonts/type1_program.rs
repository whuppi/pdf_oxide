//! The outlines of an embedded Type 1 program (`/FontFile`), by glyph name and
//! by code, drawn into the same [`OutlineBuilder`] a TrueType or CFF face draws
//! into, so whoever needs outlines reads every kind of program one way.
//!
//! `read-fonts` parses the program (PFA, PFB, or the bare form a PDF holds) and
//! runs its charstrings. What it allocates is in proportion to the bytes it is
//! given, never to a count they state, and it bounds a hostile glyph itself:
//! subroutines nest ten deep (`NESTING_DEPTH_LIMIT`), one glyph runs a million
//! operators and operands (`MAX_OPERATIONS`), and the stack holds 513 operands
//! (`MAX_STACK`). Past any of them the glyph is an error, not a shape.
//!
//! The CID-keyed form of Type 1 is not read; PDF has no key to embed it with.

use super::font_dict::glyph_name_to_unicode;
use read_fonts::model::pen::OutlinePen;
use read_fonts::ps::type1::Type1Font;
use read_fonts::types::GlyphId;
use std::borrow::Cow;
use ttf_parser::OutlineBuilder;

/// The program cannot be read, or the glyph's charstring fails: what a reader
/// draws is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Unreadable;

/// A Type 1 program that was read.
pub(crate) struct Type1Program {
    font: Type1Font,
}

impl std::fmt::Debug for Type1Program {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Type1Program").field("glyphs", &self.font.num_glyphs()).finish()
    }
}

impl Type1Program {
    /// Whether `data` is meant as a Type 1 program: PostScript text, or a PFB
    /// segment of it.
    pub(crate) fn claims(data: &[u8]) -> bool {
        let text = data.trim_ascii_start();
        text.starts_with(b"%!") || data.starts_with(&[0x80, 0x01])
    }

    /// Reads the program.
    pub(crate) fn read(data: &[u8]) -> Result<Self, Unreadable> {
        // The parser takes two first lines; readers take any.
        const FIRST: &[u8] = b"%!PS-AdobeFont";
        let data = if data.starts_with(FIRST) || data.starts_with(&[0x80, 0x01]) {
            Cow::Borrowed(data)
        } else {
            Cow::Owned([FIRST, b"\n", data].concat())
        };
        Type1Font::new(&data).map(|font| Self { font }).map_err(|_| Unreadable)
    }

    /// The units the outlines are drawn in, to the em.
    pub(crate) fn units_per_em(&self) -> f32 {
        (self.font.upem() as f32).max(1.0)
    }

    /// The glyph called `name`.
    pub(crate) fn glyph_named(&self, name: &str) -> Option<GlyphId> {
        self.font.glyph_names().find(|(_, other)| *other == name).map(|(glyph, _)| glyph)
    }

    /// The glyph whose name stands for `c`.
    pub(crate) fn glyph_of_char(&self, c: char) -> Option<GlyphId> {
        self.font
            .glyph_names()
            .find(|(_, name)| glyph_name_to_unicode(name) == Some(c))
            .map(|(glyph, _)| glyph)
    }

    /// The glyph the program's own encoding puts at `code`.
    pub(crate) fn glyph_at(&self, code: u8) -> Option<GlyphId> {
        self.font.encoding()?.map(code).filter(|glyph| *glyph != GlyphId::NOTDEF)
    }

    /// Draws `glyph`, its accents and the program's `/FontMatrix` applied.
    pub(crate) fn outline(
        &self,
        glyph: GlyphId,
        builder: &mut dyn OutlineBuilder,
    ) -> Result<(), Unreadable> {
        self.font.draw(glyph, None, &mut Pen(builder)).map(|_| ()).map_err(|_| Unreadable)
    }

    /// The box round the points of `glyph`, control points included, or `None`
    /// when it draws nothing: left, bottom, right and top.
    pub(crate) fn bounds(&self, glyph: GlyphId) -> Result<Option<[f32; 4]>, Unreadable> {
        let mut bounds = Bounds(None);
        self.outline(glyph, &mut bounds)?;
        Ok(bounds.0)
    }
}

/// `read-fonts`' pen over `ttf-parser`'s builder.
struct Pen<'a>(&'a mut dyn OutlineBuilder);

impl OutlinePen for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0.quad_to(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.0.curve_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

struct Bounds(Option<[f32; 4]>);

impl Bounds {
    fn add(&mut self, x: f32, y: f32) {
        let [left, bottom, right, top] = self.0.unwrap_or([x, y, x, y]);
        self.0 = Some([left.min(x), bottom.min(y), right.max(x), top.max(y)]);
    }
}

impl OutlineBuilder for Bounds {
    fn move_to(&mut self, x: f32, y: f32) {
        self.add(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.add(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.add(x1, y1);
        self.add(x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.add(x1, y1);
        self.add(x2, y2);
        self.add(x, y);
    }
    fn close(&mut self) {}
}
