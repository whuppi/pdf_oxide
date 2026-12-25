//! A PDF/A conversion never swaps the advances a font was laid out with.
//!
//! A font with no program gets a stand-in face, and the simple TrueType font
//! that stands in carries the face's widths (ISO 19005-1 §6.3.6: the widths in
//! the dictionary and in the program agree). So the face may stand in only when
//! its advances are the file's: otherwise every line moves, and the file is not
//! convertible.

#![cfg(all(feature = "rendering", feature = "pdfa"))]

use super::support::{open_editor_from_bytes, pdf_from_objects, stream_object};
use crate::cancel::CancelCheck;
use crate::host::dispatch::edit_convert_to_pdf_a;
use crate::host::engine_state::EngineState;
use crate::host::font_env;

/// A page showing `A` in the unembedded font `base`, with `widths` as its
/// `/Widths` for code 65.
fn page(base: &str, widths: Option<u32>) -> Vec<u8> {
    let widths = widths.map_or_else(String::new, |w| format!("/FirstChar 65 /LastChar 65 /Widths [{w}]"));
    pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << /Font << /F 5 0 R >> >> >>\nendobj\n".to_vec(),
        stream_object(4, "", b"BT /F 12 Tf 10 10 Td (A) Tj ET"),
        format!("5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /{base} /Encoding /WinAnsiEncoding {widths} >>\nendobj\n").into_bytes(),
    ])
}

fn converts(base: &str, widths: Option<u32>) -> bool {
    let mut editor = open_editor_from_bytes(&page(base, widths), "pdfa_widths");
    edit_convert_to_pdf_a(&mut editor, 2, &CancelCheck::none()).is_ok()
}

/// Helvetica's `A` is 667 units, and Liberation Sans's is the same.
#[test]
fn a_stand_in_whose_advances_are_the_files_is_embedded() {
    let _lane = EngineState::new();
    assert!(converts("Helvetica", Some(667)));
    assert!(converts("Helvetica", None));
    assert!(converts("Arial-BoldMT", Some(722)));
}

/// Helvetica-Narrow's `A` is 547 units; a face of 667 would move the line.
#[test]
fn a_stand_in_with_other_advances_is_refused() {
    let _lane = EngineState::new();
    assert!(!converts("Helvetica-Narrow", Some(547)));
    assert!(!converts("Helvetica-Narrow", None), "no face has the narrow advances");
    assert!(!converts("Helvetica", Some(547)), "the file's own widths are not Liberation's");
}

/// The name is matched whole: a style the stand-ins lack is another face.
#[test]
fn only_the_standard_names_and_their_kin_have_a_stand_in() {
    let _lane = EngineState::new();
    let db = font_env::current().db();
    for name in ["Helvetica-Narrow", "Helvetica-Light", "Helvetica-Condensed", "Arial-Black", "Helvetica-Black", "ArialNarrow"] {
        assert!(db.resolve_exact(name).is_none(), "{name} got a stand-in");
    }
    for name in [
        "Helvetica", "Helvetica-Bold", "Helvetica-BoldOblique", "Arial", "Arial,Bold", "ArialMT",
        "Arial-BoldMT", "Arial-BoldItalicMT", "Times-Roman", "Times-BoldItalic",
        "TimesNewRoman", "TimesNewRomanPS-ItalicMT", "TimesNewRomanPSMT", "CourierNewPSMT",
        "CourierNewPS-BoldItalicMT", "Courier-BoldOblique", "ABCDEF+Arial-BoldMT",
    ] {
        assert!(db.resolve_exact(name).is_some(), "{name} has no stand-in");
    }
}
