//! A page's /Resources is required (ISO 32000-1 Table 30), own or inherited
//! from an ancestor /Pages node. A full save writes an empty dictionary on a
//! page that has neither, so no reader has to repair it.

use crate::document::PdfDocument;
use crate::error::Result;
use crate::object::{Object, ObjectRef};
use std::collections::HashMap;

/// How far up the page tree a page's resources are looked for. A longer chain
/// of parents comes back to itself.
const MAX_DEPTH: usize = 64;

/// `page` with an empty /Resources when it has none of its own and `source`
/// finds none on its ancestors. A page that is not a dictionary, or has a
/// /Resources of any kind, is returned as it is. `known` keeps what each
/// ancestor was found to hand down, so the pages of one save walk each node
/// once.
pub(crate) fn complete(source: &PdfDocument, page: Object, known: &mut HashMap<u32, bool>) -> Object {
    let Object::Dictionary(mut dict) = page else { return page };
    if !dict.contains_key("Resources") && !inherited(source, &dict, known) {
        dict.insert("Resources".to_string(), Object::Dictionary(HashMap::new()));
    }
    Object::Dictionary(dict)
}

/// `page` with an empty /Resources when it has none. A merged page has taken
/// its inheritable entries into its own dictionary already.
pub(crate) fn complete_own(page: Object) -> Object {
    let Object::Dictionary(mut dict) = page else { return page };
    dict.entry("Resources".to_string()).or_insert_with(|| Object::Dictionary(HashMap::new()));
    Object::Dictionary(dict)
}

/// The resources that apply to `page`, resolved: its own, else the nearest
/// ancestor's, empty when there are none. A page's own /Resources replaces the
/// inherited one whole, never merged with it (ISO 32000-1 §7.7.3.4), so every
/// edit that writes a dictionary on a page starts from this one. `load` reads
/// an object as the edit sees it, a staged one before the source's.
pub(crate) fn effective(
    page: &HashMap<String, Object>,
    mut load: impl FnMut(ObjectRef) -> Result<Object>,
) -> Result<HashMap<String, Object>> {
    let mut holder = page.clone();
    for _ in 0..MAX_DEPTH {
        crate::cancel::poll()?;
        if let Some(resources) = holder.get("Resources") {
            return dictionary(resources, load);
        }
        let Some(parent) = holder.get("Parent").and_then(Object::as_reference) else { break };
        holder = load(parent)?.as_dict().cloned().unwrap_or_default();
    }
    Ok(HashMap::new())
}

/// The entries of the `category` of `resources`, such as `/Font`.
pub(crate) fn category(
    resources: &HashMap<String, Object>,
    category: &str,
    load: impl FnMut(ObjectRef) -> Result<Object>,
) -> Result<HashMap<String, Object>> {
    resources.get(category).map_or_else(|| Ok(HashMap::new()), |value| dictionary(value, load))
}

fn dictionary(
    value: &Object,
    mut load: impl FnMut(ObjectRef) -> Result<Object>,
) -> Result<HashMap<String, Object>> {
    Ok(match value {
        Object::Dictionary(dict) => dict.clone(),
        Object::Reference(reference) => load(*reference)?.as_dict().cloned().unwrap_or_default(),
        _ => HashMap::new(),
    })
}

/// `count` names of `stem` and a number that `taken` does not hold, in order.
pub(crate) fn unused_names(taken: &HashMap<String, Object>, stem: &str, count: usize) -> Vec<String> {
    (0..)
        .map(|at| format!("{stem}{at}"))
        .filter(|name| !taken.contains_key(name))
        .take(count)
        .collect()
}

fn inherited(source: &PdfDocument, page: &HashMap<String, Object>, known: &mut HashMap<u32, bool>) -> bool {
    let mut parent = page.get("Parent").and_then(|p| p.as_reference());
    let mut walked = std::collections::HashSet::new();
    let found = loop {
        let Some(reference) = parent else { break false };
        if let Some(&found) = known.get(&reference.id) {
            break found;
        }
        // A chain that returns to itself holds what it would inherit.
        if !walked.insert(reference.id) {
            break true;
        }
        let Ok(Some(dict)) = source.inherited_node(reference) else { break false };
        if dict.contains_key("Resources") {
            break true;
        }
        parent = dict.get("Parent").and_then(|p| p.as_reference());
    };
    known.extend(walked.into_iter().map(|id| (id, found)));
    found
}
