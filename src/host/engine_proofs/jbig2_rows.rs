//! The rows of a JBIG2 image are read from the decoder's page bitmap in place.

use super::band_proof::{bilevel, jbig2};
use super::support::{pdf_from_objects, stream_object};
use crate::document::PdfDocument;
use crate::extractors::images::decode_jbig2_rows;
use crate::object::{Object, ObjectRef};

/// The rows the image reads, `width` pixels wide, of a page `picture` wide:
/// the object the decoder is given is a page of `picture`, its dictionary says
/// `width`.
fn rows(picture: &[Vec<bool>], width: u32, extra: &str) -> Vec<Vec<u8>> {
    let doc = PdfDocument::from_bytes(pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>\nendobj\n".to_vec(),
        stream_object(
            4,
            &format!(
                "/Type /XObject /Subtype /Image /Width {width} /Height {} /ColorSpace /DeviceGray \
                 /BitsPerComponent 1 /Filter /JBIG2Decode {extra}",
                picture.len()
            ),
            &jbig2(picture),
        ),
    ]))
    .unwrap();
    let object = doc.load_object(ObjectRef::new(4, 0)).unwrap();
    let Object::Stream { dict, .. } = &object else { panic!("the image is a stream") };
    let apply = !extra.is_empty();
    let bits = decode_jbig2_rows(&object, dict, Some(&doc), width, picture.len() as u32, apply).unwrap();
    let row_bytes = (width as usize).div_ceil(8);
    let mut scratch = Vec::new();
    (0..picture.len()).map(|y| bits.row(y, row_bytes, &mut scratch).to_vec()).collect()
}

/// Packed rows, MSB first, a black pixel a clear bit, every other bit set: the
/// pixels past the page and the pad bits of the last byte are white.
fn expected(picture: &[Vec<bool>], width: usize) -> Vec<Vec<u8>> {
    let row_bytes = width.div_ceil(8);
    picture
        .iter()
        .map(|row| {
            let mut out = vec![0xFFu8; row_bytes];
            for (x, &black) in row.iter().enumerate().take(width) {
                if black {
                    out[x / 8] &= !(0x80 >> (x % 8));
                }
            }
            out
        })
        .collect()
}

/// A page whose width is no multiple of 8 reads as packed rows with white pad
/// bits, a dictionary narrower than the page loses the page's right edge and
/// one wider reads white past it, and `/Decode [1 0]` flips every bit. No
/// Dart battery can observe this: it holds the bytes of the rows the page
/// bitmap is turned into, and the render and extraction batteries only see the
/// pixels they paint.
#[test]
fn the_rows_of_a_page_bitmap_are_packed_with_white_pad_bits() {
    let picture = bilevel(13, 9);
    assert!(rows(&picture, 13, "") == expected(&picture, 13), "a page as wide as the dictionary");
    assert!(rows(&picture, 8, "") == expected(&picture, 8), "a dictionary narrower than the page");
    assert!(rows(&picture, 20, "") == expected(&picture, 20), "a dictionary wider than the page");
    let flipped: Vec<Vec<u8>> =
        expected(&picture, 13).into_iter().map(|row| row.into_iter().map(|b| !b).collect()).collect();
    assert!(rows(&picture, 13, "/Decode [1 0]") == flipped, "under /Decode [1 0]");
}

/// A JBIG2 decode polls the job's cancel while it runs, so a large page can be
/// stopped inside the decoder: a check that trips after the reading of the
/// stream stops the decode. Dart cannot time a cancel into the decoder.
#[test]
fn a_jbig2_decode_stops_when_the_job_is_cancelled() {
    let picture = bilevel(2000, 2000);
    let data = jbig2(&picture);
    let doc = PdfDocument::from_bytes(pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>\nendobj\n".to_vec(),
        stream_object(
            4,
            "/Type /XObject /Subtype /Image /Width 2000 /Height 2000 /ColorSpace /DeviceGray \
             /BitsPerComponent 1 /Filter /JBIG2Decode",
            &data,
        ),
    ]))
    .unwrap();
    let object = doc.load_object(ObjectRef::new(4, 0)).unwrap();
    let Object::Stream { dict, .. } = &object else { panic!("the image is a stream") };
    let polls = |check: &crate::cancel::CancelCheck| {
        let _job = crate::cancel::enter(check);
        let decoded = decode_jbig2_rows(&object, dict, Some(&doc), 2000, 2000, false).map(|_| ());
        (decoded, check.polls())
    };
    let (decoded, whole) = polls(&crate::cancel::CancelCheck::tripping_at(usize::MAX));
    decoded.unwrap();
    assert!(whole > 50, "the decoder never polls: {whole} polls");
    let (stopped, made) = polls(&crate::cancel::CancelCheck::tripping_at(whole / 2));
    assert!(matches!(stopped, Err(crate::error::Error::Io(_))), "{stopped:?}");
    assert!(made < whole, "the decode ran to its end: {made} of {whole}");
}

/// A page-information segment alone: a page of `width` x `height` pixels with
/// nothing drawn on it.
fn empty_page(width: u32, height: u32) -> Vec<u8> {
    let mut page = Vec::new();
    for v in [width, height, 0, 0] {
        page.extend_from_slice(&v.to_be_bytes());
    }
    page.extend_from_slice(&[0, 0, 0]);
    let mut out = Vec::new();
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&[48, 0x00, 0x01]);
    out.extend_from_slice(&(page.len() as u32).to_be_bytes());
    out.extend_from_slice(&page);
    out
}

fn decoded(width: u32, height: u32) -> crate::error::Result<()> {
    let doc = PdfDocument::from_bytes(pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>\nendobj\n".to_vec(),
        stream_object(
            4,
            &format!(
                "/Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace /DeviceGray \
                 /BitsPerComponent 1 /Filter /JBIG2Decode"
            ),
            &empty_page(width, height),
        ),
    ]))
    .unwrap();
    let object = doc.load_object(ObjectRef::new(4, 0)).unwrap();
    let Object::Stream { dict, .. } = &object else { panic!("the image is a stream") };
    decode_jbig2_rows(&object, dict, Some(&doc), width, height, false).map(|_| ())
}

/// A page whose bitmap is past the engine's limit for a decoded image is
/// refused with the resource-limit error before any of it is allocated, and a
/// page well inside the limit decodes. No Dart battery can observe this: it
/// would have to hold a file that declares a page of 600 MB, and the limit is
/// the engine's own.
#[test]
fn a_jbig2_page_past_the_decoded_image_limit_is_a_resource_limit_error() {
    // 70,000 x 70,000 pixels is 612 MB at one bit a pixel.
    match decoded(70_000, 70_000) {
        Err(crate::error::Error::ResourceLimit(message)) => {
            assert!(message.contains("268435456"), "{message}");
        },
        other => panic!("a page of 612 MB must be a resource limit, got {other:?}"),
    }
    // 8,000 x 8,000 pixels is 8 MB.
    decoded(8_000, 8_000).unwrap();
}
