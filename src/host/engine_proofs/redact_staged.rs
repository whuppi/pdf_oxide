//! A redaction works on the page as the edits before it left it: what they drew
//! stays where the box does not cover it, goes where it does, and is read with
//! the objects they staged, which the source file does not have. No Dart battery
//! sees it all: what is left in a saved file's streams is not in its text.

use super::redact_path_save::{assert_absent_everywhere, save, RED};
use super::redact_save::{obj, render, write_pdf};
use super::support::{open_editor_from_bytes, stream_object};
use crate::editor::{DocumentEditor, SaveOptions};
use crate::host::dispatch::{
    edit_add_image_stamp, edit_add_stamp, edit_set_image_bounds, edit_watermark, WatermarkPosition,
};
use crate::object::{Object, ObjectRef};
use crate::PdfDocument;
use std::collections::HashMap;

/// `pages` pages that share one content stream and one set of resources: the
/// word SECRET at y 40, PUBLIC at y 270 and a red image at the left edge.
fn source(pages: usize) -> Vec<u8> {
    let content = "q 20 0 0 20 10 200 cm /Im1 Do Q BT /F1 12 Tf 1 0 0 1 100 40 Tm (SECRET) Tj \
                   1 0 0 1 100 270 Tm (PUBLIC) Tj ET\n";
    let kids: Vec<String> = (0..pages).map(|at| format!("{} 0 R", 10 + at)).collect();
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, &format!("<< /Type /Pages /Kids [{}] /Count {pages} >>", kids.join(" "))),
        (4, stream_object(4, "", content.as_bytes())),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman /Encoding /WinAnsiEncoding >>"),
        (
            6,
            stream_object(
                6,
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8",
                &[255, 0, 0],
            ),
        ),
        obj(7, "<< /Font << /F1 5 0 R >> /XObject << /Im1 6 0 R >> >>"),
    ];
    objects.extend((0..pages).map(|at| {
        obj(
            10 + at as u32,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources 7 0 R >>",
        )
    }));
    write_pdf(&objects)
}

/// A small blue image.
fn png() -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(4, 4, image::Rgb([0, 0, 255]))
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

/// The box over SECRET.
const BOX: [f32; 4] = [95.0, 35.0, 160.0, 55.0];

fn mark_under(editor: &mut DocumentEditor, pages: Option<&[usize]>) {
    let centre = WatermarkPosition::Centre;
    edit_watermark(editor, pages, "DRAFT", 40.0, 0.0, 1.0, 0.5, 0.5, 0.5, "background", centre).unwrap();
}

fn redact(editor: &mut DocumentEditor, page: usize) -> usize {
    editor.redact_regions(page, &[BOX], Some(RED), &Default::default(), &crate::cancel::CancelCheck::none())
        .unwrap()
        .glyphs_removed
}

/// Page 0 of `with`, away from the box, looks as page 0 of `without` does.
fn assert_drawn_alike(without: &[u8], with: &[u8], what: &str) {
    let (before, after) = (render(without), render(with));
    let scale = before.width() as f32 / 300.0;
    let differ = before.enumerate_pixels().filter(|(x, y, pixel)| {
        let (px, py) = (*x as f32 / scale, 300.0 - *y as f32 / scale);
        let near = px > BOX[0] - 2.0 && px < BOX[2] + 2.0 && py > BOX[1] - 2.0 && py < BOX[3] + 2.0;
        !near && after.get_pixel(*x, *y).0.iter().zip(pixel.0).any(|(a, b)| a.abs_diff(b) > 40)
    });
    assert_eq!(differ.count(), 0, "{what}: pixels away from the box");
}

/// What `edit` draws before a redaction is drawn after it, its text is read, and
/// the redacted word is nowhere in the file.
fn assert_edit_survives(what: &str, texts: &[&str], edit: impl Fn(&mut DocumentEditor)) {
    let source = source(1);
    for garbage_collect in [true, false] {
        let mut plain = open_editor_from_bytes(&source, "redact_staged");
        edit(&mut plain);
        let without = save(&mut plain, garbage_collect);
        let mut editor = open_editor_from_bytes(&source, "redact_staged");
        edit(&mut editor);
        assert_eq!(redact(&mut editor, 0), 6, "{what}");
        let out = save(&mut editor, garbage_collect);
        assert_absent_everywhere(&out, b"(SECRET)", garbage_collect);
        let text = PdfDocument::from_bytes(out.clone()).unwrap().extract_text(0).unwrap();
        assert!(!text.contains("SECRET"), "{what}: {text:?}");
        for word in texts {
            assert!(text.contains(word), "{what}, gc {garbage_collect}: no {word} in {text:?}");
        }
        assert_drawn_alike(&without, &out, what);
    }
}

/// A mark under the page's text is still drawn and still read.
#[test]
fn a_mark_under_the_page_survives_a_redaction() {
    assert_edit_survives("a mark", &["DRAFT", "PUBLIC"], |editor| mark_under(editor, None));
}

/// Stages a mark drawn as a form on `pages`: they share the form, its font and
/// the stream that draws it, which comes first in the `/Contents` of each. The
/// form is named in a `/Resources` of each page's own or, with `shared`, in the
/// one object all pages name.
fn mark_as_form(editor: &mut DocumentEditor, pages: usize, shared: bool) {
    let reference = |id: u32| Object::Reference(ObjectRef::new(id, 0));
    let name = |name: &str| Object::Name(name.to_string());
    let dict = |entries: Vec<(&str, Object)>| -> HashMap<String, Object> {
        entries.into_iter().map(|(key, value)| (key.to_string(), value)).collect()
    };
    let numbers = |list: [i64; 4]| Object::Array(list.map(Object::Integer).to_vec());
    let stream = |entries: Vec<(&str, Object)>, data: &'static [u8]| {
        let mut entries = dict(entries);
        entries.insert("Length".to_string(), Object::Integer(data.len() as i64));
        Object::stream(entries, bytes::Bytes::from_static(data))
    };
    let (font, form, content) = (editor.alloc_id(), editor.alloc_id(), editor.alloc_id());
    let helvetica =
        dict(vec![("Type", name("Font")), ("Subtype", name("Type1")), ("BaseFont", name("Helvetica"))]);
    editor.insert_modified(font, Object::Dictionary(helvetica));
    let fonts = Object::Dictionary(dict(vec![("Helv", reference(font))]));
    let form_dict = vec![
        ("Type", name("XObject")),
        ("Subtype", name("Form")),
        ("BBox", numbers([0, 0, 300, 300])),
        ("Resources", Object::Dictionary(dict(vec![("Font", fonts)]))),
    ];
    editor.insert_modified(form, stream(form_dict, b"0.5 g BT /Helv 40 Tf 1 0 0 1 80 130 Tm (DRAFT) Tj ET"));
    editor.insert_modified(content, stream(vec![], b"q /WM0 Do Q\n"));
    for page in 0..pages {
        let page = editor.source().get_page_ref(page).unwrap();
        let mut page_dict = editor.source().load_object(page).unwrap().as_dict().unwrap().clone();
        let resources = editor.source().resolve_object(&page_dict["Resources"]).unwrap();
        let mut resources = resources.as_dict().unwrap().clone();
        let mut xobjects = resources["XObject"].as_dict().unwrap().clone();
        xobjects.insert("WM0".to_string(), reference(form));
        resources.insert("XObject".to_string(), Object::Dictionary(xobjects));
        if shared {
            let named = page_dict["Resources"].as_reference().unwrap();
            editor.insert_modified(named.id, Object::Dictionary(resources));
        } else {
            page_dict.insert("Resources".to_string(), Object::Dictionary(resources));
        }
        let old = page_dict["Contents"].clone();
        page_dict.insert("Contents".to_string(), Object::Array(vec![reference(content), old]));
        editor.insert_modified(page.id, Object::Dictionary(page_dict));
    }
}

/// A mark the page draws as a form, from a stream of its own that is first in
/// `/Contents`, with the form and its font in no source object.
#[test]
fn a_mark_drawn_as_a_form_survives_a_redaction() {
    for shared in [false, true] {
        assert_edit_survives("a form", &["DRAFT", "PUBLIC"], |editor| mark_as_form(editor, 1, shared));
    }
}

/// A stamp, an added image and a moved image are where the edit put them.
#[test]
fn stamps_and_images_survive_a_redaction() {
    assert_edit_survives("a stamp", &["PUBLIC"], |editor| {
        edit_add_stamp(editor, &[0], "Draft", 100.0, 100.0, 100.0, 40.0, 1.0).unwrap();
    });
    assert_edit_survives("an added image", &["PUBLIC"], |editor| {
        edit_add_image_stamp(editor, &[0], png(), 100.0, 100.0, 60.0, 60.0, 1.0).unwrap();
    });
    assert_edit_survives("a moved image", &["PUBLIC"], |editor| {
        edit_set_image_bounds(editor, 0, &[], "Im1", 200.0, 150.0, 40.0, 40.0).unwrap();
    });
}

/// A stamp or an image added over the word goes with the word, and the report
/// counts it: what an edit put under the box is under the box.
#[test]
fn an_added_stamp_under_the_box_goes_with_it() {
    let none = crate::cancel::CancelCheck::none();
    for image in [true, false] {
        let mut editor = open_editor_from_bytes(&source(1), "redact_staged");
        for y in [30.0, 150.0] {
            if image {
                edit_add_image_stamp(&mut editor, &[0], png(), 100.0, y, 60.0, 30.0, 1.0).unwrap();
            } else {
                edit_add_stamp(&mut editor, &[0], "Draft", 100.0, y, 60.0, 30.0, 1.0).unwrap();
            }
        }
        let report = editor.redact_regions(0, &[BOX], Some(RED), &Default::default(), &none).unwrap();
        assert_eq!(report.annotations_removed, 1, "image {image}");
        let doc = PdfDocument::from_bytes(save(&mut editor, true)).unwrap();
        let left = doc.get_annotations(0).unwrap();
        assert_eq!(left.len(), 1, "image {image}");
        assert!(left[0].rect.unwrap()[1] > 100.0, "image {image}: the one off the box stays");
    }
}

/// Three marked pages share one content stream, which the redaction of any of
/// them must not take from the others.
#[test]
fn marked_pages_that_share_their_content_are_redacted_and_saved() {
    let source = source(3);
    let cases = [&[0usize][..], &[1], &[0, 1, 2]].into_iter().flat_map(|r| [(r, 0), (r, 1), (r, 2)]);
    for (redacted, shape) in cases {
        for garbage_collect in [true, false] {
            let mut editor = open_editor_from_bytes(&source, "redact_staged");
            match shape {
                0 => mark_under(&mut editor, None),
                _ => mark_as_form(&mut editor, 3, shape == 2),
            }
            for page in redacted {
                assert_eq!(redact(&mut editor, *page), 6);
            }
            // A plain save, and one with everything the package's own save does.
            let whole = SaveOptions {
                compress: true,
                garbage_collect,
                object_streams: true,
                prune_resources: true,
                merge_duplicates: true,
                ..SaveOptions::full_rewrite()
            };
            let packed = editor.save_to_bytes_with_options(whole).unwrap();
            let packed = PdfDocument::from_bytes(packed).unwrap();
            let out = save(&mut editor, garbage_collect);
            let doc = PdfDocument::from_bytes(out.clone()).unwrap();
            for page in 0..3 {
                assert_eq!(packed.extract_text(page).unwrap(), doc.extract_text(page).unwrap());
                let text = doc.extract_text(page).unwrap();
                assert_eq!(text.contains("SECRET"), !redacted.contains(&page), "{redacted:?}, page {page}: {text:?}");
                assert!(text.contains("DRAFT") && text.contains("PUBLIC"), "{redacted:?}, page {page}: {text:?}");
            }
            if redacted.len() == 3 {
                assert_absent_everywhere(&out, b"(SECRET)", garbage_collect);
            }
        }
    }
}

/// The box takes what an earlier edit drew under it, as it takes the page's own.
#[test]
fn a_mark_under_the_box_goes_with_it() {
    let mut editor = open_editor_from_bytes(&source(1), "redact_staged");
    let corner = WatermarkPosition::Corner {
        corner: crate::host::dispatch::WatermarkCorner::BottomLeft,
        margin_x: 100.0,
        margin_y: 30.0,
    };
    edit_watermark(&mut editor, None, "DRAFT", 12.0, 0.0, 1.0, 0.5, 0.5, 0.5, "background", corner).unwrap();
    let before = PdfDocument::from_bytes(save(&mut editor, true)).unwrap();
    let mark = before.extract_chars(0).unwrap().into_iter().find(|c| c.char == 'D').unwrap();
    let rect = [mark.origin_x - 5.0, mark.origin_y - 2.0, mark.origin_x + 60.0, mark.origin_y + 10.0];
    let none = crate::cancel::CancelCheck::none();
    editor.redact_regions(0, &[rect], Some(RED), &Default::default(), &none).unwrap();
    let out = save(&mut editor, true);
    assert_absent_everywhere(&out, b"(DRAFT)", true);
    let text = PdfDocument::from_bytes(out).unwrap().extract_text(0).unwrap();
    assert!(text.contains("PUBLIC") && !text.contains("DRAFT"), "{text:?}");
}

/// A mark added after the redaction, away from the box, is drawn. One that
/// crosses the box loses what is under it when the page is saved: see
/// `an_edit_that_draws_under_the_box_later_can_be_saved`.
#[test]
fn a_mark_added_after_a_redaction_is_drawn() {
    for garbage_collect in [true, false] {
        let mut editor = open_editor_from_bytes(&source(1), "redact_staged");
        redact(&mut editor, 0);
        mark_under(&mut editor, None);
        let out = save(&mut editor, garbage_collect);
        assert_absent_everywhere(&out, b"(SECRET)", garbage_collect);
        let text = PdfDocument::from_bytes(out).unwrap().extract_text(0).unwrap();
        assert!(text.contains("DRAFT") && text.contains("PUBLIC"), "gc {garbage_collect}: {text:?}");
    }
}
