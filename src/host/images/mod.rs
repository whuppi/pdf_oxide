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
pub(crate) mod walk;

/// The error for a size the engine will not compute or allocate. It is a
/// limit, never a fault in an image's own data, so `extractImages` fails the
/// call on it where it leaves an image it cannot decode out.
pub(crate) fn limit(message: impl Into<String>) -> crate::error::Error {
    crate::error::Error::ResourceLimit(message.into())
}

/// Refuses, before any of it is allocated, a raster of `width` x `height` pixels
/// of `bytes` each that would pass the expansion limit; else its size. The
/// product is checked in 64 bits, so a size that wraps a 32-bit `usize` is
/// refused, not allocated short.
pub(crate) fn within_limit(width: u64, height: u64, bytes: u64) -> crate::error::Result<usize> {
    let limit = crate::host::heap::EXPANSION_LIMIT_BYTES as u64;
    match width.checked_mul(height).and_then(|pixels| pixels.checked_mul(bytes)) {
        Some(total) if total <= limit => Ok(total as usize),
        _ => Err(crate::host::heap::past_limit()),
    }
}

/// What `read` gave, or nothing for an image that cannot be read, which its
/// caller leaves out. A size limit is the caller's error instead.
pub(crate) fn readable<T>(read: crate::error::Result<T>) -> crate::error::Result<Option<T>> {
    match read {
        Ok(value) => Ok(Some(value)),
        Err(e @ crate::error::Error::ResourceLimit(_)) => Err(e),
        Err(_) => Ok(None),
    }
}

#[cfg(test)]
mod size_tests {
    use super::within_limit;

    #[test]
    fn a_size_that_wraps_a_32_bit_usize_is_refused() {
        // 65,536 squared is 0 in 32 bits, and 65,535 squared in RGB wraps too.
        assert_eq!(65_536u32.wrapping_mul(65_536), 0);
        assert!(within_limit(65_536, 65_536, 1).is_err());
        assert!(within_limit(65_535, 65_535, 3).is_err());
        assert!(within_limit(u64::MAX, 2, 1).is_err());
        assert_eq!(within_limit(640, 480, 3).ok(), Some(921_600));
    }
}

/// The most bytes one decoded image may take, 256 MiB: a raster of 268
/// megapixels at one byte a pixel, which no photograph or scan of a page
/// reaches. A file that asks for more is refused with [`limit`], never decoded
/// into memory. The Indexed image decode and the JBIG2 page bitmap both take it.
pub(crate) const DECODED_IMAGE_LIMIT: usize = 256 * 1024 * 1024;

/// The most scans a progressive frame may hold. A decoder is opened for each
/// and reads the stream up to it, so a file of many scans costs their number
/// times its size; an encoder writes about ten. libjpeg-turbo sets no limit of
/// its own (`TJPARAM_SCANLIMIT` defaults to none), and its decompression fuzzer
/// sets 50 and 100. Every build takes it: a CMYK JPEG is decoded without
/// rendering too, when an office export reads the images of a page.
pub(crate) const MAX_PROGRESSIVE_SCANS: usize = 256;

/// Bytes of rasters a page holds open beside the one it is drawing, and the
/// most a reduced decode's raster takes to cover its target on both sides.
pub(crate) const TABLE_BYTES: usize = 4 * 1024 * 1024;

/// The size of the inverse DCT, 1, 2, 4 or 8 samples a block side, for a
/// target of `want` samples each way, of a picture of `channels` bytes a pixel.
///
/// The size covers the target both ways while that raster fits [`TABLE_BYTES`].
/// Beyond it, it is the first size that reaches one of the target's sides, as
/// `jpeg-decoder` chooses, so a huge picture painted small keeps its memory and
/// is stretched a little on the other side, and one painted at its own size is
/// decoded whole. A decode that returns rows ends this trade; it is a later
/// task.
pub(crate) fn idct_size(width: u32, height: u32, want: Option<(u32, u32)>, channels: usize) -> usize {
    let Some((want_w, want_h)) = want else { return 8 };
    let scaled = |len: u32, size: u32| (len * size - 1) / 8 + 1;
    let first = |reaches: &dyn Fn(u32, u32) -> bool| {
        [1u32, 2, 4].into_iter().find(|&n| reaches(scaled(width, n), scaled(height, n))).unwrap_or(8)
    };
    let both = first(&|w, h| w >= want_w && h >= want_h);
    let raster = u64::from(scaled(width, both)) * u64::from(scaled(height, both)) * channels as u64;
    if raster <= TABLE_BYTES as u64 {
        both as usize
    } else {
        first(&|w, h| w >= want_w || h >= want_h) as usize
    }
}

/// The size a JPEG of `width` x `height` decodes to for a target of `want`: what
/// [`idct_size`] gives, for `jpeg-decoder`, whose own rule stops once one side
/// reaches the target and so picks that size when asked for it.
pub(crate) fn covering_size(width: u32, height: u32, want: (u32, u32), channels: usize) -> (u32, u32) {
    let n = idct_size(width, height, Some(want), channels) as u32;
    ((width * n - 1) / 8 + 1, (height * n - 1) / 8 + 1)
}

/// The colour space a JPEG's components are stored in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JpegColor {
    /// One component.
    Gray,
    /// Three components that are red, green and blue.
    Rgb,
    /// Three components that are luma and two chroma.
    YCbCr,
    /// Four components that are cyan, magenta, yellow and black.
    Cmyk,
    /// Four components: YCbCr of the colour inks, then black.
    Ycck,
}

/// What a JPEG's headers say about its colour, plus the image dictionary's
/// `/DecodeParms` `/ColorTransform`.
#[derive(Default)]
pub(crate) struct JpegColorFacts {
    /// The frame's component ids, in order.
    pub(crate) ids: Vec<u8>,
    /// Whether an APP0 JFIF marker is present.
    pub(crate) jfif: bool,
    /// The colour transform byte of an APP14 Adobe marker.
    pub(crate) adobe: Option<u8>,
    /// The image dictionary's `/ColorTransform`.
    pub(crate) color_transform: Option<i64>,
}

impl JpegColorFacts {
    /// The markers and ids are decided as libjpeg-turbo decides them, the PDF's
    /// `/ColorTransform` as PDFium, MuPDF and pdf.js read it: with no Adobe
    /// marker, 0 is RGB, JFIF or not (ISO 32000-1 Table 13 gives the entry to
    /// the marker alone). libjpeg (`default_decompress_parms` in
    /// `src/jdapimin.c`): for three components a JFIF marker means YCbCr; else
    /// an Adobe marker decides, "case 0: JCS_RGB", "case 1: JCS_YCbCr", any
    /// other transform YCbCr; else component ids 1, 2, 3 are YCbCr, ids 'R',
    /// 'G', 'B' are RGB, and any other ids YCbCr. For four components an Adobe
    /// transform of 0 is CMYK and any other is YCCK, and with no marker the
    /// inks are CMYK, unless `/ColorTransform` says YCCK.
    pub(crate) fn color(&self) -> JpegColor {
        match self.ids.len() {
            1 => JpegColor::Gray,
            4 => match (self.adobe, self.color_transform) {
                (Some(0), _) => JpegColor::Cmyk,
                (Some(_), _) | (None, Some(1)) => JpegColor::Ycck,
                (None, _) => JpegColor::Cmyk,
            },
            _ => match (self.jfif, self.adobe, self.color_transform) {
                (_, None, Some(0)) => JpegColor::Rgb,
                (true, _, _) => JpegColor::YCbCr,
                (false, Some(0), _) => JpegColor::Rgb,
                (false, Some(_), _) => JpegColor::YCbCr,
                (false, None, _) if self.ids == [b'R', b'G', b'B'] => JpegColor::Rgb,
                (false, None, _) => JpegColor::YCbCr,
            },
        }
    }
}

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
