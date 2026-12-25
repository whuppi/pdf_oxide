//! A page's /Resources is required (ISO 32000-1 Table 30), own or inherited
//! from an ancestor /Pages node. A full save writes an empty dictionary on a
//! page that has neither, so no reader has to repair it.

use crate::document::PdfDocument;
use crate::object::Object;
use std::collections::HashMap;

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
