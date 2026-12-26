//! A watermark drawn a page at a time writes what one call for every page
//! writes once: one form, one dictionary naming it, and one set of fallback
//! fonts.

#![cfg(all(feature = "rendering", feature = "cjk-form-fonts"))]

use std::sync::Arc;

use super::support::{open_editor_from_bytes, pdf_from_objects, stream_object};
use crate::host::heap;
use crate::editor::DocumentEditor;
use crate::fonts::form_fallback::{font_bytes, Fallback};
use crate::host::dispatch::{edit_watermark, WatermarkPosition};
use crate::host::engine_state::EngineState;
use crate::host::font_env::{self, FontEnv, StandardFaces};
use crate::object::{Object, ObjectRef};
use crate::PdfDocument;

const PAGES: usize = 6;

fn editor() -> DocumentEditor {
    let kids: String = (0..PAGES).map(|p| format!("{} 0 R ", 3 + p)).collect();
    let mut objects = vec![
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        format!("2 0 obj\n<< /Type /Pages /Kids [{kids}] /Count {PAGES} >>\nendobj\n").into_bytes(),
    ];
    for p in 0..PAGES {
        objects.push(format!("{} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] >>\nendobj\n", 3 + p).into_bytes());
    }
    open_editor_from_bytes(&pdf_from_objects(&objects), "per_call")
}

fn marked(text: &str, per_page: bool) -> Vec<u8> {
    let mut editor = editor();
    let pages: Vec<usize> = (0..PAGES).collect();
    let calls: Vec<Vec<usize>> = if per_page { pages.iter().map(|&p| vec![p]).collect() } else { vec![pages] };
    for call in calls {
        edit_watermark(&mut editor, Some(&call), text, 30.0, 0.0, 0.5, 0.0, 0.0, 0.0, "background", WatermarkPosition::Centre)
            .unwrap();
    }
    editor.save_to_bytes().unwrap()
}

/// `count` pages with their own equal resources and content.
fn pages(count: usize) -> Vec<u8> {
    let kids: String = (0..count).map(|p| format!("{} 0 R ", 4 + 2 * p)).collect();
    let mut objects = vec![
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        format!("2 0 obj\n<< /Type /Pages /Kids [{kids}] /Count {count} >>\nendobj\n").into_bytes(),
        b"3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_vec(),
    ];
    for p in 0..count {
        objects.push(format!("{} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>\nendobj\n", 4 + 2 * p, 5 + 2 * p).into_bytes());
        objects.push(stream_object(5 + 2 * p as u32, "", b"BT /F1 12 Tf 20 20 Td (PAGE) Tj ET"));
    }
    pdf_from_objects(&objects)
}

/// The bytes a background mark over `count` pages keeps once the read cache is
/// cleared.
fn kept(count: usize) -> usize {
    let mut editor = open_editor_from_bytes(&pages(count), "per_call_kept");
    let before = heap::live();
    edit_watermark(&mut editor, None, "MARK", 30.0, 0.0, 0.5, 0.0, 0.0, 0.0, "background", WatermarkPosition::Centre)
        .unwrap();
    editor.source().clear_object_cache();
    heap::live().saturating_sub(before)
}

/// A page costs its staged dictionary with the resources on it, not a copy of
/// the content stream or the mark: measured, 2.4 KiB a page, and 3.2 with a
/// stream of its own.
#[test]
fn a_page_keeps_its_dictionary_and_shares_its_content_stream() {
    let _lane = EngineState::new();
    let per_page = (kept(800) - kept(400)) / 400;
    assert!(per_page < 2900, "{per_page} bytes a page");
}

/// Every page of a saved file keeps its own text, the mark under it and the
/// resources both are drawn with.
#[test]
fn every_marked_page_keeps_its_text_and_resources() {
    let _lane = EngineState::new();
    let mut editor = open_editor_from_bytes(&pages(4), "per_call_text");
    edit_watermark(&mut editor, None, "MARK", 30.0, 0.0, 0.5, 0.0, 0.0, 0.0, "background", WatermarkPosition::Centre)
        .unwrap();
    let doc = PdfDocument::from_bytes(editor.save_to_bytes().unwrap()).unwrap();
    for page in 0..4 {
        let text = doc.extract_text(page).unwrap();
        assert!(text.contains("MARK") && text.contains("PAGE"), "page {page}: {text:?}");
        let dict = doc.load_object(doc.get_page_ref(page).unwrap()).unwrap();
        let resources = doc.resolve_object(dict.as_dict().unwrap().get("Resources").unwrap()).unwrap();
        assert!(resources.as_dict().is_some(), "page {page}: {resources:?}");
    }
}

/// How many objects of the file hold the name `value` in `key`.
fn count(pdf: &[u8], key: &str, value: &str) -> usize {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).unwrap();
    (1..400)
        .filter_map(|id| doc.load_object(ObjectRef::new(id, 0)).ok())
        .filter(|o| o.as_dict().and_then(|d| d.get(key)).and_then(Object::as_name) == Some(value))
        .count()
}

/// No battery sees which objects a save wrote for how many pages.
#[test]
fn a_call_a_page_writes_one_form_and_one_set_of_fonts() {
    let _lane = EngineState::new();
    font_env::install(FontEnv::new(
        StandardFaces::Bundled,
        Vec::new(),
        vec![Arc::from(font_bytes(Fallback::Cjk))],
    ));
    for text in ["EDITED", "機密"] {
        let once = marked(text, false);
        let by_page = marked(text, true);
        assert_eq!(count(&by_page, "Subtype", "Form"), 1, "{text}");
        assert_eq!(count(&by_page, "Subtype", "Type0"), count(&once, "Subtype", "Type0"), "{text}");
        // A page's own content stream and dictionary are the whole difference.
        assert!(by_page.len() <= once.len() + 64, "{text}: {} and {}", by_page.len(), once.len());
    }
}
