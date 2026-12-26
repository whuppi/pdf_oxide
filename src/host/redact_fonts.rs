//! What a redaction pass must know of a font to place its glyphs, read from
//! the font's dictionary: whether its widths can be read, the width of a code
//! `/Widths` leaves out, and the matrix and glyph boxes of a Type 3 font. A
//! font this cannot tell is left out of the pass's metrics, so a show in it
//! refuses.

use crate::content::graphics_state::Matrix;
use crate::content::operators::Operator;
use crate::document::PdfDocument;
use crate::fonts::FontInfo;
use crate::geometry::Rect;
use crate::host::content::parts::decoded_reader;
use crate::host::content::{Mode, Operators};
use crate::host::state_fonts::number;
use crate::object::Object;
use crate::redaction::engine::{ShownFont, Type3Glyphs, UnlistedWidth};
use smallvec::SmallVec;
use std::collections::{HashMap, HashSet};

/// How many operators of a glyph procedure are read to find its `d0` or `d1`,
/// which the format puts first.
const LEADING_OPERATORS: usize = 16;

/// The font `object` as the pass places its glyphs, or `None` when it cannot.
/// `boxes` asks for the boxes of a Type 3 font's glyphs, which a pass without
/// regions does not read.
pub(crate) fn shown_font(source: &PdfDocument, object: &Object, boxes: bool) -> Option<ShownFont> {
    let info = FontInfo::from_dict(object, source).ok()?;
    let dict = object.as_dict()?;
    if let Some(widths) = dict.get("Widths") {
        // The metrics leave out an element that is no number, which moves the
        // widths after it to other codes.
        let widths = source.resolve_object(widths).ok()?;
        let plain = |item: &Object| item.as_integer().is_some() || item.as_real().is_some();
        if !widths.as_array()?.iter().all(plain) {
            return None;
        }
    }
    let unlisted = unlisted_width(source, dict, &info.base_font)?;
    let type3 = if info.subtype == "Type3" {
        Some(type3_glyphs(source, dict, &info, boxes)?)
    } else {
        None
    };
    Some(ShownFont::new(info, unlisted, type3))
}

/// The fourteen fonts whose metrics every reader has.
const STANDARD_FONTS: [&str; 14] = [
    "Courier",
    "Courier-Bold",
    "Courier-Oblique",
    "Courier-BoldOblique",
    "Helvetica",
    "Helvetica-Bold",
    "Helvetica-Oblique",
    "Helvetica-BoldOblique",
    "Times-Roman",
    "Times-Bold",
    "Times-Italic",
    "Times-BoldItalic",
    "Symbol",
    "ZapfDingbats",
];

/// Where the font `dict`, named `name`, says the width of a code it does not
/// list. `None` when its descriptor cannot be read.
fn unlisted_width(
    source: &PdfDocument,
    dict: &HashMap<String, Object>,
    name: &str,
) -> Option<UnlistedWidth> {
    let descriptor = match dict.get("FontDescriptor") {
        Some(descriptor) => source.resolve_object(descriptor).ok()?,
        None => Object::Null,
    };
    let descriptor = descriptor.as_dict();
    if let Some(width) = descriptor.and_then(|d| d.get("MissingWidth")) {
        return Some(number(source, width).map_or(UnlistedWidth::Unknown, UnlistedWidth::Stated));
    }
    let embedded = descriptor.is_some_and(|d| {
        ["FontFile", "FontFile2", "FontFile3"].iter().any(|key| d.contains_key(*key))
    });
    let standard =
        !embedded && !dict.contains_key("Widths") && STANDARD_FONTS.contains(&name);
    Some(if standard { UnlistedWidth::Standard } else { UnlistedWidth::Unknown })
}

fn numbers<const N: usize>(source: &PdfDocument, object: &Object) -> Option<[f32; N]> {
    let object = source.resolve_object(object).ok()?;
    let items: Option<Vec<f32>> = object.as_array()?.iter().map(|item| number(source, item)).collect();
    items?.try_into().ok()
}

/// The matrix and glyph boxes of a Type 3 font. `None` when its matrix is
/// missing or unreadable, flattens the glyphs or tilts their baseline: the pen
/// moves along the baseline alone.
fn type3_glyphs(
    source: &PdfDocument,
    dict: &HashMap<String, Object>,
    info: &FontInfo,
    boxes: bool,
) -> Option<Type3Glyphs> {
    let [a, b, c, d, e, f] = numbers::<6>(source, dict.get("FontMatrix")?)?;
    let flat = |v: f32| v.abs() <= 1e-9;
    if flat(a) || flat(d) || !flat(b) {
        return None;
    }
    let mut glyphs = Type3Glyphs {
        matrix: Matrix { a, b, c, d, e, f },
        font_box: None,
        code_boxes: HashMap::new(),
        blank: HashSet::new(),
    };
    if !boxes {
        return Some(glyphs);
    }
    glyphs.font_box = dict.get("FontBBox").and_then(|b| numbers::<4>(source, b)).and_then(solid);
    let procedures = dict.get("CharProcs").and_then(|p| source.resolve_object(p).ok());
    let procedures = procedures.as_ref().and_then(Object::as_dict);
    for (code, name) in &info.diff_glyph_names {
        let Some(procedure) = procedures.and_then(|p| p.get(name)) else { continue };
        if let Some(found) = declared_box(source, procedure) {
            glyphs.code_boxes.insert(*code, found);
        } else if glyphs.font_box.is_none() && paints_nothing(source, procedure) {
            glyphs.blank.insert(*code);
        }
    }
    Some(glyphs)
}

/// Whether the glyph procedure `procedure` is read whole and holds nothing
/// that can put ink on the page: a space in a font that states no box.
fn paints_nothing(source: &PdfDocument, procedure: &Object) -> bool {
    let Ok(object) = source.resolve_object(procedure) else { return false };
    let Ok(reader) = decoded_reader(&object) else { return false };
    let mut operators = Operators::<_>::new(reader, Mode::Full);
    let blank = operators.by_ref().all(|operator| match operator {
        Ok(Operator::Other { name, .. }) => name == "d0" || name == "d1",
        Ok(operator) => matches!(
            operator,
            Operator::SaveState
                | Operator::RestoreState
                | Operator::Cm { .. }
                | Operator::SetLineWidth { .. }
                | Operator::MoveTo { .. }
                | Operator::LineTo { .. }
                | Operator::Rectangle { .. }
                | Operator::ClosePath
                | Operator::ClipNonZero
                | Operator::ClipEvenOdd
                | Operator::EndPath
        ),
        Err(_) => false,
    });
    blank && operators.damage().is_clean()
}

/// The box `[x0 y0 x1 y1]`, or `None` when it has no area: a font that states
/// no box writes zeros.
fn solid([x0, y0, x1, y1]: [f32; 4]) -> Option<Rect> {
    (x0 != x1 && y0 != y1)
        .then(|| Rect::from_points(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)))
}

/// The box the `d1` of the glyph procedure `procedure` declares.
fn declared_box(source: &PdfDocument, procedure: &Object) -> Option<Rect> {
    let object = source.resolve_object(procedure).ok()?;
    let operators = Operators::<_>::new(decoded_reader(&object).ok()?, Mode::Full);
    for operator in operators.take(LEADING_OPERATORS) {
        let Operator::Other { name, operands } = operator.ok()? else { continue };
        if name == "d0" {
            return None;
        }
        if name == "d1" {
            let values: Option<Vec<f32>> = operands.iter().map(|o| number(source, o)).collect();
            let [_, _, x0, y0, x1, y1] = values?.try_into().ok()?;
            return solid([x0, y0, x1, y1]);
        }
    }
    None
}
