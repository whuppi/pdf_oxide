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
/// regions does not read. `resources` are those of the stream that shows the
/// font, which the glyphs of one without its own read.
pub(crate) fn shown_font(
    source: &PdfDocument,
    object: &Object,
    boxes: bool,
    resources: &Object,
) -> Option<ShownFont> {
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
        Some(type3_glyphs(source, dict, &info, boxes, resources)?)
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
    resources: &Object,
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
        unmeasured: HashSet::new(),
    };
    if !boxes {
        return Some(glyphs);
    }
    glyphs.font_box = dict.get("FontBBox").and_then(|b| numbers::<4>(source, b)).and_then(solid);
    let procedures = dict.get("CharProcs").and_then(|p| source.resolve_object(p).ok());
    let procedures = procedures.as_ref().and_then(Object::as_dict);
    for (code, name) in &info.diff_glyph_names {
        let Some(procedure) = procedures.and_then(|p| p.get(name)) else { continue };
        // A reader cuts a glyph to the box its `d1` states. One that states
        // none is as large as what it draws, whatever the font's box says.
        if let Some(found) = declared_box(source, procedure) {
            glyphs.code_boxes.insert(*code, found);
            continue;
        }
        match drawn_box(source, procedure, dict.get("Resources").unwrap_or(resources)) {
            Some(Drawn::Nothing) => glyphs.blank.insert(*code),
            Some(Drawn::Box(found)) => {
                glyphs.code_boxes.insert(*code, found);
                false
            },
            None => glyphs.unmeasured.insert(*code),
        };
    }
    Some(glyphs)
}

/// What a glyph procedure puts on the page.
enum Drawn {
    Nothing,
    Box(Rect),
}

/// The box in glyph space of what the glyph procedure `procedure` that
/// resolves in `resources` draws with paths and images; `None` when it draws anything else or
/// cannot be read whole. A clip is not taken off, so the box is never too small.
fn drawn_box(
    source: &PdfDocument,
    procedure: &Object,
    resources: &Object,
) -> Option<Drawn> {
    let object = source.resolve_object(procedure).ok()?;
    let mut operators = Operators::<_>::new(decoded_reader(&object).ok()?, Mode::Full);
    let mut state = (Matrix::identity(), 1.0f32);
    let mut saved = Vec::new();
    let mut path: Option<Rect> = None;
    let mut ink: Option<Rect> = None;
    let join = |to: &mut Option<Rect>, more: Rect| {
        *to = Some(to.map_or(more, |to| to.union(&more)));
    };
    for operator in operators.by_ref() {
        crate::cancel::poll().ok()?;
        let operator = operator.ok()?;
        let mut points: SmallVec<[(f32, f32); 4]> = SmallVec::new();
        let (mut fills, mut strokes, mut ends) = (false, false, false);
        match operator {
            Operator::Other { name, .. } if name == "d0" || name == "d1" => {},
            Operator::SaveState => saved.push(state),
            Operator::RestoreState => state = saved.pop().unwrap_or(state),
            Operator::Cm { a, b, c, d, e, f } => {
                state.0 = Matrix { a, b, c, d, e, f }.multiply(&state.0);
            },
            Operator::SetLineWidth { width } => state.1 = width,
            Operator::MoveTo { x, y } | Operator::LineTo { x, y } => points.push((x, y)),
            Operator::CurveTo { x1, y1, x2, y2, x3, y3 } => {
                points.extend([(x1, y1), (x2, y2), (x3, y3)]);
            },
            Operator::CurveToV { x2, y2, x3, y3 } => points.extend([(x2, y2), (x3, y3)]),
            Operator::CurveToY { x1, y1, x3, y3 } => points.extend([(x1, y1), (x3, y3)]),
            Operator::Rectangle { x, y, width, height } => points.extend([
                (x, y),
                (x + width, y),
                (x + width, y + height),
                (x, y + height),
            ]),
            Operator::ClosePath | Operator::ClipNonZero | Operator::ClipEvenOdd => {},
            Operator::EndPath => ends = true,
            Operator::Fill | Operator::FillEvenOdd => (fills, ends) = (true, true),
            Operator::Stroke | Operator::CloseAndStroke => (strokes, ends) = (true, true),
            Operator::FillStroke
            | Operator::FillStrokeEvenOdd
            | Operator::CloseFillStroke
            | Operator::CloseFillStrokeEvenOdd => (strokes, ends) = (true, true),
            Operator::InlineImage { .. } => join(&mut ink, unit_square(&state.0)),
            Operator::Do { name } if is_image(source, resources, &name) => {
                join(&mut ink, unit_square(&state.0));
            },
            Operator::SetFillRgb { .. }
            | Operator::SetStrokeRgb { .. }
            | Operator::SetFillGray { .. }
            | Operator::SetStrokeGray { .. }
            | Operator::SetFillCmyk { .. }
            | Operator::SetStrokeCmyk { .. }
            | Operator::SetFillColorSpace { .. }
            | Operator::SetStrokeColorSpace { .. }
            | Operator::SetFillColor { .. }
            | Operator::SetStrokeColor { .. }
            | Operator::SetDash { .. }
            | Operator::SetLineCap { .. }
            | Operator::SetLineJoin { .. }
            | Operator::SetRenderingIntent { .. }
            | Operator::SetFlatness { .. }
            | Operator::BeginMarkedContent { .. }
            | Operator::BeginMarkedContentDict { .. }
            | Operator::EndMarkedContent => {},
            _ => return None,
        }
        for (x, y) in points {
            let p = state.0.transform_point(x, y);
            if !p.x.is_finite() || !p.y.is_finite() {
                return None;
            }
            join(&mut path, Rect::from_points(p.x, p.y, p.x, p.y));
        }
        if let (true, Some(drawn)) = (fills || strokes, path) {
            // Half the width, and as far again as a mitred corner may reach.
            let m = &state.0;
            let scale = (m.a.abs() + m.c.abs()).max(m.b.abs() + m.d.abs());
            let reach = if strokes { state.1.abs() / 2.0 * scale * MITER_LIMIT } else { 0.0 };
            join(
                &mut ink,
                Rect::from_points(
                    drawn.left() - reach,
                    drawn.top() - reach,
                    drawn.right() + reach,
                    drawn.bottom() + reach,
                ),
            );
        }
        if ends {
            path = None;
        }
    }
    operators.damage().is_clean().then(|| ink.map_or(Drawn::Nothing, Drawn::Box))
}

/// The miter limit a glyph procedure starts with.
const MITER_LIMIT: f32 = 10.0;

/// Where `matrix` puts the unit square, which an image fills.
fn unit_square(matrix: &Matrix) -> Rect {
    crate::redaction::classify::transform_bbox(&Rect::from_points(0.0, 0.0, 1.0, 1.0), matrix)
}

/// Whether `name` is an image of `resources`.
fn is_image(source: &PdfDocument, resources: &Object, name: &str) -> bool {
    let inner = |dict: Option<&Object>, key: &str| {
        source.resolve_object(dict?).ok()?.as_dict()?.get(key).cloned()
    };
    let image = inner(Some(resources), "XObject")
        .and_then(|images| inner(Some(&images), name))
        .and_then(|image| inner(Some(&image), "Subtype"));
    image.as_ref().and_then(Object::as_name) == Some("Image")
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
