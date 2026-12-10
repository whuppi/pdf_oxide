//! Text an annotation or a form field shows with a font the standard fonts
//! lack: the operations of its appearance, routed to one embedded face before
//! the fonts are subset, then serialized with the subset's remappers.

use super::content_stream::{ContentStreamBuilder, ContentStreamOp};
use super::form_fields::FormFieldEntry;
use crate::error::Result;
use crate::fonts::GlyphRemapper;
use crate::object::{decode_pdf_text_string, Object};
use std::collections::HashMap;

/// The operations of one appearance, and once the fonts are subset, the stream
/// they serialize to with the font objects it names.
#[derive(Debug, Clone)]
pub(crate) struct RoutedStream {
    pub(crate) operations: Vec<ContentStreamOp>,
    pub(crate) content: Option<Vec<u8>>,
    pub(crate) fonts: HashMap<String, Object>,
}

impl RoutedStream {
    pub(crate) fn new(operations: Vec<ContentStreamOp>) -> Self {
        Self { operations, content: None, fonts: HashMap::new() }
    }

    /// Serializes with the subset fonts' remappers and keeps the font objects
    /// the operations select.
    pub(crate) fn finalize(
        &mut self,
        remappers: &HashMap<String, GlyphRemapper>,
        font_resources: &HashMap<String, Object>,
    ) -> Result<()> {
        let mut stream = ContentStreamBuilder::new();
        let operations = self.operations.clone();
        stream.rewrite_operations(|_| Ok(operations))?;
        self.content = Some(stream.build_with_remappers(remappers)?);
        for operation in &self.operations {
            if let ContentStreamOp::SetFont(name, _) = operation {
                if let Some(font) = font_resources.get(name) {
                    self.fonts.insert(name.clone(), font.clone());
                }
            }
        }
        Ok(())
    }

    /// The form XObject of the appearance: its box and the fonts it names.
    pub(crate) fn xobject(&self, width: f32, height: f32) -> Object {
        let mut dict = HashMap::new();
        dict.insert("Type".to_string(), Object::Name("XObject".to_string()));
        dict.insert("Subtype".to_string(), Object::Name("Form".to_string()));
        dict.insert(
            "BBox".to_string(),
            Object::Array(vec![Object::Real(0.0), Object::Real(0.0), Object::Real(width as f64), Object::Real(height as f64)]),
        );
        let mut resources = HashMap::new();
        resources.insert("Font".to_string(), Object::Dictionary(self.fonts.clone()));
        dict.insert("Resources".to_string(), Object::Dictionary(resources));
        Object::stream(dict, self.content.clone().unwrap_or_default())
    }
}

/// A form field whose text no standard font encodes: the face that draws it
/// and the appearance written for it.
#[derive(Debug, Clone)]
pub(crate) struct RoutedField {
    /// The field's place in the page's list.
    pub(crate) index: usize,
    /// The resource name of the subset the appearance draws from.
    pub(crate) resource: String,
    /// The whole face the `DA` and the AcroForm's resources name.
    pub(crate) da_resource: String,
    pub(crate) stream: RoutedStream,
    pub(crate) width: f32,
    pub(crate) height: f32,
}

/// What a form field shows: its lines, the size and colour of its `/DA`, and
/// whether the text is centred (a push button's caption).
pub(crate) struct FieldText {
    pub(crate) lines: Vec<String>,
    pub(crate) size: f32,
    pub(crate) color: String,
    pub(crate) centred: bool,
    /// Whether the field is read-only: no user types in it, so a subset is enough.
    pub(crate) read_only: bool,
}

fn lookup<'a>(entry: &'a FormFieldEntry, key: &str) -> Option<&'a Object> {
    entry.widget_dict.get(key).or_else(|| entry.field_dict.get(key))
}

fn text_of(object: &Object) -> Option<String> {
    match object {
        Object::String(bytes) => Some(decode_pdf_text_string(bytes)),
        _ => None,
    }
}

/// The text a field shows: a text field's value, a combo box's selection, a
/// list box's options, a push button's caption.
pub(crate) fn field_text(entry: &FormFieldEntry) -> Option<FieldText> {
    let flags = match lookup(entry, "Ff") {
        Some(Object::Integer(f)) => *f,
        _ => 0,
    };
    let (lines, centred) = match entry.field_type.as_str() {
        "Tx" => {
            // A value the builder sets as the default is the one a viewer shows.
            let shown = lookup(entry, "V").or_else(|| lookup(entry, "DV"))?;
            (text_of(shown)?.split('\n').map(str::to_string).collect(), false)
        },
        "Ch" if flags & (1 << 17) != 0 => (vec![text_of(lookup(entry, "V")?)?], false),
        "Ch" => {
            let Some(Object::Array(options)) = lookup(entry, "Opt") else { return None };
            let lines = options
                .iter()
                .filter_map(|o| match o {
                    Object::Array(pair) => pair.last().and_then(text_of),
                    other => text_of(other),
                })
                .collect();
            (lines, false)
        },
        "Btn" if flags & (1 << 16) != 0 => {
            let Some(Object::Dictionary(mk)) = lookup(entry, "MK") else { return None };
            (vec![text_of(mk.get("CA")?)?], true)
        },
        _ => return None,
    };
    // A field with no DA (a push button) shows 12 pt black.
    let da = lookup(entry, "DA").and_then(text_of).unwrap_or_default();
    let tokens: Vec<&str> = da.split_whitespace().collect();
    let tf = tokens.iter().position(|t| *t == "Tf");
    let size = tf
        .and_then(|tf| tokens.get(tf.checked_sub(1)?))
        .and_then(|s| s.parse::<f32>().ok())
        .filter(|s| *s > 0.0)
        .unwrap_or(12.0);
    let color = match tf {
        Some(tf) if tokens.last() == Some(&"rg") || tokens.last() == Some(&"g") => tokens[tf + 1..].join(" "),
        _ => "0 g".to_string(),
    };
    Some(FieldText { lines, size, color, centred, read_only: flags & 1 != 0 })
}

/// Names `resource` as the font of the `/DA` in `dict`.
pub(crate) fn rename_da_font(dict: &mut HashMap<String, Object>, resource: &str) {
    if !dict.contains_key("DA") {
        // Only a dictionary that carries the field's value takes the entry.
        return;
    }
    let Some(da) = dict.get("DA").and_then(text_of) else { return };
    let mut tokens: Vec<String> = da.split_whitespace().map(str::to_string).collect();
    if let Some(tf) = tokens.iter().position(|t| t == "Tf") {
        if tf >= 2 {
            tokens[tf - 2] = format!("/{}", crate::host::name_bytes::escape_name(resource));
        }
    }
    dict.insert("DA".to_string(), Object::text_string(tokens.join(" ")));
}
