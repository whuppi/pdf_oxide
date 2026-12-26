//! A page's own `/Resources` replaces the inherited one whole, it is never
//! merged with it (ISO 32000-1 §7.7.3.4). So an edit that gives a page its own
//! dictionary starts from everything the page had, and a name it adds is one
//! the page does not use.

use crate::cancel::CancelCheck;
use crate::content::Operator;
use crate::document::PdfDocument;
use crate::editor::DocumentEditor;
use crate::host::dispatch::{
    edit_add_redaction, edit_add_stamp, edit_apply_redactions, edit_flatten_annotations, edit_flatten_forms,
    edit_watermark, WatermarkPosition,
};
use crate::object::{Object, ObjectRef};

use super::support::{obj, open_editor_from_bytes, stream_object, write_pdf};

/// The categories of the inherited dictionary, and the name each holds.
const INHERITED: [(&str, &str); 7] = [
    ("Font", "F1"),
    ("XObject", "FlatAnnot0"),
    ("ExtGState", "GS1"),
    ("ColorSpace", "CS1"),
    ("Pattern", "P1"),
    ("Shading", "Sh1"),
    ("Properties", "Pr1"),
];

/// Two pages that inherit their resources from their `/Pages` node: every
/// category, an XObject named as a flattened appearance would be, a filled
/// text field on the first page and nothing of their own.
fn inherited() -> Vec<u8> {
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [8 0 R] >> >>"),
        obj(
            2,
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /Resources << /Font << /F1 6 0 R >> \
             /XObject << /FlatAnnot0 7 0 R >> /ExtGState << /GS1 << /ca 0.5 >> >> \
             /ColorSpace << /CS1 /DeviceRGB >> /Pattern << /P1 10 0 R >> \
             /Shading << /Sh1 << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 1] \
             /Function << /FunctionType 2 /Domain [0 1] /N 1 >> >> >> \
             /Properties << /Pr1 << /MCID 0 >> >> /ProcSet [/PDF /Text] >> >>",
        ),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 5 0 R /Annots [8 0 R] >>"),
        obj(4, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 5 0 R >>"),
        (5, stream_object(5, "", b"BT /F1 12 Tf 20 20 Td (KEPT) Tj ET /FlatAnnot0 Do")),
        obj(6, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        (7, stream_object(7, "/Type /XObject /Subtype /Form /BBox [0 0 10 10]", b"0 g 0 0 10 10 re f")),
        obj(8, "<< /Type /Annot /Subtype /Widget /FT /Tx /T (f) /V (V) /Rect [10 260 100 280] /AP << /N 9 0 R >> >>"),
        (9, stream_object(9, "/Type /XObject /Subtype /Form /BBox [0 0 90 20]", b"0 g 0 0 90 20 re f")),
        (10, stream_object(10, "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 /Resources << >>", b"")),
    ])
}

/// What page `page` of the saved `bytes` finds under each name: the page's own
/// `/Resources`, else the parent's.
fn resources_of(bytes: Vec<u8>, page: usize) -> std::collections::HashMap<String, Object> {
    let doc = PdfDocument::from_bytes(bytes).unwrap();
    let load = |o: &Object| match o {
        Object::Reference(r) => doc.load_object(*r).unwrap(),
        other => other.clone(),
    };
    let reference = doc.get_page_ref(page).unwrap();
    let dict = doc.load_object(reference).unwrap().as_dict().unwrap().clone();
    let holder = if dict.contains_key("Resources") {
        dict
    } else {
        load(&dict["Parent"]).as_dict().unwrap().clone()
    };
    load(&holder["Resources"]).as_dict().unwrap().clone()
}

/// Every inherited name is still there, pointing at what it pointed at, and
/// `/ProcSet` with it.
fn assert_inherited_kept(bytes: &[u8], page: usize, what: &str) {
    let doc = PdfDocument::from_bytes(bytes.to_vec()).unwrap();
    let load = |o: &Object| match o {
        Object::Reference(r) => doc.load_object(*r).unwrap(),
        other => other.clone(),
    };
    let resources = resources_of(bytes.to_vec(), page);
    for (category, name) in INHERITED {
        let entries = resources.get(category).map(load);
        let entry = entries.as_ref().and_then(|e| e.as_dict()).and_then(|d| d.get(name));
        assert!(entry.is_some(), "{what}, page {page}: /{category} lost /{name}: {resources:?}");
    }
    assert!(resources.contains_key("ProcSet"), "{what}, page {page}: /ProcSet lost");
    let xobjects = load(&resources["XObject"]);
    let kept = xobjects.as_dict().unwrap()["FlatAnnot0"].as_reference();
    assert_eq!(kept, Some(ObjectRef::new(7, 0)), "{what}, page {page}: the page's FlatAnnot0 was taken");
}

/// A redacted page lists no name it does not draw, so that nothing the
/// redaction took stays listed. What it draws is all kept and resolves.
fn assert_drawn_kept(bytes: &[u8], page: usize, what: &str) {
    let doc = PdfDocument::from_bytes(bytes.to_vec()).unwrap();
    let load = |o: &Object| match o {
        Object::Reference(r) => doc.load_object(*r).unwrap(),
        other => other.clone(),
    };
    let resources = resources_of(bytes.to_vec(), page);
    let content = doc.get_page_content_data(page).unwrap();
    let drawn: Vec<(&str, String)> = crate::content::parse_content_stream(&content)
        .unwrap()
        .into_iter()
        .filter_map(|operator| match operator {
            Operator::Tf { font, .. } => Some(("Font", font)),
            Operator::Do { name } => Some(("XObject", name)),
            _ => None,
        })
        .collect();
    for (category, name) in [("Font", "F1"), ("XObject", "FlatAnnot0")] {
        assert!(drawn.contains(&(category, name.to_string())), "{what}, page {page}: /{name} is not drawn: {drawn:?}");
    }
    for (category, name) in &drawn {
        let entries = resources.get(*category).map(load);
        let entry = entries.as_ref().and_then(|e| e.as_dict()).and_then(|d| d.get(name));
        assert!(
            entry.is_some_and(|entry| !matches!(load(entry), Object::Null)),
            "{what}, page {page}: /{category} has no /{name}: {resources:?}"
        );
    }
    let xobjects = load(&resources["XObject"]);
    let kept = xobjects.as_dict().unwrap()["FlatAnnot0"].as_reference();
    assert_eq!(kept, Some(ObjectRef::new(7, 0)), "{what}, page {page}: the page's FlatAnnot0 was taken");
}

fn edited(edit: impl FnOnce(&mut DocumentEditor)) -> Vec<u8> {
    let mut editor = open_editor_from_bytes(&inherited(), "inherited_resources");
    edit(&mut editor);
    editor.save_to_bytes().unwrap()
}

/// No battery reads the dictionary a saved page names its fonts in: the
/// extractor reads the word without one.
#[test]
fn a_flatten_of_annotations_keeps_what_the_page_inherits() {
    let out = edited(|e| {
        edit_add_stamp(e, &[0, 1], "Draft", 100.0, 100.0, 100.0, 40.0, 1.0).unwrap();
        edit_flatten_annotations(e, None).unwrap();
    });
    for page in 0..2 {
        assert_inherited_kept(&out, page, "flattenAnnotations");
    }
}

/// Same case for a form flatten.
#[test]
fn a_flatten_of_forms_keeps_what_the_page_inherits() {
    let out = edited(|e| edit_flatten_forms(e, Some(&[0])).unwrap());
    assert_inherited_kept(&out, 0, "flattenForms");
}

/// What page 1 of `bytes` names as XObjects: each name and its object.
fn xobjects_of(bytes: &[u8]) -> Vec<(String, u32)> {
    let resources = resources_of(bytes.to_vec(), 1);
    let doc = PdfDocument::from_bytes(bytes.to_vec()).unwrap();
    let xobjects = match &resources["XObject"] {
        Object::Reference(r) => doc.load_object(*r).unwrap(),
        other => other.clone(),
    };
    let mut names: Vec<_> = xobjects
        .as_dict()
        .unwrap()
        .iter()
        .map(|(name, value)| (name.clone(), value.as_reference().unwrap().id))
        .collect();
    names.sort();
    names
}

/// A second flatten of a saved page takes names of its own: what the first
/// one wrote, and what the page inherited, still draw what they drew.
#[test]
fn a_second_flatten_takes_no_name_the_page_uses() {
    let stamp_and_flatten = |e: &mut DocumentEditor| {
        edit_add_stamp(e, &[1], "Draft", 100.0, 100.0, 100.0, 40.0, 1.0).unwrap();
        edit_flatten_annotations(e, Some(&[1])).unwrap();
    };
    let once = edited(stamp_and_flatten);
    let first = xobjects_of(&once);
    let mut editor = open_editor_from_bytes(&once, "inherited_twice");
    stamp_and_flatten(&mut editor);
    let second = xobjects_of(&editor.save_to_bytes().unwrap());
    assert_eq!(second.len(), 3, "the inherited one and one for each stamp: {second:?}");
    assert!(first.iter().all(|entry| second.contains(entry)), "{first:?} then {second:?}");
}

/// The same for the appearances a redaction of a flattened page draws.
#[test]
fn a_redaction_of_a_flattened_page_takes_no_name_the_page_uses() {
    let out = edited(|e| {
        edit_add_stamp(e, &[1], "Draft", 100.0, 100.0, 100.0, 40.0, 1.0).unwrap();
        edit_flatten_annotations(e, Some(&[1])).unwrap();
        edit_add_redaction(e, 1, [280.0, 280.0, 290.0, 290.0], None).unwrap();
        edit_apply_redactions(e, &CancelCheck::none()).unwrap();
    });
    assert_drawn_kept(&out, 1, "flatten then redaction");
    assert_eq!(xobjects_of(&out).len(), 2, "the inherited one and the stamp");
}

/// Same case for the mark drawn under a page.
#[test]
fn a_background_watermark_keeps_what_the_page_inherits() {
    let out = edited(|e| {
        edit_watermark(
            e, None, "MARK", 40.0, 0.0, 1.0, 0.0, 0.0, 0.0, "background", WatermarkPosition::Centre,
        )
        .unwrap();
    });
    for page in 0..2 {
        assert_inherited_kept(&out, page, "addWatermark");
    }
}

/// Same case for the redaction's rewrite of a page.
#[test]
fn a_redaction_keeps_what_the_page_inherits() {
    let out = edited(|e| {
        edit_add_redaction(e, 1, [280.0, 280.0, 290.0, 290.0], None).unwrap();
        edit_apply_redactions(e, &CancelCheck::none()).unwrap();
    });
    assert_drawn_kept(&out, 1, "redaction");
}

/// Same case for a page taken from another document.
#[test]
fn a_merged_page_keeps_what_it_inherited() {
    let mut editor = open_editor_from_bytes(&inherited(), "inherited_merge_into");
    editor.merge_from_bytes(&inherited()).unwrap();
    let out = editor.save_to_bytes().unwrap();
    let merged = resources_of(out, 2);
    for (category, _) in INHERITED {
        assert!(merged.contains_key(category), "merge: /{category} lost");
    }
}

/// Same case for text added to a loaded page, which the host's ops do not
/// reach.
#[test]
fn text_added_to_a_page_keeps_what_it_inherits() {
    let out = edited(|e| {
        let mut page_editor = e.page_editor(1).unwrap();
        page_editor.page.add_text(crate::elements::TextContent::new(
            "added",
            crate::geometry::Rect::new(20.0, 100.0, 60.0, 12.0),
            crate::elements::FontSpec { name: "Times-Roman".to_string(), size: 12.0 },
            crate::elements::TextStyle::default(),
        ));
        let page = page_editor.done().unwrap();
        e.save_page_from_editor(page).unwrap();
    });
    assert_inherited_kept(&out, 1, "add_text");
}

