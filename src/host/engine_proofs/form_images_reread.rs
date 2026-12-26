//! A form whose images are too large for the budget of the form image cache is
//! read once for a page that draws it many times, not once for each draw, and
//! nothing over that budget is held once the page's images are returned.

use super::filter_readers::HELD;
use super::own_process::alone;
use super::support::{pdf_from_objects, stream_object};
use crate::document::PdfDocument;
use std::io::Write as _;
use std::sync::atomic::Ordering;

/// The side of each image: its 3 MB of pixels are over the budget of the
/// document's cache and within what a page holds.
const SIDE: usize = 1000;

fn plain(id: usize, body: String) -> Vec<u8> {
    format!("{id} 0 obj\n{body}\nendobj\n").into_bytes()
}

/// A file of `pages` pages, page `p` drawing `forms_of(p)` in turn, `draws`
/// times each at places of their own. Form `i` draws an image of its own.
fn document(side: usize, pages: usize, forms: usize, draws: usize, forms_of: impl Fn(usize) -> Vec<usize>) -> Vec<u8> {
    let form_at = |i: usize| 3 + 2 * i;
    let page_at = |p: usize| 3 + 2 * forms + 2 * p;
    let kids: String = (0..pages).map(|p| format!("{} 0 R ", page_at(p))).collect();
    let mut objects = vec![
        plain(1, "<< /Type /Catalog /Pages 2 0 R >>".into()),
        plain(2, format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>")),
    ];
    for i in 0..forms {
        let at = form_at(i);
        objects.push(stream_object(
            at as u32,
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
                 /Resources << /XObject << /Im {} 0 R >> >>",
                at + 1
            ),
            b"q 100 0 0 100 0 0 cm /Im Do Q",
        ));
        let mut pixels = vec![0u8; side * side * 3];
        pixels[..8].copy_from_slice(&(i as u64).to_le_bytes());
        let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        packed.write_all(&pixels).unwrap();
        objects.push(stream_object(
            at as u32 + 1,
            &format!(
                "/Type /XObject /Subtype /Image /Width {side} /Height {side} \
                 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode"
            ),
            &packed.finish().unwrap(),
        ));
    }
    for p in 0..pages {
        let shown = forms_of(p);
        let names: String = shown.iter().map(|&i| format!("/Fm{i} {} 0 R ", form_at(i))).collect();
        let content: String = (0..draws)
            .flat_map(|_| shown.iter())
            .enumerate()
            .map(|(at, i)| format!("q 1 0 0 1 {} {} cm /Fm{i} Do Q\n", at % 25 * 20, at / 25 * 3))
            .collect();
        objects.push(plain(
            page_at(p),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
                 /Resources << /XObject << {names}>> >> /Contents {} 0 R >>",
                page_at(p) + 1
            ),
        ));
        objects.push(stream_object(page_at(p) as u32 + 1, "", content.as_bytes()));
    }
    pdf_from_objects(&objects)
}

/// The forms read for their images by extracting those of each of two pages,
/// each draw giving an image.
fn reads(side: usize, forms: usize, draws: usize) -> usize {
    let all = |_| (0..forms).collect::<Vec<_>>();
    let doc = PdfDocument::from_bytes(document(side, 2, forms, draws, all)).unwrap();
    for p in 0..2 {
        assert_eq!(doc.extract_images(p).unwrap().len(), forms * draws, "page {p}");
    }
    doc.form_image_reads()
}

/// One form over the budget, drawn twenty times on each of two pages, is read
/// once for each page. No Dart battery can observe this: the images are the
/// same however often the form is read.
#[test]
fn a_form_over_the_budget_is_read_once_for_a_page() {
    assert_eq!(reads(SIDE, 1, 20), 2);
}

/// Two forms over the budget, drawn in turn. No Dart battery can observe this:
/// the images are the same however often the forms are read.
#[test]
fn two_forms_over_the_budget_in_turn_are_read_once_each_for_a_page() {
    assert_eq!(reads(SIDE, 2, 10), 4);
}

/// A form whose image is over what a page holds, 8.7 MB of pixels, is read at
/// each draw. No Dart battery can observe this: the images are the same.
#[test]
fn a_form_past_the_pages_hold_is_read_at_each_draw() {
    assert_eq!(reads(1700, 1, 5), 10);
}

/// What a page held for its draws is gone once its images are returned: the
/// process keeps no 3 MB image of it. It runs in a process of its own, since
/// the counter counts every thread. No Dart battery can observe this: the
/// allocator counter is the engine's own.
#[test]
fn a_page_leaves_no_large_form_behind() {
    alone(module_path!(), "a_page_leaves_no_large_form_behind", || {
        let one = |_| vec![0];
        let doc = PdfDocument::from_bytes(document(SIDE, 1, 1, 20, one)).unwrap();
        let base = HELD.load(Ordering::Relaxed);
        drop(doc.extract_images(0).unwrap());
        let grew = HELD.load(Ordering::Relaxed).saturating_sub(base);
        println!("after a page that drew a 3 MB form: {grew} bytes more held");
        assert!(grew < 1024 * 1024, "the page left {grew} bytes behind");
    });
}
