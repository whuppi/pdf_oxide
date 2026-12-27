//! What opening a file asks of it: the last `startxref` wherever it stands,
//! sizes and counts no file holds, and a cancel or a failing source at any
//! point.
//!
//! This file is fork-only code (NOT upstream).

use crate::cancel::{enter, CancelCheck};
use crate::document::PdfDocument;
use crate::error::Error;
use crate::object::{Object, ObjectRef};
use std::io::{Cursor, Read, Seek, SeekFrom};

const HEAD: &str = "%PDF-1.5\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n\
                    2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n\
                    3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>\nendobj\n";

fn cancelled<T>(result: &crate::error::Result<T>) -> bool {
    matches!(result, Err(Error::Io(e)) if e.to_string().contains("cancelled"))
}

/// The last keyword is found at every place around the edges of the steps the
/// search takes back from the end, and an earlier one never answers for it.
#[test]
fn the_last_startxref_is_found_behind_any_padding() {
    const MIB: usize = 1024 * 1024;
    let around = |edge: usize| edge.saturating_sub(24)..edge + 4;
    let far = [2048, 16 * 1024, 128 * 1024, MIB, 2 * MIB, 3 * MIB];
    for padding in far.into_iter().flat_map(around) {
        let mut file = b"startxref\n111\n%%EOF\n".to_vec();
        file.resize(4 * MIB, b' ');
        file.extend_from_slice(b"startxref\n222\n%%EOF\n");
        file.resize(file.len() + padding, 0);
        let found = crate::xref::find_xref_offset(&mut Cursor::new(file));
        assert_eq!(found.expect("found"), 222, "{padding} bytes of padding");
    }
    let none = vec![b'x'; 3 * MIB + 5];
    assert!(crate::xref::find_xref_offset(&mut Cursor::new(none)).is_err());
}

/// A length, a width or a count no file holds is an error or a rebuilt table,
/// never an overflow: the tests run with overflow checks on.
#[test]
fn hostile_sizes_of_a_cross_reference_stream_do_not_overflow() {
    for dict in [
        "/W [1 2 1] /Length 18446744073709551615",
        "/W [1 2 1] /Length 9223372036854775807",
        "/W [1 2 1] /Length 4000000000000",
        "/W [-1 1 0] /Length 20",
        "/W [1 9 1] /Length 20",
        "/W [1 2 1] /Index [0 4294967295] /Length 20",
        "/W [1 2 1] /Index [4294967295 4294967295] /Length 20",
    ] {
        let mut file = HEAD.as_bytes().to_vec();
        let at = file.len();
        file.extend_from_slice(format!("4 0 obj\n<< /Type /XRef /Size 5 /Root 1 0 R {dict} >>\nstream\n").as_bytes());
        file.extend_from_slice(&[0; 20]);
        file.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").as_bytes());
        let doc = PdfDocument::from_bytes(file).expect("the objects are found by a scan");
        assert_eq!(doc.page_count().expect(dict), 1, "{dict}");
    }
}

/// More object numbers than are read is a limit, and where the file holds no
/// object to rebuild a table from, the caller is told that limit.
#[test]
fn a_section_past_the_object_limit_is_a_limit() {
    for section in ["0 8388609", "8388607 2", "4294967295 1"] {
        let file = format!(
            "%PDF-1.7\nxref\n{section}\ntrailer\n<< /Size 1 /Root 1 0 R >>\nstartxref\n9\n%%EOF\n"
        );
        let refused = PdfDocument::from_bytes(file.into_bytes()).map(|_| ());
        assert!(
            matches!(&refused, Err(Error::ResourceLimit(m)) if m.contains("8388607")),
            "{section}: {refused:?}"
        );
    }
}

/// A file with no table, of 12,000 objects, whose object 8 an object stream
/// alone holds.
fn torn() -> Vec<u8> {
    let mut file = HEAD.as_bytes().to_vec();
    file.extend_from_slice(b"7 0 obj\n<< /Type /ObjStm /N 1 /First 4 /Length 18 >>\nstream\n8 0 << /V /Kept >>\nendstream\nendobj\n");
    for id in 20..12_020 {
        file.extend_from_slice(format!("{id} 0 obj\n<< /N {id} >>\nendobj\n").as_bytes());
    }
    file.extend_from_slice(b"trailer\n<< /Size 12020 /Root 1 0 R >>\n");
    file
}

fn kept(doc: &PdfDocument) -> crate::error::Result<bool> {
    let object = doc.load_object(ObjectRef::new(8, 0))?;
    Ok(object.as_dict().is_some_and(|d| d.get("V") == Some(&Object::Name("Kept".to_string()))))
}

/// A cancel at any poll of an open ends it cancelled: never as a damaged file,
/// and never with a document read from half a scan.
#[test]
fn an_open_cancelled_at_any_poll_ends_cancelled() {
    let file = torn();
    let whole = CancelCheck::tripping_at(usize::MAX);
    {
        let _job = enter(&whole);
        assert_eq!(PdfDocument::from_bytes(file.clone()).expect("opens").page_count().expect("counts"), 1);
    }
    assert!(whole.polls() >= 4, "only {} polls", whole.polls());
    let mut ended = 0;
    for n in 1..=whole.polls() {
        let _job = enter(&CancelCheck::tripping_at(n));
        let opened = PdfDocument::from_bytes(file.clone());
        match &opened {
            // The poll is one of the page count's.
            Ok(_) => assert!(n > 3, "poll {n} did not end the open"),
            Err(_) => {
                assert!(cancelled(&opened), "poll {n}: {:?}", opened.err());
                ended += 1;
            },
        }
    }
    assert!(ended >= 4, "{ended} polls ended the open");
}

/// A load that is cancelled while it searches the file says so, and the
/// document answers the next one in full.
#[test]
fn a_search_cancelled_at_any_poll_leaves_the_document_whole() {
    let file = torn();
    let mut ended = 0;
    for n in 1..200 {
        let doc = PdfDocument::from_bytes(file.clone()).expect("opens");
        let cut = {
            let _job = enter(&CancelCheck::tripping_at(n));
            kept(&doc)
        };
        if matches!(cut, Ok(true)) {
            assert!(ended >= 2, "only {ended} polls in the search");
            return;
        }
        assert!(cancelled(&cut), "poll {n}: {cut:?}");
        assert!(kept(&doc).expect("loads"), "poll {n}: the later load missed it");
        ended += 1;
    }
    panic!("the search never ends");
}

/// A source that fails while the table is read is that failure: the file is
/// not scanned over a reader that no longer answers.
#[test]
fn a_source_that_fails_is_not_a_damaged_table() {
    const ANSWERED: u64 = 16 * 1024;
    struct Failing {
        data: Cursor<Vec<u8>>,
        reads: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }
    impl Read for Failing {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            // The header reads; everything near the end does not.
            if self.data.position() >= ANSWERED {
                self.reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
            }
            let left = (ANSWERED - self.data.position()) as usize;
            let n = buf.len().min(left);
            self.data.read(&mut buf[..n])
        }
    }
    impl Seek for Failing {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            self.data.seek(to)
        }
    }
    let reads = std::sync::Arc::default();
    let source = Failing {
        data: Cursor::new(torn()),
        reads: std::sync::Arc::clone(&reads),
    };
    let opened = PdfDocument::from_external_reader(Box::new(source)).map(|_| ());
    assert!(
        matches!(&opened, Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::PermissionDenied),
        "{opened:?}"
    );
    assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed), 1, "asked again after it failed");
}
