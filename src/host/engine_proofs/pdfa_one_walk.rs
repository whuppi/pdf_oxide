//! A PDF/A conversion walks the document a number of times that does not
//! grow with the fonts it gives a program.

use std::sync::atomic::Ordering;

use super::support::{obj, open_editor_from_bytes, stream_object, write_pdf};
use crate::cancel::CancelCheck;
use crate::host::dispatch::edit_convert_to_pdf_a;

/// Two pages that each show text with `fonts` of the standard text fonts,
/// none of them embedded.
fn document(fonts: usize) -> Vec<u8> {
    const NAMES: [&str; 4] = ["Helvetica", "Times-Roman", "Courier", "Helvetica-Bold"];
    let resources: String = (0..fonts).map(|i| format!("/F{i} {} 0 R ", 10 + i)).collect();
    let content: String = (0..fonts).map(|i| format!("BT /F{i} 9 Tf 20 {} Td (word) Tj ET\n", 40 + 20 * i)).collect();
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
    ];
    for page in [3, 4] {
        objects.push(obj(
            page,
            &format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 5 0 R /Resources << /Font << {resources}>> >> >>"),
        ));
    }
    objects.push((5, stream_object(5, "", content.as_bytes())));
    for (i, name) in NAMES.iter().take(fonts).enumerate() {
        objects.push(obj(
            10 + i as u32,
            &format!("<< /Type /Font /Subtype /Type1 /BaseFont /{name} /Encoding /WinAnsiEncoding >>"),
        ));
    }
    write_pdf(&objects)
}

/// The walks of a conversion of a document with `fonts` unembedded fonts.
fn walks(fonts: usize) -> usize {
    let mut editor = open_editor_from_bytes(&document(fonts), "pdfa_one_walk");
    edit_convert_to_pdf_a(&mut editor, 2, &CancelCheck::none()).expect("converts");
    editor.source().content_walks.load(Ordering::Relaxed)
}

/// A Dart battery sees the converted file, which is the same however often the
/// engine walked the document for it.
#[test]
fn a_conversion_walks_no_more_often_for_more_fonts() {
    let (one, four) = (walks(1), walks(4));
    assert_eq!(one, four, "walks for one font name and for four");
}
