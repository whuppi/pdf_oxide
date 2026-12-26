//! Proofs that a ToUnicode CMap whose destination holds a byte that is no hex
//! digit is read, never a panic: the text of a CMap is the file's bytes.

use super::support::{stream_object, write_pdf};
use crate::document::PdfDocument;

fn object(id: u32, body: &str) -> (u32, Vec<u8>) {
    super::support::obj(id, body)
}

/// The text of a page that shows byte 1 in a font whose CMap has `mapping`.
fn shown(mapping: &[u8]) -> String {
    let mut cmap = b"begincmap\n1 begincodespacerange <00> <FF> endcodespacerange\n".to_vec();
    cmap.extend_from_slice(mapping);
    cmap.extend_from_slice(b"\nendcmap\n");
    let bytes = write_pdf(&[
        object(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        object(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        object(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>"),
        (4, stream_object(4, "", b"BT /F1 12 Tf 10 10 Td <01> Tj ET")),
        object(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /ToUnicode 6 0 R >>"),
        (6, stream_object(6, "", &cmap)),
    ]);
    let doc = PdfDocument::from_bytes(bytes).expect("opens");
    doc.extract_text(0).expect("extracts")
}

/// No Dart battery can lay the byte between two chosen hex digits of a group.
#[test]
fn a_destination_of_several_characters_that_holds_another_byte_is_read() {
    for mapping in [
        &b"1 beginbfchar <01> <0041\xe90042> endbfchar"[..],
        &b"1 beginbfchar <01> <004\xe900420043> endbfchar"[..],
        &b"1 beginbfrange <01> <01> <0041\xe90042> endbfrange"[..],
        &b"1 beginbfrange <01> <01> [<0041\xe90042>] endbfrange"[..],
    ] {
        let _ = shown(mapping);
    }
}

/// The groups that are hex are still read.
#[test]
fn a_destination_of_several_characters_is_each_of_them() {
    assert_eq!(shown(b"1 beginbfchar <01> <006600660069> endbfchar").trim(), "ffi");
}
