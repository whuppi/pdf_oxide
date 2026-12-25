//! A PDF/A conversion gives each font name a program once, however many font
//! objects bear it.

use super::support::{obj, open_editor_from_bytes, stream_object, write_pdf};
use crate::cancel::CancelCheck;
use crate::host::dispatch::edit_convert_to_pdf_a;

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

/// Each more font object of a name stages its dictionary and no program of its
/// own.
#[test]
fn a_name_shared_by_many_font_objects_is_given_one_program() {
    assert_eq!(staged(6) - staged(1), 5);
}
