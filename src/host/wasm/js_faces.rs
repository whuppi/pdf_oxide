//! The shipped faces of the web engine: files beside the worker.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! The wasm carries none of the twelve Liberation faces a non-embedded
//! standard font is drawn with. `host_face_size` and `host_face_read`, set on
//! the JS global scope by executor_worker.js before the wasm loads, fetch a
//! file by name from `fonts/` beside the worker with a synchronous request.
//! Both are plain synchronous imports in every mode: they never suspend, so
//! the Asyncify list does not name them. The engine checks the file against
//! the hash of its catalogue (`host::font_embed`) before it uses a byte.

use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    /// The size in bytes of the face file `file`, fetched and held by the
    /// worker until it is read, or -1 when it cannot be had.
    fn host_face_size(file: &str) -> f64;

    /// Copies the held face file `file` into the wasm memory at `buf_ptr`,
    /// `count` bytes, and lets the worker drop it. Returns the bytes copied,
    /// or -1.
    fn host_face_read(file: &str, buf_ptr: u32, count: u32) -> i32;
}

/// The bytes of the face file `file`, or `None` when the worker cannot fetch
/// it (the file is missing, the request failed, or it is the wrong size).
pub(crate) fn fetch(file: &str) -> Option<Vec<u8>> {
    let size = host_face_size(file);
    if !(size >= 0.0) || size > u32::MAX as f64 {
        return None;
    }
    let size = size as usize;
    let mut bytes = vec![0u8; size];
    let copied = host_face_read(file, bytes.as_mut_ptr() as u32, size as u32);
    (copied == size as i32).then_some(bytes)
}
