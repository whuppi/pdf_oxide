//! A run of an imported document, in a face the document carries, that holds a
//! character the face lacks: that character is drawn by a face that has it, or
//! the import fails with it. It is never written as the missing glyph.

#![cfg(all(feature = "rendering", feature = "office", feature = "cjk-form-fonts"))]

use crate::converters::office::OfficeConverter;
use crate::document::PdfDocument;
use crate::error::Error;
use crate::fonts::form_fallback::{font_bytes, Fallback};
use crate::host::engine_state::EngineState;
use crate::host::font_embed::standard_text_face;
use crate::host::font_env::{self, FontEnv, StandardFaces};
use crate::object::{Object, ObjectRef};
use office_oxide::docx::write::{DocxWriter, Run};
use std::sync::Arc;

fn install(fallbacks: Vec<Arc<[u8]>>) {
    font_env::install(FontEnv::new(StandardFaces::Bundled, Vec::new(), fallbacks));
}

/// A document whose only run is set in the dingbats face it carries, which
/// holds `✓` and neither `Ω` nor `機`.
fn docx(text: &str) -> Vec<u8> {
    let mut writer = DocxWriter::new();
    writer.embed_font("Marks", standard_text_face("ZapfDingbats").unwrap());
    writer.add_rich_paragraph(&[Run::new(text).font("Marks")]);
    let mut out = std::io::Cursor::new(Vec::new());
    writer.write_to(&mut out).unwrap();
    out.into_inner()
}

fn convert(text: &str) -> crate::error::Result<String> {
    let pdf = OfficeConverter::new().convert_docx_bytes(&docx(text))?;
    PdfDocument::from_bytes(pdf)?.extract_text(0)
}

/// No battery sees which face drew a character of an imported run.
#[test]
fn a_character_the_carried_face_lacks_is_drawn_by_a_face_that_has_it() {
    let _lane = EngineState::new();
    install(Vec::new());
    let text = convert("✓Ω").unwrap();
    assert!(text.contains('✓') && text.contains('Ω'), "{text:?}");
}

/// No battery can install a face set without the character for an import.
#[test]
fn a_character_no_face_has_fails_the_import_and_names_it() {
    let _lane = EngineState::new();
    install(Vec::new());
    let error = convert("✓機").unwrap_err();
    let Error::FontMissing { sample_text, font_name, .. } = &error else { panic!("{error:?}") };
    assert_eq!(sample_text, "機");
    assert_eq!(font_name, "Marks", "the run's face is named");

    install(vec![Arc::from(font_bytes(Fallback::Cjk))]);
    let text = convert("✓機").unwrap();
    assert!(text.contains('✓') && text.contains('機'), "{text:?}");
}

/// The base names of the fonts the converted file holds.
fn base_fonts(pdf: Vec<u8>) -> String {
    let doc = PdfDocument::from_bytes(pdf).unwrap();
    (1..200)
        .filter_map(|id| doc.load_object(ObjectRef::new(id, 0)).ok())
        .filter_map(|o| o.as_dict().and_then(|d| d.get("BaseFont")).and_then(Object::as_name).map(str::to_string))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The document's other faces come before the caller's and the bundled ones.
#[test]
fn another_face_the_document_carries_draws_what_the_run_face_lacks() {
    let _lane = EngineState::new();
    install(Vec::new());
    let mut writer = DocxWriter::new();
    writer.embed_font("Marks", standard_text_face("ZapfDingbats").unwrap());
    writer.embed_font("Typewriter", standard_text_face("Courier").unwrap());
    writer.add_rich_paragraph(&[Run::new("✓Ω").font("Marks")]);
    let mut out = std::io::Cursor::new(Vec::new());
    writer.write_to(&mut out).unwrap();
    let pdf = OfficeConverter::new().convert_docx_bytes(&out.into_inner()).unwrap();
    let names = base_fonts(pdf.clone());
    assert!(names.contains("+Typewriter"), "{names}");
    assert!(!names.contains("LiberationSans"), "{names}");
    assert!(PdfDocument::from_bytes(pdf).unwrap().extract_text(0).unwrap().contains('Ω'));
}

/// A character of the standard encoding takes the same order: it is drawn by
/// an embedded face, not by a standard font with no program.
#[test]
fn a_latin_character_the_run_face_lacks_is_drawn_by_an_embedded_face() {
    let _lane = EngineState::new();
    install(Vec::new());
    let pdf = OfficeConverter::new().convert_docx_bytes(&docx("✓A")).unwrap();
    let names = base_fonts(pdf.clone());
    assert!(names.contains("LiberationSans"), "{names}");
    assert!(PdfDocument::from_bytes(pdf).unwrap().extract_text(0).unwrap().contains('A'));
}

/// A joiner, a zero-width space, a byte-order mark, a direction mark and a
/// variation selector draw nothing, so no face has to hold them.
#[test]
fn a_character_that_draws_nothing_needs_no_face() {
    let _lane = EngineState::new();
    install(Vec::new());
    for hidden in ['\u{200B}', '\u{200D}', '\u{200E}', '\u{2060}', '\u{FE0F}', '\u{FEFF}'] {
        let text = convert(&format!("✓{hidden}✓"));
        assert!(text.as_ref().is_ok_and(|t| t.contains('✓')), "U+{:04X}: {text:?}", hidden as u32);
    }
}

/// A curly quote the face lacks is drawn as itself, not as a straight one.
#[test]
fn a_character_the_carried_face_lacks_is_never_replaced_by_another() {
    let _lane = EngineState::new();
    install(Vec::new());
    let text = convert("✓ \u{201C}x\u{201D}").unwrap();
    assert!(text.contains('\u{201C}') && text.contains('\u{201D}'), "{text:?}");
}
