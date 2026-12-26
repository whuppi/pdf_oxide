//! The glyphs a subset keeps include the ones the renderer draws for each code
//! it shows, by the renderer's own route: a font with only a (1,0) cmap and
//! WinAnsi codes is read by the character's Mac OS Roman code.

#![cfg(all(feature = "rendering", feature = "pdfa"))]

use std::collections::BTreeSet;

use super::support::{page_with, stream_object};
use crate::editor::{DocumentEditor, SaveOptions};
use crate::fonts::FontInfo;
use crate::host::font_embed::{mac_cmap, standard_text_face, with_cmap};
use crate::host::font_subset::{keeps_outlines, truetype, Kind};
use crate::object::ObjectRef;
use crate::PdfDocument;

/// The Mac OS Roman code of `é`, and the code of `È` there, which is `é`'s in
/// WinAnsi.
const MAC_E_ACUTE: u8 = 0x8E;
const WIN_E_ACUTE: u8 = 0xE9;

/// A program of printable ASCII and `é`, `È`, with a (1,0) cmap alone, and the
/// id of `é`'s glyph in it.
fn program() -> (Vec<u8>, u16) {
    let face = standard_text_face("Helvetica").unwrap();
    let parsed = ttf_parser::Face::parse(&face, 0).unwrap();
    let gid = |c: char| parsed.glyph_index(c).unwrap().0;
    let mut codes: Vec<(u8, char)> = (0x20u8..0x7F).map(|c| (c, c as char)).collect();
    codes.push((MAC_E_ACUTE, 'é'));
    codes.push((WIN_E_ACUTE, 'È'));
    let used: BTreeSet<u16> = codes.iter().map(|&(_, c)| gid(c)).collect();
    let (subset, remapper) = crate::fonts::subset_font_bytes(&face, 0, &used).unwrap();
    let mut glyphs = [0u8; 256];
    for (code, c) in &codes {
        glyphs[usize::from(*code)] = u8::try_from(remapper.get(gid(*c)).unwrap()).unwrap();
    }
    let acute = remapper.get(gid('é')).unwrap();
    (with_cmap(&subset, &mac_cmap(&glyphs)).unwrap(), acute)
}

/// The `/F` font over `program`, as the renderer reads it.
fn source(program: &[u8]) -> Vec<u8> {
    let widths = vec!["500"; 224].join(" ");
    let font = format!("5 0 obj\n<< /Type /Font /Subtype /TrueType /BaseFont /Mac /Encoding /WinAnsiEncoding /FirstChar 32 /LastChar 255 /Widths [{widths}] /FontDescriptor 6 0 R >>\nendobj\n");
    let descriptor = "6 0 obj\n<< /Type /FontDescriptor /FontName /Mac /Flags 32 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 7 0 R >>\nendobj\n";
    page_with(
        "BT /F 40 Tf 10 40 Td <E9> Tj ET",
        "/Font << /F 5 0 R >>",
        &[font.into_bytes(), descriptor.as_bytes().to_vec(), stream_object(7, "", program)],
    )
}

/// The wall behind the lookups: a cut that leaves a shown code's glyph without
/// its outline is not taken.
#[test]
fn a_cut_that_blanks_a_shown_code_is_refused() {
    let (program, acute) = program();
    let doc = PdfDocument::from_bytes(source(&program)).unwrap();
    let font = doc.load_object(ObjectRef::new(5, 0)).unwrap();
    let info = FontInfo::from_dict(&font, &doc).unwrap();
    let cut = |keep: &[u16]| truetype::subset(&program, &keep.iter().copied().collect()).unwrap();
    assert!(keeps_outlines(&info, Kind::TrueTypeSimple, &[0xE9], &program, &cut(&[0, acute])));
    assert!(!keeps_outlines(&info, Kind::TrueTypeSimple, &[0xE9], &program, &cut(&[0])));
}

/// No battery reads the outlines of a subsetted program.
#[test]
fn the_glyph_the_renderer_draws_for_a_shown_code_is_kept() {
    let (program, acute) = program();
    let saved = DocumentEditor::from_bytes(source(&program))
        .unwrap()
        .save_to_bytes_with_options(SaveOptions { prune_resources: true, ..SaveOptions::full_rewrite() })
        .unwrap();

    let doc = PdfDocument::from_bytes(saved).unwrap();
    let file = (1..100)
        .filter_map(|id| doc.load_object(ObjectRef::new(id, 0)).ok())
        .find_map(|o| o.as_dict()?.get("FontFile2")?.as_reference())
        .expect("the program");
    let cut = doc.load_object(file).unwrap().decode_stream_data().unwrap();
    assert!(cut.len() < program.len(), "the program was not cut");
    let face = ttf_parser::Face::parse(&cut, 0).unwrap();
    assert!(
        face.glyph_bounding_box(ttf_parser::GlyphId(acute)).is_some(),
        "the glyph of é has no outline after the cut"
    );
}
