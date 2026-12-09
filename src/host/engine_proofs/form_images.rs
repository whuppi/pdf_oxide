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
