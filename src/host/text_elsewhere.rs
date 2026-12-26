//! Which places of a document hold text that is on no page a redaction reads,
//! as a save would write them now: a redaction leaves them, and its report
//! names them so that a caller can.
//!
//! It is a child module of the editor (see `document_editor.rs`), so it reads
//! the edits staged so far.

use super::DocumentEditor;
use crate::editor::form_fields::FormFieldValue;
use crate::editor::EditableDocument;
use crate::error::Result;
use crate::object::{Object, ObjectRef};
use std::collections::{HashMap, HashSet};

/// The `/Info` entries that say who made the file and when, not what is in it.
const MAKER_KEYS: [&str; 5] = ["Creator", "Producer", "CreationDate", "ModDate", "Trapped"];

/// The places that hold text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct TextElsewhere {
    pub bookmarks: bool,
    pub metadata: bool,
    pub attachments: bool,
    pub form_values: bool,
    /// A page that is in no page tree: a template a script can show.
    pub hidden_pages: bool,
}

/// Whether a field's `/V` holds text: a string, or a list with one. The state
/// of a checkbox or a radio button is a name, and names no text.
fn is_text(value: &Object) -> bool {
    match value {
        Object::String(text) => !text.is_empty(),
        Object::Array(items) => items.iter().any(is_text),
        Object::Stream { .. } => true,
        _ => false,
    }
}

impl DocumentEditor {
    /// Reads the places from the catalog, the `/Info` and the form; the form's
    /// fields are read up to the first value.
    pub(super) fn text_elsewhere(&mut self) -> Result<TextElsewhere> {
        let root = self.source.trailer().as_dict().and_then(|t| t.get("Root")).cloned();
        let catalog = match root.as_ref() {
            Some(root) => self.staged(root)?.as_dict().cloned().unwrap_or_default(),
            None => HashMap::new(),
        };
        Ok(TextElsewhere {
            bookmarks: self.entry(&catalog, "Outlines")?.is_some_and(|outlines| {
                outlines.as_dict().is_some_and(|outlines| outlines.contains_key("First"))
            }),
            metadata: catalog.contains_key("Metadata") || self.has_document_info()?,
            attachments: !self.embedded_files.is_empty()
                || catalog.contains_key("AF")
                || match self.entry(&catalog, "Names")? {
                    Some(names) => names.as_dict().is_some_and(|n| n.contains_key("EmbeddedFiles")),
                    None => false,
                },
            form_values: !self.remove_acroform && self.has_field_text(&catalog)?,
            hidden_pages: self.has_hidden_pages(&catalog)?,
        })
    }

    /// Whether the document names a page that its page tree does not hold: any
    /// in `/Names /Templates`, and one in `/Names /Pages` that no reader pages
    /// to. A redaction works on the pages of the tree, so what such a page
    /// repeats of them stays.
    fn has_hidden_pages(&self, catalog: &HashMap<String, Object>) -> Result<bool> {
        let Some(names) = self.entry(catalog, "Names")? else { return Ok(false) };
        let Some(names) = names.as_dict() else { return Ok(false) };
        let mut shown: Option<HashSet<u32>> = None;
        for (key, hidden) in [("Templates", true), ("Pages", false)] {
            let mut seen: HashSet<u32> = HashSet::new();
            let mut stack: Vec<Object> = names.get(key).cloned().into_iter().collect();
            while let Some(node) = stack.pop() {
                crate::cancel::poll()?;
                if node.as_reference().is_some_and(|r| !seen.insert(r.id)) {
                    continue;
                }
                let node = self.staged(&node)?;
                let Some(node) = node.as_dict() else { continue };
                if let Some(Object::Array(kids)) = self.entry(node, "Kids")? {
                    stack.extend(kids);
                }
                let Some(Object::Array(pairs)) = self.entry(node, "Names")? else { continue };
                for page in pairs.chunks(2).filter_map(|pair| pair.get(1)) {
                    let listed = match page.as_reference() {
                        Some(_) if hidden => false,
                        Some(page) => {
                            if shown.is_none() {
                                let pages = self.source.all_page_refs()?;
                                shown = Some(pages.into_iter().map(|page| page.id).collect());
                            }
                            shown.as_ref().is_some_and(|shown| shown.contains(&page.id))
                        },
                        None => false,
                    };
                    if !listed && !matches!(page, Object::Null) {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    /// `object`, a reference followed to its staged edit or its source.
    fn staged(&self, object: &Object) -> Result<Object> {
        match object {
            Object::Reference(r) => self.staged_object(*r),
            other => Ok(other.clone()),
        }
    }

    fn entry(&self, dict: &HashMap<String, Object>, key: &str) -> Result<Option<Object>> {
        dict.get(key).map(|value| self.staged(value)).transpose()
    }

    fn has_document_info(&mut self) -> Result<bool> {
        if self.modified_info.is_some() {
            let info = self.get_info()?;
            return Ok([info.title, info.author, info.subject, info.keywords]
                .into_iter()
                .flatten()
                .any(|text| !text.is_empty()));
        }
        let info = self.source.trailer().as_dict().and_then(|t| t.get("Info")).cloned();
        let Some(info) = info else { return Ok(false) };
        let info = self.staged(&info)?;
        Ok(info.as_dict().into_iter().flatten().any(|(key, value)| {
            !MAKER_KEYS.contains(&key.as_str()) && self.staged(value).is_ok_and(|v| is_text(&v))
        }))
    }

    fn has_field_text(&self, catalog: &HashMap<String, Object>) -> Result<bool> {
        let set = self.modified_form_fields.iter().any(|(name, field)| {
            !self.deleted_form_fields.contains(name)
                && match field.value() {
                    FormFieldValue::Text(text) | FormFieldValue::Choice(text) => !text.is_empty(),
                    FormFieldValue::MultiChoice(texts) => texts.iter().any(|text| !text.is_empty()),
                    FormFieldValue::Boolean(_) | FormFieldValue::None => false,
                }
        });
        if set {
            return Ok(true);
        }
        let Some(form) = self.entry(catalog, "AcroForm")? else { return Ok(false) };
        let Some(fields) = form.as_dict().and_then(|form| form.get("Fields")) else {
            return Ok(false);
        };
        let dropped = self.redacted_annotation_ids()?;
        let mut seen: HashSet<u32> = HashSet::new();
        let mut stack: Vec<(ObjectRef, String)> = Vec::new();
        let push = |list: &Object, parent: &str, stack: &mut Vec<(ObjectRef, String)>| {
            let kids = list.as_array().into_iter().flatten().filter_map(Object::as_reference);
            stack.extend(kids.map(|kid| (kid, parent.to_string())));
        };
        push(&self.staged(fields)?, "", &mut stack);
        while let Some((field, parent)) = stack.pop() {
            crate::cancel::poll()?;
            if dropped.contains(&field.id) || !seen.insert(field.id) {
                continue;
            }
            // A field that cannot be read is not known to hold no text.
            let Ok(object) = self.staged_object(field) else { return Ok(true) };
            let Some(dict) = object.as_dict() else { continue };
            let name = match dict.get("T") {
                Some(Object::String(own)) => {
                    let own = crate::optional_content::decode_pdf_text_string(own);
                    if parent.is_empty() { own } else { format!("{parent}.{own}") }
                },
                _ => parent,
            };
            if self.deleted_form_fields.contains(&name) {
                continue;
            }
            let kids = self.entry(dict, "Kids")?;
            // A field whose every widget a redaction dropped goes with them.
            let gone = kids.as_ref().and_then(Object::as_array).is_some_and(|kids| {
                !kids.is_empty()
                    && kids.iter().all(|kid| kid.as_reference().is_some_and(|k| dropped.contains(&k.id)))
            });
            if !gone
                && !self.modified_form_fields.contains_key(&name)
                && self.entry(dict, "V")?.is_some_and(|value| is_text(&value))
            {
                return Ok(true);
            }
            if let Some(kids) = kids {
                push(&kids, &name, &mut stack);
            }
        }
        Ok(false)
    }
}
