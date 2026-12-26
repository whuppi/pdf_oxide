//! A member of an object stream that a limit stops is that error when it is
//! loaded; the members beside it read.
//!
//! This file is fork-only code (NOT upstream).

use super::*;
use crate::document::PdfDocument;
use crate::object::ObjectRef;

/// A file whose objects 1 to 5 sit in object stream 6: the catalog, the
/// pages, a page, one nested past the limit, and `last`.
fn pdf(last: &str) -> Vec<u8> {
    let deep = "[".repeat(300) + &"]".repeat(300);
    let members = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>",
        &deep,
        last,
    ];
    let (mut table, mut body) = (String::new(), String::new());
    for (i, member) in members.iter().enumerate() {
        table += &format!("{} {} ", i + 1, body.len());
        body += member;
        body.push(' ');
    }
    let mut out = b"%PDF-1.5\n".to_vec();
    let stream_at = out.len();
    out.extend_from_slice(
        format!(
            "6 0 obj\n<< /Type /ObjStm /N 5 /First {} /Length {} >>\nstream\n{table}{body}\nendstream\nendobj\n",
            table.len(),
            table.len() + body.len()
        )
        .as_bytes(),
    );
    let xref_at = out.len();
    let mut rows: Vec<u8> = vec![0, 0, 0, 0, 0];
    for index in 0..5u8 {
        rows.extend_from_slice(&[2, 0, 0, 6, index]);
    }
    for at in [stream_at, xref_at] {
        let at = u32::try_from(at).expect("small").to_be_bytes();
        rows.extend_from_slice(&[1, at[1], at[2], at[3], 0]);
    }
    out.extend_from_slice(
        format!(
            "7 0 obj\n<< /Type /XRef /Size 8 /W [1 3 1] /Root 1 0 R /Length {} >>\nstream\n",
            rows.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(&rows);
    out.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{xref_at}\n%%EOF\n").as_bytes());
    out
}

/// Both ways a stream is read, whole and one member at a time from a large
/// one that is kept decoded.
#[test]
fn a_member_past_a_limit_is_an_error_and_the_rest_read() {
    let large = format!("({})", "x".repeat(2 * 1024 * 1024));
    for (what, last) in [("whole", "(last)"), ("one at a time", large.as_str())] {
        let doc = PdfDocument::from_bytes(pdf(last)).expect(what);
        assert_eq!(doc.page_count().expect(what), 1, "{what}");
        for _ in 0..2 {
            let loaded = doc.load_object(ObjectRef::new(4, 0));
            assert!(
                matches!(&loaded, Err(Error::ResourceLimit(m)) if m.contains("256 levels")),
                "{what}: {:?}",
                loaded.map(|o| o.type_name())
            );
            let beside = doc.load_object(ObjectRef::new(5, 0)).expect(what);
            assert_eq!(beside.as_string().map(<[u8]>::len), Some(last.len() - 2), "{what}");
        }
    }
}

/// A number the table names twice is the later of its objects that can be
/// read, and a limit on that one is not covered by the earlier.
#[test]
fn a_limit_on_the_later_of_two_members_is_the_answer() {
    let deep = "[".repeat(300) + &"]".repeat(300);
    for (first, second, reads) in [("(early)", deep.as_str(), false), (deep.as_str(), "(late)", true)] {
        let table = format!("9 0 9 {} ", first.len() + 1);
        let data = format!("{table}{first} {second}");
        let dict = [
            ("Type", Object::Name("ObjStm".to_string())),
            ("N", Object::Integer(2)),
            ("First", Object::Integer(table.len() as i64)),
        ];
        let dict = dict.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        let decoded = decode_object_stream(&Object::stream(dict, data.into_bytes()), None, 0, 0)
            .expect("a stream");
        let all = decoded.read_all();
        assert_eq!(all.objects.contains_key(&9), reads, "{first:.9}");
        assert_eq!(all.refused.contains_key(&9), !reads, "{first:.9}");
        assert_eq!(decoded.read_member(9).is_ok(), reads, "{first:.9}");
    }
}
