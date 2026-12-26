//! A stream's data with parts left out as it is read.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! What a sanitize takes out of a stream (the metadata inside an image file or
//! an XFA document) is a list of ranges. The save reads the stream round them,
//! in pieces, so neither the stream nor what is left of it is ever held.

use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;

use crate::error::Result;
use crate::object::{Object, StreamBody};

/// A byte range, `[start, end)`, and the bytes written in its place.
pub(crate) type Range = (u64, u64, &'static [u8]);

/// The end of a range that reaches the end of the data.
pub(crate) const TO_THE_END: u64 = u64::MAX;

/// A body without some ranges of its data.
#[derive(Debug, Clone, PartialEq)]
pub struct Cut {
    /// The body as it was.
    pub(crate) body: StreamBody,
    /// The dictionary whose filters are undone first, when the ranges are
    /// counted in what they pack.
    unpacked: Option<HashMap<String, Object>>,
    /// What is left out: sorted and apart.
    ranges: Arc<[Range]>,
}

impl Cut {
    /// `body` without `ranges` of its data, or of what the filters of
    /// `unpacked` make of it.
    pub(crate) fn body(
        body: StreamBody,
        unpacked: Option<HashMap<String, Object>>,
        ranges: Vec<Range>,
    ) -> StreamBody {
        StreamBody::Cut(Arc::new(Self { body, unpacked, ranges: ranges.into() }))
    }

    /// Reads what is left.
    pub(crate) fn reader(&self) -> Result<Box<dyn Read>> {
        let whole = whole_reader(&self.body, self.unpacked.as_ref())?;
        Ok(Box::new(Without::new(whole, Arc::clone(&self.ranges))))
    }
}

/// Reads `body`, or what the filters of `unpacked` make of it.
pub(crate) fn whole_reader(
    body: &StreamBody,
    unpacked: Option<&HashMap<String, Object>>,
) -> Result<Box<dyn Read>> {
    match unpacked {
        Some(dict) => crate::host::content::parts::decoded_reader(&Object::Stream {
            dict: dict.clone(),
            body: body.clone(),
        }),
        None => body.owned_reader(),
    }
}

/// Adds `range` to `ranges`, joined to the last one when they touch.
pub(crate) fn push(ranges: &mut Vec<Range>, range: Range) {
    match ranges.last_mut() {
        Some(last) if last.1 == range.0 && last.2.is_empty() && range.2.is_empty() => {
            last.1 = range.1;
        },
        _ => ranges.push(range),
    }
}

/// A reader of `inner` that leaves out `ranges`, sorted and apart.
struct Without<R> {
    inner: R,
    at: u64,
    ranges: Arc<[Range]>,
    next: usize,
    /// How much of the bytes in place of the next range is written.
    written: usize,
}

impl<R: Read> Without<R> {
    fn new(inner: R, ranges: Arc<[Range]>) -> Self {
        Self { inner, at: 0, ranges, next: 0, written: 0 }
    }
}

impl<R: Read> Read for Without<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let Some(&(start, end, instead)) = self.ranges.get(self.next) else {
                return self.inner.read(out);
            };
            if self.at < start {
                let most = usize::try_from(start - self.at).unwrap_or(usize::MAX).min(out.len());
                let read = self.inner.read(&mut out[..most])?;
                self.at += read as u64;
                return Ok(read);
            }
            let left = &instead[self.written..];
            if !left.is_empty() {
                let count = left.len().min(out.len());
                out[..count].copy_from_slice(&left[..count]);
                self.written += count;
                return Ok(count);
            }
            if end == TO_THE_END {
                return Ok(0);
            }
            let skipped =
                std::io::copy(&mut (&mut self.inner).take(end - self.at), &mut std::io::sink())?;
            self.at += skipped;
            if self.at < end {
                return Ok(0);
            }
            self.next += 1;
            self.written = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader asked for one byte at a time leaves out the same bytes.
    #[test]
    fn a_range_is_left_out_whatever_the_reads() {
        let ranges: Arc<[Range]> =
            vec![(0, 2, &b""[..]), (4, 5, b"xy"), (8, TO_THE_END, b"")].into();
        let mut reader = Without::new(&b"0123456789"[..], ranges);
        let mut out = Vec::new();
        let mut byte = [0];
        while reader.read(&mut byte).unwrap() == 1 {
            out.push(byte[0]);
        }
        assert_eq!(out, b"23xy567");
    }
}
