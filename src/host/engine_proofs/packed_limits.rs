//! A packed object past the expansion limit is the load's error, never a Null
//! that changes what the file means. No Dart battery can observe it: the
//! object it parses takes a gigabyte.

use crate::document::PdfDocument;
use crate::error::Error;
use crate::object::ObjectRef;

/// A file whose object 6 is packed in object stream 5: an array padded to more
/// decoded bytes than the limit. Only a cross-reference stream can name a
/// packed object.
fn packed_array() -> Vec<u8> {
    use std::io::Write;
    let table = b"6 0 ";
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(table).expect("compresses");
    z.write_all(b"[").expect("compresses");
    let chunk = vec![b' '; 1 << 20];
    for _ in 0..1025 {
        z.write_all(&chunk).expect("compresses");
    }
    z.write_all(b"]").expect("compresses");
    let packed = z.finish().expect("finishes");

    let mut bytes = b"%PDF-1.5\n".to_vec();
    let mut offsets = Vec::new();
    for (id, body) in [
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, "<< /Type /Pages /Kids [] /Count 0 >>"),
    ] {
        offsets.push(bytes.len() as u32);
        bytes.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    offsets.push(bytes.len() as u32);
    bytes.extend_from_slice(
        format!(
            "5 0 obj\n<< /Type /ObjStm /N 1 /First {} /Filter /FlateDecode /Length {} >>\nstream\n",
            table.len(),
            packed.len()
        )
        .as_bytes(),
    );
    bytes.extend_from_slice(&packed);
    bytes.extend_from_slice(b"\nendstream\nendobj\n");
    let xref_at = bytes.len() as u32;
    // Object 0 is free; 1, 2 and 5 sit in the file; 6 is member 0 of stream 5.
    let mut rows = vec![0, 0, 0, 0, 0, 0xFF, 0xFF];
    let mut row = |kind: u8, second: u32, third: u16| {
        rows.push(kind);
        rows.extend_from_slice(&second.to_be_bytes());
        rows.extend_from_slice(&third.to_be_bytes());
    };
    row(1, offsets[0], 0);
    row(1, offsets[1], 0);
    row(0, 0, 0);
    row(0, 0, 0);
    row(1, offsets[2], 0);
    row(2, 5, 0);
    row(1, xref_at, 0);
    bytes.extend_from_slice(
        format!(
            "7 0 obj\n<< /Type /XRef /Size 8 /W [1 4 2] /Root 1 0 R /Length {} >>\nstream\n",
            rows.len()
        )
        .as_bytes(),
    );
    bytes.extend_from_slice(&rows);
    bytes.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{xref_at}\n%%EOF\n").as_bytes());
    bytes
}

/// A request with no fields, or with a handle and a format.
#[cfg(all(feature = "native-bridge", feature = "extract"))]
fn request(op: &str, handle: Option<i32>) -> Vec<u8> {
    let mut out = vec![op.len() as u8];
    out.extend_from_slice(op.as_bytes());
    let Some(handle) = handle else {
        out.extend_from_slice(&0u16.to_le_bytes());
        return out;
    };
    out.extend_from_slice(&2u16.to_le_bytes());
    out.push(8);
    out.extend_from_slice(b"handleId");
    out.push(1);
    out.extend_from_slice(&handle.to_le_bytes());
    out.push(6);
    out.extend_from_slice(b"format");
    out.push(5);
    out.extend_from_slice(&9u32.to_le_bytes());
    out.extend_from_slice(b"plainText");
    out
}

#[cfg(all(feature = "native-bridge", feature = "extract"))]
/// No Dart battery sees it apart from a gigabyte of text: the font map this
/// file's text is read with is past the limit, and text extraction reads on
/// past a map it cannot load.
#[test]
fn an_op_that_met_a_refusal_answers_it_whatever_the_code_above_made_of_it() {
    use super::support::{stream_object, write_pdf};
    use crate::host::bridge_api::{handle_request, BoxedReader, BoxedWriter};

    let object = |id: u32, body: &str| super::support::obj(id, body);
    let bytes = write_pdf(&[
        object(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        object(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        object(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>"),
        (4, stream_object(4, "", b"BT /F1 10 Tf 10 100 Td (AB) Tj ET")),
        object(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /ToUnicode 6 0 R >>"),
        (6, stream_object(6, "/Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns 2000000000 >>", &[0x78, 0x9C, 3, 0, 0, 0, 0, 1])),
    ]);
    let mut state = crate::host::engine_state::EngineState::new();
    let cancel = crate::cancel::CancelCheck::none();
    let source = BoxedReader(Box::new(std::io::Cursor::new(bytes)));
    let opened = handle_request(&mut state, &request("open", None), None, vec![source], Vec::new(), &cancel);
    assert_eq!(opened.first(), Some(&1), "the file opens");
    let handle = *state.documents.keys().next().expect("a document") as i32;
    let sink = BoxedWriter::new(Vec::new());
    let answer = handle_request(&mut state, &request("extract", Some(handle)), None, Vec::new(), vec![sink], &cancel);
    let said = String::from_utf8_lossy(&answer);
    assert!(answer.first() != Some(&1) && said.contains("expands past"), "{said}");
}

/// Battery: the object it refuses takes a gigabyte. The memory probe's
/// object-stream bomb is the same refusal at the parse.
#[test]
fn a_packed_object_past_the_limit_is_the_resource_limit_and_never_a_null() {
    let doc = PdfDocument::from_bytes(packed_array()).expect("opens");
    let loaded = doc.load_object(ObjectRef::new(6, 0));
    assert!(matches!(loaded, Err(Error::ResourceLimit(_))), "{:?}", loaded.map(|o| o.type_name()));
}
