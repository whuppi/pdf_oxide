//! A file placed as an image is shown as every image viewer shows it: its
//! EXIF orientation turns the placement, and an Adobe CMYK JPEG is not drawn
//! as its negative.
//!
//! Dart can place these, but cannot write every one of the eight orientations
//! or a CMYK JPEG, and reading the drawn pixels against the tag is only
//! possible here.

#![cfg(all(feature = "rendering", feature = "test-support"))]

use crate::cancel::CancelCheck;
use crate::host::positioned_write::CountingWriter;
use crate::host::probe::build_image_page;
use crate::rendering::{render_page, RenderOptions};
use crate::PdfDocument;
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const WHITE: [u8; 3] = [255, 255, 255];

/// A picture of `w` x `h` in four quadrants: red, green over blue, white.
fn quadrants(w: usize, h: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for y in 0..h {
        for x in 0..w {
            out.extend_from_slice(match (x < w / 2, y < h / 2) {
                (true, true) => &RED,
                (false, true) => &GREEN,
                (true, false) => &BLUE,
                (false, false) => &WHITE,
            });
        }
    }
    out
}

fn jpeg(pixels: &[u8], w: u16, h: u16) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, 95);
    encoder.set_sampling_factor(SamplingFactor::R_4_4_4);
    encoder.encode(pixels, w, h, ColorType::Rgb).unwrap();
    out
}

/// A TIFF block holding the one tag, as an EXIF segment or a PNG `eXIf` chunk
/// holds it.
fn exif(orientation: u16, big_endian: bool) -> Vec<u8> {
    let put16 = |v: u16| if big_endian { v.to_be_bytes() } else { v.to_le_bytes() };
    let put32 = |v: u32| if big_endian { v.to_be_bytes() } else { v.to_le_bytes() };
    let mut out = if big_endian { b"MM".to_vec() } else { b"II".to_vec() };
    out.extend(put16(42));
    out.extend(put32(8));
    out.extend(put16(1));
    out.extend(put16(0x0112));
    out.extend(put16(3));
    out.extend(put32(1));
    out.extend(put16(orientation));
    out.extend([0, 0]);
    out.extend(put32(0));
    out
}

fn with_exif_jpeg(jpeg: &[u8], orientation: u16, big_endian: bool) -> Vec<u8> {
    let mut segment = b"Exif\0\0".to_vec();
    segment.extend(exif(orientation, big_endian));
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
    out.extend(((segment.len() + 2) as u16).to_be_bytes());
    out.extend(segment);
    out.extend_from_slice(&jpeg[2..]);
    out
}

fn png(pixels: &[u8], w: u32, h: u32, orientation: u16) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, w, h);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_chunk(png::chunk::eXIf, &exif(orientation, false)).unwrap();
        writer.write_image_data(pixels).unwrap();
    }
    out
}

/// The page `builderAddImagePage` makes of `image`, rendered one pixel a point:
/// its size and the colour at the middle of each quadrant, top left, top right,
/// bottom left, bottom right.
fn shown(image: Vec<u8>) -> ((u32, u32), [[u8; 3]; 4]) {
    let mut writer = CountingWriter::new(Vec::new());
    build_image_page(image, &mut writer, &CancelCheck::none()).unwrap();
    let doc = PdfDocument::from_bytes(writer.into_inner()).unwrap();
    let rendered = render_page(&doc, 0, &RenderOptions::with_dpi(72)).unwrap();
    let img = image::load_from_memory(&rendered.data).unwrap().to_rgb8();
    let (w, h) = img.dimensions();
    let at = |x: u32, y: u32| img.get_pixel(x, y).0;
    (
        (w, h),
        [at(w / 4, h / 4), at(3 * w / 4, h / 4), at(w / 4, 3 * h / 4), at(3 * w / 4, 3 * h / 4)],
    )
}

/// Which of the picture's four colours each of `seen` is nearest to.
fn named(seen: [[u8; 3]; 4]) -> [char; 4] {
    seen.map(|c| {
        [(RED, 'R'), (GREEN, 'G'), (BLUE, 'B'), (WHITE, 'W')]
            .into_iter()
            .min_by_key(|(want, _)| want.iter().zip(c).map(|(&a, b)| u32::from(a.abs_diff(b))).sum::<u32>())
            .unwrap()
            .1
    })
}

/// Each EXIF orientation turns the placement as viewers turn the picture, for
/// a JPEG of either byte order and a PNG: the page is the picture's size on
/// screen, and the file's bytes are never re-encoded.
#[test]
fn every_orientation_places_an_image_as_it_is_shown() {
    let (w, h) = (64usize, 32usize);
    let pixels = quadrants(w, h);
    let base = jpeg(&pixels, w as u16, h as u16);
    let table = [
        (1, "RGBW", (64, 32)),
        (2, "GRWB", (64, 32)),
        (3, "WBGR", (64, 32)),
        (4, "BWRG", (64, 32)),
        (5, "RBGW", (32, 64)),
        (6, "BRWG", (32, 64)),
        (7, "WGBR", (32, 64)),
        (8, "GWRB", (32, 64)),
    ];
    for (orientation, want, size) in table {
        for (name, image) in [
            ("jpeg le", with_exif_jpeg(&base, orientation, false)),
            ("jpeg be", with_exif_jpeg(&base, orientation, true)),
            ("png", png(&pixels, w as u32, h as u32, orientation)),
        ] {
            let (got_size, got) = shown(image);
            assert_eq!(got_size, size, "{name} {orientation}: the page");
            let got: String = named(got).iter().collect();
            assert_eq!(got, want, "{name} {orientation}");
        }
    }
}

/// An image stamp is turned like a page image, in the rectangle the caller
/// gives.
#[test]
fn an_image_stamp_is_turned_as_its_file_says() {
    let pixels = quadrants(64, 32);
    let base = jpeg(&pixels, 64, 32);
    let page = crate::host::engine_proofs::support::pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 32 64] >>\nendobj\n".to_vec(),
    ]);
    let mut editor = crate::editor::DocumentEditor::from_bytes(page).unwrap();
    crate::host::dispatch::edit_add_image_stamp(
        &mut editor,
        &[0],
        crate::host::image_embed::ImageBytes::Whole(with_exif_jpeg(&base, 6, false)),
        0.0,
        0.0,
        32.0,
        64.0,
        1.0,
    )
    .unwrap();
    let doc = PdfDocument::from_bytes(editor.save_to_bytes().unwrap()).unwrap();
    let rendered = render_page(&doc, 0, &RenderOptions::with_dpi(72)).unwrap();
    let img = image::load_from_memory(&rendered.data).unwrap().to_rgb8();
    let at = |x: u32, y: u32| img.get_pixel(x, y).0;
    let got: String = named([at(8, 16), at(24, 16), at(8, 48), at(24, 48)]).iter().collect();
    assert_eq!(got, "BRWG");
}

/// A page of 200 x 200 that draws a 2 x 2 image of four colours turned as
/// `orientation` says, at (50, 60).
fn turned_image_page(orientation: u8) -> Vec<u8> {
    let (w, h) = if orientation >= 5 { (32.0, 64.0) } else { (64.0, 32.0) };
    let [a, b, c, d, e, f] = crate::writer::oriented_matrix(orientation, 50.0, 60.0, w, h);
    let content = format!("q {a} {b} {c} {d} {e} {f} cm /Im0 Do Q");
    let samples: Vec<u8> = [RED, GREEN, BLUE, WHITE].concat();
    crate::host::engine_proofs::support::pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] \
          /Resources << /XObject << /Im0 5 0 R >> >> /Contents 4 0 R >>\nendobj\n"
            .to_vec(),
        crate::host::engine_proofs::support::stream_object(4, "", content.as_bytes()),
        crate::host::engine_proofs::support::stream_object(
            5,
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8",
            &samples,
        ),
    ])
}

fn raster(pdf: Vec<u8>) -> image::RgbImage {
    let doc = PdfDocument::from_bytes(pdf).unwrap();
    let rendered = render_page(&doc, 0, &RenderOptions::with_dpi(72)).unwrap();
    image::load_from_memory(&rendered.data).unwrap().to_rgb8()
}

/// A listed image's bounds are the box of what is drawn: set as they are, the
/// page renders pixel for pixel as it did, and moved by ten points the picture
/// moves by ten points, however it is turned.
#[test]
fn the_bounds_of_a_turned_image_are_the_box_that_is_drawn() {
    for orientation in 1..=8u8 {
        let (w, h) = if orientation >= 5 { (32.0, 64.0) } else { (64.0, 32.0) };
        let source = turned_image_page(orientation);
        let before = raster(source.clone());
        let mut editor = crate::editor::DocumentEditor::from_bytes(source.clone()).unwrap();
        let listed = editor.get_page_image_placements(0).unwrap();
        assert_eq!(listed[0].bounds, [50.0, 60.0, w, h], "orientation {orientation}");
        let [x, y, bw, bh] = listed[0].bounds;
        editor.set_image_bounds(0, "Im0", x, y, bw, bh).unwrap();
        assert!(raster(editor.save_to_bytes().unwrap()) == before, "{orientation}: set as listed");

        let mut editor = crate::editor::DocumentEditor::from_bytes(source).unwrap();
        editor.set_image_bounds(0, "Im0", x + 10.0, y + 10.0, bw, bh).unwrap();
        let after = raster(editor.save_to_bytes().unwrap());
        // Ten points right and ten up, at one pixel a point.
        for (px, py, was) in before.enumerate_pixels() {
            if px + 10 < 200 && py >= 10 {
                assert_eq!(after.get_pixel(px + 10, py - 10), was, "{orientation}: ({px}, {py})");
            }
        }
    }
}

/// A CMYK JPEG with an Adobe marker stores its inks inverted: the page says so
/// with `/Decode`, and pure cyan renders cyan.
#[test]
fn an_adobe_cmyk_jpeg_of_pure_cyan_renders_cyan() {
    let pixels: Vec<u8> = [255u8, 0, 0, 0].repeat(16 * 16);
    let mut out = Vec::new();
    Encoder::new(&mut out, 95).encode(&pixels, 16, 16, ColorType::Cmyk).unwrap();
    let (_, seen) = shown(out);
    let [r, g, b] = seen[0];
    assert!(r < 90 && g > 150 && b > 200, "not cyan: {:?}", seen[0]);
}

/// A frame this engine cannot put in a PDF is refused, not embedded as eight
/// bit colour.
#[test]
fn a_twelve_bit_or_two_component_jpeg_is_refused() {
    let base = jpeg(&quadrants(16, 16), 16, 16);
    let frame = base.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
    for (name, at, value) in [("twelve bit", frame + 4, 12u8), ("two components", frame + 9, 2)] {
        let mut bad = base.clone();
        bad[at] = value;
        let mut writer = CountingWriter::new(Vec::new());
        let got = build_image_page(bad, &mut writer, &CancelCheck::none());
        assert!(got.is_err(), "{name}: embedded");
    }
}
