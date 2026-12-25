//! CallbackReader — O(1)-memory source I/O via condvar.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! Implements `Read + Seek` for the PDF engine. The reader runs on a
//! lane thread. The host (Dart main isolate) fills read requests via
//! shared memory. Communication: std::sync Mutex+Condvar (cross-platform).
//! The lane thread sleeps (zero CPU) while waiting for bytes.
//!
//! O(1)-memory guarantee: at most one shared-buffer chunk (64KB) is
//! in flight at any time, and the reader keeps at most a few such blocks of
//! the source (`read_blocks`), a budget shared by the readers of a job. The
//! source file is never buffered in memory.
//!
//! Lifecycle:
//!   1. Lane thread locks the mutex
//!   2. Lane thread numbers the request and writes (offset, count) to the
//!      shared buffer
//!   3. Lane thread posts the host's wake-up
//!   4. Lane thread blocks on condvar (atomically unlocks mutex + parks)
//!   5. Dart reads from DataSource, writes the bytes and their length to the
//!      shared buffer
//!   6. Dart calls `channel_answer_read`, which locks the mutex, stores the
//!      response word (request number + READY), signals the condvar and
//!      unlocks. The word is stored nowhere else: the lane reads it under the
//!      mutex, so it cannot see the word before the bytes
//!   7. Lane thread wakes (mutex re-locked), copies bytes, unlocks, returns
//!
//! Cancellation: FLAG_CANCELLED lives in the channel's own cancel word,
//! written only by Rust, and is STICKY — a request never touches it, so a
//! cancel can never be erased by a racing request cycle. The token is
//! checked before each request and re-checked (with the sticky flag)
//! before notifying.
//! Because the terminating caller takes this buffer's pair mutex before flagging,
//! a terminate can never land between the re-check and the notify call —
//! so once a terminate returns, this reader will never wake the host
//! again.

use crate::host::native::cancel::CancelFlags;
use crate::host::read_blocks::{Blocks, Plan};
use crate::host::native::notify::Notify;
use crate::host::native::shared_buffer::{self as sb, read_channel as rc};
use std::io::{self, Read, Seek, SeekFrom};

/// Read+Seek implementation backed by shared-memory I/O with the host.
pub struct CallbackReader {
    buf: *mut u8,
    notify: Notify,
    token: CancelFlags,
    position: u64,
    length: u64,
    /// The last blocks the host answered, so a read that returns to one is a
    /// copy, not a trip.
    blocks: Blocks,
}

unsafe impl Send for CallbackReader {}
unsafe impl Sync for CallbackReader {}

impl CallbackReader {
    /// `plan` is how many blocks of the source the reader holds
    /// ([`Plan::native`] of the job's sources).
    ///
    /// # Safety
    ///
    /// - `buf` must point to a read-channel buffer (`rc::TOTAL_SIZE` bytes)
    ///   with sync initialized via `sb::init_sync`.
    /// - The buffer must outlive this reader.
    pub(crate) unsafe fn new(
        buf: *mut u8,
        notify: Notify,
        length: u64,
        token: CancelFlags,
        plan: Plan,
    ) -> Self {
        Self { buf, notify, token, position: 0, length, blocks: Blocks::new(plan) }
    }
}

fn is_cancelled(buf: *mut u8, token: &CancelFlags) -> bool {
    token.is_cancelled() || sb::is_cancelled(buf, rc::OFFSET_CANCEL)
}

/// One trip to the host: asks for `count` bytes of the source at `offset`,
/// waits for the answer and copies what came into `into`.
fn trip(
    buf: *mut u8,
    notify: Notify,
    token: &CancelFlags,
    offset: u64,
    count: usize,
    into: &mut [u8],
) -> io::Result<usize> {
    let pair = unsafe { sb::get_sync(buf, rc::OFFSET_SYNC_PTR) };
    let guard = pair.mutex.lock().unwrap();

    // Dart answers by echoing this number; an answer to any earlier
    // request on the channel (a cancelled one, answered late) is not ours.
    let request = sb::next_request(buf, rc::OFFSET_REQUEST_SEQ);
    unsafe {
        sb::write_i64(buf, rc::OFFSET_REQUEST_OFFSET, offset as i64);
        sb::write_i64(buf, rc::OFFSET_REQUEST_COUNT, count as i64);
    }

    // Re-check after the request is written: FLAG_CANCELLED is
    // sticky, so both an executor terminate and a buffer-flag cancel are
    // caught here, before the host is woken for a read nobody wants.
    if is_cancelled(buf, token) {
        return Err(cancelled_read());
    }

    // A refused post is a host that is gone: nothing will answer.
    if !notify.ring() {
        return Err(cancelled_read());
    }

    let flags = sb::wait_for_response(
        pair,
        guard,
        buf,
        rc::OFFSET_RESPONSE,
        rc::OFFSET_CANCEL,
        request,
        token,
    )
    .inspect_err(|_| crate::host::bridge_api::note_cancelled_read())?;

    if flags & sb::FLAG_READY != 0 {
        let got = unsafe { sb::read_i64(buf, rc::OFFSET_RESPONSE_LENGTH) };
        // A length below nothing or past the buffer answers no read of ours,
        // and the bytes it stands for are not there.
        let Some(n) = usize::try_from(got).ok().filter(|&n| n <= into.len()) else {
            return Err(crate::host::bridge_api::fail_source("the host answered a read with a length outside the buffer"));
        };
        unsafe {
            let src = sb::data_ptr(buf, rc::OFFSET_DATA);
            std::ptr::copy_nonoverlapping(src, into.as_mut_ptr(), n);
        }
        return Ok(n);
    }

    if flags & sb::FLAG_ERROR != 0 {
        return Err(crate::host::bridge_api::fail_source("host read failed"));
    }

    Err(cancelled_read())
}

impl Read for CallbackReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.position >= self.length {
            return Ok(0);
        }
        if is_cancelled(self.buf, &self.token) {
            return Err(cancelled_read());
        }

        // A read the host failed ends the op: the engine reads on only to be
        // told the same thing, and never to be given bytes it would take for
        // a source that recovered.
        if let Some(error) = crate::host::bridge_api::source_failure() {
            return Err(error);
        }

        if out.is_empty() {
            return Ok(0);
        }

        // A block the host answered before is served as it is; a miss asks
        // for a whole aligned block, since the engine reads through a small
        // buffer and every trip costs a wake-up of the host, whatever its size.
        let (buf, notify) = (self.buf, self.notify);
        let token = &self.token;
        let n = self.blocks.read(self.position, out, self.length, |offset, count, into| {
            trip(buf, notify, token, offset, count, into)
        })?;
        self.position += n as u64;
        Ok(n)
    }
}

/// The error of a read that the op's cancel ends, noted so that the op cannot
/// answer success if the engine swallows it.
fn cancelled_read() -> io::Error {
    crate::host::bridge_api::note_cancelled_read();
    crate::host::native::cancel::cancelled()
}

impl Seek for CallbackReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let new_pos = match pos {
            SeekFrom::Start(offset) => offset as i64,
            SeekFrom::End(offset) => self.length as i64 + offset,
            SeekFrom::Current(offset) => self.position as i64 + offset,
        };
        if new_pos < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek to negative position",
            ));
        }
        self.position = new_pos as u64;
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    unsafe extern "C" fn noop_notify(_: i64) {}

    #[test]
    fn seek_positions() {
        let mut buf = vec![0u8; rc::TOTAL_SIZE];
        unsafe { sb::init_sync(buf.as_mut_ptr(), rc::OFFSET_SYNC_PTR); }

        let mut reader = unsafe {
            CallbackReader::new(buf.as_mut_ptr(), Notify::calling(noop_notify), 1000, CancelFlags::unconnected(), Plan::native(1, rc::DATA_CAPACITY))
        };

        assert_eq!(reader.seek(SeekFrom::Start(500)).unwrap(), 500);
        assert_eq!(reader.seek(SeekFrom::Current(100)).unwrap(), 600);
        assert_eq!(reader.seek(SeekFrom::End(-100)).unwrap(), 900);
        assert_eq!(reader.seek(SeekFrom::Start(0)).unwrap(), 0);

        unsafe { sb::destroy_sync(buf.as_mut_ptr(), rc::OFFSET_SYNC_PTR); }
    }

    /// Runs `work` on a thread of its own and answers what it ended with, or
    /// nothing when it is still waiting after five seconds.
    fn within_five_seconds<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        let (sent, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || sent.send(work()).ok());
        received.recv_timeout(std::time::Duration::from_secs(5)).ok()
    }

    #[test]
    fn a_read_whose_request_is_refused_ends_at_once() {
        // Leaked: a read that hangs must keep its buffer.
        let buf = Box::leak(vec![0u8; rc::TOTAL_SIZE].into_boxed_slice()).as_mut_ptr();
        unsafe { sb::init_sync(buf, rc::OFFSET_SYNC_PTR) };
        let address = buf as usize;
        let ended = within_five_seconds(move || {
            let mut reader = unsafe {
                CallbackReader::new(address as *mut u8, Notify::Refusing, 1000, CancelFlags::unconnected(), Plan::native(1, rc::DATA_CAPACITY))
            };
            reader.read(&mut [0u8; 16]).map_err(|error| error.kind())
        });
        assert!(ended.expect("the read waited for a host that is gone").is_err());
    }

    #[test]
    fn read_at_eof() {
        let mut buf = vec![0u8; rc::TOTAL_SIZE];
        unsafe { sb::init_sync(buf.as_mut_ptr(), rc::OFFSET_SYNC_PTR); }

        let mut reader = unsafe {
            CallbackReader::new(buf.as_mut_ptr(), Notify::calling(noop_notify), 0, CancelFlags::unconnected(), Plan::native(1, rc::DATA_CAPACITY))
        };
        let mut out = [0u8; 16];
        assert_eq!(reader.read(&mut out).unwrap(), 0);

        unsafe { sb::destroy_sync(buf.as_mut_ptr(), rc::OFFSET_SYNC_PTR); }
    }

    #[test]
    fn read_with_cancelled_token_returns_non_retryable_error() {
        let mut buf = vec![0u8; rc::TOTAL_SIZE];
        unsafe { sb::init_sync(buf.as_mut_ptr(), rc::OFFSET_SYNC_PTR); }

        let job = Arc::new(AtomicBool::new(true));
        let token = CancelFlags::new(Arc::new(AtomicBool::new(false)), job);
        let mut reader = unsafe {
            CallbackReader::new(buf.as_mut_ptr(), Notify::calling(noop_notify), 1000, token, Plan::native(1, rc::DATA_CAPACITY))
        };
        let mut out = [0u8; 16];
        let err = reader.read(&mut out).unwrap_err();
        // Must NOT be Interrupted — std combinators retry that kind.
        assert_ne!(err.kind(), io::ErrorKind::Interrupted);
        assert!(err.to_string().contains("cancelled"));

        unsafe { sb::destroy_sync(buf.as_mut_ptr(), rc::OFFSET_SYNC_PTR); }
    }

    #[test]
    fn read_with_cancelled_buffer_flag_returns_non_retryable_error() {
        let mut buf = vec![0u8; rc::TOTAL_SIZE];
        unsafe { sb::init_sync(buf.as_mut_ptr(), rc::OFFSET_SYNC_PTR); }
        sb::set_cancelled(buf.as_mut_ptr(), rc::OFFSET_CANCEL);

        let mut reader = unsafe {
            CallbackReader::new(buf.as_mut_ptr(), Notify::calling(noop_notify), 1000, CancelFlags::unconnected(), Plan::native(1, rc::DATA_CAPACITY))
        };
        let mut out = [0u8; 16];
        let err = reader.read(&mut out).unwrap_err();
        assert_ne!(err.kind(), io::ErrorKind::Interrupted);
        assert!(err.to_string().contains("cancelled"));

        unsafe { sb::destroy_sync(buf.as_mut_ptr(), rc::OFFSET_SYNC_PTR); }
    }
}
