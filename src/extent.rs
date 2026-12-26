//! A stream's data as a window onto the document it was loaded from.
//!
//! This file is fork-only code (NOT upstream).

use crate::byte_source::{ByteSource, SourceReader};
use crate::cache::MutexExt;
use crate::encryption::stream::{Cipher, Crypt};
use crate::encryption::EncryptionHandler;
use crate::error::{Error, Result};
use crate::object::ObjectRef;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};

/// What every stream of one document reads through: its bytes, and what
/// deciphers them.
pub(crate) struct StreamSource {
    /// Behind a lock because a document may move its bytes from its file into
    /// memory before the file is written over; its streams follow.
    bytes: Mutex<ByteSource>,
    /// The document's own handler, so a stream loaded before a password
    /// authenticates reads its plaintext after it.
    handler: Arc<Mutex<Option<EncryptionHandler>>>,
    /// The file's permanent identifier (§14.4) when its trailer says that it
    /// is encrypted; empty when it has none.
    encrypted_file: Option<Vec<u8>>,
}

impl StreamSource {
    pub(crate) fn new(
        bytes: ByteSource,
        handler: Arc<Mutex<Option<EncryptionHandler>>>,
        encrypted_file: Option<Vec<u8>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            bytes: Mutex::new(bytes),
            handler,
            encrypted_file,
        })
    }

    /// Read from `bytes` from now on: the same bytes, held elsewhere.
    #[cfg(all(not(unix), not(target_arch = "wasm32")))]
    pub(crate) fn move_to(&self, bytes: ByteSource) {
        *self.bytes.lock_or_recover() = bytes;
    }
}

/// A window onto a document's bytes that reads itself: where the stream's
/// data starts, how long it is, and which rule deciphers it. A clone shares
/// the window, so it costs a count, not the data.
///
/// How the data is deciphered is decided when a reader opens, from the
/// document's handler at that moment.
#[derive(Clone)]
pub struct Extent(Arc<Window>);

struct Window {
    source: Arc<StreamSource>,
    start: u64,
    len: u64,
    obj: ObjectRef,
    crypt: Crypt,
}

impl Extent {
    pub(crate) fn new(
        source: Arc<StreamSource>,
        start: u64,
        len: u64,
        obj: ObjectRef,
        crypt: Crypt,
    ) -> Self {
        Self(Arc::new(Window {
            source,
            start,
            len,
            obj,
            crypt,
        }))
    }

    /// The stored length, which for an enciphered stream is the length of the
    /// ciphertext.
    pub fn len(&self) -> u64 {
        self.0.len
    }

    /// Whether no data is stored.
    pub fn is_empty(&self) -> bool {
        self.0.len == 0
    }

    /// The same window, deciphered by another rule.
    pub(crate) fn under(&self, crypt: Crypt) -> Self {
        let w = &*self.0;
        Self::new(Arc::clone(&w.source), w.start, w.len, w.obj, crypt)
    }

    /// The stored bytes as they sit in the document, never deciphered.
    pub(crate) fn stored_reader(&self) -> Result<Box<dyn Read>> {
        let mut reader = self.0.source.bytes.lock_or_recover().reader();
        reader.seek(SeekFrom::Start(self.0.start))?;
        Ok(Box::new(Stored {
            reader,
            left: self.0.len,
        }))
    }

    /// The data once deciphered, with its filters still applied. The reader
    /// owns what it reads from.
    pub(crate) fn raw_reader(&self) -> Result<Box<dyn Read>> {
        let cipher = self.cipher()?;
        let stored = self.stored_reader()?;
        Ok(match cipher {
            Cipher::Identity => stored,
            cipher => Box::new(cipher.decrypting(stored)?),
        })
    }

    fn cipher(&self) -> Result<Cipher> {
        let w = &*self.0;
        match self.0.source.handler.lock_or_recover().as_ref() {
            Some(handler) => handler.cipher_for(&w.crypt, w.obj.id, u32::from(w.obj.gen)),
            None => match &w.crypt {
                Crypt::Named(name) if name != "Identity" => Err(Error::InvalidPdf(format!(
                    "stream {} {} names the crypt filter /{name} in an unencrypted document",
                    w.obj.id, w.obj.gen
                ))),
                _ => Ok(Cipher::Identity),
            },
        }
    }
}

/// What a stream's stored bytes are read under. Two streams of the same stored
/// bytes hold the same data only when this is the same.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ReadUnder {
    /// No key: the bytes are the data.
    Nothing,
    /// A key, by a digest of what makes it this one.
    Key([u8; 32]),
    /// A key that nothing in the document tells apart from another.
    Unknown,
}

impl ReadUnder {
    pub(crate) fn same(self, other: Self) -> bool {
        self != Self::Unknown && self == other
    }

    /// Each part counts with its length, so no two lists of parts run together.
    fn key(parts: &[&[u8]]) -> Self {
        use sha2::Digest;
        let mut hasher = sha2::Sha256::new();
        for part in parts {
            hasher.update((part.len() as u64).to_le_bytes());
            hasher.update(part);
        }
        Self::Key(hasher.finalize().into())
    }

    /// The key itself, for a tag that is written down.
    pub(crate) fn tag(self) -> Option<String> {
        match self {
            Self::Nothing => Some(String::new()),
            Self::Key(digest) => Some(digest.iter().map(|b| format!("{b:02x}")).collect()),
            Self::Unknown => None,
        }
    }
}

impl Extent {
    /// What the stored bytes are read under. While a document is locked its
    /// key is not known, but the file and the object it belongs to are: two
    /// revisions of one file read a stream under one key.
    pub(crate) fn read_under(&self) -> ReadUnder {
        let w = &*self.0;
        let handler = w.source.handler.lock_or_recover();
        let locked = |file: &[&[u8]]| {
            let object = format!("{} {} {:?}", w.obj.id, w.obj.gen, w.crypt);
            ReadUnder::key(&[&[b"locked", object.as_bytes()], file].concat())
        };
        match (handler.as_ref(), &w.source.encrypted_file) {
            _ if w.crypt == Crypt::Clear => ReadUnder::Nothing,
            (None, None) => ReadUnder::Nothing,
            // Encryption that this crate could not set up.
            (None, Some(id)) if id.is_empty() => ReadUnder::Unknown,
            (None, Some(id)) => locked(&[id]),
            (Some(handler), _) => {
                match handler.cipher_for(&w.crypt, w.obj.id, u32::from(w.obj.gen)) {
                    Ok(Cipher::Identity) => ReadUnder::Nothing,
                    Ok(Cipher::Aes { size, key }) => {
                        ReadUnder::key(&[format!("{size:?}").as_bytes(), &key])
                    },
                    Ok(Cipher::Rc4 { key }) => ReadUnder::key(&[b"RC4", &key]),
                    Err(_) => locked(&handler.key_material()),
                }
            },
        }
    }
}

/// Equal when the documents store the same bytes and read them under the same
/// key, or both under none: a revision's stream equals the same stream of the
/// revision before it, and the same ciphertext under two keys does not.
impl PartialEq for Extent {
    fn eq(&self, other: &Self) -> bool {
        let (a, b) = (&*self.0, &*other.0);
        if Arc::ptr_eq(&a.source, &b.source)
            && (a.start, a.len, a.obj) == (b.start, b.len, b.obj)
            && a.crypt == b.crypt
        {
            return true;
        }
        a.len == b.len
            && self.read_under().same(other.read_under())
            && match (self.stored_reader(), other.stored_reader()) {
                (Ok(a), Ok(b)) => same_bytes(a, b),
                _ => false,
            }
    }
}

/// Whether two readers yield the same bytes, compared a piece at a time. One
/// that fails equals nothing.
pub(crate) fn same_bytes(mut a: impl Read, mut b: impl Read) -> bool {
    const PIECE: u64 = 64 * 1024;
    let (mut one, mut other) = (Vec::new(), Vec::new());
    loop {
        one.clear();
        other.clear();
        let read = (&mut a).take(PIECE).read_to_end(&mut one).is_ok()
            && (&mut b).take(PIECE).read_to_end(&mut other).is_ok();
        if !read || one != other {
            return false;
        }
        if one.is_empty() {
            return true;
        }
    }
}

impl std::fmt::Debug for Extent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let w = &*self.0;
        write!(f, "Extent {{ obj: {} {}, start: {}, len: {} }}", w.obj.id, w.obj.gen, w.start, w.len)
    }
}

/// The bytes of one window. The document held all of them when the window was
/// made, so an end before the window's is an error, never a short stream.
struct Stored {
    reader: SourceReader,
    left: u64,
}

impl Read for Stored {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let want = usize::try_from(self.left).map_or(buf.len(), |left| left.min(buf.len()));
        if want == 0 {
            return Ok(0);
        }
        let n = self.reader.read(&mut buf[..want])?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("the document ended {} bytes before its stream did", self.left),
            ));
        }
        self.left -= n as u64;
        Ok(n)
    }
}

#[cfg(test)]
#[path = "_tests/extent__tests.rs"]
mod tests;
