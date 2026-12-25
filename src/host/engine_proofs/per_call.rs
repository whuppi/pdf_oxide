//! A watermark drawn a page at a time writes what one call for every page
//! writes once: one form, one dictionary naming it, and one set of fallback
//! fonts.

#![cfg(all(feature = "rendering", feature = "cjk-form-fonts"))]

use std::sync::Arc;

use super::support::{open_editor_from_bytes, pdf_from_objects};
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

/// How many objects of the file hold the name `value` in `key`.
fn count(pdf: &[u8], key: &str, value: &str) -> usize {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).unwrap();
    (1..400)
        .filter_map(|id| doc.load_object(ObjectRef::new(id, 0)).ok())
        .filter(|o| o.as_dict().and_then(|d| d.get(key)).and_then(Object::as_name) == Some(value))
        .count()
}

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
