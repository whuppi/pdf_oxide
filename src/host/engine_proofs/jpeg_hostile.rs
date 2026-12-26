//! A JPEG whose headers lie, or whose colour is not the common one, ends in
//! the pixels libjpeg would give or in a typed error, never in a panic.
//!
//! Dart batteries cannot write these: every fixture they decode comes from an
//! encoder that writes a plain JFIF file.

use crate::document::PdfDocument;
use crate::extractors::images::extract_image_from_xobject_at;
use crate::extractors::ImageData;
#[cfg(feature = "rendering")]
use crate::host::images::dct::Jpeg;
use crate::object::ObjectRef;
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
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

/// The planes of [`picture`] stored as a JPEG's components with no colour
/// conversion, at full chroma.
fn stored_planes() -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, 95);
    encoder.set_sampling_factor(SamplingFactor::R_4_4_4);
    encoder.encode(&picture(3), W as u16, H as u16, ColorType::Ycbcr).unwrap();
    out
}

/// The planes of the fixture and the JPEG that stores them unconverted.
pub(super) fn planes_and_stored() -> (Vec<u8>, Vec<u8>) {
    (picture(3), stored_planes())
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

/// A three-component JPEG with its component ids renamed, its JFIF marker kept
/// or dropped, and an Adobe marker of the given transform or none.
pub(super) fn retagged(jpeg: &[u8], ids: [u8; 3], jfif: bool, adobe: Option<u8>) -> Vec<u8> {
    let (head, scan) = segments(jpeg);
    let mut out = vec![0xFF, 0xD8];
    if jfif {
        out.extend(marked(0xE0, b"JFIF\0\x01\x02\0\0\x01\0\x01\0\0"));
    }
    if let Some(transform) = adobe {
        let mut payload = b"Adobe\0\x64\0\0\0\0".to_vec();
        payload.push(transform);
        out.extend(marked(0xEE, &payload));
    }
    for (marker, mut payload) in head {
        match marker {
            0xE0 | 0xEE => continue,
            0xC0 | 0xC2 => {
                for (i, id) in ids.iter().enumerate() {
                    payload[6 + 3 * i] = *id;
                }
            },
            _ => {},
        }
        out.extend(marked(marker, &payload));
    }
    let mut rest = jpeg[scan..].to_vec();
    for (i, id) in ids.iter().enumerate() {
        rest[5 + 2 * i] = *id;
    }
    out.extend(rest);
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

fn mean_difference(a: &[u8], b: &[u8]) -> (u8, f64) {
    assert_eq!(a.len(), b.len());
    let diffs = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y));
    let max = diffs.clone().max().unwrap_or(0);
    (max, diffs.map(f64::from).sum::<f64>() / a.len() as f64)
}

/// The colour of a three-component JPEG is decided as libjpeg decides it, and a
/// PDF's `/ColorTransform` speaks only where no marker does. A JPEG whose
/// components are its R, G and B must come back as the planes it holds.
#[test]
fn the_colour_of_a_jpeg_is_decided_as_libjpeg_decides_it() {
    let planes = picture(3);
    let stored = stored_planes();
    let transform_0 = "/DecodeParms << /ColorTransform 0 >>";
    let kept = [
        ("ids RGB, no marker", retagged(&stored, *b"RGB", false, None), ""),
        ("ColorTransform 0", retagged(&stored, [1, 2, 3], false, None), transform_0),
        ("Adobe transform 0", retagged(&stored, [1, 2, 3], false, Some(0)), ""),
        ("Adobe transform 0, ids RGB", retagged(&stored, *b"RGB", false, Some(0)), ""),
        ("ColorTransform 0 over JFIF", retagged(&stored, [1, 2, 3], true, None), transform_0),
    ];
    for (name, jpeg, parms) in &kept {
        let got = extracted(&image_document(jpeg, "/DeviceRGB", parms)).unwrap();
        let (largest, mean) = mean_difference(&got, &planes);
        assert!(largest <= 8 && mean <= 1.5, "{name}: largest {largest}, mean {mean:.3}");
    }
    let converted = [
        ("ids 123, no marker", retagged(&stored, [1, 2, 3], false, None), ""),
        ("JFIF before the ids", retagged(&stored, *b"RGB", true, None), ""),
        ("Adobe transform 1 before the ids", retagged(&stored, *b"RGB", false, Some(1)), ""),
    ];
    for (name, jpeg, parms) in &converted {
        let got = extracted(&image_document(jpeg, "/DeviceRGB", parms)).unwrap();
        let (_, mean) = mean_difference(&got, &planes);
        assert!(mean > 20.0, "{name}: read as RGB, mean {mean:.3}");
    }
}

/// `djpeg` (libjpeg-turbo) decoded these files, written by `cjpeg`, to the
/// pixels beside them.
#[test]
fn the_colour_of_a_jpeg_matches_djpeg() {
    for (jpeg, ppm) in [
        (&include_bytes!("fixtures/colour_rgb_adobe.jpg")[..], &include_bytes!("fixtures/colour_rgb_adobe.ppm")[..]),
        (&include_bytes!("fixtures/colour_ycc_jfif.jpg")[..], &include_bytes!("fixtures/colour_ycc_jfif.ppm")[..]),
    ] {
        let got = extracted(&image_document(jpeg, "/DeviceRGB", "")).unwrap();
        // A binary PPM: three header lines, then the pixels.
        let pixels = &ppm[ppm.iter().enumerate().filter(|(_, &b)| b == b'\n').nth(2).unwrap().0 + 1..];
        let (largest, mean) = mean_difference(&got, pixels);
        assert!(largest <= 2 && mean < 0.5, "largest {largest}, mean {mean:.3}");
    }
}

#[cfg(feature = "rendering")]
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

#[cfg(feature = "rendering")]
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

#[cfg(feature = "rendering")]
/// A truncated JPEG draws what it holds and leaves the rest flat, as libjpeg
/// does (`jdhuff.c`: an MCU past the end of the data is left zeroed), not
/// noise decoded out of zero bits. With restart intervals the cut file is read
/// the same way, never refused.
#[test]
fn the_rows_past_the_end_of_a_truncated_jpeg_are_flat() {
    for channels in [1, 3] {
        for restart in [0u16, 2] {
            let mut jpeg = Vec::new();
            let mut encoder = Encoder::new(&mut jpeg, 90);
            encoder.set_sampling_factor(SamplingFactor::R_4_4_4);
            if restart > 0 {
                encoder.set_restart_interval(restart);
            }
            let color = if channels == 1 { ColorType::Luma } else { ColorType::Rgb };
            encoder.encode(&picture(channels), W as u16, H as u16, color).unwrap();
            let (_, scan) = segments(&jpeg);
            jpeg.truncate(scan + (jpeg.len() - scan) / 2);
            let open = || Ok(Box::new(Cursor::new(jpeg.clone())) as Box<dyn Read>);
            let samples = Jpeg::read_with(&open).unwrap().samples(&open, None).unwrap();
            let tail = &samples.bytes[samples.bytes.len() - W * 8 * channels..];
            assert!(tail.iter().all(|&s| s == 128), "{channels} channels, restart {restart}");
            assert!(samples.bytes[..W * 8 * channels].iter().any(|&s| s != 128), "{channels} {restart}");
        }
    }
}

/// A reduced decode holds at least the target's samples each way, not on the
/// shorter side only: an image painted wide and low keeps its width.
#[test]
fn a_reduced_decode_covers_the_target_both_ways() {
    let doc = image_document(&encode(3, false), "/DeviceRGB", "");
    let object = doc.load_object(ObjectRef::new(4, 0)).unwrap();
    let image = extract_image_from_xobject_at(Some(&doc), &object, None, None, Some((40, 6))).unwrap();
    assert!(image.width() >= 40 && image.height() >= 6, "{}x{}", image.width(), image.height());
}

/// A four-component file goes to the other decoder, which counts no scans: the
/// limit holds before it, on the samples and on the PNG an office export asks
/// for. No Dart battery can tell the refusal from the decoder's own walk: an
/// export leaves the image out either way.
#[test]
fn a_cmyk_jpeg_of_thousands_of_scans_is_a_limit() {
    let mut jpeg = Vec::new();
    let mut encoder = Encoder::new(&mut jpeg, 80);
    encoder.set_progressive(true);
    encoder.encode(&[0u8; 16 * 16 * 4], 16, 16, ColorType::Cmyk).unwrap();
    let (_, scan) = segments(&jpeg);
    let mut many = jpeg[..scan].to_vec();
    for _ in 0..10_000 {
        many.extend_from_slice(&[0xFF, 0xDA, 0, 8, 1, 0, 0, 0, 0, 0]);
    }
    many.extend_from_slice(&[0xFF, 0xD9]);
    let got = extracted(&image_document(&many, "/DeviceCMYK", ""));
    assert!(matches!(got, Err(crate::error::Error::ResourceLimit(_))), "{:?}", got.map(|p| p.len()));
    // The separations of a render read the samples themselves.
    #[cfg(feature = "rendering")]
    {
        let raw = crate::extractors::images::decode_cmyk_jpeg_to_raw_cmyk(&many);
        assert!(matches!(raw, Err(crate::error::Error::ResourceLimit(_))), "{:?}", raw.map(|p| p.len()));
    }
    let doc = image_document(&many, "/DeviceCMYK", "");
    let object = doc.load_object(ObjectRef::new(4, 0)).unwrap();
    let file = crate::extractors::images::extract_image_from_xobject(Some(&doc), &object, None, None).unwrap();
    let png = file.to_png_bytes();
    assert!(matches!(png, Err(crate::error::Error::ResourceLimit(_))), "{:?}", png.map(|p| p.len()));
}

/// An Adobe transform of 1 on four components is read as YCCK, as libjpeg
/// assumes, and its samples are inverted as every other YCCK's are.
#[test]
fn a_four_component_jpeg_with_transform_one_is_read_as_ycck() {
    let pixels: Vec<u8> = [200u8, 40, 90, 10].repeat(16 * 16);
    let mut jpeg = Vec::new();
    Encoder::new(&mut jpeg, 95).encode(&pixels, 16, 16, ColorType::CmykAsYcck).unwrap();
    let at = jpeg.windows(5).position(|w| w == b"Adobe").unwrap() + 11;
    assert_eq!(jpeg[at], 2);
    let decoded = |jpeg: &[u8]| {
        let doc = image_document(jpeg, "/DeviceCMYK", "");
        extracted(&doc).unwrap()
    };
    let two = decoded(&jpeg);
    jpeg[at] = 1;
    assert_eq!(decoded(&jpeg), two);
}

/// A reduced decode covers the target on both sides while that raster fits the
/// held-raster budget, and otherwise takes the size that reaches one side, never
/// a smaller one: a JPEG painted at its own size is untouched, a huge one on a
/// page keeps its memory, and one painted wide and low gets its width.
#[test]
fn a_reduced_decode_covers_both_sides_while_the_raster_fits() {
    use crate::host::images::{idct_size, TABLE_BYTES};
    assert_eq!(idct_size(4096, 3072, Some((4096, 3072)), 3), 8, "painted at its own size");
    assert_eq!(idct_size(4096, 3072, Some((1275, 1650)), 3), 4, "a huge one on a page: half, as before");
    assert_eq!(idct_size(4000, 4000, Some((1000, 50)), 3), 2, "1000 samples over 1000 pixels");
    // A gray raster of 2048 x 2048 is the budget to the byte.
    assert_eq!(TABLE_BYTES, 2048 * 2048);
    assert_eq!(idct_size(4096, 4096, Some((10, 2048)), 1), 4, "covering fits");
    assert_eq!(idct_size(4097, 4097, Some((10, 2049)), 1), 1, "one byte over: the one-side size");
}

/// No size and target decodes smaller than under the one-side rule: a sweep of
/// sizes no page a battery builds would reach.
#[test]
fn no_target_decodes_smaller_than_the_one_side_rule_gave() {
    use crate::host::images::idct_size;
    let one_side = |w: u32, h: u32, (ww, wh): (u32, u32)| {
        let scaled = |len: u32, n: u32| (len * n - 1) / 8 + 1;
        [1u32, 2, 4].into_iter().find(|&n| scaled(w, n) >= ww || scaled(h, n) >= wh).unwrap_or(8) as usize
    };
    let sizes = [(1, 1), (8, 8), (9, 17), (64, 48), (640, 480), (1000, 4000), (4000, 1000), (4096, 3072),
        (4096, 4096), (8192, 7680), (65_535, 1), (65_535, 65_535)];
    let targets = [(1, 1), (10, 2000), (50, 50), (320, 40), (1000, 50), (1275, 1650), (4096, 3072), (70_000, 70_000)];
    for &(w, h) in &sizes {
        for &want in &targets {
            for channels in [1, 3] {
                let got = idct_size(w, h, Some(want), channels);
                assert!(got >= one_side(w, h, want), "{w}x{h} to {want:?}, {channels}: {got}");
            }
        }
    }
}

#[cfg(feature = "rendering")]
/// A file of many scans opens one decoder each, so past the scans a real file
/// has the image is refused before any of them is opened.
#[test]
fn a_jpeg_of_thousands_of_scans_is_a_limit_before_a_decoder_is_opened() {
    let gray = encode(1, false);
    let (_, scan) = segments(&gray);
    let mut many = gray[..scan].to_vec();
    for _ in 0..10_000 {
        many.extend_from_slice(&[0xFF, 0xDA, 0, 8, 1, 0, 0, 0, 63, 0]);
    }
    let opened = std::cell::Cell::new(0);
    let open = || {
        opened.set(opened.get() + 1);
        Ok(Box::new(Cursor::new(many.clone())) as Box<dyn Read>)
    };
    let refused = Jpeg::read_with(&open).err().expect("refused");
    assert!(matches!(refused, crate::error::Error::ResourceLimit(_)), "{refused:?}");
    assert_eq!(opened.get(), 1);
    let got = extracted(&image_document(&many, "/DeviceGray", ""));
    assert!(matches!(got, Err(crate::error::Error::ResourceLimit(_))), "{got:?}");
}
