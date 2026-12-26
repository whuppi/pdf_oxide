// ── pdf_manipulator patch: one object number answers with one object ──
//! A free cross-reference entry whose object body is still in the file, and
//! that says nothing of where the body stands, is the null object: see item 3
//! of `docs/spec-deviations.md`.
//!
//! ISO 32000-1 §7.5.4: a free entry holds the next free object's number and
//! the generation its own number takes next. `0000000000 00001 f` is such an
//! entry, so object 5 is deleted, and a body left in the file does not bring it
//! back. An entry that holds its own object's place is another matter
//! (`test_one_number_loads_one_object`).
// ── end pdf_manipulator patch ──

use pdf_oxide::object::{Object, ObjectRef};
use pdf_oxide::PdfDocument;

fn page() -> Vec<u8> {
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut off = [0usize; 6];
    let mut obj = |pdf: &mut Vec<u8>, id: usize, body: &str| {
        off[id] = pdf.len();
        pdf.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
    };
    obj(&mut pdf, 1, "<< /Type /Catalog /Pages 2 0 R >>");
    obj(&mut pdf, 2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    obj(&mut pdf, 3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>");
    obj(&mut pdf, 4, "<< /Kind /Kept >>");
    obj(&mut pdf, 5, "<< /Kind /Freed >>");
    let xref = pdf.len();
    pdf.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
    for id in 1..=4 {
        pdf.extend_from_slice(format!("{:010} 00000 n \n", off[id]).as_bytes());
    }
    pdf.extend_from_slice(b"0000000000 00001 f \n");
    pdf.extend_from_slice(
        format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    pdf
}

#[test]
// ── pdf_manipulator patch: one object number answers with one object ──
fn test_a_free_entry_with_no_place_is_null_though_its_body_is_present() {
    // ── end pdf_manipulator patch ──
    let doc = PdfDocument::from_bytes(page()).expect("open");
    let got = doc.load_object(ObjectRef::new(5, 0)).expect("object 5");
    // ── pdf_manipulator patch: one object number answers with one object ──
    assert_eq!(got, Object::Null);
    // ── end pdf_manipulator patch ──
}
