//! Which images a document draws, and where.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! Two views. `page_image_xobject_names` answers "which `Do` names on this
//! page are images" for `editorPageImages` (upstream's `get_page_images`
//! records every `Do`, forms included). `document_images` groups every
//! painted image XObject across the given pages by object, with one
//! placement per `Do`, for the reducer: a shared image is decided once.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::content::Matrix;
use crate::document::PdfDocument;
use crate::error::Result;
use crate::object::{Object, ObjectRef};

// ── pdf_manipulator patch: a page's draws inside its forms are bounded ──
/// The draws a page may make from inside its forms: ten times and more the
/// most any page of the test corpus makes. A form drawn many times multiplies
/// the draws inside it, so a file of a few kilobytes can ask for more work
/// than ever ends. Tests take a smaller one.
pub(crate) const MAX_DRAWS_IN_FORMS: usize = if cfg!(test) { 20_000 } else { 100_000 };

/// The refusal of a page past [`MAX_DRAWS_IN_FORMS`].
pub(crate) fn too_many_draws() -> crate::error::Error {
    crate::host::images::limit(format!("a page draws more than {MAX_DRAWS_IN_FORMS} times inside its forms"))
}
// ── end pdf_manipulator patch ──

/// One painted image XObject and every place it is drawn.
pub struct Entry {
    /// The image XObject.
    pub object: ObjectRef,
    /// One CTM per `Do`, forms composed in, across all given pages.
    pub placements: Vec<Matrix>,
}

/// Every image XObject painted on `source_pages` (source page indices),
/// grouped by object, ascending object id. Inline images have no object
/// and are not listed.
pub fn document_images(
    source: &PdfDocument,
    source_pages: &[usize],
    cancel: &crate::cancel::CancelCheck,
) -> Result<Vec<Entry>> {
    let mut by_object: BTreeMap<u32, Entry> = BTreeMap::new();
    for &page in source_pages {
        cancel.check()?;
        for handle in source.page_image_handles(page)? {
            let Some(object) = handle.object_ref() else {
                continue;
            };
            by_object
                .entry(object.id)
                .or_insert_with(|| Entry {
                    object,
                    placements: Vec::new(),
                })
                .placements
                .push(handle.ctm());
        }
    }
    Ok(by_object.into_values().collect())
}

/// The names in the page's `/XObject` resources whose target stream has
/// `/Subtype /Image`.
///
/// `/Resources` is inheritable (PDF 32000-1 §7.7.3.4): when the page has
/// none, the nearest ancestor `Pages` node that has one applies.
/// Malformed entries (a name that resolves to nothing, or to a
/// non-stream) are not images and are skipped, never an error.
pub fn page_image_xobject_names(
    source: &PdfDocument,
    page_ref: ObjectRef,
) -> Result<HashSet<String>> {
    let mut names = HashSet::new();
    let Some(resources) = inherited_resources(source, page_ref)? else {
        return Ok(names);
    };
    let Some(xobjects) = resources
        .get("XObject")
        .and_then(|x| xobject_dict(source, x))
    else {
        return Ok(names);
    };
    for (name, target) in xobjects {
        crate::cancel::poll()?;
        let Ok(obj) = source.resolve_object(&target) else {
            continue;
        };
        let Object::Stream { dict, .. } = obj else {
            continue;
        };
        if dict.get("Subtype").and_then(|s| s.as_name()) == Some("Image") {
            names.insert(name);
        }
    }
    Ok(names)
}

/// The page's own `/Resources`, else the first one found walking `/Parent`.
pub(crate) fn inherited_resources(
    source: &PdfDocument,
    page_ref: ObjectRef,
) -> Result<Option<HashMap<String, Object>>> {
    // ── pdf_manipulator patch: a /Pages node is read once, not once per page under it ──
    // `seen` ends a `/Parent` chain that returns to itself.
    let mut seen = std::collections::HashSet::new();
    let mut at = page_ref;
    loop {
        let Some(dict) = source.inherited_node(at)? else {
            return Ok(None);
        };
        if let Some(resources) = dict.get("Resources") {
            let resolved = source.resolve_object(resources)?;
            return Ok(resolved.as_dict().cloned());
        }
        match dict.get("Parent").and_then(|p| p.as_reference()) {
            Some(parent) if seen.insert(parent.id) => at = parent,
            _ => return Ok(None),
        }
    }
    // ── end pdf_manipulator patch ──
}

pub(crate) fn xobject_dict(source: &PdfDocument, value: &Object) -> Option<HashMap<String, Object>> {
    source.resolve_object(value).ok()?.as_dict().cloned()
}
