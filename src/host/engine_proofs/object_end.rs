//! Proofs that an object ends at its `endobj` keyword, never at those bytes
//! inside a string or a comment (ISO 32000-1 7.2), and two refusals that are
//! limits.

use super::support::write_pdf;
use crate::document::PdfDocument;
use crate::host::binary_codec::{kind_of, ErrorKind};
use crate::object::{Object, ObjectRef};

fn object(id: u32, body: &str) -> (u32, Vec<u8>) {
    super::support::obj(id, body)
}

/// Object 4 of a one-page file whose body is `body`, as the loader reads it.
fn loaded(body: &str) -> Object {
    let bytes = write_pdf(&[
        object(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        object(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        object(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"),
        object(4, body),
    ]);
    let doc = PdfDocument::from_bytes(bytes).expect("opens");
    doc.load_object(ObjectRef::new(4, 0)).expect("loads")
}

fn last_entry(body: &str) -> Option<i64> {
    loaded(body).as_dict()?.get("After")?.as_integer()
}

/// No Dart battery can observe it: it reads single objects as the loader gives them, many shapes of each.
#[test]
fn a_string_that_holds_the_keyword_does_not_end_its_object() {
    for body in [
        "<< /A (endobj) /After 7 >>",
        "<< /A (a \\) endobj (nested endobj) \\\\) /After 7 >>",
        "<< /A (x) % endobj in a comment\n /After 7 >>",
        "<< /A <656e646f626a> /B#20endobj 1 /After 7 >>",
        "<< /A (>) /C (stream) /After 7 >>",
    ] {
        assert_eq!(last_entry(body), Some(7), "{body}");
    }
}

/// Battery: the object is past the first window the loader reads.
#[test]
fn a_long_string_that_holds_the_keyword_is_read_whole() {
    let body = format!("<< /A ({}) /After 7 >>", "endobj % ( ) ".repeat(40_000));
    assert_eq!(last_entry(&body), Some(7));
}

/// A string that is never closed: the object ends at the keyword, as it did.
#[test]
fn a_broken_object_still_ends_at_its_keyword() {
    for body in ["<< /After 7 >> (never closed", "<< /After 7 >> <41 never closed"] {
        assert_eq!(loaded(body).as_dict().and_then(|d| d.get("After")?.as_integer()), Some(7), "{body}");
    }
}

#[cfg(feature = "rendering")]
/// No Dart battery can observe it: image reduction keeps an image its encoder refuses, so the refusal reaches no caller.
#[test]
fn a_jpeg_side_past_the_format_is_a_limit() {
    use crate::host::images::encode::encode_jpeg;
    use crate::host::images::policy::Subsampling;
    let refused = encode_jpeg(&vec![0u8; 70_000], 70_000, 1, 1, 75, Subsampling::Half).expect_err("past 65535");
    assert_eq!(kind_of(&refused) as u8, ErrorKind::Unsupported as u8, "{refused}");
}

/// The rebuild finds no object here, so what the table refused is what the
/// caller is told.
#[test]
fn an_xref_section_past_the_limit_is_a_limit() {
    let bytes = b"%PDF-1.7\nxref\n0 1000001\ntrailer\n<< /Size 1 /Root 1 0 R >>\nstartxref\n9\n%%EOF\n".to_vec();
    let refused = PdfDocument::from_bytes(bytes).map(|_| ()).expect_err("no object to rebuild from");
    assert_eq!(kind_of(&refused) as u8, ErrorKind::Unsupported as u8, "{refused}");
    assert!(refused.to_string().contains("1000000"), "{refused}");
}
