//! A face the caller gave is embedded in a PDF/A conversion, with or without
//! rendering: the conversion cuts a subset from it and draws nothing.
//!
//! No Dart battery can observe the build without rendering: the batteries run
//! the engine with every capability.

#![cfg(feature = "pdfa")]

use std::sync::Arc;

use super::support::{obj, open_editor_from_bytes, write_pdf};
use crate::cancel::CancelCheck;
use crate::host::dispatch::edit_convert_to_pdf_a;
use crate::host::font_env::{self, FontEnv, FontSet, StandardFaces};

/// One line of Helvetica the file does not embed.
fn helvetica_page() -> Vec<u8> {
    let content = "BT /F1 12 Tf 72 720 Td (Hello) Tj ET";
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>"),
        obj(4, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"),
        (5, super::support::stream_object(5, "", content.as_bytes())),
    ])
}

/// Converts the page under an env whose only face is the family `named`, if any.
fn converted(named: Option<&str>) -> crate::error::Result<()> {
    let face: Arc<[u8]> = Arc::from(crate::host::font_embed::standard_text_face("Courier").expect("a face"));
    let families = named
        .map(|name| vec![(name.to_string(), FontSet { regular: Some(face), ..FontSet::default() })])
        .unwrap_or_default();
    font_env::install(FontEnv::new(StandardFaces::None, families, Vec::new()));
    let mut editor = open_editor_from_bytes(&helvetica_page(), "pdfa_caller_face");
    let done = edit_convert_to_pdf_a(&mut editor, 2, &CancelCheck::none()).map(drop);
    font_env::install(FontEnv::new(StandardFaces::Bundled, Vec::new(), Vec::new()));
    done
}

/// A family of the name is embedded; an env with no face for it is told which
/// font to add.
#[test]
fn a_caller_face_is_embedded_and_a_missing_one_is_named() {
    converted(Some("Helvetica")).expect("the caller's face is embedded");
    let refused = converted(None).expect_err("no face draws it");
    assert!(
        matches!(&refused, crate::error::Error::FontMissing { font_name, .. } if font_name == "Helvetica"),
        "{refused:?}"
    );
}
