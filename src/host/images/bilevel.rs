//! The rows of a bilevel image a decoder composed whole, read in place.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! JBIG2 composes its page bitmap before any row could leave it (the ruled
//! exception: the `hugeJbig2` rows of the memory wall), so one bitmap is held
//! for the life of the image. The decoder hands it over as rows of 32-bit
//! words, black as 1; the image cursors want packed bytes, MSB first, padded
//! to a byte, where a black pixel is a clear bit. [`Bilevel`] keeps the
//! decoder's bitmap and converts one row at a time, so the page is held once,
//! not once by the decoder and once more as packed rows.

/// A bilevel image's packed rows: `row_bytes` each, MSB first, a clear bit a
/// black pixel and a set bit a white one; a pad bit is white.
pub(crate) enum Bilevel {
    /// Rows that are held packed.
    Bytes(Vec<u8>),
    /// The page bitmap of a JBIG2 decode, read row by row. `invert` flips
    /// every bit, as a `/Decode [1 0]` does.
    Jbig2 { page: hayro_jbig2::PageBitmap, width: u32, invert: bool },
}

impl Bilevel {
    /// The bytes the rows take in memory.
    pub(crate) fn retained(&self) -> usize {
        match self {
            Bilevel::Bytes(packed) => packed.len(),
                    Bilevel::Jbig2 { page, .. } => {
                page.height() as usize * (page.width() as usize).div_ceil(32) * 4
            },
        }
    }

    /// How many rows of `row_bytes` bytes the held bytes make; a page is white
    /// below its last row, so it has no end.
    pub(crate) fn rows(&self, row_bytes: usize) -> usize {
        match self {
            Bilevel::Bytes(packed) => packed.len() / row_bytes.max(1),
            Bilevel::Jbig2 { .. } => usize::MAX,
        }
    }

    /// Row `y` of `row_bytes` bytes. A held row is returned as it is; a JBIG2
    /// row is made in `scratch`. A row the page does not reach is white.
    pub(crate) fn row<'a>(&'a self, y: usize, row_bytes: usize, scratch: &'a mut Vec<u8>) -> &'a [u8] {
        match self {
            Bilevel::Bytes(packed) => &packed[y * row_bytes..(y + 1) * row_bytes],
                    Bilevel::Jbig2 { page, width, invert } => {
                scratch.clear();
                scratch.resize(row_bytes, 0xFF);
                if y < page.height() as usize {
                    if let Some(words) = page.rows().nth(y) {
                        for (chunk, word) in scratch.chunks_mut(4).zip(words) {
                            for (byte, bits) in chunk.iter_mut().zip(word.to_be_bytes()) {
                                *byte = !bits;
                            }
                        }
                    }
                }
                // Pixels of the page past the image's width are not the image.
                if width % 8 != 0 {
                    scratch[row_bytes - 1] |= 0xFF >> (width % 8);
                }
                if *invert {
                    for byte in scratch.iter_mut() {
                        *byte = !*byte;
                    }
                }
                scratch
            },
        }
    }
}
