//! Where a document's bytes come from: a buffer in memory, or a file read
//! by offset.
//!
//! ISO 32000-1:2008 §7.5.5 has a reader find the cross-reference section
//! from the end of the file and every object by its byte offset (§7.5.4,
//! §7.5.6; Annex F describes the same random access by offset), so nothing
//! in the format asks for the whole file in memory. A document opened from
//! a path reads the bytes it needs, when it needs them, through a small
//! block cache of fixed size; one given bytes reads from them in place.
//!
//! The file is not memory-mapped. A map makes the file's bytes look like
//! memory the process owns, and a file another process truncates turns the
//! next read of a vanished page into `SIGBUS` — a crash, not an error.
//! Positional reads see the same truncation as a short read, which is
//! reported.
//!
//! A file that changes after it was opened is not read as if it had not:
//! its length and modification time are recorded at open, and a read that
//! finds either different, or comes up short, is an error — "the file
//! changed or was truncated since it was opened" — never zero-filled or
//! partial bytes. Once seen, the change sticks: every later read fails too,
//! cached blocks included. The check is as good as those two values: a
//! rewrite that keeps the length and restores the modification time (or
//! lands within the file system's time granularity) is not seen, which is
//! why the file must not be changed while a document has it open. Replacing
//! the file — a new file renamed over the path, as this crate's own saves
//! do — leaves an open document reading the file it opened.

// ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
use crate::cache::MutexExt;
// ── end pdf_manipulator patch ──
use std::io::{self, BufRead, Read, Seek, SeekFrom};
use std::sync::Arc;
// ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
use std::sync::Mutex;
// ── end pdf_manipulator patch ──

/// The bytes one cached block holds.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const BLOCK_SIZE: usize = 64 * 1024;

/// The blocks the cache keeps: 4 MiB, whatever the file's size.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const CACHE_BLOCKS: usize = 64;

/// A document's bytes: a shared buffer, or a file read by offset. Either
/// may be a prefix of what it reads from — the revision a signature
/// covers, read without copying it (§12.8.1).
#[derive(Clone)]
pub(crate) enum ByteSource {
    /// Bytes held in memory; the first `len` of them are the document.
    Memory { bytes: Arc<Vec<u8>>, len: usize },
    /// A file; its first `len` bytes are the document.
    #[cfg(not(target_arch = "wasm32"))]
    File { file: Arc<FileSource>, len: u64 },
    // ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
    /// A caller's reader; its first `len` bytes are the document.
    External { reader: Arc<ExternalSource>, len: u64 },
    // ── end pdf_manipulator patch ──
}

impl ByteSource {
    /// A source over `bytes`, all of them.
    pub(crate) fn memory(bytes: Arc<Vec<u8>>) -> Self {
        let len = bytes.len();
        Self::Memory { bytes, len }
    }

    /// A source over the file at `path`, as it is now. What is not a regular
    /// file — a pipe, a terminal, a character device — has no offsets to
    /// read by, and is read into memory as it streams.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn open_file(path: &std::path::Path) -> io::Result<Self> {
        let mut handle = std::fs::File::open(path)?;
        let meta = handle.metadata()?;
        if !meta.is_file() {
            let mut bytes = Vec::new();
            handle.read_to_end(&mut bytes)?;
            return Ok(Self::memory(Arc::new(bytes)));
        }
        let file = Arc::new(FileSource::new(handle, &meta, path));
        let len = file.len;
        Ok(Self::File { file, len })
    }

    // ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
    /// A source over a caller's reader, all of it. The bytes are asked for as
    /// the document needs them and never held here: the reader keeps what it
    /// wants to keep.
    pub(crate) fn external(mut reader: Box<dyn ReadSeek>) -> io::Result<Self> {
        let len = reader.seek(SeekFrom::End(0))?;
        let reader = Arc::new(ExternalSource {
            reader: Mutex::new(io::BufReader::with_capacity(EXTERNAL_BUFFER, reader)),
        });
        Ok(Self::External { reader, len })
    }
    // ── end pdf_manipulator patch ──

    /// The document's length in bytes.
    pub(crate) fn len(&self) -> u64 {
        match self {
            Self::Memory { len, .. } => *len as u64,
            // ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
            Self::External { len, .. } => *len,
            // ── end pdf_manipulator patch ──
            #[cfg(not(target_arch = "wasm32"))]
            Self::File { len, .. } => *len,
        }
    }

    /// Whether the bytes are read from a file.
    #[cfg(test)]
    pub(crate) fn is_file(&self) -> bool {
        match self {
            Self::Memory { .. } => false,
            // ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
            Self::External { .. } => false,
            // ── end pdf_manipulator patch ──
            #[cfg(not(target_arch = "wasm32"))]
            Self::File { .. } => true,
        }
    }

    /// The first `len` bytes of this source (all of them when `len` is not
    /// shorter), sharing what it reads from.
    #[cfg_attr(not(feature = "signatures"), allow(dead_code))]
    pub(crate) fn prefix(&self, len: u64) -> Self {
        match self {
            Self::Memory { bytes, len: own } => Self::Memory {
                bytes: Arc::clone(bytes),
                len: usize::try_from(len).map_or(*own, |l| l.min(*own)),
            },
            // ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
            Self::External { reader, len: own } => Self::External {
                reader: Arc::clone(reader),
                len: len.min(*own),
            },
            // ── end pdf_manipulator patch ──
            #[cfg(not(target_arch = "wasm32"))]
            Self::File { file, len: own } => Self::File {
                file: Arc::clone(file),
                len: len.min(*own),
            },
        }
    }

    /// A reader of the document's bytes, from its first byte.
    pub(crate) fn reader(&self) -> SourceReader {
        match self {
            Self::Memory { bytes, len } => SourceReader::Memory(io::Cursor::new(SharedBytes {
                bytes: Arc::clone(bytes),
                len: *len,
            })),
            // ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
            Self::External { reader, len } => {
                SourceReader::External(ExternalCursor::new(Arc::clone(reader), *len))
            },
            // ── end pdf_manipulator patch ──
            #[cfg(not(target_arch = "wasm32"))]
            Self::File { file, len } => SourceReader::File(FileCursor::new(Arc::clone(file), *len)),
        }
    }

    /// Fill `buf` with the bytes at `offset`: all of them, or an error. A
    /// range past the document's end is an `UnexpectedEof` error.
    pub(crate) fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let within = offset
            .checked_add(buf.len() as u64)
            .is_some_and(|end| end <= self.len());
        if !within {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "bytes {offset}..+{} lie past the document's {} bytes",
                    buf.len(),
                    self.len()
                ),
            ));
        }
        match self {
            Self::Memory { bytes, .. } => {
                // `offset + buf.len()` is within `len`, which is a `usize`.
                let at = offset as usize;
                buf.copy_from_slice(&bytes[at..at + buf.len()]);
                Ok(())
            },
            // ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
            Self::External { reader, .. } => reader.read_exact_at(offset, buf),
            // ── end pdf_manipulator patch ──
            #[cfg(not(target_arch = "wasm32"))]
            Self::File { file, .. } => file.read_exact_at(offset, buf),
        }
    }

    /// Up to `max` bytes from `offset`, fewer where the document ends first.
    #[cfg_attr(not(feature = "signatures"), allow(dead_code))]
    pub(crate) fn read_up_to(&self, offset: u64, max: usize) -> io::Result<Vec<u8>> {
        let available = self.len().saturating_sub(offset);
        let n = usize::try_from(available).map_or(max, |a| a.min(max));
        let mut buf = vec![0u8; n];
        self.read_exact_at(offset, &mut buf)?;
        Ok(buf)
    }

    /// The document's bytes, contiguous. A buffer that already holds exactly
    /// them is shared; a file is read whole, after checking it is unchanged.
    pub(crate) fn to_shared_bytes(&self) -> io::Result<Arc<Vec<u8>>> {
        match self {
            Self::Memory { bytes, len } if *len == bytes.len() => Ok(Arc::clone(bytes)),
            Self::Memory { bytes, len } => Ok(Arc::new(bytes[..*len].to_vec())),
            // ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
            Self::External { reader, len } => {
                let too_large = || io::Error::from(io::ErrorKind::OutOfMemory);
                let n = usize::try_from(*len).map_err(|_| too_large())?;
                let mut buf = Vec::new();
                buf.try_reserve_exact(n).map_err(|_| too_large())?;
                buf.resize(n, 0);
                reader.read_exact_at(0, &mut buf)?;
                Ok(Arc::new(buf))
            },
            // ── end pdf_manipulator patch ──
            #[cfg(not(target_arch = "wasm32"))]
            Self::File { file, len } => {
                file.check_unchanged()?;
                let n = usize::try_from(*len).map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::OutOfMemory,
                        format!("a {len}-byte file does not fit in this address space"),
                    )
                })?;
                let mut buf = Vec::new();
                buf.try_reserve_exact(n).map_err(|e| {
                    io::Error::new(
                        io::ErrorKind::OutOfMemory,
                        format!("cannot hold the {len}-byte file in memory: {e}"),
                    )
                })?;
                buf.resize(n, 0);
                file.read_exact_at(0, &mut buf)?;
                Ok(Arc::new(buf))
            },
        }
    }

    /// An error once a read has found the file changed (no new check of the
    /// file: see [`Self::check_unchanged`]); never for bytes in memory.
    pub(crate) fn ensure_not_found_changed(&self) -> io::Result<()> {
        match self {
            Self::Memory { .. } => Ok(()),
            // ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
            Self::External { .. } => Ok(()),
            // ── end pdf_manipulator patch ──
            #[cfg(not(target_arch = "wasm32"))]
            Self::File { file, .. } => file.ensure_not_found_changed(),
        }
    }

    /// An error when the file has changed since it was opened; nothing to
    /// check for bytes in memory.
    pub(crate) fn check_unchanged(&self) -> io::Result<()> {
        match self {
            Self::Memory { .. } => Ok(()),
            // ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
            Self::External { .. } => Ok(()),
            // ── end pdf_manipulator patch ──
            #[cfg(not(target_arch = "wasm32"))]
            Self::File { file, .. } => file.check_unchanged(),
        }
    }

    /// Call `visit` with the document's bytes in order, a window at a time,
    /// for a scan that looks for patterns starting anywhere in them.
    ///
    /// Each call is `visit(base, window, from, to)`: `window` is the bytes
    /// from offset `base`, and the patterns to look for are those starting
    /// at an index in `from..to`. The window holds the byte before `from`
    /// (when there is one), for a pattern that must follow a line break,
    /// and `overlap` bytes after `to` (fewer at the end), so a pattern of
    /// up to `overlap` bytes that starts before `to` is wholly in it. The
    /// `from..to` ranges of successive calls tile the document. Bytes in
    /// memory are one window, not copied. Stops early when `visit` returns
    /// `false`.
    pub(crate) fn scan_windows(
        &self,
        step: usize,
        overlap: usize,
        mut visit: impl FnMut(u64, &[u8], usize, usize) -> bool,
    ) -> io::Result<()> {
        match self {
            Self::Memory { bytes, len } => {
                // One window: in memory there is nothing to bound.
                let _ = (step, overlap);
                visit(0, &bytes[..*len], 0, *len);
                Ok(())
            },
            // ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
            _ => {
                // A reader's window is the most it holds beside the caller's own.
                let step = match self {
                    Self::External { .. } => step.min(EXTERNAL_WINDOW),
                    _ => step,
                };
            // ── end pdf_manipulator patch ──
                let len = self.len();
                let mut at = 0u64;
                let mut buf = Vec::new();
                while at < len {
                    let base = at.saturating_sub(1);
                    let from = (at - base) as usize;
                    let want = (from + step + overlap) as u64;
                    let n =
                        usize::try_from((len - base).min(want)).unwrap_or(from + step + overlap);
                    buf.resize(n, 0);
                    self.read_exact_at(base, &mut buf)?;
                    let to = (from + step).min(n);
                    if !visit(base, &buf, from, to) {
                        break;
                    }
                    at += step as u64;
                }
                Ok(())
            },
        }
    }

    /// Whether `needle` occurs in the document.
    #[cfg_attr(
        any(not(feature = "signatures"), target_arch = "wasm32"),
        allow(dead_code)
    )]
    pub(crate) fn contains(&self, needle: &[u8]) -> io::Result<bool> {
        if needle.is_empty() {
            return Ok(true);
        }
        let mut found = false;
        self.scan_windows(1 << 20, needle.len() - 1, |_, window, from, to| {
            found = window[from..]
                .windows(needle.len())
                .take(to - from)
                .any(|w| w == needle);
            !found
        })?;
        Ok(found)
    }

    /// Whether this source reads the file at `path` (the same file, not a
    /// file of the same bytes).
    #[cfg(all(not(unix), not(target_arch = "wasm32")))]
    pub(crate) fn reads_file(&self, path: &std::path::Path) -> bool {
        match self {
            Self::Memory { .. } => false,
            // ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
            Self::External { .. } => false,
            // ── end pdf_manipulator patch ──
            Self::File { file, .. } => file.is_file_at(path),
        }
    }
}

/// A shared buffer, of which the first `len` bytes are served.
#[derive(Clone)]
pub(crate) struct SharedBytes {
    bytes: Arc<Vec<u8>>,
    len: usize,
}

impl AsRef<[u8]> for SharedBytes {
    fn as_ref(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

/// A reader of a [`ByteSource`]: `Read`, `Seek` and `BufRead` over the
/// document's bytes.
///
/// `fill_buf` serves bytes in place without copying them: from the buffer
/// for bytes in memory, from a cached block for a file. It returns some of
/// what follows the position, never necessarily all of it — a block's
/// worth for a file — and an empty slice only at the document's end; a
/// caller that needs more consumes and fills again, as `BufRead` intends.
pub(crate) enum SourceReader {
    Memory(io::Cursor<SharedBytes>),
    #[cfg(not(target_arch = "wasm32"))]
    File(FileCursor),
    // ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
    External(ExternalCursor),
    // ── end pdf_manipulator patch ──
}

impl Read for SourceReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Memory(r) => r.read(buf),
            #[cfg(not(target_arch = "wasm32"))]
            Self::File(r) => r.read(buf),
            // ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
            Self::External(r) => r.read(buf),
            // ── end pdf_manipulator patch ──
        }
    }
}

impl Seek for SourceReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match self {
            Self::Memory(r) => r.seek(pos),
            #[cfg(not(target_arch = "wasm32"))]
            Self::File(r) => r.seek(pos),
            // ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
            Self::External(r) => r.seek(pos),
            // ── end pdf_manipulator patch ──
        }
    }
}

impl BufRead for SourceReader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        match self {
            Self::Memory(r) => r.fill_buf(),
            #[cfg(not(target_arch = "wasm32"))]
            Self::File(r) => r.fill_buf(),
            // ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
            Self::External(r) => r.fill_buf(),
            // ── end pdf_manipulator patch ──
        }
    }

    fn consume(&mut self, amt: usize) {
        match self {
            Self::Memory(r) => r.consume(amt),
            #[cfg(not(target_arch = "wasm32"))]
            Self::File(r) => r.consume(amt),
            // ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
            Self::External(r) => r.consume(amt),
            // ── end pdf_manipulator patch ──
        }
    }
}

// ── pdf_manipulator patch: a document's bytes can be a caller's reader, asked for piece by piece ──
/// `Read + Seek + Send`, which a trait object can only name through one trait.
pub(crate) trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

/// What a position in a caller's reader buffers, and what the reader's own
/// small reads share: `BufReader`'s size.
const EXTERNAL_BUFFER: usize = 8 * 1024;

/// The step of a scan over a caller's reader (see
/// [`ByteSource::scan_windows`]).
const EXTERNAL_WINDOW: usize = 64 * 1024;

/// A caller's reader, shared by every position in the document.
///
/// One read is one seek and one read under one lock, so two threads never
/// read each other's position. A seek inside the bytes buffered keeps them:
/// objects read one after another cost one read of the reader, not one each.
pub(crate) struct ExternalSource {
    reader: Mutex<io::BufReader<Box<dyn ReadSeek>>>,
}

impl ExternalSource {
    /// Fill `buf` from `offset`, or fail with the reader's own error.
    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut reader = self.reader.lock_or_recover();
        let here = reader.stream_position()?;
        match i64::try_from(i128::from(offset) - i128::from(here)) {
            Ok(by) => reader.seek_relative(by)?,
            Err(_) => {
                reader.seek(SeekFrom::Start(offset))?;
            },
        }
        reader.read_exact(buf)
    }
}

/// A position in an [`ExternalSource`].
pub(crate) struct ExternalCursor {
    source: Arc<ExternalSource>,
    /// The document's length: a prefix of what the reader holds, or all of it.
    len: u64,
    pos: u64,
    /// The bytes last buffered, and where they start.
    held: Vec<u8>,
    held_at: u64,
}

impl ExternalCursor {
    fn new(source: Arc<ExternalSource>, len: u64) -> Self {
        Self { source, len, pos: 0, held: Vec::new(), held_at: 0 }
    }

    fn holds_pos(&self) -> bool {
        self.pos >= self.held_at && self.pos < self.held_at + self.held.len() as u64
    }
}

impl Read for ExternalCursor {
    /// Fills `buf` as far as the document goes: a short count means its end.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut filled = 0;
        while filled < buf.len() && self.pos < self.len {
            let want = buf.len() - filled;
            if want >= EXTERNAL_BUFFER && !self.holds_pos() {
                let n = usize::try_from(self.len - self.pos).map_or(want, |left| left.min(want));
                self.source.read_exact_at(self.pos, &mut buf[filled..filled + n])?;
                self.pos += n as u64;
                filled += n;
                continue;
            }
            let available = self.fill_buf()?;
            let n = available.len().min(want);
            buf[filled..filled + n].copy_from_slice(&available[..n]);
            self.consume(n);
            filled += n;
        }
        Ok(filled)
    }
}

impl Seek for ExternalCursor {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = target.ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "seek before the start of the document")
        })?;
        Ok(self.pos)
    }
}

impl BufRead for ExternalCursor {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.pos >= self.len {
            return Ok(&[]);
        }
        if !self.holds_pos() {
            let left = self.len - self.pos;
            let n = usize::try_from(left).map_or(EXTERNAL_BUFFER, |left| left.min(EXTERNAL_BUFFER));
            let mut held = std::mem::take(&mut self.held);
            held.resize(n, 0);
            // A read that fails leaves nothing held.
            self.source.read_exact_at(self.pos, &mut held)?;
            self.held = held;
            self.held_at = self.pos;
        }
        Ok(&self.held[(self.pos - self.held_at) as usize..])
    }

    fn consume(&mut self, amt: usize) {
        self.pos = self.pos.saturating_add(amt as u64);
    }
}
// ── end pdf_manipulator patch ──

/// The error for a file that is no longer the one opened.
#[cfg(not(target_arch = "wasm32"))]
fn changed_error(path: &std::path::Path, what: &str) -> io::Error {
    io::Error::other(format!(
        "the file changed or was truncated since it was opened ({what}): {}",
        path.display()
    ))
}

/// What identifies the file's state at open: its length and modification
/// time.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct FileState {
    len: u64,
    modified: Option<std::time::SystemTime>,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileState {
    fn of(meta: &std::fs::Metadata) -> Self {
        Self {
            len: meta.len(),
            modified: meta.modified().ok(),
        }
    }
}

/// An open file read by offset, through a bounded block cache.
///
/// Reads are positional — `pread` on Unix, `ReadFile` at an offset on
/// Windows — so threads share the one handle without a shared position to
/// race on. Elsewhere a mutex holds the seek and the read together.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct FileSource {
    #[cfg(any(unix, windows))]
    file: std::fs::File,
    #[cfg(not(any(unix, windows)))]
    file: Mutex<std::fs::File>,
    path: std::path::PathBuf,
    /// The file as it was at open.
    opened: FileState,
    /// The file's length at open: the bytes there are to read.
    len: u64,
    /// Set once a read found the file changed; every read fails after.
    changed: std::sync::atomic::AtomicBool,
    cache: Mutex<BlockCache>,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileSource {
    /// The open regular file `file`, whose metadata at open is `meta`.
    fn new(file: std::fs::File, meta: &std::fs::Metadata, path: &std::path::Path) -> Self {
        let opened = FileState::of(meta);
        Self {
            #[cfg(any(unix, windows))]
            file,
            #[cfg(not(any(unix, windows)))]
            file: Mutex::new(file),
            path: path.to_path_buf(),
            opened,
            len: opened.len,
            changed: std::sync::atomic::AtomicBool::new(false),
            cache: Mutex::new(BlockCache::new(CACHE_BLOCKS)),
        }
    }

    /// The bytes the cache holds now (for its bound's test).
    #[cfg(test)]
    pub(crate) fn cached_bytes(&self) -> usize {
        self.cache.lock_or_recover().bytes()
    }

    fn metadata(&self) -> io::Result<std::fs::Metadata> {
        #[cfg(any(unix, windows))]
        {
            self.file.metadata()
        }
        #[cfg(not(any(unix, windows)))]
        {
            self.file.lock_or_recover().metadata()
        }
    }

    /// An error when the file's length or modification time is not what it
    /// was at open, or a read has already found it changed.
    pub(crate) fn check_unchanged(&self) -> io::Result<()> {
        use std::sync::atomic::Ordering;
        if self.changed.load(Ordering::Acquire) {
            return Err(changed_error(&self.path, "an earlier read found it changed"));
        }
        let now = FileState::of(&self.metadata()?);
        if now != self.opened {
            self.changed.store(true, Ordering::Release);
            let what = if now.len != self.opened.len {
                format!("{} bytes at open, {} now", self.opened.len, now.len)
            } else {
                "modified since".to_string()
            };
            return Err(changed_error(&self.path, &what));
        }
        Ok(())
    }

    /// One positional read; the platform's own.
    fn pread(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        #[cfg(unix)]
        {
            std::os::unix::fs::FileExt::read_at(&self.file, buf, offset)
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::FileExt::seek_read(&self.file, buf, offset)
        }
        #[cfg(not(any(unix, windows)))]
        {
            use std::io::{Read as _, Seek as _};
            let mut file = self.file.lock_or_recover();
            file.seek(SeekFrom::Start(offset))?;
            file.read(buf)
        }
    }

    /// Fill `buf` from `offset`, which with `buf` lies within the length at
    /// open; a short read, or the file found changed after the read, is an
    /// error.
    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        use std::sync::atomic::Ordering;
        if self.changed.load(Ordering::Acquire) {
            return Err(changed_error(&self.path, "an earlier read found it changed"));
        }
        let mut filled = 0;
        while filled < buf.len() {
            match self.pread(offset + filled as u64, &mut buf[filled..]) {
                Ok(0) => {
                    self.changed.store(true, Ordering::Release);
                    return Err(changed_error(
                        &self.path,
                        &format!("it ends before byte {}", offset + filled as u64),
                    ));
                },
                Ok(n) => filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {},
                Err(e) => return Err(e),
            }
        }
        // Checked after the read, so a change made while reading is seen.
        self.check_unchanged()
    }

    /// An error once a read has found the file changed.
    fn ensure_not_found_changed(&self) -> io::Result<()> {
        if self.changed.load(std::sync::atomic::Ordering::Acquire) {
            return Err(changed_error(&self.path, "an earlier read found it changed"));
        }
        Ok(())
    }

    /// Block `index`, from the cache or read into it.
    fn block(&self, index: u64) -> io::Result<Arc<[u8]>> {
        self.ensure_not_found_changed()?;
        if let Some(block) = self.cache.lock_or_recover().get(index) {
            return Ok(block);
        }
        let start = index * BLOCK_SIZE as u64;
        let n = usize::try_from(self.len.saturating_sub(start).min(BLOCK_SIZE as u64))
            .unwrap_or(BLOCK_SIZE);
        let mut buf = vec![0u8; n];
        self.read_exact_at(start, &mut buf)?;
        let block: Arc<[u8]> = buf.into();
        self.cache
            .lock_or_recover()
            .insert(index, Arc::clone(&block));
        Ok(block)
    }

    /// Whether `path` names this file: the same path once both are made
    /// canonical (a hard link to it, or the file renamed since it was
    /// opened, is not seen as it).
    #[cfg(not(unix))]
    fn is_file_at(&self, path: &std::path::Path) -> bool {
        match (std::fs::canonicalize(&self.path), std::fs::canonicalize(path)) {
            (Ok(own), Ok(other)) => own == other,
            _ => false,
        }
    }
}

/// The least recently used blocks, at most `capacity` of them.
#[cfg(not(target_arch = "wasm32"))]
struct BlockCache {
    capacity: usize,
    /// `(block index, its bytes, the tick of its last use)`.
    entries: Vec<(u64, Arc<[u8]>, u64)>,
    tick: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl BlockCache {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: Vec::with_capacity(capacity),
            tick: 0,
        }
    }

    fn get(&mut self, index: u64) -> Option<Arc<[u8]>> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.entries.iter_mut().find(|(i, _, _)| *i == index)?;
        entry.2 = tick;
        Some(Arc::clone(&entry.1))
    }

    fn insert(&mut self, index: u64, block: Arc<[u8]>) {
        self.tick += 1;
        if let Some(entry) = self.entries.iter_mut().find(|(i, _, _)| *i == index) {
            *entry = (index, block, self.tick);
            return;
        }
        if self.entries.len() >= self.capacity {
            if let Some(oldest) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, (_, _, used))| *used)
                .map(|(at, _)| at)
            {
                self.entries.swap_remove(oldest);
            }
        }
        self.entries.push((index, block, self.tick));
    }

    #[cfg(test)]
    fn bytes(&self) -> usize {
        self.entries.iter().map(|(_, b, _)| b.len()).sum()
    }
}

/// A position in a [`FileSource`], read through its block cache.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct FileCursor {
    file: Arc<FileSource>,
    /// The document's length: a prefix of the file, or all of it.
    len: u64,
    pos: u64,
    /// The block the position was last served from, and where it starts.
    block: Option<(u64, Arc<[u8]>)>,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileCursor {
    fn new(file: Arc<FileSource>, len: u64) -> Self {
        Self {
            file,
            len,
            pos: 0,
            block: None,
        }
    }

    /// Whether the held block holds the byte at the position.
    fn block_covers_pos(&self) -> bool {
        self.block
            .as_ref()
            .is_some_and(|(start, b)| self.pos >= *start && self.pos < *start + b.len() as u64)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Read for FileCursor {
    /// Fills `buf` as far as the document goes, as a reader over memory
    /// does: a short count means the end of the document, not of a block.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut filled = 0;
        while filled < buf.len() && self.pos < self.len {
            let want = buf.len() - filled;
            if want >= BLOCK_SIZE && !self.block_covers_pos() {
                // A read of a block or more goes to the file directly, so a
                // large stream does not cycle the cache.
                let n = usize::try_from((self.len - self.pos).min(want as u64)).unwrap_or(want);
                self.file
                    .read_exact_at(self.pos, &mut buf[filled..filled + n])?;
                self.pos += n as u64;
                filled += n;
                continue;
            }
            let available = self.fill_buf()?;
            let n = available.len().min(want);
            buf[filled..filled + n].copy_from_slice(&available[..n]);
            self.consume(n);
            filled += n;
        }
        Ok(filled)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Seek for FileCursor {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        match target {
            Some(n) => {
                self.pos = n;
                Ok(n)
            },
            None => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid seek to a negative or overflowing position",
            )),
        }
    }

    fn stream_position(&mut self) -> io::Result<u64> {
        Ok(self.pos)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl BufRead for FileCursor {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        // Not even the block already held is served once the file is found
        // changed.
        self.file.ensure_not_found_changed()?;
        if self.pos >= self.len {
            return Ok(&[]);
        }
        if !self.block_covers_pos() {
            let index = self.pos / BLOCK_SIZE as u64;
            let block = self.file.block(index)?;
            self.block = Some((index * BLOCK_SIZE as u64, block));
        }
        let (start, block) = self.block.as_ref().expect("a block covers the position");
        let from = (self.pos - start) as usize;
        let to = usize::try_from((self.len - start).min(block.len() as u64)).unwrap_or(block.len());
        Ok(&block[from..to])
    }

    fn consume(&mut self, amt: usize) {
        self.pos = self.pos.saturating_add(amt as u64);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// A file of `len` bytes, each byte its offset's low byte mixed with
    /// its block, so a byte read from the wrong place is a different byte.
    fn patterned(len: usize) -> (tempfile::NamedTempFile, Vec<u8>) {
        let bytes: Vec<u8> = (0..len)
            .map(|i| (i as u8) ^ ((i / BLOCK_SIZE) as u8).wrapping_mul(31))
            .collect();
        let mut file = tempfile::NamedTempFile::new().expect("temp file");
        std::io::Write::write_all(&mut file, &bytes).expect("write");
        (file, bytes)
    }

    #[test]
    fn test_reads_from_a_file_are_the_files_bytes_at_every_offset() {
        let len = BLOCK_SIZE * 3 + 777;
        let (file, bytes) = patterned(len);
        let source = ByteSource::open_file(file.path()).expect("open");
        assert_eq!(source.len(), len as u64);
        for &(at, n) in &[
            (0usize, 10usize),
            (BLOCK_SIZE - 3, 9),
            (BLOCK_SIZE * 2 - 1, BLOCK_SIZE + 2),
            (len - 5, 5),
        ] {
            let mut buf = vec![0u8; n];
            source.read_exact_at(at as u64, &mut buf).expect("read");
            assert_eq!(buf, bytes[at..at + n], "bytes at {at}");
        }
        let mut whole = Vec::new();
        source.reader().read_to_end(&mut whole).expect("read all");
        assert_eq!(whole, bytes);
        assert_eq!(*source.to_shared_bytes().expect("whole"), bytes);
    }

    /// A named pipe streams its bytes once: they are read into memory.
    #[cfg(unix)]
    #[test]
    fn test_a_pipe_is_read_into_memory() {
        let dir = tempfile::tempdir().expect("dir");
        let fifo = dir.path().join("fifo");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        if !made.is_ok_and(|s| s.success()) {
            return;
        }
        let writer = {
            let fifo = fifo.clone();
            std::thread::spawn(move || std::fs::write(fifo, b"%PDF-1.4 piped").expect("write"))
        };
        let source = ByteSource::open_file(&fifo).expect("open the pipe");
        writer.join().expect("writer");
        assert!(!source.is_file());
        assert_eq!(&**source.to_shared_bytes().expect("bytes"), b"%PDF-1.4 piped");
    }

    #[test]
    fn test_a_read_past_the_documents_end_is_an_error_not_zeros() {
        let (file, _) = patterned(100);
        let source = ByteSource::open_file(file.path()).expect("open");
        let mut buf = [0u8; 10];
        let err = source
            .read_exact_at(95, &mut buf)
            .expect_err("past the end");
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    /// `fill_buf` serves bytes in place from a cached block and stops at
    /// the block's end, and a line read across blocks reads every byte.
    #[test]
    fn test_a_file_reader_serves_blocks_in_place_and_reads_across_them() {
        let len = BLOCK_SIZE * 2 + 10;
        let (file, bytes) = patterned(len);
        let source = ByteSource::open_file(file.path()).expect("open");
        let mut reader = source.reader();
        reader
            .seek(SeekFrom::Start(BLOCK_SIZE as u64 - 4))
            .expect("seek");
        let served = reader.fill_buf().expect("fill").to_vec();
        assert_eq!(served, bytes[BLOCK_SIZE - 4..BLOCK_SIZE], "served up to the block's end");
        // A second fill without a consume serves the same bytes.
        assert_eq!(reader.fill_buf().expect("fill again"), &served[..]);
        reader.consume(4);
        assert_eq!(reader.fill_buf().expect("next block"), &bytes[BLOCK_SIZE..BLOCK_SIZE * 2]);
        // A single read call fills its buffer across the block boundary.
        reader.seek(SeekFrom::Start(10)).expect("seek");
        let mut buf = vec![0u8; BLOCK_SIZE * 2];
        assert_eq!(reader.read(&mut buf).expect("read"), BLOCK_SIZE * 2);
        assert_eq!(buf, bytes[10..10 + BLOCK_SIZE * 2]);
        // At the end there is nothing to serve.
        reader.seek(SeekFrom::End(0)).expect("seek end");
        assert!(reader.fill_buf().expect("fill at end").is_empty());
        assert_eq!(reader.read(&mut buf).expect("read at end"), 0);
    }

    /// Reading a file many times the cache's size through the reader keeps
    /// the cache within its fixed bound.
    #[test]
    fn test_the_block_cache_stays_within_its_bound_over_a_large_file() {
        let len = BLOCK_SIZE * CACHE_BLOCKS * 4 + 123;
        let (file, bytes) = patterned(len);
        let source = ByteSource::open_file(file.path()).expect("open");
        let ByteSource::File { file: shared, .. } = &source else {
            panic!("a file source");
        };
        let bound = BLOCK_SIZE * CACHE_BLOCKS;
        let mut reader = source.reader();
        let mut seen = 0usize;
        loop {
            let chunk = reader.fill_buf().expect("fill");
            if chunk.is_empty() {
                break;
            }
            assert_eq!(chunk, &bytes[seen..seen + chunk.len()]);
            let n = chunk.len();
            reader.consume(n);
            seen += n;
            assert!(shared.cached_bytes() <= bound, "cache over its bound");
        }
        assert_eq!(seen, len);
        // Full, to within the file's short last block.
        assert!(shared.cached_bytes() > bound - BLOCK_SIZE, "the cache fills to its bound");
        // Small reads scattered over the file stay in the bound as well.
        for i in 0..(len / 4096) {
            let at = (i * 7919 * 4096) % (len - 16);
            let mut buf = [0u8; 16];
            source.read_exact_at(at as u64, &mut buf).expect("read");
            reader.seek(SeekFrom::Start(at as u64)).expect("seek");
            reader.read_exact(&mut buf).expect("read");
            assert_eq!(buf, bytes[at..at + 16]);
        }
        assert!(shared.cached_bytes() <= bound);
    }

    #[test]
    fn test_a_truncated_file_is_an_error_and_stays_one() {
        let len = BLOCK_SIZE * 2;
        let (file, _) = patterned(len);
        let source = ByteSource::open_file(file.path()).expect("open");
        let mut reader = source.reader();
        // The first block is read and cached while the file is whole.
        assert!(!reader.fill_buf().expect("fill").is_empty());
        file.as_file()
            .set_len(BLOCK_SIZE as u64 + 10)
            .expect("truncate");
        reader
            .seek(SeekFrom::Start(BLOCK_SIZE as u64 + 20))
            .expect("seek");
        let err = reader.fill_buf().expect_err("bytes past the new end");
        assert!(err.to_string().contains("changed or was truncated"), "{err}");
        // Even the cached first block is not served now.
        reader.seek(SeekFrom::Start(0)).expect("seek");
        let mut buf = [0u8; 4];
        assert!(reader.read(&mut buf).is_err());
        assert!(source.check_unchanged().is_err());
        assert!(source.to_shared_bytes().is_err());
    }

    #[test]
    fn test_a_file_rewritten_in_place_is_an_error_not_its_new_bytes() {
        let len = BLOCK_SIZE + 100;
        let (file, _) = patterned(len);
        let source = ByteSource::open_file(file.path()).expect("open");
        // The same length, other bytes, written later than the open.
        std::fs::write(file.path(), vec![b'x'; len]).expect("rewrite");
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(file.path())
            .and_then(|f| f.set_modified(later))
            .expect("set mtime");
        let mut buf = [0u8; 8];
        let err = source
            .read_exact_at(0, &mut buf)
            .expect_err("a changed file");
        assert!(err.to_string().contains("changed or was truncated"), "{err}");
    }

    #[test]
    fn test_a_prefix_reads_only_its_own_bytes() {
        let (file, bytes) = patterned(BLOCK_SIZE + 50);
        let source = ByteSource::open_file(file.path()).expect("open");
        let prefix = source.prefix(BLOCK_SIZE as u64 + 7);
        let mut all = Vec::new();
        prefix.reader().read_to_end(&mut all).expect("read");
        assert_eq!(all, bytes[..BLOCK_SIZE + 7]);
        assert_eq!(prefix.reader().seek(SeekFrom::End(0)).expect("end"), BLOCK_SIZE as u64 + 7);
        let memory = ByteSource::memory(Arc::new(bytes.clone())).prefix(10);
        let mut all = Vec::new();
        memory.reader().read_to_end(&mut all).expect("read");
        assert_eq!(all, bytes[..10]);
    }

    #[test]
    fn test_a_search_finds_a_needle_across_window_boundaries() {
        let mut bytes = vec![b'.'; (1 << 20) * 2 + 5];
        let at = (1 << 20) - 3;
        bytes[at..at + 8].copy_from_slice(b"/Needle!");
        let mut file = tempfile::NamedTempFile::new().expect("temp file");
        std::io::Write::write_all(&mut file, &bytes).expect("write");
        let source = ByteSource::open_file(file.path()).expect("open");
        assert!(source.contains(b"/Needle!").expect("search"));
        assert!(!source.contains(b"/Absent").expect("search"));
        assert!(ByteSource::memory(Arc::new(bytes))
            .contains(b"/Needle!")
            .expect("search"));
    }

    /// Threads reading the one source at once each read their own bytes.
    #[test]
    fn test_threads_sharing_a_file_source_read_their_own_bytes() {
        let len = BLOCK_SIZE * 8;
        let (file, bytes) = patterned(len);
        let source = ByteSource::open_file(file.path()).expect("open");
        let bytes = Arc::new(bytes);
        let handles: Vec<_> = (0..4)
            .map(|t| {
                let source = source.clone();
                let bytes = Arc::clone(&bytes);
                std::thread::spawn(move || {
                    let mut reader = source.reader();
                    for i in 0..2000usize {
                        let at = (i * 4099 + t * 1013) % (len - 64);
                        let mut buf = [0u8; 64];
                        reader.seek(SeekFrom::Start(at as u64)).expect("seek");
                        reader.read_exact(&mut buf).expect("read");
                        assert_eq!(buf[..], bytes[at..at + 64]);
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().expect("thread");
        }
    }
}
