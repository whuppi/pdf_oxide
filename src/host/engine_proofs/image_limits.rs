//! Proofs that no image's declared size decides how much is allocated: each
//! path refuses a size past the expansion limit with the resource-limit error.
//! No Dart battery can observe these: each would have to hold the gigabytes it
//! is refusing to prove they were not asked for.

use super::support::{pdf_from_objects, stream_object};
use crate::document::PdfDocument;
use crate::error::Error;
use crate::extractors::images::extract_image_from_xobject;
use crate::object::{Object, ObjectRef};

/// A document whose object 4 is a stream of `dict` and `data`.
fn holding(dict: &str, data: &[u8]) -> (PdfDocument, Object) {
    let doc = PdfDocument::from_bytes(pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>\nendobj\n".to_vec(),
        stream_object(4, dict, data),
    ]))
    .expect("opens");
    let object = doc.load_object(ObjectRef::new(4, 0)).expect("loads");
    (doc, object)
}

fn zlib(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(data).expect("compresses");
    z.finish().expect("finishes")
}

fn refused<T>(result: crate::error::Result<T>, what: &str) {
    match result {
        Err(Error::ResourceLimit(_)) => {},
        Err(other) => panic!("{what}: expected the resource limit, got {other:?}"),
        Ok(_) => panic!("{what}: expected the resource limit, got an image"),
    }
}

fn extracted(dict: &str, data: &[u8]) -> crate::error::Result<()> {
    let (doc, object) = holding(&format!("/Type /XObject /Subtype /Image {dict}"), data);
    extract_image_from_xobject(Some(&doc), &object, None, None).map(|_| ())
}

/// No Dart battery sees it: the raster it refuses is 1.2 GB.
#[test]
fn a_raw_image_past_the_limit_is_refused_wide_or_tall() {
    let data = zlib(&[0; 16]);
    let wide = "/Width 400000000 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode";
    refused(extracted(wide, &data), "one row of 400 million pixels");
    let tall = "/Width 40000 /Height 40000 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode";
    refused(extracted(tall, &data), "1.6 billion pixels");
}

/// No Dart battery sees it: the raster it refuses is 1.6 GB.
#[test]
fn a_fax_page_past_the_limit_is_refused() {
    let dict = "/Width 40000 /Height 40000 /ColorSpace /DeviceGray /BitsPerComponent 1 \
                /Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns 40000 >>";
    refused(extracted(dict, &[0; 16]), "a fax page of 1.6 billion pixels");
}

/// No Dart battery sees it: the row it refuses is past a gigabyte.
#[test]
fn a_predictor_row_past_the_limit_is_refused() {
    let dict = "/Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns 1200000000 >>";
    let (_, object) = holding(dict, &zlib(&[0; 16]));
    refused(object.decode_stream_data(), "a predictor row of 1.2 GB");
}

#[cfg(feature = "rendering")]
/// No Dart battery sees it: the raster it refuses is 1.2 GB.
#[test]
fn a_jpeg_frame_past_the_limit_is_refused() {
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 80)
        .encode(&[128; 8 * 8 * 3], 8, 8, jpeg_encoder::ColorType::Rgb)
        .expect("encodes");
    // The frame header's height and width follow its marker, length and precision.
    let sof = jpeg.windows(2).position(|w| w == [0xFF, 0xC0]).expect("a baseline frame");
    for at in [sof + 5, sof + 7] {
        jpeg[at..at + 2].copy_from_slice(&20_000u16.to_be_bytes());
    }
    let (doc, object) = holding(
        "/Type /XObject /Subtype /Image /Width 20000 /Height 20000 /ColorSpace /DeviceRGB \
         /BitsPerComponent 8 /Filter /DCTDecode",
        &jpeg,
    );
    // The decoding entry the lanes use; the library one hands the file back.
    let decoded = crate::extractors::images::extract_image_from_xobject_at(Some(&doc), &object, None, None, None);
    refused(decoded, "a JPEG frame of 20,000 squared");
    // The library entry hands the file back; decoding that file is refused too.
    let file = extract_image_from_xobject(Some(&doc), &object, None, None).expect("the file as it is");
    refused(file.to_dynamic_image(), "decoding the file of 20,000 squared");
}

#[cfg(feature = "rendering")]
/// No Dart battery sees it: the raster it refuses is past a gigabyte.
#[test]
fn a_cmyk_jpeg_frame_past_the_limit_is_refused() {
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 80)
        .encode(&[128; 8 * 8 * 4], 8, 8, jpeg_encoder::ColorType::Cmyk)
        .expect("encodes");
    let sof = jpeg.windows(2).position(|w| w == [0xFF, 0xC0]).expect("a baseline frame");
    for at in [sof + 5, sof + 7] {
        jpeg[at..at + 2].copy_from_slice(&16_385u16.to_be_bytes());
    }
    // The scan is left out: a decoder that allocates and then reads finds no data.
    let sos = jpeg.windows(2).position(|w| w == [0xFF, 0xDA]).expect("a scan");
    jpeg.truncate(sos + 16);
    refused(crate::extractors::images::decode_cmyk_jpeg_to_rgb(&jpeg), "CMYK to RGB");
    refused(crate::extractors::images::decode_cmyk_jpeg_to_raw_cmyk(&jpeg), "CMYK samples");
    refused(crate::extractors::images::decode_cmyk_jpeg_to_rgb_with_profile(&jpeg, None), "CMYK with a profile");
}

#[cfg(all(feature = "rendering", feature = "jpeg2000"))]
/// No Dart battery sees it: the raster it refuses is past a gigabyte.
#[test]
fn a_jpx_frame_past_the_limit_is_refused() {
    let mut jp2 = include_bytes!("../../../tests/fixtures/jpx/sample_gray.jp2").to_vec();
    let size = |jp2: &mut Vec<u8>, at: usize| jp2[at..at + 4].copy_from_slice(&40_000u32.to_be_bytes());
    // The image header box of the container: height, then width.
    let ihdr = jp2.windows(4).position(|w| w == b"ihdr").expect("an image header box");
    size(&mut jp2, ihdr + 4);
    size(&mut jp2, ihdr + 8);
    // The codestream's SIZ: marker, length, capabilities, the image and tile sizes.
    let siz = jp2.windows(2).position(|w| w == [0xFF, 0x51]).expect("a size marker");
    size(&mut jp2, siz + 6);
    size(&mut jp2, siz + 10);
    size(&mut jp2, siz + 22);
    size(&mut jp2, siz + 26);
    refused(crate::decoders::jpx::decode_jpx_at(&jp2, None), "a JPX frame of 40,000 squared");
}

/// No Dart battery sees it: the row it refuses is past a gigabyte.
#[test]
fn a_row_cursor_over_a_row_past_the_limit_is_refused() {
    let (doc, object) = holding(
        "/Type /XObject /Subtype /Image /Width 400000000 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8",
        &[0; 16],
    );
    let Object::Stream { dict, .. } = &object else { panic!("a stream") };
    refused(
        crate::extractors::images::row_geometry(Some(&doc), dict, None),
        "a row of 1.2 GB",
    );
}

#[cfg(feature = "rendering")]
/// No Dart battery sees it: the mask it refuses is 1.25 GB.
#[test]
fn a_stencil_mask_past_the_limit_is_refused() {
    let (doc, object) = holding(
        "/Type /XObject /Subtype /Image /ImageMask true /Width 100000 /Height 100000 \
         /BitsPerComponent 1 /Filter /JBIG2Decode",
        &[0; 16],
    );
    refused(
        crate::host::images::stream::ImageRows::open_stencil(&doc, &object).map(|_| ()),
        "a stencil of 10 billion pixels",
    );
}

/// No Dart battery sees it: the raster it refuses is 1.2 GB.
#[cfg(feature = "rendering")]
#[test]
fn the_row_reader_refuses_a_raster_past_the_limit() {
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 80)
        .encode(&[128; 8 * 8 * 3], 8, 8, jpeg_encoder::ColorType::Rgb)
        .expect("encodes");
    let sof = jpeg.windows(2).position(|w| w == [0xFF, 0xC0]).expect("a baseline frame");
    for at in [sof + 5, sof + 7] {
        jpeg[at..at + 2].copy_from_slice(&20_000u16.to_be_bytes());
    }
    let open = || Ok(Box::new(std::io::Cursor::new(jpeg.clone())) as Box<dyn std::io::Read>);
    let frame = crate::host::images::dct::Jpeg::read_with(&open).expect("headers");
    // A decode that starts anyway is cancelled at its second row.
    let check = crate::cancel::CancelCheck::tripping_at(2);
    let _job = crate::cancel::enter(&check);
    refused(frame.samples(&open, None), "the whole raster of 20,000 squared");
}
