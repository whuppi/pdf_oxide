//! A stand-in program whose glyphs take the advances a font was laid out with.
//!
//! A font with no twin (a narrow, black or light name, or one whose `/Widths`
//! differ from every face) is drawn with the face of its nearest family, each
//! glyph scaled sideways to the width the file gives its code, which is what
//! the PDF/A width rule asks of an embedded program (ISO 19005-1 §6.3.6). The
//! scaling goes both ways, so the ink fills the advance. PDFium, drawing a
//! stand-in it chose itself, scales a glyph only when the file's width is the
//! narrower one and centres it when it is wider (charposlist.cpp); the two
//! look alike for a narrow name and differ for a wide or black one, where
//! PDFium leaves the letters as thin as the stand-in's with space around them.
//! A glyph is written per code, so two codes of one glyph may take two widths,
//! and a composite glyph is written as its contours, scaled with them.

use super::sfnt::{mac_cmap, with_cmap};
use crate::host::font_subset::truetype::tables;

/// One point of a glyph contour, in font units.
#[derive(Clone, Copy)]
struct Point {
    x: f32,
    y: f32,
    on: bool,
}

#[derive(Default)]
struct Contours {
    closed: Vec<Vec<Point>>,
    open: Vec<Point>,
}

impl Contours {
    fn push(&mut self, x: f32, y: f32, on: bool) {
        self.open.push(Point { x, y, on });
    }
}

impl ttf_parser::OutlineBuilder for Contours {
    fn move_to(&mut self, x: f32, y: f32) {
        self.close();
        self.push(x, y, true);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.push(x, y, true);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.push(x1, y1, false);
        self.push(x, y, true);
    }
    fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, x: f32, y: f32) {
        // A `glyf` face has no cubic curves.
        self.push(x, y, true);
    }
    fn close(&mut self) {
        let mut contour = std::mem::take(&mut self.open);
        // A closing segment back to the first point is implied.
        if let (Some(first), Some(last)) = (contour.first().copied(), contour.last().copied()) {
            if contour.len() > 1 && last.on && last.x == first.x && last.y == first.y {
                contour.pop();
            }
        }
        if !contour.is_empty() {
            self.closed.push(contour);
        }
    }
}

/// A glyph's `glyf` entry and what the other tables say about it.
struct Glyph {
    data: Vec<u8>,
    advance: u16,
    x_min: i16,
    points: usize,
    contours: usize,
}

fn coordinate(value: f32) -> i16 {
    value.round().clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
}

/// The simple glyph of `contours` with x scaled by `factor`, empty when it has
/// no contour.
fn encode(contours: &[Vec<Point>], factor: f32, advance: u16) -> Glyph {
    let points: Vec<(i16, i16, bool)> = contours
        .iter()
        .flatten()
        .map(|p| (coordinate(p.x * factor), coordinate(p.y), p.on))
        .collect();
    if points.is_empty() {
        return Glyph { data: Vec::new(), advance, x_min: 0, points: 0, contours: 0 };
    }
    let bound = |pick: fn(&(i16, i16, bool)) -> i16, max: bool| {
        let values = points.iter().map(pick);
        if max { values.max() } else { values.min() }.unwrap_or(0)
    };
    let (x_min, y_min) = (bound(|p| p.0, false), bound(|p| p.1, false));
    let (x_max, y_max) = (bound(|p| p.0, true), bound(|p| p.1, true));

    let mut data = Vec::new();
    data.extend_from_slice(&(contours.len() as i16).to_be_bytes());
    for value in [x_min, y_min, x_max, y_max] {
        data.extend_from_slice(&value.to_be_bytes());
    }
    let mut end = 0usize;
    for contour in contours {
        end += contour.len();
        data.extend_from_slice(&((end - 1) as u16).to_be_bytes());
    }
    data.extend_from_slice(&0u16.to_be_bytes()); // no instructions
    data.extend(points.iter().map(|p| u8::from(p.2)));
    for axis in [0, 1] {
        let mut last = 0i16;
        for point in &points {
            let value = if axis == 0 { point.0 } else { point.1 };
            data.extend_from_slice(&value.wrapping_sub(last).to_be_bytes());
            last = value;
        }
    }
    if data.len() % 2 != 0 {
        data.push(0);
    }
    Glyph { data, advance, x_min, points: points.len(), contours: contours.len() }
}

/// What a scaled program holds: its bytes and the glyph of each code.
pub(crate) struct Scaled {
    pub program: Vec<u8>,
    pub glyphs: [u8; 256],
}

fn put16(table: &mut [u8], at: usize, value: u16) -> Option<()> {
    table.get_mut(at..at + 2)?.copy_from_slice(&value.to_be_bytes());
    Some(())
}

/// A TrueType program with a glyph for each code of `glyphs_of`: the face's
/// glyph `gid`, `width` thousandths of an em wide. `None` when the face is not
/// a `glyf` face, when more than 255 codes are asked for, or when a glyph of it
/// cannot be read.
pub(crate) fn scaled(face_bytes: &[u8], glyphs_of: &[(u8, u16, f32)]) -> Option<Scaled> {
    let face = ttf_parser::Face::parse(face_bytes, 0).ok()?;
    face.tables().glyf?;
    if glyphs_of.len() > 255 {
        return None;
    }
    let units = f32::from(face.units_per_em());
    let mut glyphs = vec![Glyph { data: Vec::new(), advance: (units / 2.0) as u16, x_min: 0, points: 0, contours: 0 }];
    let mut by_code = [0u8; 256];
    for &(code, gid, width) in glyphs_of {
        let id = ttf_parser::GlyphId(gid);
        let own = face.glyph_hor_advance(id)?;
        let target = (width * units / 1000.0).round().clamp(0.0, f32::from(u16::MAX));
        // A width of zero, or a face glyph with no advance, leaves the outline
        // as it is.
        let factor = if target > 0.0 && own > 0 { target / f32::from(own) } else { 1.0 };
        let mut contours = Contours::default();
        // No outline is a glyph with no ink, as a space has.
        let _ = face.outline_glyph(id, &mut contours);
        ttf_parser::OutlineBuilder::close(&mut contours);
        by_code[usize::from(code)] = glyphs.len() as u8;
        glyphs.push(encode(&contours.closed, factor, target as u16));
    }

    let source = |tag: &[u8; 4]| {
        tables(face_bytes)?
            .into_iter()
            .find(|t| &t.tag == tag)
            .map(|t| face_bytes[t.offset..t.offset + t.length].to_vec())
    };
    let mut head = source(b"head")?;
    let mut hhea = source(b"hhea")?;
    let mut maxp = source(b"maxp")?;

    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    let mut hmtx = Vec::new();
    for glyph in &glyphs {
        loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
        glyf.extend_from_slice(&glyph.data);
        hmtx.extend_from_slice(&glyph.advance.to_be_bytes());
        hmtx.extend_from_slice(&glyph.x_min.to_be_bytes());
    }
    loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());

    put16(&mut head, 50, 1)?; // long loca offsets
    put16(&mut hhea, 10, glyphs.iter().map(|g| g.advance).max()?)?;
    put16(&mut hhea, 34, glyphs.len() as u16)?;
    put16(&mut maxp, 4, glyphs.len() as u16)?;
    put16(&mut maxp, 6, glyphs.iter().map(|g| g.points).max()? as u16)?;
    put16(&mut maxp, 8, glyphs.iter().map(|g| g.contours).max()? as u16)?;
    for at in [10, 12, 26, 28, 30] {
        put16(&mut maxp, at, 0)?; // no composite glyphs and no instructions
    }

    let mut parts: Vec<([u8; 4], Vec<u8>)> = vec![
        (*b"glyf", glyf),
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"maxp", maxp),
    ];
    for tag in [b"OS/2", b"name"] {
        if let Some(table) = source(tag) {
            parts.push((*tag, table));
        }
    }
    // Glyph names are per glyph id of the face, so the table says it has none.
    if let Some(mut post) = source(b"post").filter(|p| p.len() >= 32) {
        post.truncate(32);
        post[..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());
        parts.push((*b"post", post));
    }
    parts.sort_by_key(|(tag, _)| *tag);

    // A table directory with the offsets left for `with_cmap`, which lays the
    // tables out and sets every checksum.
    let mut font = vec![0, 1, 0, 0];
    font.extend_from_slice(&(parts.len() as u16).to_be_bytes());
    font.resize(12 + 16 * parts.len(), 0);
    for (i, (tag, bytes)) in parts.iter().enumerate() {
        let offset = font.len();
        let at = 12 + 16 * i;
        font[at..at + 4].copy_from_slice(tag);
        font[at + 8..at + 12].copy_from_slice(&(offset as u32).to_be_bytes());
        font[at + 12..at + 16].copy_from_slice(&(bytes.len() as u32).to_be_bytes());
        font.extend_from_slice(bytes);
    }
    let program = with_cmap(&font, &mac_cmap(&by_code))?;
    Some(Scaled { program, glyphs: by_code })
}
