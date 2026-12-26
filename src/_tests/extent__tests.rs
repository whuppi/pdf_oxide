//! A stream loaded from a document is a window that reads itself.
//!
//! This file is fork-only code (NOT upstream).

use super::*;
use crate::crypto::{AesKeySize, Padding};
use crate::document::PdfDocument;
use crate::encryption::stream::from_io;
use crate::object::{Object, StreamBody};

/// A file of these objects, numbered from 1, each written exactly as given
/// between its `N 0 obj` and its `endobj`.
fn pdf(objects: &[Vec<u8>], trailer: &str) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj", i + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"endobj\n");
    }
    let (at, n) = (out.len(), objects.len() + 1);
    out.extend_from_slice(format!("xref\n0 {n}\n0000000000 65535 f \n").as_bytes());
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    let end = format!("trailer\n<< /Size {n} /Root 1 0 R {trailer} >>\nstartxref\n{at}\n%%EOF\n");
    out.extend_from_slice(end.as_bytes());
    out
}

fn with_stream(stream: &[u8]) -> Vec<u8> {
    pdf(
        &[
            b"\n<< /Type /Catalog /Pages 2 0 R >>\n".to_vec(),
            b"\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\n".to_vec(),
            b"\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>\n".to_vec(),
            stream.to_vec(),
            b"\n12\n".to_vec(),
        ],
        "",
    )
}

fn body_of(doc: &PdfDocument, id: u32) -> StreamBody {
    match doc.load_object(ObjectRef::new(id, 0)).expect("load") {
        Object::Stream { body, .. } => body,
        other => panic!("object {id} is not a stream: {other:?}"),
    }
}

/// Wherever the dictionary, the keyword and the data stand, and whether
/// `/Length` is right, wrong, indirect or missing, the window is the data's.
#[test]
fn a_window_is_the_streams_data_however_it_is_written() {
    // Holds the keywords of a stream's end as part of a longer word, and a
    // line break at each end.
    let data = b"\nab endob c\r";
    assert_eq!(data.len(), 12);
    let cases: [(&str, &[u8], &[u8]); 9] = [
        ("a direct length", b"\n<< /Length 12 >>\nstream\n\nab endob c\r\nendstream\n", data),
        ("an indirect length", b"\n<< /Length 5 0 R >>\nstream\r\n\nab endob c\r\nendstream\n", data),
        ("on the header's line", b" << /Length 12 >> stream\n\nab endob c\r\nendstream\n", data),
        ("no space after obj", b"<< /Length 12 >>\nstream\n\nab endob c\r\nendstream\n", data),
        ("no line end before endstream", b"\n<< /Length 12 >>\nstream\n\nab endob c\rendstream\n", data),
        ("a lone CR after the keyword", b"\n<< /Length 6 >>\nstream\rabcdef\nendstream\n", b"abcdef"),
        ("a length too short", b"\n<< /Length 3 >>\nstream\nabcdef\nendstream\n", b"abcdef"),
        ("a length past the file", b" << /Length 99999 >>\nstream\nabcdef\r\nendstream\n", b"abcdef"),
        ("no length", b"\n<< /A 1 >>\nstream\nabcdef\nendstream\n", b"abcdef"),
    ];
    for (what, stream, want) in cases {
        let doc = PdfDocument::from_bytes(with_stream(stream)).expect(what);
        let body = body_of(&doc, 4);
        assert!(matches!(body, StreamBody::Extent(_)), "{what}: the data was read into memory");
        assert_eq!(body.read_whole_raw().expect(what), want, "{what}");
        assert_eq!(body.len(), want.len() as u64, "{what}");
        assert_eq!(body.read_whole_stored().expect(what), want, "{what}");
    }
}

/// Streams are equal when what is stored is, in one document, between two and
/// beside data held in memory, as they were when an object held its data.
#[test]
fn streams_are_equal_by_what_is_stored() {
    let six = |data: &str| {
        let stream = format!("\n<< /Length 6 >>\nstream\n{data}\nendstream\n");
        PdfDocument::from_bytes(with_stream(stream.as_bytes())).expect("open")
    };
    let (one, same, other) = (six("abcdef"), six("abcdef"), six("abcdeg"));
    assert_eq!(body_of(&one, 4), body_of(&one, 4));
    assert_eq!(body_of(&one, 4), body_of(&same, 4));
    assert_ne!(body_of(&one, 4), body_of(&other, 4));
    let held = |data: &[u8]| StreamBody::from(data.to_vec());
    assert_eq!(body_of(&one, 4), held(b"abcdef"));
    assert_eq!(held(b"abcdef"), body_of(&one, 4));
    assert_ne!(body_of(&one, 4), held(b"abcdeg"));
    assert_ne!(body_of(&one, 4), held(b"abcde"));
}

/// The handler of a file with this identifier and an empty user password.
fn handler(algorithm: crate::encryption::Algorithm, file_id: &[u8], unlocked: bool) -> EncryptionHandler {
    let dict = crate::encryption::EncryptDictBuilder::new(algorithm)
        .user_password(if unlocked { b"" } else { b"secret" })
        .owner_password(b"owner")
        .build(file_id)
        .expect("an encryption dictionary");
    let mut handler =
        EncryptionHandler::new(&dict.to_object(), file_id.to_vec()).expect("a handler");
    assert_eq!(handler.authenticate(b"").expect("authenticate"), unlocked);
    handler
}

/// The same stored bytes are the same data only under the same key: under two
/// keys, or with a key beside none, they decipher to different things.
#[test]
fn equal_bytes_under_different_keys_are_different_streams() {
    use crate::encryption::Algorithm;
    let stored: Arc<Vec<u8>> = Arc::new((0..64).collect());
    let stream = |handler: Option<EncryptionHandler>, file: Option<&[u8]>, id: u32| {
        let source = StreamSource::new(
            ByteSource::memory(Arc::clone(&stored)),
            Arc::new(Mutex::new(handler)),
            file.map(<[u8]>::to_vec),
        );
        StreamBody::Extent(Extent::new(source, 0, 64, ObjectRef::new(id, 0), Crypt::Stream))
    };
    let (one, two): (&[u8], &[u8]) = (b"file number one.", b"file number two.");
    let plain = || stream(None, None, 4);
    let held = StreamBody::from(stored.to_vec());
    assert_eq!(plain(), plain());
    assert_eq!(plain(), stream(None, None, 9), "no key depends on the object");
    assert_eq!(plain(), held);

    for algorithm in [Algorithm::Rc4_128, Algorithm::Aes128] {
        for unlocked in [true, false] {
            let what = format!("{algorithm:?}, unlocked {unlocked}");
            let a = handler(algorithm, one, unlocked);
            let b = handler(algorithm, two, unlocked);
            let of = |h: &EncryptionHandler, file, id| stream(Some(h.clone()), Some(file), id);
            assert_eq!(of(&a, one, 4), of(&a, one, 4), "{what}: two revisions of one file");
            assert_ne!(of(&a, one, 4), of(&b, two, 4), "{what}: two files");
            assert_ne!(of(&a, one, 4), of(&a, one, 5), "{what}: the key of another object");
            assert_ne!(of(&a, one, 4), plain(), "{what}: beside a plain document");
            assert_ne!(of(&a, one, 4), held, "{what}: beside bytes in memory");
        }
    }

    // Encryption the crate cannot set up: the file's identifier is all there is.
    assert_eq!(stream(None, Some(one), 4), stream(None, Some(one), 4));
    assert_ne!(stream(None, Some(one), 4), stream(None, Some(two), 4));
    assert_ne!(stream(None, Some(one), 4), plain());
    assert_ne!(stream(None, Some(b""), 4), stream(None, Some(b""), 4));
}

/// A stream is a pointer's worth in an object, so arrays of objects weigh
/// what they did when a stream held its data.
#[test]
fn an_extent_does_not_make_an_object_larger() {
    assert_eq!(std::mem::size_of::<StreamBody>(), std::mem::size_of::<bytes::Bytes>());
    assert_eq!(std::mem::size_of::<Extent>(), std::mem::size_of::<usize>());
}

/// A window the document no longer holds is an error, not a short stream.
#[test]
fn a_document_that_ends_inside_a_window_is_an_error() {
    let source = StreamSource::new(
        ByteSource::memory(Arc::new(b"0123456789".to_vec())),
        Arc::new(Mutex::new(None)),
        None,
    );
    let extent = |start, len| {
        StreamBody::Extent(Extent::new(
            Arc::clone(&source),
            start,
            len,
            ObjectRef::new(1, 0),
            Crypt::Stream,
        ))
    };
    assert_eq!(extent(2, 5).read_whole_raw().expect("inside"), b"23456");
    assert_eq!(extent(10, 0).read_whole_raw().expect("empty"), b"");
    assert!(matches!(extent(6, 5).read_whole_raw(), Err(Error::Io(_))));
}

/// The bytes a cipher is given in pieces decipher as the whole does.
#[test]
fn data_deciphers_in_pieces_of_any_size() {
    struct Pieces<'a>(&'a [u8], usize);
    impl Read for Pieces<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf.len().min(self.1);
            self.0.read(&mut buf[..n])
        }
    }
    let key = vec![7u8; 16];
    let iv = [9u8; 16];
    for len in [0usize, 1, 15, 16, 17, 1000, 70_000] {
        let plain: Vec<u8> = (0..len).map(|b| (b as u8).wrapping_mul(7)).collect();
        let whole = crate::crypto::active()
            .symmetric()
            .aes_cbc_encrypt(AesKeySize::Aes128, &key, &iv, &plain, Padding::Pkcs7)
            .expect("enciphers");
        let stored = [iv.to_vec(), whole].concat();
        for piece in [1usize, 15, 16, 17, 4096, 65_535, 65_536] {
            let cipher = Cipher::Aes {
                size: AesKeySize::Aes128,
                key: key.clone(),
            };
            let mut got = Vec::new();
            cipher
                .decrypting(Pieces(&stored, piece))
                .expect("a cipher")
                .read_to_end(&mut got)
                .map_err(from_io)
                .expect("deciphers");
            assert_eq!(got, plain, "{len} bytes in pieces of {piece}");
        }
    }
}
