//! The images a page draws through its forms are listed with the path of
//! forms that leads to them, and an edit moves one on copies of those forms:
//! the page that was edited draws the new place and every other page keeps the
//! forms it had.
//!
//! These open a document and save an editor, because the Dart audit counts
//! placements against `pdfimages` only on the files its fixtures write, and no
//! battery builds a form that another page also draws.

use super::support::{open_editor_from_bytes, pdf_from_objects, stream_object};
use crate::document::PdfDocument;
use crate::editor::{DocumentEditor, EncryptionAlgorithm, EncryptionConfig, SaveOptions};

/// Two pages that draw the form `Fm1`. `Fm1` draws the image `Im1` and the
/// form `Fm2`, which sits at (300, 400) and draws the image `Im2`.
pub(super) fn two_pages_one_form() -> Vec<u8> {
    let page = |id: u32, contents: u32| {
        format!(
            "{id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] \
             /Resources << /XObject << /Fm1 6 0 R >> >> /Contents {contents} 0 R >>\nendobj\n"
        )
        .into_bytes()
    };
    pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>\nendobj\n".to_vec(),
        page(3, 7),
        page(4, 8),
        stream_object(5, "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", &[128]),
        stream_object(
            6,
            "/Type /XObject /Subtype /Form /BBox [0 0 600 800] \
             /Resources << /XObject << /Im1 5 0 R /Fm2 9 0 R >> >>",
            b"q 100 0 0 50 10 20 cm /Im1 Do Q /Fm2 Do",
        ),
        stream_object(7, "", b"/Fm1 Do"),
        stream_object(8, "", b"/Fm1 Do"),
        stream_object(
            9,
            "/Type /XObject /Subtype /Form /BBox [0 0 600 800] /Matrix [1 0 0 1 300 400] \
             /Resources << /XObject << /Im2 5 0 R >> >>",
            b"q 20 0 0 20 0 0 cm /Im2 Do Q",
        ),
    ])
}

type Seen = Vec<(Vec<String>, String, [f32; 4])>;

fn seen(editor: &mut DocumentEditor, page: usize) -> Seen {
    let mut images: Seen = editor
        .get_page_image_placements(page)
        .unwrap()
        .into_iter()
        .map(|p| (p.form_path, p.name, p.bounds))
        .collect();
    images.sort_by(|a, b| a.1.cmp(&b.1));
    images
}

fn path(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

fn reopened(editor: &mut DocumentEditor) -> DocumentEditor {
    open_editor_from_bytes(&editor.save_to_bytes().unwrap(), "form_images")
}

/// An image a form draws is listed with the names of the forms on its way,
/// and its place is the one the forms' transforms give it on the page.
#[test]
fn the_images_a_page_draws_through_forms_are_listed_with_their_path() {
    let mut editor = open_editor_from_bytes(&two_pages_one_form(), "form_images");
    let expected: Seen = vec![
        (path(&["Fm1"]), "Im1".to_string(), [10.0, 20.0, 100.0, 50.0]),
        (path(&["Fm1", "Fm2"]), "Im2".to_string(), [300.0, 400.0, 20.0, 20.0]),
    ];
    assert_eq!(seen(&mut editor, 0), expected);
    assert_eq!(seen(&mut editor, 1), expected);
}

/// The edit shows on the page that was edited and nowhere else, since the
/// other page draws the form that was there.
#[test]
fn an_image_moved_in_a_form_moves_on_that_page_alone() {
    let mut editor = open_editor_from_bytes(&two_pages_one_form(), "form_images");
    editor
        .set_nested_image_bounds(0, &path(&["Fm1"]), "Im1", [200.0, 300.0, 40.0, 20.0])
        .unwrap();
    let mut saved = reopened(&mut editor);
    assert_eq!(
        seen(&mut saved, 0),
        vec![
            (path(&["Fm1"]), "Im1".to_string(), [200.0, 300.0, 40.0, 20.0]),
            (path(&["Fm1", "Fm2"]), "Im2".to_string(), [300.0, 400.0, 20.0, 20.0]),
        ]
    );
    assert_eq!(
        seen(&mut saved, 1),
        vec![
            (path(&["Fm1"]), "Im1".to_string(), [10.0, 20.0, 100.0, 50.0]),
            (path(&["Fm1", "Fm2"]), "Im2".to_string(), [300.0, 400.0, 20.0, 20.0]),
        ]
    );
}

/// An image two forms deep is reached through the copies of both, with the
/// place asked for in page space whatever the forms' own transforms are.
#[test]
fn an_image_moved_two_forms_deep_moves_through_both_copies() {
    let mut editor = open_editor_from_bytes(&two_pages_one_form(), "form_images");
    editor
        .set_nested_image_bounds(0, &path(&["Fm1", "Fm2"]), "Im2", [50.0, 60.0, 10.0, 10.0])
        .unwrap();
    let mut saved = reopened(&mut editor);
    assert_eq!(
        seen(&mut saved, 0),
        vec![
            (path(&["Fm1"]), "Im1".to_string(), [10.0, 20.0, 100.0, 50.0]),
            (path(&["Fm1", "Fm2"]), "Im2".to_string(), [50.0, 60.0, 10.0, 10.0]),
        ]
    );
    assert_eq!(
        seen(&mut saved, 1),
        vec![
            (path(&["Fm1"]), "Im1".to_string(), [10.0, 20.0, 100.0, 50.0]),
            (path(&["Fm1", "Fm2"]), "Im2".to_string(), [300.0, 400.0, 20.0, 20.0]),
        ]
    );
}

/// Two images of one form, and two forms of one path, are edited in one save.
#[test]
fn two_edits_of_one_page_share_the_copies_of_their_forms() {
    let mut editor = open_editor_from_bytes(&two_pages_one_form(), "form_images");
    editor
        .set_nested_image_bounds(0, &path(&["Fm1"]), "Im1", [1.0, 2.0, 30.0, 40.0])
        .unwrap();
    editor
        .set_nested_image_bounds(0, &path(&["Fm1", "Fm2"]), "Im2", [5.0, 6.0, 7.0, 8.0])
        .unwrap();
    let mut saved = reopened(&mut editor);
    assert_eq!(
        seen(&mut saved, 0),
        vec![
            (path(&["Fm1"]), "Im1".to_string(), [1.0, 2.0, 30.0, 40.0]),
            (path(&["Fm1", "Fm2"]), "Im2".to_string(), [5.0, 6.0, 7.0, 8.0]),
        ]
    );
}

/// The two pages as an encrypted file under the empty user password.
fn encrypted_two_pages_one_form(algorithm: EncryptionAlgorithm) -> Vec<u8> {
    DocumentEditor::from_bytes(two_pages_one_form())
        .unwrap()
        .save_to_bytes_with_options(SaveOptions::with_encryption(
            EncryptionConfig::new("", "owner").with_algorithm(algorithm),
        ))
        .unwrap()
}

/// The form copies are streams the editor stages, and the save encrypts a
/// staged stream with the document's own key under its own object number: an
/// image moved in a form of an encrypted file reads back moved, and the other
/// page's form, which is the source's own bytes, still reads as it did. A
/// Dart battery reads decoded content and renders it, but cannot tell a copy
/// written as plain text under a file that says it is encrypted.
#[test]
fn an_image_moved_in_a_form_of_an_encrypted_file_reads_back_under_every_algorithm() {
    for algorithm in [
        EncryptionAlgorithm::Rc4_40,
        EncryptionAlgorithm::Rc4_128,
        EncryptionAlgorithm::Aes128,
        EncryptionAlgorithm::Aes256,
    ] {
        for kept in [false, true] {
            let source = encrypted_two_pages_one_form(algorithm);
            assert!(PdfDocument::from_bytes(source.clone()).unwrap().is_encrypted(), "{algorithm:?}");
            let mut editor = DocumentEditor::from_bytes(source).unwrap();
            editor
                .set_nested_image_bounds(0, &path(&["Fm1", "Fm2"]), "Im2", [50.0, 60.0, 10.0, 10.0])
                .unwrap();
            let options = if kept {
                SaveOptions { keep_source_encryption: true, ..SaveOptions::full_rewrite() }
            } else {
                SaveOptions::with_encryption(EncryptionConfig::new("", "owner").with_algorithm(algorithm))
            };
            let saved = editor.save_to_bytes_with_options(options).unwrap();
            assert!(PdfDocument::from_bytes(saved.clone()).unwrap().is_encrypted(), "{algorithm:?} kept {kept}");
            let mut reopened = DocumentEditor::from_bytes(saved).unwrap();
            assert_eq!(
                seen(&mut reopened, 0),
                vec![
                    (path(&["Fm1"]), "Im1".to_string(), [10.0, 20.0, 100.0, 50.0]),
                    (path(&["Fm1", "Fm2"]), "Im2".to_string(), [50.0, 60.0, 10.0, 10.0]),
                ],
                "{algorithm:?} kept {kept}"
            );
            assert_eq!(
                seen(&mut reopened, 1),
                vec![
                    (path(&["Fm1"]), "Im1".to_string(), [10.0, 20.0, 100.0, 50.0]),
                    (path(&["Fm1", "Fm2"]), "Im2".to_string(), [300.0, 400.0, 20.0, 20.0]),
                ],
                "{algorithm:?} kept {kept}"
            );
        }
    }
}

/// A name that is not an image of that form, or a path that is not a form, is
/// the caller's mistake, refused before anything is staged.
#[test]
fn an_image_a_form_does_not_draw_is_refused() {
    let mut editor = open_editor_from_bytes(&two_pages_one_form(), "form_images");
    for (names, image) in [(&["Fm1"][..], "Im2"), (&["Nope"][..], "Im1"), (&["Fm1", "Fm2"][..], "Im1")] {
        let refused = editor.set_nested_image_bounds(0, &path(names), image, [0.0, 0.0, 1.0, 1.0]);
        assert!(refused.is_err(), "{names:?} {image}");
    }
    assert!(!editor.is_modified());
}

/// One page that draws the image `Im0` itself and the form `Fm1`, which draws
/// `Im1`.
fn page_and_form_images() -> Vec<u8> {
    pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] \
          /Resources << /XObject << /Im0 5 0 R /Fm1 6 0 R >> >> /Contents 4 0 R >>\nendobj\n"
            .to_vec(),
        stream_object(4, "", b"q 100 0 0 50 10 20 cm /Im0 Do Q /Fm1 Do"),
        stream_object(5, "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", &[128]),
        stream_object(
            6,
            "/Type /XObject /Subtype /Form /BBox [0 0 600 800] /Resources << /XObject << /Im1 5 0 R >> >>",
            b"q 20 0 0 20 300 400 cm /Im1 Do Q",
        ),
    ])
}

fn under_watermark(editor: &mut DocumentEditor) {
    crate::host::dispatch::edit_watermark(
        editor,
        Some(&[0]),
        "UNDER",
        24.0,
        0.0,
        1.0,
        0.0,
        0.0,
        0.0,
        "background",
        crate::host::dispatch::WatermarkPosition::Centre,
    )
    .unwrap();
}

/// The content of page 0, the names of its XObjects and the text it extracts
/// to, in the saved file.
fn saved_page(editor: &mut DocumentEditor) -> (String, Vec<String>, String) {
    let doc = PdfDocument::from_bytes(editor.save_to_bytes().unwrap()).unwrap();
    let page = doc.get_page(0).unwrap();
    let resources = doc.resolve_object(page.as_dict().unwrap().get("Resources").unwrap()).unwrap();
    let names = |key: &str| -> Vec<String> {
        resources
            .as_dict()
            .unwrap()
            .get(key)
            .map(|v| {
                let mut names: Vec<String> =
                    doc.resolve_object(v).unwrap().as_dict().unwrap().keys().cloned().collect();
                names.sort();
                names
            })
            .unwrap_or_default()
    };
    let content = String::from_utf8_lossy(&doc.get_page_content_data(0).unwrap()).into_owned();
    let xobjects = names("XObject");
    (content, xobjects, doc.extract_text(0).unwrap())
}

/// The under watermark is a form the page's staged `/Resources` name.
/// A move inside a form rebuilds those resources, so it has to start from the
/// staged ones, in either order of the two edits.
#[test]
fn a_move_inside_a_form_keeps_the_font_of_an_under_watermark() {
    for watermark_first in [true, false] {
        let mut editor = open_editor_from_bytes(&page_and_form_images(), "form_images");
        let moved = |editor: &mut DocumentEditor| {
            editor.set_nested_image_bounds(0, &path(&["Fm1"]), "Im1", [200.0, 300.0, 40.0, 20.0]).unwrap();
        };
        if watermark_first {
            under_watermark(&mut editor);
            moved(&mut editor);
        } else {
            moved(&mut editor);
            under_watermark(&mut editor);
        }
        let (content, xobjects, text) = saved_page(&mut editor);
        assert!(content.trim_start().starts_with("q 1 0 0 1") && content.contains("/WM0 Do"), "{content}");
        assert!(content.find("/WM0 Do") < content.find("/Fm1 Do"), "{watermark_first}: {content}");
        assert!(xobjects.contains(&"WM0".to_string()), "{watermark_first}: {xobjects:?}");
        assert!(xobjects.contains(&"Fm1".to_string()), "{watermark_first}");
        assert!(text.contains("UNDER"), "{watermark_first}: {text}");
        let mut saved = reopened(&mut editor);
        assert!(
            seen(&mut saved, 0).contains(&(path(&["Fm1"]), "Im1".to_string(), [200.0, 300.0, 40.0, 20.0])),
            "{watermark_first}"
        );
    }
}

/// A move of an image the page draws itself rewrites the page's content, which
/// has to be the content the page is saved with, watermark and all.
#[test]
fn a_move_on_the_page_keeps_an_under_watermark() {
    for watermark_first in [true, false] {
        let mut editor = open_editor_from_bytes(&page_and_form_images(), "form_images");
        let moved = |editor: &mut DocumentEditor| {
            editor.set_image_bounds(0, "Im0", 200.0, 300.0, 40.0, 20.0).unwrap();
        };
        if watermark_first {
            under_watermark(&mut editor);
            moved(&mut editor);
        } else {
            moved(&mut editor);
            under_watermark(&mut editor);
        }
        let (content, xobjects, text) = saved_page(&mut editor);
        assert!(content.contains("/WM0 Do"), "{watermark_first}: {content}");
        assert!(content.find("/WM0 Do") < content.find("/Im0 Do"), "{watermark_first}: {content}");
        assert!(xobjects.contains(&"WM0".to_string()), "{watermark_first}: {xobjects:?}");
        assert!(text.contains("UNDER"), "{watermark_first}: {text}");
        let mut saved = reopened(&mut editor);
        let listed = seen(&mut saved, 0);
        assert!(
            listed.contains(&(path(&[]), "Im0".to_string(), [200.0, 300.0, 40.0, 20.0])),
            "{watermark_first}: {listed:?}"
        );
    }
}

/// A page that draws `levels` forms nested, each drawing the next `draws`
/// times, the last one drawing an image.
fn fanned_forms(levels: usize, draws: usize) -> Vec<u8> {
    let mut objects = vec![
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] \
          /Resources << /XObject << /F 6 0 R >> >> /Contents 4 0 R >>\nendobj\n"
            .to_vec(),
        stream_object(4, "", b"/F Do"),
        stream_object(5, "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", &[128]),
    ];
    for level in 0..levels {
        let id = 6 + level as u32;
        let (child, content) = if level + 1 == levels {
            (5, "/C Do".to_string())
        } else {
            (id + 1, "/C Do ".repeat(draws))
        };
        objects.push(stream_object(
            id,
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 600 800] /Resources << /XObject << /C {child} 0 R >> >>"),
            content.as_bytes(),
        ));
    }
    pdf_from_objects(&objects)
}

/// Each form is read once however often it is drawn, by the listing and by the
/// reducer's inventory alike, and a page whose forms multiply into more images
/// than a page can hold is a limit, not a walk without end. The count of reads
/// has no red run on the code before the shared walk: the inventory there
/// counted none, so there was no number to see fail.
#[test]
fn a_form_drawn_many_times_is_read_once_and_the_walk_is_bounded() {
    use crate::host::images::inventory::document_images;
    use crate::host::images::walk::FORM_READS;
    let reads = || FORM_READS.with(|reads| reads.replace(0));
    let mut editor = open_editor_from_bytes(&fanned_forms(6, 6), "form_images");
    let images = 6 * 6 * 6 * 6 * 6;
    reads();
    assert_eq!(editor.get_page_image_placements(0).unwrap().len(), images);
    assert_eq!(reads(), 6, "the listing");
    let entries = document_images(editor.source(), &[0], &crate::cancel::CancelCheck::none()).unwrap();
    assert_eq!(entries[0].placements.len(), images);
    assert_eq!(reads(), 6, "the inventory");

    let mut editor = open_editor_from_bytes(&fanned_forms(8, 10), "form_images");
    let refused = editor.get_page_image_placements(0);
    assert!(matches!(refused, Err(crate::error::Error::ResourceLimit(_))), "{:?}", refused.map(|p| p.len()));
    let reduced = document_images(editor.source(), &[0], &crate::cancel::CancelCheck::none());
    assert!(matches!(reduced, Err(crate::error::Error::ResourceLimit(_))), "{:?}", reduced.map(|e| e.len()));
}

/// A form that leads to no image is passed over before anything is counted: a
/// page that is one form drawing an image-less form many times over, with one
/// image, lists that image, and nothing is refused.
#[test]
fn draws_that_hold_no_image_are_not_counted() {
    let many = crate::host::images::walk::MAX_PLACEMENTS + 1;
    let outer = format!("{}/I Do", "/E Do ".repeat(many));
    let pdf = pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] \
          /Resources << /XObject << /F 6 0 R >> >> /Contents 4 0 R >>\nendobj\n"
            .to_vec(),
        stream_object(4, "", b"/F Do"),
        stream_object(5, "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", &[128]),
        stream_object(
            6,
            "/Type /XObject /Subtype /Form /BBox [0 0 600 800] /Resources << /XObject << /E 7 0 R /I 5 0 R >> >>",
            outer.as_bytes(),
        ),
        stream_object(7, "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << >>", b"0 0 m 1 1 l S"),
    ]);
    let mut editor = open_editor_from_bytes(&pdf, "form_images");
    assert_eq!(editor.get_page_image_placements(0).unwrap().len(), 1);
    let entries = crate::host::images::inventory::document_images(
        editor.source(),
        &[0],
        &crate::cancel::CancelCheck::none(),
    )
    .unwrap();
    assert_eq!(entries[0].placements.len(), 1);
}

/// Listing the images of a page whose image was moved reads its content as it
/// goes: a page of megabytes is never written out whole. No Dart battery can
/// see the memory a listing takes.
#[test]
fn listing_a_moved_page_holds_no_copy_of_its_content() {
    let mut content = "0 0 m 1 1 l S\n".repeat(600_000);
    content.push_str("q 100 0 0 50 10 20 cm /C Do Q\n");
    let pdf = pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] \
          /Resources << /XObject << /C 5 0 R >> >> /Contents 4 0 R >>\nendobj\n"
            .to_vec(),
        stream_object(4, "", content.as_bytes()),
        stream_object(5, "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", &[128]),
    ]);
    let mut editor = open_editor_from_bytes(&pdf, "form_images");
    editor.set_image_bounds(0, "C", 200.0, 300.0, 40.0, 20.0).unwrap();
    let (listed, grown) = super::filter_readers::thread_growth(|| editor.get_page_image_placements(0).unwrap());
    assert_eq!(listed[0].bounds, [200.0, 300.0, 40.0, 20.0]);
    assert!(grown < 4 * 1024 * 1024, "{grown} bytes for a page of {}", content.len());
}

#[cfg(feature = "rendering")]
/// A redaction that rewrites a form leaves nothing to copy a moved image from,
/// so the call that would make the pair is refused, in either order, and the
/// editor still saves with the first edit alone.
#[test]
fn a_move_inside_a_form_the_redaction_rewrites_is_refused_at_the_call() {
    let area = [300.0, 400.0, 310.0, 410.0];
    let refused = |r: crate::error::Result<()>| matches!(r, Err(crate::error::Error::Unsupported(_)));
    let to = [200.0, 300.0, 40.0, 20.0];

    let mut editor = open_editor_from_bytes(&page_and_form_images(), "form_images");
    editor.add_redaction(0, area, None).unwrap();
    editor.apply_redactions_destructive(crate::redaction::RedactionOptions::default()).unwrap();
    assert!(refused(editor.set_nested_image_bounds(0, &path(&["Fm1"]), "Im1", to)));
    editor.save_to_bytes().unwrap();

    let mut editor = open_editor_from_bytes(&page_and_form_images(), "form_images");
    editor.set_nested_image_bounds(0, &path(&["Fm1"]), "Im1", to).unwrap();
    editor.add_redaction(0, area, None).unwrap();
    let applied = editor.apply_redactions_destructive(crate::redaction::RedactionOptions::default());
    assert!(refused(applied.map(|_| ())));
    let mut saved = reopened(&mut editor);
    assert!(seen(&mut saved, 0).iter().any(|s| s.1 == "Im1" && s.2 == to));
}

/// A redacted page keeps a move inside a form too.
#[test]
fn a_move_inside_a_form_of_a_redacted_page_is_written() {
    let mut editor = open_editor_from_bytes(&page_and_form_images(), "form_images");
    editor.add_redaction(0, [500.0, 700.0, 520.0, 720.0], None).unwrap();
    editor
        .apply_redactions_destructive(crate::redaction::RedactionOptions::default())
        .unwrap();
    editor.set_nested_image_bounds(0, &path(&["Fm1"]), "Im1", [200.0, 300.0, 40.0, 20.0]).unwrap();
    let mut saved = reopened(&mut editor);
    let listed = seen(&mut saved, 0);
    assert!(
        listed.iter().any(|s| s.1 == "Im1" && s.2 == [200.0, 300.0, 40.0, 20.0]),
        "{listed:?}"
    );
}

/// A form's `/Matrix` is applied to what the form draws before the transform
/// around its `Do`: the reducer measures the image at the size it is drawn.
#[test]
fn the_inventory_composes_a_forms_matrix_before_the_transform_around_it() {
    let pdf = pdf_from_objects(&[
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] \
          /Resources << /XObject << /F 6 0 R >> >> /Contents 4 0 R >>\nendobj\n"
            .to_vec(),
        stream_object(4, "", b"q 0 1 -1 0 300 0 cm /F Do Q"),
        stream_object(5, "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", &[128]),
        stream_object(
            6,
            "/Type /XObject /Subtype /Form /BBox [0 0 600 800] /Matrix [2 0 0 1 0 0] \
             /Resources << /XObject << /I 5 0 R >> >>",
            b"q 100 0 0 50 0 0 cm /I Do Q",
        ),
    ]);
    let doc = PdfDocument::from_bytes(pdf).unwrap();
    let entries = crate::host::images::inventory::document_images(&doc, &[0], &crate::cancel::CancelCheck::none()).unwrap();
    let m = entries[0].placements[0];
    let size = [(m.a * m.a + m.b * m.b).sqrt(), (m.c * m.c + m.d * m.d).sqrt()];
    assert_eq!(size, [200.0, 50.0]);
}
