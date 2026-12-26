//! What was added to a signed file after the revision a signature covers:
//! nothing, only later signatures and what they need, or something else.
//!
//! The revision is opened as a file of its own and its objects are compared
//! with the file's. An object the revision had may differ only in the one
//! way its role allows a later signature to change it; everything else is a
//! change. No certificate is trusted here, so a later signature is judged by
//! what it adds, never by who made it.

use std::collections::{HashMap, HashSet};

use crate::document::PdfDocument;
use crate::error::{Error, Result};
use crate::object::Object;

/// What follows the revision a signature covers, from least to most. A value
/// is a ceiling: that kind of update and those above it in the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // The form and annotation values are limits; no update is classified as one.
pub(crate) enum Updates {
    /// Nothing: the signature covers the whole file.
    None,
    /// A validation store, a document time-stamp, or white space alone.
    ValidationData,
    /// Later signatures, their fields and invisible widgets.
    Signatures,
    /// As `Signatures`, and at least one later signature is drawn on a page:
    /// its widget has a rectangle with an area.
    VisibleSignature,
    /// Form field values.
    FormFilling,
    /// Annotations.
    Annotations,
    /// Not recognized, or a file that cannot be compared.
    Other,
}

impl Updates {
    /// The one mapping to what a caller is told.
    pub(crate) fn wire(self) -> &'static str {
        match self {
            Updates::None => "none",
            Updates::ValidationData => "validationData",
            Updates::Signatures | Updates::VisibleSignature => "signatures",
            Updates::FormFilling => "formFilling",
            Updates::Annotations => "annotations",
            Updates::Other => "other",
        }
    }

    /// The place in the list a caller is told, for comparing with a limit.
    pub(crate) fn rank(self) -> u8 {
        match self {
            Updates::None => 0,
            Updates::ValidationData => 1,
            Updates::Signatures | Updates::VisibleSignature => 2,
            Updates::FormFilling => 3,
            Updates::Annotations => 4,
            Updates::Other => 5,
        }
    }
}

type Dict = HashMap<String, Object>;

/// What follows the first `signed` bytes of `doc`'s file. A failure of the
/// source or a limit of ours fails the job; a revision that cannot be read
/// is `Other`.
pub(crate) fn updates_after(doc: &PdfDocument, signed: u64) -> Result<Updates> {
    let len = doc.source_len()?;
    if signed >= len {
        return Ok(Updates::None);
    }
    let mut tail = TailScan::default();
    let mut chunk = vec![0u8; 65536];
    let mut at = signed;
    while at < len {
        let read = doc.read_source_at(at, &mut chunk)?;
        if read == 0 {
            break;
        }
        tail.read(&chunk[..read]);
        at += read as u64;
    }
    if tail.blank {
        return Ok(Updates::ValidationData);
    }
    if !tail.table {
        return Ok(Updates::Other);
    }
    match compare(doc, signed) {
        Ok(changes) => Ok(changes),
        Err(e @ (Error::Io(_) | Error::Unsupported(_) | Error::RecursionLimitExceeded(_))) => {
            Err(e)
        },
        Err(_) => Ok(Updates::Other),
    }
}

/// Whether the bytes are white space alone, and whether they hold a
/// cross-reference section's `startxref`.
struct TailScan {
    blank: bool,
    table: bool,
    last: Vec<u8>,
}

impl Default for TailScan {
    fn default() -> Self {
        Self {
            blank: true,
            table: false,
            last: Vec::new(),
        }
    }
}

impl TailScan {
    fn read(&mut self, bytes: &[u8]) {
        const KEY: &[u8] = b"startxref";
        self.blank &= bytes.iter().all(|b| b.is_ascii_whitespace() || *b == 0);
        self.last.extend_from_slice(bytes);
        self.table |= self.last.windows(KEY.len()).any(|w| w == KEY);
        let keep = self.last.len().saturating_sub(KEY.len() - 1);
        self.last.drain(..keep);
    }
}

/// The two revisions and what the comparison has justified so far.
struct Comparison<'a> {
    before: PdfDocument,
    now: &'a PdfDocument,
    /// Objects of the revision whose change is explained by their role.
    justified: HashSet<u32>,
    /// Whether a later signature is drawn on a page.
    visible: bool,
    /// Whether a later signature, a document time-stamp apart, was added.
    signed: bool,
    /// Whether the catalog or the form changed in a way only a signature
    /// does.
    needs_signature: bool,
}

fn resolve(doc: &PdfDocument, object: Option<&Object>) -> Result<Object> {
    match object {
        Some(Object::Reference(r)) => doc.load_object(*r),
        Some(other) => Ok(other.clone()),
        None => Ok(Object::Null),
    }
}

fn dictionary(doc: &PdfDocument, object: Option<&Object>) -> Result<Dict> {
    Ok(resolve(doc, object)?.as_dict().cloned().unwrap_or_default())
}

fn list(doc: &PdfDocument, object: Option<&Object>) -> Result<Vec<Object>> {
    Ok(resolve(doc, object)?
        .as_array()
        .cloned()
        .unwrap_or_default())
}

/// Whether two dictionaries agree on every key but `free`.
fn same_but(before: &Dict, now: &Dict, free: &[&str]) -> bool {
    before
        .keys()
        .chain(now.keys())
        .filter(|key| !free.contains(&key.as_str()))
        .all(|key| before.get(key) == now.get(key))
}

/// Whether `now` keeps every entry of `before`, at any depth of direct
/// dictionaries.
fn keeps(before: &Object, now: &Object) -> bool {
    match (before, now) {
        (Object::Dictionary(before), Object::Dictionary(now)) => before
            .iter()
            .all(|(key, value)| now.get(key).is_some_and(|new| keeps(value, new))),
        _ => before == now,
    }
}

fn compare(now: &PdfDocument, signed: u64) -> Result<Updates> {
    let before = now.open_prefix(signed)?;
    if before.xref_repaired() {
        return Ok(Updates::Other);
    }
    let mut comparison = Comparison {
        before,
        now,
        justified: HashSet::new(),
        visible: false,
        signed: false,
        needs_signature: false,
    };
    if !comparison.run()? || (comparison.needs_signature && !comparison.signed) {
        return Ok(Updates::Other);
    }
    Ok(match (comparison.visible, comparison.signed) {
        (true, _) => Updates::VisibleSignature,
        (false, true) => Updates::Signatures,
        (false, false) => Updates::ValidationData,
    })
}

impl Comparison<'_> {
    fn trailer(doc: &PdfDocument, key: &str) -> Option<Object> {
        doc.trailer().as_dict().and_then(|t| t.get(key)).cloned()
    }

    /// Notes that the object `value` refers to, when it is one the revision
    /// had, may differ: the caller compares what it holds.
    fn justify(&mut self, value: Option<&Object>) {
        if let Some(r) = value.and_then(Object::as_reference) {
            self.justified.insert(r.id);
        }
    }

    /// Whether every difference is one a later signature makes.
    fn run(&mut self) -> Result<bool> {
        if Self::trailer(&self.before, "Encrypt") != Self::trailer(self.now, "Encrypt") {
            return Ok(false);
        }
        if self.before.all_page_refs()? != self.now.all_page_refs()? {
            return Ok(false);
        }
        Ok(self.catalog()?
            && self.pages()?
            && self.info()?
            && self.objects()?
            && self.dangling()?)
    }

    fn catalog(&mut self) -> Result<bool> {
        let (old_root, new_root) =
            (Self::trailer(&self.before, "Root"), Self::trailer(self.now, "Root"));
        self.justify(old_root.as_ref());
        let old = dictionary(&self.before, old_root.as_ref())?;
        let new = dictionary(self.now, new_root.as_ref())?;
        if !same_but(&old, &new, &["AcroForm", "DSS", "Perms", "Extensions", "Version"]) {
            return Ok(false);
        }
        self.justify(old.get("Extensions"));
        if let Some(perms) = old.get("Perms") {
            let (was, is) =
                (resolve(&self.before, Some(perms))?, resolve(self.now, new.get("Perms"))?);
            if !keeps(&was, &is) {
                return Ok(false);
            }
            self.needs_signature |= was != is;
            self.justify(Some(perms));
        } else {
            self.needs_signature |= new.contains_key("Perms");
        }
        if let Some(store) = old.get("DSS") {
            if !new.contains_key("DSS") {
                return Ok(false);
            }
            self.validation_store(store)?;
        }
        self.form(old.get("AcroForm"), new.get("AcroForm"))
    }

    /// The objects the revision's validation store is made of: a later one
    /// may write them again.
    fn validation_store(&mut self, store: &Object) -> Result<()> {
        let mut queue = vec![store.clone()];
        let mut seen = HashSet::new();
        while let Some(object) = queue.pop() {
            match object {
                Object::Reference(r) if seen.insert(r.id) => {
                    self.justified.insert(r.id);
                    queue.push(self.before.load_object(r)?);
                },
                Object::Array(items) => queue.extend(items),
                Object::Dictionary(d) => queue.extend(d.into_values()),
                _ => {},
            }
        }
        Ok(())
    }

    fn form(&mut self, old_ref: Option<&Object>, new_ref: Option<&Object>) -> Result<bool> {
        if old_ref.is_some() && new_ref.is_none() {
            return Ok(false);
        }
        let old = dictionary(&self.before, old_ref)?;
        let new = dictionary(self.now, new_ref)?;
        if !same_but(&old, &new, &["Fields", "SigFlags", "DR"]) {
            return Ok(false);
        }
        if let Some(resources) = old.get("DR") {
            if !new.get("DR").is_some_and(|is| keeps(resources, is)) {
                return Ok(false);
            }
        }
        self.needs_signature |= old.get("DR") != new.get("DR");
        self.justify(old_ref);
        self.justify(old.get("Fields"));
        let was = list(&self.before, old.get("Fields"))?;
        let is = list(self.now, new.get("Fields"))?;
        if !is.starts_with(&was) {
            return Ok(false);
        }
        for added in &is[was.len()..] {
            if !self.new_signature_field(added, false, None)? {
                return Ok(false);
            }
        }
        self.signed_fields(&was)
    }

    /// An empty signature field the revision had may be signed since.
    fn signed_fields(&mut self, fields: &[Object]) -> Result<bool> {
        let mut queue = fields.to_vec();
        let mut seen = HashSet::new();
        while let Some(field) = queue.pop() {
            let Some(r) = field.as_reference() else {
                continue;
            };
            if !seen.insert(r.id) {
                continue;
            }
            let was = dictionary(&self.before, Some(&field))?;
            queue.extend(list(&self.before, was.get("Kids"))?);
            if !crate::host::signature_fields::is_signature_field(&was) || was.contains_key("V") {
                continue;
            }
            let is = dictionary(self.now, Some(&field))?;
            if !is.contains_key("V") {
                continue;
            }
            if !same_but(&was, &is, &["V", "AP", "AS", "F", "Ff", "M", "DA", "MK"])
                || !self.new_signature(is.get("V"))?
            {
                return Ok(false);
            }
            self.justified.insert(r.id);
            self.visible |= has_area(self.now, is.get("Rect"))?;
        }
        Ok(true)
    }

    /// Whether `value` is a signature dictionary the revision did not have.
    fn new_signature(&mut self, value: Option<&Object>) -> Result<bool> {
        if value
            .and_then(Object::as_reference)
            .is_some_and(|r| self.before.object_entry(r.id).is_some())
        {
            return Ok(false);
        }
        let dict = dictionary(self.now, value)?;
        let signature = dict.contains_key("ByteRange") && dict.contains_key("Contents");
        self.signed |=
            signature && !matches!(dict.get("Type"), Some(Object::Name(n)) if n == "DocTimeStamp");
        Ok(signature)
    }

    /// Whether `item` is a signature field or widget made after the revision:
    /// a new object, with a new signature, and no action.
    fn new_signature_field(
        &mut self,
        item: &Object,
        widget: bool,
        inherited: Option<&Dict>,
    ) -> Result<bool> {
        let _level = crate::host::depth::enter()?;
        let Some(r) = item.as_reference() else {
            return Ok(false);
        };
        if self.before.object_entry(r.id).is_some() {
            return Ok(false);
        }
        let dict = dictionary(self.now, Some(item))?;
        let is_widget = matches!(dict.get("Subtype"), Some(Object::Name(n)) if n == "Widget");
        if (widget && !is_widget) || dict.contains_key("A") || dict.contains_key("AA") {
            return Ok(false);
        }
        let parent = match dict.get("Parent") {
            Some(parent) => Some(dictionary(self.now, Some(parent))?),
            None => None,
        };
        let above = inherited.or(parent.as_ref());
        let entry = |key: &str| dict.get(key).or_else(|| above.and_then(|a| a.get(key)));
        if !matches!(entry("FT"), Some(Object::Name(n)) if n == "Sig") {
            return Ok(false);
        }
        if let Some(value) = entry("V") {
            // A field signed before the revision is not a new one.
            if !self.new_signature(Some(value))? {
                return Ok(false);
            }
        } else if !dict.contains_key("Kids") {
            return Ok(false);
        }
        if is_widget {
            self.visible |= has_area(self.now, dict.get("Rect"))?;
        }
        if let Some(kids) = dict.get("Kids") {
            let mut down = above.cloned().unwrap_or_default();
            down.extend(dict.clone());
            down.remove("Kids");
            for kid in list(self.now, Some(kids))? {
                if !self.new_signature_field(&kid, false, Some(&down))? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn pages(&mut self) -> Result<bool> {
        for page in self.before.all_page_refs()? {
            let was = dictionary(&self.before, Some(&Object::Reference(page)))?;
            let is = dictionary(self.now, Some(&Object::Reference(page)))?;
            if !same_but(&was, &is, &["Annots"]) {
                return Ok(false);
            }
            self.justified.insert(page.id);
            self.justify(was.get("Annots"));
            let old = list(&self.before, was.get("Annots"))?;
            let new = list(self.now, is.get("Annots"))?;
            if !new.starts_with(&old) {
                return Ok(false);
            }
            for added in &new[old.len()..] {
                if !self.new_signature_field(added, true, None)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn info(&mut self) -> Result<bool> {
        let (old_ref, new_ref) =
            (Self::trailer(&self.before, "Info"), Self::trailer(self.now, "Info"));
        self.justify(old_ref.as_ref());
        let old = dictionary(&self.before, old_ref.as_ref())?;
        let new = dictionary(self.now, new_ref.as_ref())?;
        Ok(same_but(&old, &new, &["ModDate", "Producer"]))
    }

    /// Every object the revision had is as it was, or its role explains the
    /// difference.
    fn objects(&mut self) -> Result<bool> {
        let had: Vec<u32> = self.before.object_numbers().collect();
        for id in had {
            crate::cancel::poll()?;
            let Some(was) = self.before.object_entry(id) else {
                continue;
            };
            let is = self.now.object_entry(id);
            // A member moves with its object stream.
            let moved = was.0 == crate::xref::XRefEntryType::Compressed
                && u32::try_from(was.1)
                    .ok()
                    .is_some_and(|c| self.before.object_entry(c) != self.now.object_entry(c));
            if (is == Some(was) && !moved) || self.justified.contains(&id) {
                continue;
            }
            if is.is_none() {
                return Ok(false);
            }
            let r = crate::object::ObjectRef::new(id, 0);
            let (old, new) = (self.before.load_object(r)?, self.now.load_object(r)?);
            // A stream's extent says where it is, not what it holds.
            if old != new || matches!(old, Object::Stream { .. }) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// A reference of the revision to an object it lacked stays one: a later
    /// definition would fill it.
    fn dangling(&mut self) -> Result<bool> {
        let had: Vec<u32> = self.before.object_numbers().collect();
        let mut missing = HashSet::new();
        let trailer = self.before.trailer().clone();
        self.references(&trailer, &mut missing);
        for id in had {
            crate::cancel::poll()?;
            if self.before.object_entry(id).is_none() {
                continue;
            }
            let object = self
                .before
                .load_object(crate::object::ObjectRef::new(id, 0))?;
            self.references(&object, &mut missing);
        }
        for r in missing {
            if self.now.object_entry(r.id).is_some() || self.now.load_object(r)? != Object::Null {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn references(&self, object: &Object, missing: &mut HashSet<crate::object::ObjectRef>) {
        match object {
            Object::Reference(r) if self.before.object_entry(r.id).is_none() => {
                missing.insert(*r);
            },
            Object::Array(items) => items.iter().for_each(|o| self.references(o, missing)),
            Object::Dictionary(d) | Object::Stream { dict: d, .. } => {
                d.values().for_each(|o| self.references(o, missing))
            },
            _ => {},
        }
    }
}

/// Whether the rectangle covers any of a page.
fn has_area(doc: &PdfDocument, rect: Option<&Object>) -> Result<bool> {
    let corners: Vec<f64> = list(doc, rect)?
        .iter()
        .filter_map(|v| match v {
            Object::Integer(i) => Some(*i as f64),
            Object::Real(r) => Some(*r),
            _ => None,
        })
        .collect();
    Ok(matches!(corners[..], [x0, y0, x1, y1] if x0 != x1 && y0 != y1))
}
