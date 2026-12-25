//! Inputs the fuzz target found, each the smallest that showed it.

use crate::document::PdfDocument;

/// Battery: a panic ends the lane under any observer, and the bytes are not a
/// file anyone would write. A byte outside UTF-8 just before an object's
/// header was cut through the middle.
#[test]
fn a_byte_outside_utf_8_before_an_object_header_is_read_past() {
    let bytes = b"\xda0objstartxref\nxref\n0 6\n0 0 ntrailer<<>>\n2".to_vec();
    if let Ok(doc) = PdfDocument::from_bytes(bytes) {
        let _ = doc.extract_text(0);
    }
}
