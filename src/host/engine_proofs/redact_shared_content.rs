//! What becomes of the source's content streams when a page is redacted: they
//! leave the file, except the ones another page still draws. A stream the
//! redacted page alone drew is written under no save option, however the page
//! named it.

use super::redact_path_save::{assert_absent_everywhere, save, RED};
use super::redact_save::{obj, stream, write_pdf, DPI};
use super::support::open_editor_from_bytes;
use crate::rendering::{render_page, RenderOptions};
use crate::PdfDocument;

const BOX: [f32; 4] = [15.0, 135.0, 130.0, 170.0];

/// Two pages whose `/Contents` are `first` and `second`.
fn two_pages(first: &str, second: &str, extra: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    let page = |id: u32, contents: &str| {
        obj(
            id,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] \
                 /Resources << /Font << /F1 5 0 R >> >> /Contents {contents} >>"
            ),
        )
    };
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
        page(3, first),
        page(4, second),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ];
    objects.extend(extra);
    write_pdf(&objects)
}

fn redact(source: &[u8], garbage_collect: bool) -> Vec<u8> {
    let mut editor = open_editor_from_bytes(source, "redact_shared_content");
    editor.add_redaction(0, BOX, Some(RED)).unwrap();
    let report = editor.apply_redactions_destructive(Default::default()).unwrap();
    assert!(report.glyphs_removed > 0);
    save(&mut editor, garbage_collect)
}

fn text(bytes: &[u8], page: usize) -> String {
    PdfDocument::from_bytes(bytes.to_vec()).unwrap().extract_text(page).unwrap()
}

fn pixels(bytes: &[u8], page: usize) -> Vec<u8> {
    let doc = PdfDocument::from_bytes(bytes.to_vec()).unwrap();
    render_page(&doc, page, &RenderOptions::with_dpi(DPI)).unwrap().data
}

const SECRET: &[u8] = b"BT /F1 12 Tf 1 0 0 1 20 150 Tm (TOPSECRET) Tj 1 0 0 1 20 60 Tm (PUBLIC) Tj ET\n";
const HEADER: &[u8] = b"BT /F1 12 Tf 1 0 0 1 20 280 Tm (HEADER) Tj ET\n";

/// A page that draws the stream of the redacted page goes on drawing it.
#[test]
fn a_page_that_shares_the_content_of_a_redacted_page_keeps_it() {
    let source = two_pages("6 0 R", "6 0 R", vec![stream(6, SECRET)]);
    for garbage_collect in [true, false] {
        let out = redact(&source, garbage_collect);
        let first = text(&out, 0);
        assert!(!first.contains("SECRET") && first.contains("PUBLIC"), "gc={garbage_collect}: {first}");
        assert!(text(&out, 1).contains("TOPSECRET"), "gc={garbage_collect}");
        assert!(pixels(&out, 1) == pixels(&source, 1), "gc={garbage_collect}: the other page changed");
    }
}

/// The streams of a `/Contents` array that is an object of its own go with it.
#[test]
fn the_streams_of_an_indirect_content_array_leave_the_file() {
    let source = two_pages(
        "9 0 R",
        "8 0 R",
        vec![
            stream(6, SECRET),
            stream(8, b"BT /F1 12 Tf 20 60 Td (OTHER) Tj ET\n"),
            obj(9, "[6 0 R]"),
        ],
    );
    for garbage_collect in [true, false] {
        let out = redact(&source, garbage_collect);
        assert_absent_everywhere(&out, b"SECRET", garbage_collect);
        assert!(text(&out, 0).contains("PUBLIC") && text(&out, 1).contains("OTHER"));
    }
}

/// An image only a form under the box drew goes with the form.
#[test]
fn what_only_a_dropped_form_draws_leaves_the_file() {
    let form = super::support::stream_object(
        6,
        "/Type /XObject /Subtype /Form /BBox [0 0 40 20] /Resources << /XObject << /Im0 7 0 R >> >>",
        b"q 40 0 0 20 0 0 cm /Im0 Do Q\n",
    );
    let image = super::support::stream_object(
        7,
        "/Type /XObject /Subtype /Image /Width 6 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
        b"SECRET",
    );
    let source = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] \
             /Resources << /XObject << /Fm0 6 0 R >> >> /Contents 4 0 R >>",
        ),
        stream(4, b"q 1 0 0 1 40 145 cm /Fm0 Do Q\n"),
        (6, form),
        (7, image),
    ]);
    for garbage_collect in [true, false] {
        let mut editor = open_editor_from_bytes(&source, "redact_dropped_form");
        editor.add_redaction(0, BOX, Some(RED)).unwrap();
        editor.apply_redactions_destructive(Default::default()).unwrap();
        let out = save(&mut editor, garbage_collect);
        assert_absent_everywhere(&out, b"SECRET", garbage_collect);
    }
}

/// A header two pages share stays for the page that is not redacted, and the
/// stream only the redacted page drew goes.
#[test]
fn a_header_stream_two_pages_share_stays_and_the_secret_goes() {
    for (first, extra) in [
        ("[7 0 R 6 0 R]", None),
        ("9 0 R", Some(obj(9, "[7 0 R 6 0 R]"))),
        ("9 0 R", Some(obj(9, "[7 0 R 10 0 R]"))),
    ] {
        let mut objects =
            vec![stream(6, SECRET), stream(7, HEADER), stream(8, b"BT /F1 12 Tf 20 60 Td (OTHER) Tj ET\n")];
        if let Some(array) = extra {
            // The last case names the secret through one more object.
            if array.1.windows(4).any(|w| w == b"10 0") {
                objects[0] = stream(10, SECRET);
            }
            objects.push(array);
        }
        let source = two_pages(first, "[7 0 R 8 0 R]", objects);
        for garbage_collect in [true, false] {
            let out = redact(&source, garbage_collect);
            let case = format!("{first}, gc={garbage_collect}");
            assert_absent_everywhere(&out, b"SECRET", garbage_collect);
            assert!(text(&out, 0).contains("HEADER"), "{case}");
            let other = text(&out, 1);
            assert!(other.contains("HEADER") && other.contains("OTHER"), "{case}: {other}");
            assert!(pixels(&out, 1) == pixels(&source, 1), "{case}: the other page changed");
        }
    }
}
