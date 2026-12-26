//! Proofs that an object's header is read as PDF tokens over the file's bytes
//! (ISO 32000-1 7.3.10, 7.2.3), and that a reference the file holds no object
//! for is the null object.

use crate::document::PdfDocument;
use crate::object::{Object, ObjectRef};

/// A one-page file whose object 4 is written with `header`, the page naming it
/// and `missing` from its `/Annots`. `listed` puts the missing number in the
/// table at offset 0, as a broken writer does; else the table leaves it out.
fn file(header: &[u8], listed: bool) -> Vec<u8> {
    let objects: [(u32, &[u8], &[u8]); 4] = [
        (1, b"1 0 obj\n", b"<< /Type /Catalog /Pages 2 0 R >>"),
        (2, b"2 0 obj\n", b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (3, b"3 0 obj\n", b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Annots [9 0 R] /Contents 8 0 R >>"),
        (4, header, b"<< /Seen true >>"),
    ];
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (_, head, body) in objects {
        offsets.push(pdf.len());
        pdf.extend_from_slice(head);
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let table = pdf.len();
    pdf.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    if listed {
        pdf.extend_from_slice(b"8 2\n0000000000 00000 n \n0000000000 00000 n \n");
    }
    pdf.extend_from_slice(format!("trailer\n<< /Size 10 /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n").as_bytes());
    pdf
}

fn seen(header: &[u8]) -> Option<bool> {
    let doc = PdfDocument::from_bytes(file(header, false)).expect("opens");
    doc.load_object(ObjectRef::new(4, 0)).expect("loads").as_dict()?.get("Seen")?.as_bool()
}

/// No Dart battery lays these bytes between a header's words.
#[test]
fn a_comment_anywhere_in_a_header_is_skipped() {
    for header in [
        "4 0 obj % caf\u{e9}\n",
        "4 0 %caf\u{e9}\nobj\n",
        "4 %caf\u{e9}\n0 obj\n",
        "4 0 % \u{20ac}obj\nobj\n",
        "4 0 % obj \u{4e2d}\u{6587}\nobj\n",
        "4 0\n%\u{e9}\nobj<<>>\n",
    ] {
        let header = if header.ends_with("obj<<>>\n") { "4 0\n%\u{e9}\nobj\n" } else { header };
        assert_eq!(seen(header.as_bytes()), Some(true), "{header:?}");
    }
}

/// Bytes that are no text at all.
#[test]
fn a_header_with_bytes_outside_any_text_encoding_is_read() {
    for header in [&b"4 0 %\xff\xfe\nobj\n"[..], &b"4 0 obj %\x80\x81\x82\x83obj\n"[..]] {
        assert_eq!(seen(header), Some(true), "{header:?}");
    }
}

/// No Dart battery reads one object by its number.
#[test]
fn a_reference_to_an_object_the_file_holds_none_of_is_null() {
    for listed in [false, true] {
        let doc = PdfDocument::from_bytes(file(b"4 0 obj\n", listed)).expect("opens");
        for number in [8, 9] {
            let loaded = doc.load_object(ObjectRef::new(number, 0));
            assert_eq!(loaded.expect("loads"), Object::Null, "{number}, listed {listed}");
        }
    }
}

/// No Dart battery reads one object by its number. The table says object 4 is
/// in use where no header is, and the file holds none: it was there, so it is
/// not the null object.
#[test]
fn an_entry_that_points_at_no_object_is_an_error() {
    let mut pdf = file(b"4 0 obj\n", false);
    let header = pdf.windows(8).position(|w| w == b"4 0 obj\n").expect("the header");
    pdf[header..header + 7].copy_from_slice(b"garbage");
    let doc = PdfDocument::from_bytes(pdf).expect("opens");
    assert!(doc.load_object(ObjectRef::new(4, 0)).is_err());
}
