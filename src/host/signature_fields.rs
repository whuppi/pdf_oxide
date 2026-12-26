//! Which signature fields a document has and which dictionaries their `/V`
//! name. One walk, for the list of signatures and for the rule that a
//! signature's `/Contents` is not encrypted.

use std::collections::{HashMap, HashSet};

use crate::document::PdfDocument;
use crate::error::{Error, Result};
use crate::object::{Object, ObjectRef};

/// A signature field that has a value.
pub(crate) struct SignatureField {
    /// The `/V` as written: a reference, or a dictionary written in the field.
    pub value: Object,
    /// The indirect object that holds `value` when it is written in place.
    #[cfg_attr(not(feature = "signatures"), allow(dead_code))]
    pub holder: Option<ObjectRef>,
}

/// Whether the `/Contents` of a dictionary at `/V` of `field` is that of a
/// signature dictionary written in place: the field states `/FT /Sig`.
pub(crate) fn is_signature_field(field: &HashMap<String, Object>) -> bool {
    matches!(field.get("FT"), Some(Object::Name(n)) if n == "Sig")
}

/// The signature fields that have a value: the form's, in the order it lists
/// them, then those only a page's widgets reach. `/FT` and `/V` are
/// inherited from a parent field, and two fields with one value are one.
///
/// No value is loaded: the answer is what names it.
pub(crate) fn signature_fields(doc: &PdfDocument) -> Result<Vec<SignatureField>> {
    let mut walk = Walk::default();
    let catalog = doc.catalog()?;
    let catalog = catalog
        .as_dict()
        .ok_or_else(|| Error::InvalidPdf("Catalog is not a dictionary".to_string()))?;

    if let Some(form) = catalog.get("AcroForm") {
        let form = resolve(doc, form)?;
        if let Some(fields) = form.as_dict().and_then(|f| f.get("Fields")) {
            if let Some(fields) = resolve(doc, fields)?.as_array() {
                for field in fields {
                    walk.field(doc, field, false, None)?;
                }
            }
        }
    }
    for page in doc.all_page_refs()? {
        crate::cancel::poll()?;
        let page = doc.load_object(page)?;
        let Some(annots) = page.as_dict().and_then(|p| p.get("Annots")) else {
            continue;
        };
        let annots = resolve(doc, annots)?;
        for annot in annots.as_array().into_iter().flatten() {
            walk.widget(doc, annot)?;
        }
    }
    Ok(walk.found)
}

fn resolve(doc: &PdfDocument, object: &Object) -> Result<Object> {
    match object.as_reference() {
        Some(r) => doc.load_object(r),
        None => Ok(object.clone()),
    }
}

/// `/V` as written and the object that holds it.
type Value = (Object, Option<ObjectRef>);

#[derive(Default)]
struct Walk {
    found: Vec<SignatureField>,
    fields: HashSet<ObjectRef>,
    values: HashSet<ObjectRef>,
    holders: HashSet<ObjectRef>,
}

impl Walk {
    fn record(&mut self, (value, holder): Value) {
        let new = match (value.as_reference(), holder) {
            (Some(r), _) => self.values.insert(r),
            (None, Some(holder)) => self.holders.insert(holder),
            (None, None) => true,
        };
        if new && value != Object::Null {
            self.found.push(SignatureField { value, holder });
        }
    }

    /// One node of the field tree, and its kids.
    fn field(
        &mut self,
        doc: &PdfDocument,
        node: &Object,
        is_sig: bool,
        value: Option<Value>,
    ) -> Result<()> {
        // A field reached twice adds nothing the first visit did not.
        if node.as_reference().is_some_and(|r| !self.fields.insert(r)) {
            return Ok(());
        }
        let _level = crate::host::depth::enter()?;
        let field = resolve(doc, node)?;
        let Some(dict) = field.as_dict() else {
            return Ok(());
        };
        let is_sig = if dict.contains_key("FT") {
            is_signature_field(dict)
        } else {
            is_sig
        };
        let value = dict
            .get("V")
            .map(|v| (v.clone(), node.as_reference()))
            .or(value);
        if is_sig {
            if let Some(value) = value.clone() {
                self.record(value);
            }
        }
        if let Some(kids) = dict.get("Kids") {
            for kid in resolve(doc, kids)?.as_array().into_iter().flatten() {
                self.field(doc, kid, is_sig, value.clone())?;
            }
        }
        Ok(())
    }

    /// A page's widget, with what it inherits up its `/Parent` chain.
    fn widget(&mut self, doc: &PdfDocument, annot: &Object) -> Result<()> {
        let mut node = annot.clone();
        let mut seen = HashSet::new();
        let (mut kind, mut value): (Option<bool>, Option<Value>) = (None, None);
        for depth in 0.. {
            if node.as_reference().is_some_and(|r| !seen.insert(r))
                || depth > crate::host::depth::MAX_FILE_DEPTH
            {
                break;
            }
            let object = resolve(doc, &node)?;
            let Some(dict) = object.as_dict() else { break };
            if depth == 0 && !matches!(dict.get("Subtype"), Some(Object::Name(n)) if n == "Widget")
            {
                return Ok(());
            }
            if kind.is_none() && dict.contains_key("FT") {
                kind = Some(is_signature_field(dict));
            }
            if value.is_none() {
                value = dict.get("V").map(|v| (v.clone(), node.as_reference()));
            }
            match dict.get("Parent") {
                Some(parent) => node = parent.clone(),
                None => break,
            }
        }
        if let (Some(true), Some(value)) = (kind, value) {
            self.record(value);
        }
        Ok(())
    }
}
