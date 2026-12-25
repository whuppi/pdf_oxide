//! Image work for the host layer: what images a document draws, how they
//! are classified, what a policy decides for them, and (behind the
//! `rendering` feature) how they are re-encoded.
//!
//! This module is part of the pdf_manipulator host layer (NOT upstream).
//!
//! Five stages, one file each: `inventory` (which images, drawn where),
//! `classify` (what an image is), `policy` (what to do with it, a pure
//! decision), `execute` (do it), `report` (say what happened). `inventory`
//! is core because `editorPageImages` needs it without any codec.
//!
//! Two more files serve the page render rather than the reducer: `stream`
//! reads an image's rows as the page's bands ask for them, and `resample`
//! also holds the row-at-a-time resampler those rows go through.

pub mod inventory;

/// The error for a size the engine will not compute or allocate. It is a
/// limit, never a fault in an image's own data, so `extractImages` fails the
/// call on it where it leaves an image it cannot decode out.
pub(crate) fn limit(message: impl Into<String>) -> crate::error::Error {
    crate::error::Error::ResourceLimit(message.into())
}

/// Refuses, before any of it is allocated, a raster of `width` x `height` pixels
/// of `bytes` each that would pass the expansion limit.
pub(crate) fn within_limit(width: u64, height: u64, bytes: u64) -> crate::error::Result<()> {
    let limit = crate::host::heap::EXPANSION_LIMIT_BYTES as u64;
    match width.checked_mul(height).and_then(|pixels| pixels.checked_mul(bytes)) {
        Some(total) if total <= limit => Ok(()),
        _ => Err(crate::host::heap::past_limit()),
    }
}

/// The most bytes one decoded image may take, 256 MiB: a raster of 268
/// megapixels at one byte a pixel, which no photograph or scan of a page
/// reaches. A file that asks for more is refused with [`limit`], never decoded
/// into memory. The Indexed image decode and the JBIG2 page bitmap both take it.
pub(crate) const DECODED_IMAGE_LIMIT: usize = 256 * 1024 * 1024;

#[cfg(feature = "rendering")]
pub mod bilevel;
#[cfg(feature = "rendering")]
pub mod classify;
#[cfg(feature = "rendering")]
pub mod encode;
#[cfg(feature = "rendering")]
pub mod execute;
#[cfg(feature = "rendering")]
pub mod policy;
#[cfg(feature = "rendering")]
pub mod report;
#[cfg(feature = "rendering")]
pub mod resample;
#[cfg(feature = "rendering")]
pub mod separation;
#[cfg(feature = "rendering")]
pub mod stream;
#[cfg(feature = "rendering")]
pub mod dct;
#[cfg(feature = "rendering")]
pub mod redact_copy;
