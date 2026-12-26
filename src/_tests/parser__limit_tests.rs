//! A limit met inside an object is never read around.
//!
//! This file is fork-only code (NOT upstream).

use super::*;
use crate::document::PdfDocument;
use crate::error::Error;
use crate::object::ObjectRef;

fn refusal(input: &[u8], limit: usize) -> Option<String> {
    let failure = parse_object_within(input, limit).err()?;
    let error = limit_of(&failure).unwrap_or_else(|| panic!("not a limit: {failure:?}"));
    assert!(matches!(error, Error::ResourceLimit(_)), "{error:?}");
    Some(error.to_string())
}

fn nested(open: &str, close: &str, levels: usize) -> Vec<u8> {
    [open.repeat(levels), "0".to_string(), close.repeat(levels)].concat().into_bytes()
}

/// However an object nests, it parses up to the limit and is refused past it,
/// whole: a dictionary does not come back without the entry that was too deep.
#[test]
fn an_object_nested_past_the_limit_is_refused_whole() {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            for (open, close) in [("[", "]"), ("<< /A ", " >>"), ("<< /B 1 /A [", "] /C 2 >>")] {
                let per = 1 + usize::from(open.ends_with('[') && open.len() > 1);
                let deepest = MAX_OBJECT_DEPTH / per;
                assert_eq!(refusal(&nested(open, close, deepest), usize::MAX), None, "{open}");
                for levels in [deepest + 1, 10_000, 1_000_000] {
                    let said = refusal(&nested(open, close, levels), usize::MAX);
                    assert!(said.is_some_and(|m| m.contains("256 levels")), "{levels} of {open}");
                }
            }
        })
        .expect("a thread with a small stack")
        .join()
        .expect("no overflow");
}

/// What one object takes is counted as its collections grow, over all of them
/// together, and stopped at the limit.
#[test]
fn an_object_that_expands_past_the_limit_is_refused() {
    let item = std::mem::size_of::<Object>();
    let flat = [b"[".to_vec(), b"0 ".repeat(10_000), b"]".to_vec()].concat();
    let many = [b"[".to_vec(), b"[0]".repeat(10_000), b"]".to_vec()].concat();
    let entries: String = (0..10_000).map(|i| format!("/K{i} 0 ")).collect();
    let entries = format!("<< {entries} >>").into_bytes();
    for (what, input, items) in [("flat", flat, 10_000), ("many", many, 50_000), ("dictionary", entries, 10_000)] {
        // Enough for what it holds, with room for the doubling of each.
        assert_eq!(refusal(&input, items * item * 6), None, "{what}");
        let said = refusal(&input, items * item / 2);
        assert!(said.is_some_and(|m| m.contains("expands past")), "{what}");
    }
}

/// A key written again and again, or a null entry, is not counted each time,
/// also when the dictionary is full: one of these sizes is, however it grows.
#[test]
fn entries_that_are_not_added_do_not_add_up() {
    for size in 1..30 {
        let keys: String = (0..size).map(|i| format!("/K{i} 1 ")).collect();
        for entry in ["/K0 0 ", "/A null "] {
            let input = format!("<< {keys} {} >>", entry.repeat(10_000)).into_bytes();
            let enough = 200 * std::mem::size_of::<(String, Object)>();
            assert_eq!(refusal(&input, enough), None, "{size} entries, then {entry}");
        }
    }
}

/// The count follows what the collections really reserve.
#[test]
fn what_is_counted_is_what_a_collection_reserves() {
    for len in [1usize, 4, 5, 100, 5000] {
        let input = [b"[".to_vec(), b"0 ".repeat(len), b"]".to_vec()].concat();
        let held = std::cell::Cell::new(0);
        let room = Room {
            held: &held,
            limit: usize::MAX,
        };
        let (_, object) = parse_object_at_depth(&input, 0, room).expect("parses");
        let Object::Array(items) = object else {
            panic!("not an array");
        };
        assert_eq!(held.get(), items.capacity() * std::mem::size_of::<Object>(), "{len} items");
    }
}

/// A load that meets a limit is that limit's error: not a null object, not an
/// earlier copy, and not an object with a part missing.
#[test]
fn a_load_that_meets_a_limit_is_an_error() {
    let deep = String::from_utf8(nested("[", "]", 300)).expect("ascii");
    for (what, body) in [
        ("an array", deep.clone()),
        ("an entry of a dictionary", format!("<< /Before 1 /Deep {deep} /After 2 >>")),
        ("an entry of a stream", format!("<< /Deep {deep} /Length 3 >>\nstream\nabc\nendstream")),
    ] {
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let mut table = String::from("xref\n0 5\n0000000000 65535 f \n");
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>",
            body.as_str(),
        ];
        // An earlier definition of the last object, which an update replaced.
        pdf.extend_from_slice(b"4 0 obj\n(earlier)\nendobj\n");
        for (i, object) in objects.iter().enumerate() {
            table += &format!("{:010} 00000 n \n", pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", i + 1).as_bytes());
        }
        let at = pdf.len();
        let end = format!("{table}trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{at}\n%%EOF\n");
        pdf.extend_from_slice(end.as_bytes());
        let doc = PdfDocument::from_bytes(pdf).expect("open");
        for _ in 0..2 {
            let loaded = doc.load_object(ObjectRef::new(4, 0));
            assert!(
                matches!(&loaded, Err(Error::ResourceLimit(m)) if m.contains("256 levels")),
                "{what}: {loaded:?}"
            );
        }
        assert_eq!(doc.page_count().expect("the rest reads"), 1, "{what}");
    }
}
