//! What a document says of a redacted page beside the page's own content: the
//! structure tree above a removed mark, the page's thumbnail and private data,
//! the annotations under a box however the page lists them, the other copy of a
//! form's values in its XFA, and an image's alternates. Each holds the secret
//! once, and the saved file holds it nowhere; the twin outside the box stays.
//! What the pass cannot read, it refuses.

use super::redact_path_save::{assert_absent_everywhere, save, RED};
use super::redact_save::{obj, stream, write_pdf};
use super::support::{contains, open_editor_from_bytes, stream_object};
use crate::error::Error;
use crate::redaction::RedactionReport;
use crate::PdfDocument;

const BOX: [f32; 4] = [15.0, 135.0, 130.0, 170.0];
/// `QXZ` under the box and `PUBLIC` outside it, in marked content 0 and 1.
const MARKED: &[u8] = b"/Span << /MCID 0 >> BDC BT /F1 12 Tf 1 0 0 1 20 150 Tm (QXZ) Tj ET EMC\n\
    /Span << /MCID 1 >> BDC BT /F1 12 Tf 1 0 0 1 20 60 Tm (PUBLIC) Tj ET EMC\n";

/// One page with `keys` in its dictionary and `catalog` in the catalog's.
fn page(catalog: &str, keys: &str, content: Option<&[u8]>, extra: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    let contents = if content.is_some() { "/Contents 4 0 R" } else { "" };
    let mut objects = vec![
        obj(1, &format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] {contents} {keys} >>"
            ),
        ),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ];
    objects.extend(content.map(|content| stream(4, content)));
    objects.extend(extra);
    write_pdf(&objects)
}

const FONT: &str = "/Resources << /Font << /F1 5 0 R >> >>";

fn redact(source: &[u8], garbage_collect: bool) -> Result<(Vec<u8>, RedactionReport), Error> {
    let mut editor = open_editor_from_bytes(source, "redact_beside_content");
    editor.add_redaction(0, BOX, Some(RED))?;
    let report = editor.apply_redactions_destructive(Default::default())?;
    Ok((save(&mut editor, garbage_collect), report))
}

fn assert_gone(case: &str, source: &[u8], gone: &[&str], kept: &[&str]) {
    for garbage_collect in [true, false] {
        let (out, _) = redact(source, garbage_collect).unwrap();
        for secret in gone {
            println!("{case}: {secret}");
            assert_absent_everywhere(&out, secret.as_bytes(), garbage_collect);
        }
        for public in kept {
            assert!(contains(&out, public.as_bytes()), "{case}, gc={garbage_collect}: {public} went");
        }
    }
}

/// Every element above a removed mark loses the strings that say what it held,
/// and so do its attributes; an element of kept marks alone does not.
#[test]
fn the_ancestors_of_removed_content_lose_their_strings() {
    let source = page(
        "/StructTreeRoot 10 0 R",
        &format!("/StructParents 0 {FONT}"),
        Some(MARKED),
        vec![
            obj(10, "<< /Type /StructTreeRoot /K 11 0 R /ParentTree << /Nums [0 [14 0 R 15 0 R]] >> >>"),
            obj(11, "<< /Type /StructElem /S /Document /P 10 0 R /K [12 0 R 15 0 R] >>"),
            obj(
                12,
                "<< /Type /StructElem /S /Sect /P 11 0 R /K 13 0 R /T (SECRET-TITLE) \
                 /ActualText (SECRET-ACTUAL) >>",
            ),
            obj(
                13,
                "<< /Type /StructElem /S /P /P 12 0 R /K 14 0 R /Alt (SECRET-ALT) /E (SECRET-E) \
                 /A [<< /O /Table /Summary (SECRET-SUMMARY) /RowSpan 2 >> 0] >>",
            ),
            obj(14, "<< /Type /StructElem /S /Span /P 13 0 R /Pg 3 0 R /K 0 >>"),
            obj(
                15,
                "<< /Type /StructElem /S /P /P 11 0 R /Pg 3 0 R /K 1 /Alt (KEPT-ALT) /T (KEPT-TITLE) >>",
            ),
        ],
    );
    assert_gone(
        "ancestors",
        &source,
        &["SECRET-TITLE", "SECRET-ACTUAL", "SECRET-ALT", "SECRET-E", "SECRET-SUMMARY"],
        &["KEPT-ALT", "KEPT-TITLE", "/RowSpan"],
    );
}

/// A tagged page whose dictionary has no `/StructParents`, as an editor that
/// drops it leaves: the owner is found from the tree.
#[test]
fn the_owner_of_removed_content_is_found_without_the_parent_tree() {
    let source = page(
        "/StructTreeRoot 10 0 R",
        FONT,
        Some(MARKED),
        vec![
            obj(10, "<< /Type /StructTreeRoot /K [11 0 R 12 0 R] >>"),
            obj(
                11,
                "<< /Type /StructElem /S /P /P 10 0 R /K << /Type /MCR /Pg 3 0 R /MCID 0 >> \
                 /ActualText (SECRET-ACTUAL) >>",
            ),
            obj(
                12,
                "<< /Type /StructElem /S /P /P 10 0 R /Pg 3 0 R /K [1] /ActualText (KEPT-ACTUAL) >>",
            ),
        ],
    );
    assert_gone("no parent tree", &source, &["SECRET-ACTUAL"], &["KEPT-ACTUAL"]);
}

/// The element of a dropped annotation loses its strings too.
#[test]
fn the_element_of_a_dropped_annotation_loses_its_strings() {
    let source = page(
        "/StructTreeRoot 10 0 R",
        &format!("{FONT} /Annots [20 0 R 21 0 R]"),
        Some(MARKED),
        vec![
            obj(
                10,
                "<< /Type /StructTreeRoot /K [11 0 R 12 0 R] \
                 /ParentTree << /Nums [1 11 0 R 2 12 0 R] >> >>",
            ),
            obj(
                11,
                "<< /Type /StructElem /S /Link /P 10 0 R /Alt (SECRET-LINK) \
                 /K << /Type /OBJR /Obj 20 0 R /Pg 3 0 R >> >>",
            ),
            obj(
                12,
                "<< /Type /StructElem /S /Link /P 10 0 R /Alt (KEPT-LINK) \
                 /K << /Type /OBJR /Obj 21 0 R /Pg 3 0 R >> >>",
            ),
            obj(20, "<< /Type /Annot /Subtype /Link /Rect [20 140 120 165] /StructParent 1 >>"),
            obj(21, "<< /Type /Annot /Subtype /Link /Rect [20 20 120 40] /StructParent 2 >>"),
        ],
    );
    assert_gone("annotation", &source, &["SECRET-LINK"], &["KEPT-LINK"]);
}

/// The picture of the page before the box, and an application's own copy of
/// its artwork, however deep it hangs.
#[test]
fn the_thumbnail_and_the_private_data_of_a_redacted_page_leave_the_file() {
    let source = page(
        "",
        &format!(
            "{FONT} /Thumb 20 0 R /Metadata 23 0 R /LastModified (D:20200101) \
             /PieceInfo << /Illustrator << /LastModified (D:20200101) /Private 21 0 R >> >>"
        ),
        Some(MARKED),
        vec![
            (
                20,
                stream_object(
                    20,
                    "/Width 12 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
                    b"SECRET-THUMB",
                ),
            ),
            obj(21, "<< /AIPrivateData1 22 0 R >>"),
            stream(22, b"SECRET-ARTWORK"),
            stream(23, b"SECRET-XMP"),
        ],
    );
    assert_gone("page keys", &source, &["SECRET-THUMB", "SECRET-ARTWORK", "SECRET-XMP"], &["PUBLIC"]);
}

/// An annotation written into the page's array goes as one the array names
/// does, and so does a reply to a dropped one.
#[test]
fn a_direct_annotation_and_a_reply_under_the_box_are_dropped() {
    let source = page(
        "",
        &format!(
            "{FONT} /Annots [<< /Type /Annot /Subtype /FreeText /Rect [20 140 120 165] \
             /Contents (SECRET-DIRECT) /AP << /N 22 0 R >> >> \
             << /Type /Annot /Subtype /FreeText /Rect [20 20 120 40] /Contents (KEPT-DIRECT) >> \
             20 0 R 21 0 R 23 0 R 25 0 R]"
        ),
        Some(MARKED),
        vec![
            obj(23, "<< /Type /Annot /Subtype /Link /Rect [20 140 120 165] /A 24 0 R >>"),
            obj(24, "<< /S /URI /URI (https://example.com/SECRET-URI) >>"),
            obj(25, "<< /Type /Annot /Subtype /Link /Rect [20 20 120 40] /A 26 0 R >>"),
            obj(26, "<< /S /URI /URI (https://example.com/KEPT-URI) >>"),
            obj(20, "<< /Type /Annot /Subtype /Text /Rect [20 140 40 160] /Contents (SECRET-NOTE) >>"),
            obj(
                21,
                "<< /Type /Annot /Subtype /Text /Rect [200 20 220 40] /IRT 20 0 R \
                 /Contents (SECRET-REPLY) >>",
            ),
            (
                22,
                stream_object(
                    22,
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 25]",
                    b"% SECRET-APPEARANCE\n",
                ),
            ),
        ],
    );
    assert_gone(
        "annotations",
        &source,
        &["SECRET-DIRECT", "SECRET-NOTE", "SECRET-REPLY", "SECRET-APPEARANCE", "SECRET-URI"],
        &["KEPT-DIRECT", "KEPT-URI"],
    );
    let (_, report) = redact(&source, true).unwrap();
    assert_eq!(report.annotations_removed, 4);
}

/// A page that draws nothing itself still loses the annotations under the box.
#[test]
fn a_page_without_content_loses_its_annotations() {
    let source = page(
        "",
        "/Annots [20 0 R 21 0 R]",
        None,
        vec![
            obj(20, "<< /Type /Annot /Subtype /FreeText /Rect [20 140 120 165] /Contents (SECRET-NOTE) >>"),
            obj(21, "<< /Type /Annot /Subtype /FreeText /Rect [20 20 120 40] /Contents (KEPT-NOTE) >>"),
        ],
    );
    assert_gone("no content", &source, &["SECRET-NOTE"], &["KEPT-NOTE"]);
    let (_, report) = redact(&source, true).unwrap();
    assert_eq!((report.regions, report.annotations_removed), (1, 1));
}

/// A form's values are written a second time in its XFA, which some readers
/// draw instead of the page.
#[test]
fn the_xfa_of_a_redacted_form_leaves_the_file() {
    let source = page(
        "/AcroForm << /Fields [20 0 R 21 0 R] /XFA [(template) 22 0 R (datasets) 23 0 R] >>",
        &format!("{FONT} /Annots [20 0 R 21 0 R]"),
        Some(MARKED),
        vec![
            obj(
                20,
                "<< /Type /Annot /Subtype /Widget /FT /Tx /T (name) /V (SECRET-VALUE) \
                 /Rect [20 142 120 162] /P 3 0 R >>",
            ),
            obj(
                21,
                "<< /Type /Annot /Subtype /Widget /FT /Tx /T (city) /V (KEPT-VALUE) \
                 /Rect [20 20 120 40] /P 3 0 R >>",
            ),
            stream(22, b"<template><field name='name'/></template>"),
            stream(23, b"<datasets><name>SECRET-VALUE</name></datasets>"),
        ],
    );
    assert_gone("xfa", &source, &["SECRET-VALUE", "/XFA"], &["KEPT-VALUE"]);
}

/// The alternates of an image a box covers in part show the whole picture.
#[test]
fn the_alternates_of_a_covered_image_leave_the_file() {
    let image = |id: u32, keys: &str, data: &[u8]| {
        (
            id,
            stream_object(
                id,
                &format!(
                    "/Type /XObject /Subtype /Image /Width 12 /Height 1 /BitsPerComponent 8 \
                     /ColorSpace /DeviceGray {keys}"
                ),
                data,
            ),
        )
    };
    let source = page(
        "",
        "/Resources << /XObject << /Im0 20 0 R >> >>",
        Some(b"q 200 0 0 20 20 145 cm /Im0 Do Q\n"),
        vec![
            image(
                20,
                "/Alternates [<< /Image 21 0 R /DefaultForPrinting true >>] /Metadata 22 0 R",
                b"SECRETPUBLIC",
            ),
            image(21, "", b"SECRET-OTHER"),
            stream(22, b"SECRET-XMP"),
        ],
    );
    assert_gone("alternates", &source, &["SECRET"], &[]);
}

/// A `Do` of an XObject that cannot be read, or is of no known kind, refuses:
/// it may draw under the box.
#[test]
fn an_x_object_that_cannot_be_read_is_refused() {
    for (case, object) in [
        ("no kind", stream_object(20, "/Type /XObject", b"(SECRET) Tj\n")),
        ("broken header", b"20 0 obx << /Type /XObject /Subtype /Form >>\nendobj\n".to_vec()),
    ] {
        let source = page(
            "",
            "/Resources << /XObject << /Fm0 20 0 R >> >>",
            Some(b"/Fm0 Do\n"),
            vec![(20, object)],
        );
        let mut editor = open_editor_from_bytes(&source, "redact_beside_content");
        editor.add_redaction(0, BOX, Some(RED)).unwrap();
        let result = editor.apply_redactions_destructive(Default::default());
        assert!(matches!(result, Err(Error::Unsupported(_))), "{case}: {result:?}");
    }
}

/// Text in the cell of a tiling pattern or in the form of a soft mask is
/// drawn where the mark that uses it is, not where the pass reads it: a box
/// that meets it refuses.
#[test]
fn text_a_pattern_or_a_soft_mask_draws_under_the_box_is_refused() {
    let cell = |keys: &str| {
        stream_object(
            20,
            &format!("{keys} /BBox [0 0 300 300] {FONT}"),
            b"BT /F1 12 Tf 1 0 0 1 20 150 Tm (SECRET) Tj ET\n",
        )
    };
    let pattern = page(
        "",
        "/Resources << /Pattern << /P0 20 0 R >> >>",
        Some(b"/Pattern cs /P0 scn 0 0 300 300 re f\n"),
        vec![(
            20,
            cell("/PatternType 1 /PaintType 1 /TilingType 1 /XStep 300 /YStep 300"),
        )],
    );
    let mask = page(
        "",
        "/Resources << /ExtGState << /GS1 << /SMask << /S /Alpha /G 20 0 R >> >> >> >>",
        Some(b"/GS1 gs 0 0 300 300 re f\n"),
        vec![(20, cell("/Type /XObject /Subtype /Form /Group << /S /Transparency >>"))],
    );
    for (case, source) in [("pattern", pattern), ("soft mask", mask)] {
        match redact(&source, true) {
            Err(Error::Unsupported(_)) => {},
            Err(other) => panic!("{case}: {other:?}"),
            Ok((_, report)) => panic!("{case}: not refused, {report:?}"),
        }
    }
}

/// An append would keep the bytes the redaction removed, so it is refused.
#[test]
fn an_incremental_save_of_a_redacted_document_is_refused() {
    let source = page("", FONT, Some(MARKED), vec![]);
    let mut editor = open_editor_from_bytes(&source, "redact_beside_content");
    editor.add_redaction(0, BOX, Some(RED)).unwrap();
    editor.apply_redactions_destructive(Default::default()).unwrap();
    assert!(editor.incremental_refusal().is_some());
    let result = editor.save_to_bytes_with_options(crate::editor::SaveOptions::incremental());
    if let Ok(out) = result {
        assert!(!contains(&out, b"QXZ"), "the append keeps the removed text");
    }
    let out = save(&mut editor, true);
    assert!(PdfDocument::from_bytes(out).unwrap().extract_text(0).unwrap().contains("PUBLIC"));
}
