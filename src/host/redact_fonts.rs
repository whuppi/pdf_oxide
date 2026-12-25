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
use crate::object::{Object, ObjectRef};
use crate::redaction::engine::{ShownFont, Type3Glyphs};
use std::collections::HashMap;
use std::sync::Arc;

/// How many operators of a glyph procedure are read to find its `d0` or `d1`,
/// which the format puts first.
const LEADING_OPERATORS: usize = 16;

/// The name the font of the ExtGState `state` goes by among the fonts of its
/// resources. No font resource can have it: a PDF name holds no NUL.
pub(crate) fn state_font_key(state: &str) -> String {
    format!("\0{state}")
}

/// Whether `key` is a [`state_font_key`] and no name of a `/Font` entry.
pub(crate) fn is_state_font_key(key: &str) -> bool {
    key.starts_with('\0')
}

/// The font and size the ExtGState dictionary `state` sets, `None` when it
/// sets none.
///
/// # Errors
/// `Err(())` when its `/Font` is not `[reference number]`: a font that is no
/// object cannot be followed to its scrub.
pub(crate) fn state_font(
    source: &PdfDocument,
    state: &HashMap<String, Object>,
) -> Result<Option<(ObjectRef, f32)>, ()> {
    let Some(value) = state.get("Font") else { return Ok(None) };
    let value = source.resolve_object(value).map_err(|_| ())?;
    let Some([Object::Reference(font), size]) = value.as_array().map(Vec::as_slice) else {
        return Err(());
    };
    match number(source, size) {
        Some(size) => Ok(Some((*font, size))),
        None => Err(()),
    }
}

/// A font an ExtGState sets.
pub(crate) struct StateFont {
    /// The state's resource name.
    pub state: String,
    pub font: ObjectRef,
    pub size: f32,
}

/// The fonts the ExtGStates of `resources` set. A state whose font cannot be
/// read is left out.
pub(crate) fn state_fonts(source: &PdfDocument, resources: &Object) -> Vec<StateFont> {
    let states = resources
        .as_dict()
        .and_then(|d| d.get("ExtGState"))
        .and_then(|states| source.resolve_object(states).ok());
    let mut out = Vec::new();
    for (name, state) in states.as_ref().and_then(Object::as_dict).into_iter().flatten() {
        let Ok(state) = source.resolve_object(state) else { continue };
        let Some(state) = state.as_dict() else { continue };
        if let Ok(Some((font, size))) = state_font(source, state) {
            out.push(StateFont { state: name.clone(), font, size });
        }
    }
    out
}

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
    let missing_width = dict
        .get("FontDescriptor")
        .and_then(|descriptor| source.resolve_object(descriptor).ok())
        .and_then(|descriptor| {
            number(source, descriptor.as_dict()?.get("MissingWidth")?)
        });
    let type3 = if info.subtype == "Type3" {
        Some(type3_glyphs(source, dict, &info, boxes)?)
    } else {
        None
    };
    Some(ShownFont { info: Arc::new(info), missing_width, type3 })
}

fn number(source: &PdfDocument, object: &Object) -> Option<f32> {
    let object = source.resolve_object(object).ok()?;
    let value = object.as_real().or_else(|| object.as_integer().map(|i| i as f64))? as f32;
    value.is_finite().then_some(value)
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
        }
    }
    Some(glyphs)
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
