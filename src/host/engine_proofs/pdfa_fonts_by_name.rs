//! A PDF/A conversion gives each font name a program once, however many font
//! objects bear it.

use super::support::{obj, open_editor_from_bytes, stream_object, write_pdf};
use crate::cancel::CancelCheck;
use crate::compliance::{ErrorCode, PdfALevel, PdfAValidator};
use crate::editor::SaveOptions;
use crate::host::dispatch::edit_convert_to_pdf_a;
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
