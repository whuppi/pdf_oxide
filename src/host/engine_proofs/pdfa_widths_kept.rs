//! A PDF/A conversion never swaps the advances a font was laid out with.
//!
//! A font with no program gets a stand-in face, and the simple TrueType font
//! that stands in carries the widths of the program it embeds (ISO 19005-1
//! §6.3.6: the widths in the dictionary and in the program agree). Where the
//! face's advances are not the file's (a narrow, black or light name has no
//! twin), the glyphs are scaled sideways to the file's `/Widths`, so every
//! line stays where it was. A font with no `/Widths` and no twin cannot be
//! converted: no advance of it is known.

#![cfg(all(feature = "rendering", feature = "pdfa"))]

use super::support::{open_editor_from_bytes, pdf_from_objects, stream_object};
use crate::cancel::CancelCheck;
use crate::document::PdfDocument;
use crate::host::dispatch::edit_convert_to_pdf_a;
use crate::host::engine_state::EngineState;
use crate::host::font_env;
use crate::object::Object;

/// A page showing `text` (a PDF literal) in the unembedded font `base`, with
/// `widths` for the codes from 65 on.
fn page(base: &str, widths: Option<&str>, text: &str) -> Vec<u8> {
    let widths = widths.map_or_else(String::new, |w| {
        let last = 64 + w.split_whitespace().count();
        format!("/FirstChar 65 /LastChar {last} /Widths [{w}]")
    });
    pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << /Font << /F 5 0 R >> >> >>\nendobj\n".to_vec(),
        stream_object(4, "", format!("BT /F 12 Tf 10 10 Td ({text}) Tj ET").as_bytes()),
        format!("5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /{base} /Encoding /WinAnsiEncoding {widths} >>\nendobj\n").into_bytes(),
    ])
}

fn convert(base: &str, widths: Option<&str>, text: &str) -> Option<Vec<u8>> {
    let mut editor = open_editor_from_bytes(&page(base, widths, text), "pdfa_widths");
    edit_convert_to_pdf_a(&mut editor, 2, &CancelCheck::none()).ok()?;
    Some(editor.save_to_bytes().unwrap())
}

/// A page showing `A` in the unembedded font `base`, whose `/FontDescriptor`
/// says `flags`.
fn described(base: &str, flags: i64) -> Vec<u8> {
    pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << /Font << /F 5 0 R >> >> >>\nendobj\n".to_vec(),
        stream_object(4, "", b"BT /F 12 Tf 10 10 Td (A) Tj ET"),
        format!("5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /{base} /Encoding /WinAnsiEncoding /FirstChar 65 /LastChar 65 /Widths [500] /FontDescriptor 6 0 R >>\nendobj\n").into_bytes(),
        format!("6 0 obj\n<< /Type /FontDescriptor /FontName /{base} /Flags {flags} >>\nendobj\n").into_bytes(),
    ])
}

/// What the conversion says of `pdf`: the error, or `converted`.
fn outcome(pdf: &[u8]) -> String {
    let mut editor = open_editor_from_bytes(pdf, "pdfa_widths");
    match edit_convert_to_pdf_a(&mut editor, 2, &CancelCheck::none()) {
        Err(error) => error.to_string(),
        Ok(_) => "converted".to_string(),
    }
}

/// A stand-in is for the bundled faces' own families alone: a barcode, a
/// script or a text face of another name is another design.
#[test]
fn another_family_is_missing_by_name() {
    let _lane = EngineState::new();
    for (base, flags) in
        [("Code128", 4), ("BrushScriptMT", 10), ("Garamond", 34), ("HelveticaNeue-Light", 32), ("ArialRoundedMTBold", 32)]
    {
        let said = outcome(&described(base, flags));
        assert!(said.contains(base) && said != "converted", "{base}: {said}");
    }
}

/// A descriptor that says Symbolic or Script (ISO 32000-1 Table 123, bits 3
/// and 4) has no stand-in, whatever its name says.
#[test]
fn a_symbolic_or_script_font_of_a_bundled_name_has_no_stand_in() {
    let _lane = EngineState::new();
    for flags in [4, 8, 36, 40] {
        let said = outcome(&described("Helvetica-Narrow", flags));
        assert!(said.contains("Helvetica-Narrow"), "{flags}: {said}");
    }
    assert_eq!(outcome(&described("Helvetica-Narrow", 32)), "converted");
}

/// The report names each substitute whose glyphs were scaled, and no other.
#[test]
fn the_report_names_each_scaled_stand_in() {
    let _lane = EngineState::new();
    let stand_ins = |base: &str, widths: &str| {
        let mut editor = open_editor_from_bytes(&page(base, Some(widths), "A"), "pdfa_widths");
        edit_convert_to_pdf_a(&mut editor, 2, &CancelCheck::none()).unwrap().stand_ins
    };
    let narrow = stand_ins("Helvetica-Narrow", "547");
    assert_eq!(narrow.len(), 1, "{narrow:?}");
    assert_eq!(narrow[0].0, "Helvetica-Narrow");
    assert!(narrow[0].1.contains("LiberationSans"), "{narrow:?}");
    assert!(stand_ins("Helvetica", "667").is_empty(), "its twin stands as it is");
}

/// The embedded program of the converted file's font, and the `/Widths` of it.
fn program(pdf: &[u8]) -> (Vec<u8>, Vec<f64>) {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).unwrap();
    let load = |o: &Object| match o {
        Object::Reference(r) => doc.load_object(*r).unwrap(),
        other => other.clone(),
    };
    for id in 1..200 {
        let Ok(object) = doc.load_object(crate::object::ObjectRef::new(id, 0)) else { continue };
        let Some(font) = object.as_dict() else { continue };
        if font.get("Subtype").and_then(Object::as_name) != Some("TrueType") {
            continue;
        }
        let first = font["FirstChar"].as_integer().unwrap() as usize;
        let widths = load(&font["Widths"]);
        let mut by_code = vec![0.0; first];
        by_code.extend(
            widths
                .as_array()
                .unwrap()
                .iter()
                .map(|w| w.as_real().or_else(|| w.as_integer().map(|i| i as f64)).unwrap()),
        );
        let descriptor = load(&font["FontDescriptor"]);
        let file = load(&descriptor.as_dict().unwrap()["FontFile2"]);
        return (file.decode_stream_data().unwrap(), by_code);
    }
    panic!("the converted file has no TrueType font");
}

/// The advance and the ink's width, in thousandths of the em, of the glyph the
/// program's `(1,0)` cmap gives `code`.
fn glyph(program: &[u8], code: u8) -> (f32, f32) {
    let face = ttf_parser::Face::parse(program, 0).unwrap();
    let id = face
        .tables()
        .cmap
        .unwrap()
        .subtables
        .into_iter()
        .find_map(|s| s.glyph_index(u32::from(code)))
        .unwrap();
    let thousandths = 1000.0 / f32::from(face.units_per_em());
    let ink = face.glyph_bounding_box(id).map_or(0.0, |b| f32::from(b.x_max - b.x_min));
    (f32::from(face.glyph_hor_advance(id).unwrap()) * thousandths, ink * thousandths)
}

/// Helvetica's `A` is 667 units, and Liberation Sans's is the same.
#[test]
fn a_stand_in_whose_advances_are_the_files_is_embedded() {
    let _lane = EngineState::new();
    assert!(convert("Helvetica", Some("667"), "A").is_some());
    assert!(convert("Helvetica", None, "A").is_some());
    assert!(convert("Arial-BoldMT", Some("722"), "A").is_some());
}

/// Each name with no twin keeps the file's widths, and its glyphs are as much
/// narrower or wider as their advances are.
#[test]
fn a_name_with_no_twin_keeps_the_files_widths_with_glyphs_scaled_to_them() {
    let _lane = EngineState::new();
    let whole = program(&convert("Helvetica", Some("667 667"), "A").unwrap()).0;
    let (_, whole_ink) = glyph(&whole, b'A');
    for base in [
        "Helvetica-Narrow", "Helvetica-Light", "Arial-Black", "Helvetica-Condensed", "ArialNarrow",
        "Helvetica",
    ] {
        // 547 is 82% of 667; the composite `é` is scaled through its parts.
        let widths = format!("547 547 {}", "0 ".repeat(233 - 67));
        let widths = format!("{widths} 455");
        let out = convert(base, Some(&widths), "A\\351").unwrap_or_else(|| panic!("{base} is refused"));
        let (program, written) = program(&out);
        assert!((written[65] - 547.0).abs() < 0.01, "{base}: {written:?}");
        assert!((written[233] - 455.0).abs() < 0.01, "{base}: {written:?}");
        let (advance, ink) = glyph(&program, b'A');
        assert!((advance - 547.0).abs() < 1.0, "{base}: advance {advance}");
        if base == "Helvetica" {
            let ratio = ink / whole_ink;
            assert!((ratio - 547.0 / 667.0).abs() < 0.02, "{base}: ink ratio {ratio}");
        }
        let (advance, ink) = glyph(&program, 0xE9);
        assert!((advance - 455.0).abs() < 1.0 && ink > 100.0, "{base}: é {advance} {ink}");
    }
}

/// No advance of a name with no twin is known without `/Widths`.
#[test]
fn a_name_with_no_twin_and_no_widths_is_refused() {
    let _lane = EngineState::new();
    assert!(convert("Helvetica-Narrow", None, "A").is_none());
    assert!(convert("Wingdings", Some("500"), "A").is_none(), "symbols have no family to guess");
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
