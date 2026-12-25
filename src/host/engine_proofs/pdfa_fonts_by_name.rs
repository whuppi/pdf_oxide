//! A PDF/A conversion gives each font name a program once, however many font
//! objects bear it.

use super::support::{obj, open_editor_from_bytes, stream_object, write_pdf};
use crate::cancel::CancelCheck;
use crate::compliance::{ErrorCode, PdfALevel, PdfAValidator};
use crate::editor::SaveOptions;
use crate::fonts::Encoding;
use crate::host::dispatch::edit_convert_to_pdf_a;
use crate::host::engine_state::EngineState;
use crate::host::font_embed::{codes_from, retrofit};
use crate::host::font_env::{self, FontEnv, FontSet, StandardFaces};
use crate::PdfDocument;

/// `pages` pages that each show text in their own unembedded Helvetica.
fn document(pages: usize) -> Vec<u8> {
    let kids: String = (0..pages).map(|i| format!("{} 0 R ", 10 + i)).collect();
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, &format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>")),
        (5, stream_object(5, "", b"BT /F 9 Tf 20 40 Td (word) Tj ET")),
    ];
    for i in 0..pages {
        objects.push(obj(
            10 + i as u32,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 5 0 R \
                 /Resources << /Font << /F {} 0 R >> >> >>",
                100 + i
            ),
        ));
        objects.push(obj(100 + i as u32, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"));
    }
    write_pdf(&objects)
}

/// The objects a conversion of `pages` such pages stages.
fn staged(pages: usize) -> usize {
    let mut editor = open_editor_from_bytes(&document(pages), "pdfa_fonts_by_name");
    edit_convert_to_pdf_a(&mut editor, 2, &CancelCheck::none()).expect("converts");
    editor.staged_objects().len()
}

const INLINE: &str = "<< /Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >> >> >>";

/// The unembedded fonts a PDF/A check still finds after `pdf` is converted and
/// saved.
fn unembedded_after_conversion(pdf: Vec<u8>) -> Vec<String> {
    let mut editor = open_editor_from_bytes(&pdf, "pdfa_fonts_by_name");
    edit_convert_to_pdf_a(&mut editor, 2, &CancelCheck::none()).expect("converts");
    let saved = editor.save_to_bytes_with_options(SaveOptions::full_rewrite()).expect("saves");
    let mut document = PdfDocument::from_bytes(saved).expect("reopens");
    PdfAValidator::new()
        .validate(&mut document, PdfALevel::A2b)
        .expect("validates")
        .errors
        .into_iter()
        .filter(|e| e.code == ErrorCode::FontNotEmbedded)
        .map(|e| e.message)
        .collect()
}

/// A file of two pages showing text in Helvetica, the resources of each as
/// `resources` says: on the page, or on the `/Pages` node above them.
fn two_pages(first: &str, second: &str, node: &str) -> Vec<u8> {
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, &format!("<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 {node} >>")),
        obj(3, &format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 5 0 R {first} >>")),
        obj(4, &format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 5 0 R {second} >>")),
        (5, stream_object(5, "", b"BT /F 9 Tf 20 40 Td (word) Tj ET")),
        obj(6, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"),
    ])
}

/// A font written inline in its resources is embedded as one that is an object
/// of its own: inline on each page, on the node the pages inherit from, and
/// beside an indirect font of the same name.
#[test]
fn a_font_written_inline_is_embedded() {
    let inline = format!("/Resources {INLINE}");
    let indirect = "/Resources << /Font << /F 6 0 R >> >>";
    for (what, pdf) in [
        ("inline on each page", two_pages(&inline, &inline, "")),
        ("inherited from the node", two_pages("", "", &inline)),
        ("inline beside an object", two_pages(indirect, &inline, "")),
    ] {
        let left = unembedded_after_conversion(pdf);
        assert!(left.is_empty(), "{what}: {left:?}");
    }
}

/// Each more font object of a name stages its dictionary and no program of its
/// own.
#[test]
fn a_name_shared_by_many_font_objects_is_given_one_program() {
    assert_eq!(staged(6) - staged(1), 5);
}

/// One page that shows two CIDs in the composite font `/F`, of `/BaseFont`
/// `name`, over a descendant `cid_font` that `extra` completes.
fn composite(name: &str, cid_font: &str, extra: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 5 0 R /Resources << /Font << /F 6 0 R >> >> >>"),
        (5, stream_object(5, "", b"BT /F 9 Tf 20 40 Td <00410042> Tj ET")),
        obj(6, &format!("<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H /DescendantFonts [7 0 R] >>")),
        obj(7, cid_font),
    ];
    objects.extend(extra);
    write_pdf(&objects)
}

const CID_INFO: &str = "/CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 2 >>";

/// A descriptor of the font `name`, with what `file` names.
fn descriptor(name: &str, file: &str) -> (u32, Vec<u8>) {
    obj(8, &format!("<< /Type /FontDescriptor /FontName /{name} /Flags 4 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 {file} >>"))
}

fn refusal(pdf: Vec<u8>, part: i32) -> String {
    let mut editor = open_editor_from_bytes(&pdf, "pdfa_fonts_by_name");
    match edit_convert_to_pdf_a(&mut editor, part, &CancelCheck::none()) {
        Ok(_) => "converted".to_string(),
        Err(error) => error.to_string(),
    }
}

/// A refusal names a font as the page's resources do, and says why it cannot be
/// embedded: never as missing, and never by the name of its descendant.
#[test]
fn a_composite_font_is_refused_by_the_name_its_resources_give_it() {
    for (subtype, name) in [("CIDFontType0", "Ryumin-Light-Identity-V"), ("CIDFontType2", "Ryumin-Light")] {
        let cid = format!("<< /Type /Font /Subtype /{subtype} /BaseFont /Ryumin-Light {CID_INFO} /FontDescriptor 8 0 R >>");
        let pdf = composite(name, &cid, vec![descriptor("Ryumin-Light", "")]);
        let message = refusal(pdf.clone(), 2);
        assert!(
            message.contains(&format!("Font '{name}' cannot be embedded: it is a CID-keyed font")) && !message.contains("not found"),
            "{subtype}: {message}"
        );
        let mut document = PdfDocument::from_bytes(pdf).expect("opens");
        let found: Vec<_> = PdfAValidator::new()
            .validate(&mut document, PdfALevel::A2b)
            .expect("validates")
            .errors
            .into_iter()
            .filter(|e| e.code == ErrorCode::FontNotEmbedded)
            .collect();
        assert!(!found.is_empty() && found.iter().all(|e| e.location.as_deref() == Some(name)), "{subtype}: {found:?}");
    }
}

/// A font with no `/BaseFont` is refused for that, not as one the resources
/// lack.
#[test]
fn a_font_with_no_name_is_refused_for_having_none() {
    let pdf = String::from_utf8(document(1)).unwrap().replace("/BaseFont /Helvetica ", "                    ").into_bytes();
    let message = refusal(pdf, 2);
    assert!(message.contains("no /BaseFont") && !message.contains("not found"), "{message}");
}

/// A subset's listing is reported by the name the resources give the font.
#[test]
fn a_subset_listing_names_the_font_of_the_resources() {
    let face = crate::host::font_embed::standard_text_face("Helvetica").expect("a bundled face");
    let cid = format!("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /ABCDEF+Face {CID_INFO} /CIDToGIDMap /Identity /DW 600 /FontDescriptor 8 0 R >>");
    let program = (9, stream_object(9, &format!("/Length1 {}", face.len()), &face));
    let extra = vec![descriptor("ABCDEF+Face", "/FontFile2 9 0 R"), program];
    let message = refusal(composite("ABCDEF+Face-Identity-H", &cid, extra), 1);
    assert!(message.contains("the subset ABCDEF+Face-Identity-H has no CIDSet"), "{message}");
}

/// The `/BaseFont` of each font of the first page, after `pdf` is converted and
/// saved, each with its descriptor's `/FontName`.
fn names_after_conversion(pdf: Vec<u8>) -> Vec<(String, String)> {
    let mut editor = open_editor_from_bytes(&pdf, "pdfa_fonts_by_name");
    edit_convert_to_pdf_a(&mut editor, 2, &CancelCheck::none()).expect("converts");
    let saved = editor.save_to_bytes_with_options(SaveOptions::full_rewrite()).expect("saves");
    let mut document = PdfDocument::from_bytes(saved).expect("reopens");
    let page = document.get_page(0).expect("a page");
    let resources = document.resolve_references(&page.as_dict().unwrap()["Resources"], 2).unwrap();
    let fonts = document.resolve_references(&resources.as_dict().unwrap()["Font"], 1).unwrap();
    fonts
        .as_dict()
        .unwrap()
        .values()
        .map(|font| {
            let font = document.resolve_references(font, 1).unwrap();
            let font = font.as_dict().unwrap();
            let descriptor = document.resolve_references(&font["FontDescriptor"], 1).unwrap();
            (
                font["BaseFont"].as_name().unwrap().to_string(),
                descriptor.as_dict().unwrap()["FontName"].as_name().unwrap().to_string(),
            )
        })
        .collect()
}

/// `face` with no name of its own to be embedded by: its PostScript name
/// records are read as records of no known kind.
fn without_postscript_name(face: &[u8]) -> Vec<u8> {
    let mut out = face.to_vec();
    let word = |out: &[u8], at: usize| usize::from(u16::from_be_bytes([out[at], out[at + 1]]));
    let record = (0..word(&out, 4))
        .map(|i| 12 + 16 * i)
        .find(|&record| &out[record..record + 4] == b"name")
        .expect("a name table");
    let table = u32::from_be_bytes(out[record + 8..record + 12].try_into().unwrap()) as usize;
    for i in 0..word(&out, table + 2) {
        let id = table + 6 + 12 * i + 6;
        if word(&out, id) == 6 {
            out[id..id + 2].copy_from_slice(&999u16.to_be_bytes());
        }
    }
    out
}

/// A subset is named by its tag and the face's own PostScript name, or the name
/// it stands for when the face gives none.
#[test]
fn a_subset_keeps_the_name_of_its_face() {
    let _lane = EngineState::new();
    let face = |name: &str| -> std::sync::Arc<[u8]> {
        std::sync::Arc::from(crate::host::font_embed::standard_text_face(name).expect("a bundled face"))
    };
    let of = |regular| FontSet { regular: Some(regular), ..FontSet::default() };
    font_env::install(FontEnv::new(StandardFaces::Bundled, vec![("Brand".to_string(), of(face("Times-Bold")))], Vec::new()));
    for (base_font, expected) in [("Helvetica", "LiberationSans"), ("Brand", "LiberationSerif-Bold")] {
        let pdf = String::from_utf8(document(1)).unwrap().replace("/BaseFont /Helvetica", &format!("/BaseFont /{base_font}"));
        for (font, descriptor) in names_after_conversion(pdf.into_bytes()) {
            let (tag, name) = font.split_once('+').expect("a subset tag");
            assert!(tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()), "{font}");
            assert_eq!(name, expected, "{base_font}");
            assert_eq!(descriptor, font, "{base_font}");
        }
    }

    // A face with no PostScript name cannot enter an env, so the name it then
    // takes is held at the embedder.
    let nameless = without_postscript_name(&face("Courier"));
    let codes = codes_from(&Encoding::Standard("WinAnsiEncoding".to_string()), &Default::default(), &Default::default()).unwrap();
    for stands_for in ["Plain", "QWERTY+Plain"] {
        let mut id = 0;
        let built = retrofit(&nameless, stands_for, &codes, &mut || {
            id += 1;
            id
        })
        .expect("a subset");
        let font = built.font["BaseFont"].as_name().unwrap();
        assert_eq!(font.split_once('+').expect("a subset tag").1, "Plain", "{stands_for}");
    }
}
