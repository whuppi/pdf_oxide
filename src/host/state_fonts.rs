//! The font an ExtGState sets (`/Font [reference size]`), for every reader of
//! text: `gs` selects it as `Tf` selects a named one, but the resources give it
//! no name.

use crate::document::PdfDocument;
use crate::object::{Object, ObjectRef};
use std::collections::HashMap;

/// The name `font` goes by where fonts are held by resource name. It is the
/// same in every content stream, and no font resource can have it: a PDF name
/// holds no NUL.
pub(crate) fn state_font_key(font: ObjectRef) -> String {
    format!("\0{} {}", font.id, font.gen)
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
/// object cannot be named.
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

/// The fonts and sizes the ExtGStates of `resources` set, by the state's
/// resource name. A state whose font cannot be read is left out.
pub(crate) fn state_fonts(
    source: &PdfDocument,
    resources: &Object,
) -> HashMap<String, (ObjectRef, f32)> {
    let resources = source.resolve_object(resources).ok();
    let states = resources
        .as_ref()
        .and_then(Object::as_dict)
        .and_then(|d| d.get("ExtGState"))
        .and_then(|states| source.resolve_object(states).ok());
    let mut out = HashMap::new();
    for (name, state) in states.as_ref().and_then(Object::as_dict).into_iter().flatten() {
        let Ok(state) = source.resolve_object(state) else { continue };
        let Some(state) = state.as_dict() else { continue };
        if let Ok(Some(font)) = state_font(source, state) {
            out.insert(name.clone(), font);
        }
    }
    out
}

/// `object` as a finite number, a reference followed.
pub(crate) fn number(source: &PdfDocument, object: &Object) -> Option<f32> {
    let object = source.resolve_object(object).ok()?;
    let value = object.as_real().or_else(|| object.as_integer().map(|i| i as f64))? as f32;
    value.is_finite().then_some(value)
}
