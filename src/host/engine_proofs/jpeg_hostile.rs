//! A JPEG whose headers lie, or whose colour is not the common one, ends in
//! the pixels libjpeg would give or in a typed error, never in a panic.
//!
//! Dart batteries cannot write these: every fixture they decode comes from an
//! encoder that writes a plain JFIF file.

use crate::document::PdfDocument;
use crate::extractors::images::extract_image_from_xobject_at;
use crate::extractors::ImageData;
use crate::host::images::dct::Jpeg;
use crate::object::ObjectRef;
use jpeg_encoder::{ColorType, Encoder};
use std::io::{Cursor, Read};

use super::support::{pdf_from_objects, stream_object};

const W: usize = 64;
const H: usize = 48;

fn picture(channels: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(W * H * channels);
    for y in 0..H {
        for x in 0..W {
            let ramp = (x * 3 + y) as u8;
            match channels {
                1 => out.push(ramp),
                _ => out.extend_from_slice(&[ramp, (y * 5) as u8, (255 - x * 3) as u8]),
            }
        }
    }
    out
}

fn encode(channels: usize, progressive: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, 85);
    encoder.set_progressive(progressive);
    let color = if channels == 1 { ColorType::Luma } else { ColorType::Rgb };
    encoder.encode(&picture(channels), W as u16, H as u16, color).unwrap();
    out
}

/// The segments of a JPEG up to its first scan header, as `(marker, payload)`,
/// and the offset of that header.
fn segments(jpeg: &[u8]) -> (Vec<(u8, Vec<u8>)>, usize) {
    let mut at = 2;
    let mut out = Vec::new();
    loop {
        let marker = jpeg[at + 1];
        if marker == 0xDA {
            return (out, at);
        }
        let len = usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
        out.push((marker, jpeg[at + 4..at + 2 + len].to_vec()));
        at += 2 + len;
    }
}

fn marked(marker: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0xFF, marker];
    out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn image_document(jpeg: &[u8], space: &str, parms: &str) -> PdfDocument {
    PdfDocument::from_bytes(pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>\nendobj\n".to_vec(),
        stream_object(
            4,
            &format!(
                "/Type /XObject /Subtype /Image /Width {W} /Height {H} /ColorSpace {space} \
                 /BitsPerComponent 8 /Filter /DCTDecode {parms}"
            ),
            jpeg,
        ),
    ]))
    .unwrap()
}

/// The samples the extractor decodes from the image of [`image_document`].
fn extracted(doc: &PdfDocument) -> crate::error::Result<Vec<u8>> {
    let object = doc.load_object(ObjectRef::new(4, 0))?;
    let image = extract_image_from_xobject_at(Some(doc), &object, None, None, None)?;
    match image.data() {
        ImageData::Raw { pixels, .. } => Ok(pixels.clone()),
        other => panic!("not decoded: {other:?}"),
    }
}

/// A scan header naming five components, or one component twice, is refused:
/// the decoder keeps a predictor per component.
#[test]
fn a_scan_header_that_lies_about_its_components_is_refused() {
    let jpeg = encode(3, false);
    let (_, scan) = segments(&jpeg);
    let after = scan + 2 + usize::from(u16::from_be_bytes([jpeg[scan + 2], jpeg[scan + 3]]));
    for (name, header) in [
        ("five components", vec![5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 63, 0]),
        ("one component twice", vec![3, 0, 0, 0, 0, 1, 0x11, 0, 63, 0]),
    ] {
        let mut hostile = jpeg[..scan].to_vec();
        hostile.extend(marked(0xDA, &header));
        hostile.extend_from_slice(&jpeg[after..]);
        let open = || Ok(Box::new(Cursor::new(hostile.clone())) as Box<dyn Read>);
        assert!(Jpeg::read_with(&open).is_err(), "{name}: read");
        assert!(extracted(&image_document(&hostile, "/DeviceRGB", "")).is_err(), "{name}: decoded");
    }
}

/// Every single-byte change of a small JPEG's headers ends in pixels or an
/// error.
#[test]
fn no_change_of_a_jpeg_header_byte_panics() {
    for progressive in [false, true] {
        let mut jpeg = Vec::new();
        let mut encoder = Encoder::new(&mut jpeg, 80);
        encoder.set_progressive(progressive);
        encoder.encode(&picture(3)[..24 * 16 * 3], 24, 16, ColorType::Rgb).unwrap();
        let (_, scan) = segments(&jpeg);
        for at in 2..scan + 14 {
            for value in [0u8, 1, 2, 3, 4, 5, 0x11, 0x44, 0x7F, 0x80, 0xC0, 0xC2, 0xD9, 0xDA, 0xFF] {
                let mut mutated = jpeg.clone();
                mutated[at] = value;
                let open = || Ok(Box::new(Cursor::new(mutated.clone())) as Box<dyn Read>);
                let Ok(parsed) = Jpeg::read_with(&open) else { continue };
                let (w, h) = parsed.size();
                if parsed.has_pixels() && u64::from(w) * u64::from(h) < 1 << 20 {
                    let _ = parsed.samples(&open, None);
                }
            }
        }
    }
}
