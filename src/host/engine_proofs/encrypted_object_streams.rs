//! An object stream of an encrypted file is enciphered whole, and a few producers
//! leave it in the clear. The enciphered bytes were tried as they are stored
//! first: about one small file in 600,000 has bytes that pass for damaged Flate
//! data, what was recovered from them passed for the list of the stream, and its
//! objects, the catalog among them, were null with the right password.
//!
//! No Dart battery holds such files: which bytes a file gets is chance, and the
//! package writes no stream in the clear into an encrypted one.
#![cfg(feature = "legacy-crypto")]

use super::support::pdf_from_objects;
use crate::document::PdfDocument;
use crate::editor::{DocumentEditor, EncryptionAlgorithm, EncryptionConfig, SaveOptions};
use crate::encryption::stream::Cipher;
use crate::encryption::EncryptionHandler;
use crate::error::Error;
use crate::host::binary_codec::{kind_of, ErrorKind};
use crate::object::{Object, ObjectRef};
use crate::writer::ObjectSerializer;
use std::io::{Read, Write};

const ALGORITHMS: [EncryptionAlgorithm; 4] = [
    EncryptionAlgorithm::Rc4_40,
    EncryptionAlgorithm::Rc4_128,
    EncryptionAlgorithm::Aes128,
    EncryptionAlgorithm::Aes256,
];

/// Two files this package wrote, whose object stream begins, enciphered, like
/// Flate data: what is recovered is `+0+0+0` in one and ` 5 5 5` in the other.
const PASSES_FOR_DAMAGED: [&[u8]; 2] = [
    include_bytes!("fixtures/encrypted_objstm_reads_as_damaged_1.pdf"),
    include_bytes!("fixtures/encrypted_objstm_reads_as_damaged_2.pdf"),
];

fn unlocked(pdf: &[u8], password: &str) -> PdfDocument {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).expect("opens");
    assert!(doc.authenticate(password.as_bytes()).expect("asks"), "the password is right");
    doc
}

/// The two files read with their password, are saved without it, and are locked
/// before it. No Dart battery makes such a file: its bytes are chance.
#[test]
fn enciphered_bytes_that_pass_for_damaged_data_are_deciphered() {
    for pdf in PASSES_FOR_DAMAGED {
        let read = |doc: &PdfDocument| -> Vec<String> {
            let count = doc.page_count().expect("counts");
            (0..count).map(|page| doc.extract_text(page).expect("reads").trim().to_string()).collect()
        };
        assert_eq!(read(&unlocked(pdf, "test-password")), ["REMOVE ME", "HELLO-FROM-PAGE-ONE"]);
        let mut editor = DocumentEditor::from_document(unlocked(pdf, "test-password")).expect("edits");
        let plain = editor.save_to_bytes().expect("saves");
        assert_eq!(read(&PdfDocument::from_bytes(plain).expect("opens")), ["REMOVE ME", "HELLO-FROM-PAGE-ONE"]);
        // Before the password it stays an encrypted file, and nothing is remembered.
        let doc = PdfDocument::from_bytes(pdf.to_vec()).expect("opens");
        assert!(doc.page_count().is_err());
        assert!(doc.authenticate(b"test-password").expect("asks"));
        assert_eq!(doc.page_count().expect("counts"), 2);
    }
}

/// What the package writes itself, under every algorithm.
#[test]
fn every_algorithm_reads_its_object_streams() {
    for algorithm in ALGORITHMS {
        let config = EncryptionConfig::new("user", "owner").with_algorithm(algorithm);
        let pdf = DocumentEditor::from_bytes(base())
            .expect("edits")
            .save_to_bytes_with_options(SaveOptions { object_streams: true, ..SaveOptions::with_encryption(config) })
            .expect("saves");
        assert!(pdf.windows(6).any(|w| w == b"ObjStm"), "{algorithm:?}: no object stream to read");
        assert_eq!(unlocked(&pdf, "user").page_count().expect("counts"), 1, "{algorithm:?}");
    }
}

/// One page, and object 5, reached from the catalog.
fn base() -> Vec<u8> {
    pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R /Word 5 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>\nendobj\n".to_vec(),
        b"4 0 obj\n<< /Unused true >>\nendobj\n".to_vec(),
        b"5 0 obj\n<< /Is /Old >>\nendobj\n".to_vec(),
    ])
}

const STREAM: u32 = 50;

/// [`base`] encrypted, with an update that puts object 5 into object stream 50,
/// whose stored bytes `store` makes with the cipher of that stream and whose
/// dictionary has `entries`.
fn packed(algorithm: EncryptionAlgorithm, entries: &str, store: impl FnOnce(&Cipher) -> Vec<u8>) -> Vec<u8> {
    let config = EncryptionConfig::new("user", "owner").with_algorithm(algorithm);
    let mut pdf = DocumentEditor::from_bytes(base())
        .expect("edits")
        .save_to_bytes_with_options(SaveOptions { object_streams: false, ..SaveOptions::with_encryption(config) })
        .expect("saves");
    let doc = unlocked(&pdf, "user");
    let mut trailer = doc.trailer().as_dict().expect("a trailer").clone();
    let encrypt = match &trailer["Encrypt"] {
        Object::Reference(at) => doc.load_object(*at).expect("reads"),
        direct => direct.clone(),
    };
    let id = trailer["ID"].as_array().expect("an ID")[0].as_string().expect("a string").to_vec();
    let mut handler = EncryptionHandler::new(&encrypt, id).expect("a handler");
    assert!(handler.authenticate(b"user").expect("asks"));
    let data = store(&handler.cipher_for(STREAM, 0).expect("a cipher"));

    let prev = crate::xref::find_xref_offset(&mut std::io::Cursor::new(&pdf)).expect("a table");
    let stream_at = pdf.len();
    pdf.extend_from_slice(format!("{STREAM} 0 obj\n<< /Type /ObjStm {entries} /Length {} >>\nstream\n", data.len()).as_bytes());
    pdf.extend_from_slice(&data);
    pdf.extend_from_slice(b"\nendstream\nendobj\n");
    let table_at = pdf.len();
    // Object 5 in the stream, the stream, and this table itself.
    let mut rows = Vec::new();
    for (kind, field, last) in [(2u8, STREAM, 0u8), (1, stream_at as u32, 0), (1, table_at as u32, 0)] {
        rows.push(kind);
        rows.extend_from_slice(&field.to_be_bytes());
        rows.push(last);
    }
    trailer.retain(|key, _| ["Root", "Encrypt", "ID"].contains(&key.as_str()));
    let int = |n: usize| Object::Integer(n as i64);
    let list = |of: &[usize]| Object::Array(of.iter().map(|&n| int(n)).collect());
    trailer.extend([
        ("Type".to_string(), Object::Name("XRef".to_string())),
        ("Prev".to_string(), int(prev as usize)),
        ("Size".to_string(), int(STREAM as usize + 2)),
        ("Index".to_string(), list(&[5, 1, STREAM as usize, 2])),
        ("W".to_string(), list(&[1, 4, 1])),
        ("Length".to_string(), int(rows.len())),
    ]);
    pdf.extend_from_slice(format!("{} 0 obj\n", STREAM + 1).as_bytes());
    pdf.extend_from_slice(&ObjectSerializer::compact().serialize(&Object::Dictionary(trailer)));
    pdf.extend_from_slice(b"\nstream\n");
    pdf.extend_from_slice(&rows);
    pdf.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{table_at}\n%%EOF\n").as_bytes());
    pdf
}

fn enciphered(cipher: &Cipher, plain: &[u8]) -> Vec<u8> {
    let mut out = cipher.encrypting(Vec::new(), [7; 16]).expect("starts");
    out.write_all(plain).expect("enciphers");
    out.finish().expect("ends")
}

fn deciphered(cipher: &Cipher, stored: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    // A pad that is none ends the read; what came before it is there.
    let _ = cipher.decrypting(stored).expect("starts").read_to_end(&mut out);
    out
}

fn deflated(data: &[u8]) -> Vec<u8> {
    let mut out = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    out.write_all(data).expect("deflates");
    out.finish().expect("ends")
}

const LIST: &[u8] = b"5 0 << /Is /New >>";
const FLATE: &str = "/N 1 /First 4 /Filter /FlateDecode";

/// What object 5 says it is.
fn word(pdf: &[u8]) -> crate::error::Result<Option<String>> {
    let object = unlocked(pdf, "user").load_object(ObjectRef::new(5, 0))?;
    Ok(object.as_dict().map(|d| d["Is"].as_name().expect("a name").to_string()))
}

/// Enciphered, or in the clear where the deciphered bytes read as nothing: the
/// reading that holds is taken. The stream in the clear reads without the
/// password too.
#[test]
fn the_reading_that_holds_is_taken() {
    for algorithm in ALGORITHMS {
        let new = Some("New".to_string());
        assert_eq!(word(&packed(algorithm, FLATE, |c| enciphered(c, &deflated(LIST)))).expect("reads"), new, "{algorithm:?}, enciphered");
        let clear = packed(algorithm, FLATE, |_| deflated(LIST));
        assert_eq!(word(&clear).expect("reads"), new, "{algorithm:?}, in the clear");
        let locked = PdfDocument::from_bytes(clear).expect("opens");
        assert!(locked.load_object(ObjectRef::new(5, 0)).expect("reads").as_dict().is_some(), "{algorithm:?}, locked");
    }
}

/// The reverse accident: a stream in the clear whose deciphered bytes make a
/// whole list. It does not name the object asked for, so the other reading is
/// taken.
#[test]
fn a_list_without_the_object_gives_way_to_the_one_that_names_it() {
    let mut tried = 0usize;
    let pdf = packed(EncryptionAlgorithm::Aes128, "/N 1 /First 4", |cipher| {
        for n in 0..2_000_000u32 {
            // The number stands in the second block, which the first one deciphers.
            let stored = format!("5 0 << /Is /New /Try {n:010} /And (what follows, which fills a block or two more) >>").into_bytes();
            let other = deciphered(cipher, &stored);
            tried += 1;
            // Object `d` at offset `d`: a list of one, whatever comes after it.
            if other.len() > 14 && other[0].is_ascii_digit() && other[0] != b'5' && other[1].is_ascii_whitespace() && other[2].is_ascii_digit() && !other[3].is_ascii_digit() {
                return stored;
            }
        }
        panic!("none of {tried} streams makes a list");
    });
    assert_eq!(word(&pdf).expect("reads"), Some("New".to_string()));
}

/// Damage is recovered from once neither reading holds as it stands, in the
/// deciphered bytes first.
#[test]
fn a_damaged_stream_is_still_recovered() {
    let long = [LIST, &b" ".repeat(3000), &(0..3000u32).flat_map(|n| (n * 7919).to_string().into_bytes()).collect::<Vec<_>>()].concat();
    // Flate data without its two bytes of header is damage to a strict reading.
    let headless = |data: &[u8]| deflated(data)[2..].to_vec();
    for algorithm in ALGORITHMS {
        let new = Some("New".to_string());
        assert_eq!(word(&packed(algorithm, FLATE, |c| enciphered(c, &headless(&long)))).expect("reads"), new, "{algorithm:?}, enciphered");
        assert_eq!(word(&packed(algorithm, FLATE, |_| headless(&long))).expect("reads"), new, "{algorithm:?}, in the clear");
        // Cut off after the object: its list is whole.
        let cut = |data: &[u8]| { let all = deflated(data); all[..all.len() / 2].to_vec() };
        assert_eq!(word(&packed(algorithm, FLATE, |c| enciphered(c, &cut(&long)))).expect("reads"), new, "{algorithm:?}, cut off");
    }
}

/// A source that fails while a reading is tried is that failure, at whichever
/// read it fails: it says nothing about the reading, and the next load finds the
/// object.
#[test]
fn a_source_that_fails_is_no_wrong_reading() {
    use std::io::{Cursor, Seek, SeekFrom};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    /// Fails once, at the read that finds the count at one.
    struct Failing(Cursor<Vec<u8>>, Arc<AtomicUsize>);
    impl Read for Failing {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let left = self.1.load(Ordering::Relaxed);
            self.1.store(left.saturating_sub(1), Ordering::Relaxed);
            if left == 1 {
                return Err(std::io::Error::other("the source is away"));
            }
            self.0.read(buf)
        }
    }
    impl Seek for Failing {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            self.0.seek(to)
        }
    }
    // The object stands far into the data, so the list is judged over many reads.
    const FAR: usize = 400_000;
    let noise: Vec<u8> = (0..FAR as u32 / 4).flat_map(|n| n.wrapping_mul(2_654_435_761).rotate_left(n % 31).to_be_bytes()).collect();
    let data = [format!("5 {FAR} ").as_bytes(), &noise, b"<< /Is /New >>"].concat();
    let entries = format!("/N 1 /First {} /Filter /FlateDecode", data.len() - FAR - 14);
    let pdf = packed(EncryptionAlgorithm::Aes128, &entries, |c| enciphered(c, &deflated(&data)));
    let mut failures = 0;
    for at in 1.. {
        let left = Arc::new(AtomicUsize::new(0));
        let doc = PdfDocument::from_external_reader(Box::new(Failing(Cursor::new(pdf.clone()), Arc::clone(&left)))).expect("opens");
        assert!(doc.authenticate(b"user").expect("asks"));
        left.store(at, Ordering::Relaxed);
        let loaded = doc.load_object(ObjectRef::new(5, 0));
        if left.load(Ordering::Relaxed) > 0 {
            assert!(loaded.expect("reads").as_dict().is_some());
            break;
        }
        // A read of the object itself, once its stream is known, is null today.
        if let Err(error) = loaded {
            assert!(error.to_string().contains("the source is away"), "read {at}: {error}");
            failures += 1;
        }
        left.store(0, Ordering::Relaxed);
    }
    assert!(failures > 3, "{failures} reads failed: the list was judged without the source");
}

/// Where neither reading holds the object is an error, and a save refuses: it was
/// null, and a save wrote the file without it. A list that is whole and does not
/// name the object leaves it null, as in a file that is not encrypted.
#[test]
fn an_object_neither_reading_holds_is_an_error_and_no_null() {
    let noise: Vec<u8> = (0..160u32).map(|n| (n.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    for algorithm in ALGORITHMS {
        let broken = packed(algorithm, FLATE, |_| noise.clone());
        let error = word(&broken).expect_err("does not read");
        assert_eq!(kind_of(&error), ErrorKind::Corrupted, "{algorithm:?}: what the caller is told");
        let error = error.to_string();
        assert!(error.contains("object 5 is in the file") && error.contains("does not read"), "{algorithm:?}: {error}");
        let doc = unlocked(&broken, "user");
        assert_eq!(doc.page_count().expect("counts"), 1, "{algorithm:?}: the page beside it");
        let saved = DocumentEditor::from_document(doc).expect("edits").save_to_bytes();
        let refused = saved.expect_err("saved without the object");
        assert_eq!(kind_of(&refused), ErrorKind::Corrupted, "{algorithm:?}: {refused}");

        let other = packed(algorithm, FLATE, |c| enciphered(c, &deflated(b"6 0 << /Is /Other >>")));
        assert_eq!(word(&other).expect("reads"), None, "{algorithm:?}: a list that names another object");
    }
}

/// A list counts only when it is whole: `/N` pairs, and a first object inside the
/// data.
#[test]
fn a_list_that_is_not_whole_is_no_reading() {
    for (what, entries, data) in [
        ("a pair short", "/N 2 /First 4 /Filter /FlateDecode", LIST),
        ("past the end", "/N 1 /First 5 /Filter /FlateDecode", &b"5 90 << /Is /New >>"[..]),
        ("no data after the list", "/N 1 /First 4 /Filter /FlateDecode", &b"5 0 "[..]),
    ] {
        let pdf = packed(EncryptionAlgorithm::Aes128, entries, |c| enciphered(c, &deflated(data)));
        assert!(matches!(word(&pdf), Err(Error::ParseError { .. })), "{what}");
    }
}
