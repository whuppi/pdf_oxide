//! What a flatten call reads the save draws from, and every edit between them
//! drops it.

use std::sync::atomic::Ordering;

use super::support::{obj, open_editor_from_bytes, stream_object, write_pdf};
use crate::cancel::CancelCheck;
use crate::editor::{DocumentEditor, SaveOptions};
use crate::host::dispatch;

/// Two pages: the first with `squares` square annotations that share one
/// appearance, and both with a text field that has a value and an appearance.
fn document(squares: usize) -> Vec<u8> {
    let annots: Vec<String> = (0..squares).map(|k| format!("{} 0 R", 20 + k)).collect();
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [8 0 R 9 0 R] /DA (/Helv 10 Tf 0 g) >> >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
        obj(3, &format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Annots [8 0 R {}] >>", annots.join(" "))),
        obj(4, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Annots [9 0 R] >>"),
        (5, stream_object(5, "/Type /XObject /Subtype /Form /BBox [0 0 100 20]", b"0 0 m S")),
        obj(8, "<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /V (one) /F 4 /Rect [10 10 110 30] /AP << /N 5 0 R >> >>"),
        obj(9, "<< /Type /Annot /Subtype /Widget /FT /Tx /T (b) /V (two) /F 4 /Rect [10 10 110 30] /AP << /N 5 0 R >> >>"),
    ];
    for k in 0..squares {
        objects.push(obj(
            20 + k as u32,
            "<< /Type /Annot /Subtype /Square /F 4 /Rect [20 40 60 80] /AP << /N 5 0 R >> >>",
        ));
    }
    write_pdf(&objects)
}

fn save(editor: &mut DocumentEditor) -> Vec<u8> {
    editor.save_to_bytes_with_options(SaveOptions::full_rewrite()).expect("saves")
}

/// The annotations parsed by an annotation flatten and its save.
fn parses(squares: usize) -> usize {
    let mut editor = open_editor_from_bytes(&document(squares), "flatten_reading");
    let before = editor.source().annotation_parses.load(Ordering::Relaxed);
    dispatch::edit_flatten_annotations(&mut editor, Some(&[0])).expect("flattens");
    save(&mut editor);
    editor.source().annotation_parses.load(Ordering::Relaxed) - before
}

/// A Dart battery sees the flattened file, not how often an annotation was
/// parsed for it.
#[test]
fn a_flattened_annotation_is_parsed_once() {
    // The squares, and the one widget of the page: the call reads each once.
    assert_eq!(parses(10) - 10, parses(100) - 100, "parses beyond one a square");
    assert!(parses(100) <= 110, "{} parses for 100 squares", parses(100));
}

/// Bytes that do not compress.
fn noise(length: usize) -> Vec<u8> {
    let mut state = 0x2545_F491u32;
    (0..length)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect()
}

/// Two pages with every kind of thing an edit op changes: a text field, a check
/// box, a combo box, a list box, an image, an unembedded Helvetica and a
/// document information dictionary on the first page, a text field on the
/// second.
fn rich() -> Vec<u8> {
    let widget = |id: u32, rest: &str, page: u32| {
        obj(id, &format!("<< /Type /Annot /Subtype /Widget /F 4 /P {page} 0 R {rest} >>"))
    };
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [8 0 R 9 0 R 10 0 R 11 0 R 12 0 R] /DA (/Helv 10 Tf 0 g) >> >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Contents 6 0 R /Resources << /Font << /F 13 0 R >> /XObject << /Im0 14 0 R >> >> /Annots [8 0 R 10 0 R 11 0 R 12 0 R] >>"),
        obj(4, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Annots [9 0 R] >>"),
        (5, stream_object(5, "/Type /XObject /Subtype /Form /BBox [0 0 100 20]", b"0 0 m S")),
        (6, stream_object(6, "", b"BT /F 12 Tf 20 700 Td (hello) Tj ET q 100 0 0 100 100 100 cm /Im0 Do Q")),
        widget(8, "/FT /Tx /T (a) /V (one) /Rect [10 10 110 30] /AP << /N 5 0 R >>", 3),
        widget(9, "/FT /Tx /T (b) /V (two) /Rect [10 10 110 30] /AP << /N 5 0 R >>", 4),
        widget(10, "/FT /Btn /T (c) /V /Off /AS /Off /Rect [10 40 30 60] /AP << /N << /Yes 5 0 R /Off 5 0 R >> >>", 3),
        widget(11, "/FT /Ch /T (d) /Ff 131072 /Opt [(x) (y)] /V (x) /Rect [10 70 110 90]", 3),
        widget(12, "/FT /Ch /T (e) /Ff 2097152 /Opt [(x) (y)] /V (x) /Rect [10 100 110 130]", 3),
        obj(13, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"),
        (14, stream_object(14, "/Type /XObject /Subtype /Image /Width 200 /Height 200 /ColorSpace /DeviceGray /BitsPerComponent 8", &noise(200 * 200))),
        // A standard font embedded, so that there is one to unembed.
        obj(15, "<< /Type /FontDescriptor /FontName /Courier /Flags 32 /FontFile2 16 0 R >>"),
        (16, stream_object(16, "", b"not a font")),
    ])
}

type Edit = fn(&mut DocumentEditor);

fn mark_redaction(e: &mut DocumentEditor) {
    dispatch::edit_add_redaction(e, 0, [0.0, 690.0, 100.0, 720.0], None).expect("marks");
}

fn png() -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 20, 20, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).expect("the PNG encodes");
    out.into_inner()
}

/// The edit each `editOp` of the wire makes, with what has to be done before the
/// flatten for it to have something to do.
const OPS: [(&str, Option<Edit>, Edit); 42] = [
    ("keepPages", None, |e| dispatch::edit_select_pages(e, &[0]).expect("keeps")),
    ("deletePages", None, |e| dispatch::edit_delete_pages(e, &[1]).expect("deletes")),
    ("rotatePages", None, |e| dispatch::edit_rotate_pages(e, &[0], 90).expect("rotates")),
    ("setRotation", None, |e| dispatch::edit_set_rotation(e, &[0], 90).expect("rotates")),
    ("setMetadata", None, |e| {
        let info = crate::editor::DocumentInfo { title: Some("t".to_string()), ..Default::default() };
        dispatch::edit_set_metadata(e, info).expect("sets")
    }),
    ("movePage", None, |e| dispatch::edit_move_page(e, 0, 1).expect("moves")),
    ("flattenForms", None, |e| dispatch::edit_flatten_forms(e, Some(&[1])).expect("flattens")),
    ("flattenAnnotations", None, |e| dispatch::edit_flatten_annotations(e, Some(&[1])).expect("flattens")),
    ("clearRedactions", Some(mark_redaction), dispatch::edit_clear_redactions),
    ("applyRedactions", Some(mark_redaction), |e| {
        dispatch::edit_apply_redactions(e, &CancelCheck::none()).expect("applies");
    }),
    ("redact", None, |e| {
        dispatch::edit_redact(e, 0, &[[0.0, 690.0, 100.0, 720.0]], None, &CancelCheck::none()).expect("redacts");
    }),
    ("sanitize", None, |e| {
        dispatch::edit_sanitize(e, &["metadata", "scripts"], &CancelCheck::none()).expect("sanitizes");
    }),
    ("setMediaBox", None, |e| dispatch::edit_set_media_box(e, &[0], [0.0, 0.0, 500.0, 700.0]).expect("sets")),
    ("setCropBox", None, |e| dispatch::edit_set_crop_box(e, &[0], Some([0.0, 0.0, 500.0, 700.0])).expect("sets")),
    ("reduceImages", None, |e| {
        let policy = dispatch::ImagePolicyArgs {
            color_ppi: Some(1.0),
            gray_ppi: Some(1.0),
            mono_ppi: Some(1.0),
            downsample_threshold: 1.0,
            jpeg_quality: 10,
            allow_lossy: true,
            convert_cmyk_to_rgb: false,
            min_pixels: 1,
            min_savings: -1000.0,
            chroma: "auto".into(),
            recompress_jpeg: true,
        };
        dispatch::edit_reduce_images(e, policy, &CancelCheck::none()).expect("reduces");
    }),
    ("embedFile", None, |e| {
        let data = dispatch::FileData::Whole(b"x".to_vec());
        dispatch::edit_embed_file(e, "a.txt", data, "", "text/plain", "").expect("embeds")
    }),
    ("watermark", None, |e| {
        dispatch::edit_watermark(e, None, "w", 20.0, 0.0, 0.5, 0.5, 0.5, 0.5, "foreground", dispatch::WatermarkPosition::Centre)
            .expect("watermarks")
    }),
    ("addStamp", None, |e| {
        dispatch::edit_add_stamp(e, &[0], "Approved", 10.0, 10.0, 80.0, 20.0, 1.0).expect("adds")
    }),
    ("addImageStamp", None, |e| {
        dispatch::edit_add_image_stamp(e, &[0], png(), 10.0, 10.0, 40.0, 40.0, 1.0).expect("stamps")
    }),
    ("unembedStandardFonts", None, |e| {
        dispatch::edit_unembed_standard_fonts(e).expect("unembeds");
    }),
    ("setFormFieldValue", None, |e| dispatch::edit_set_form_field_value(e, "a", "new").expect("sets")),
    ("setFormFieldChoice", None, |e| dispatch::edit_set_form_field_choice(e, "d", "y").expect("sets")),
    ("setFormFieldChoices", None, |e| {
        dispatch::edit_set_form_field_choices(e, "e", &["y".to_string()]).expect("sets")
    }),
    ("clearFormFieldValue", None, |e| dispatch::edit_clear_form_field_value(e, "a").expect("clears")),
    ("setCheckboxFieldValue", None, |e| dispatch::edit_set_checkbox_field_value(e, "c", true).expect("sets")),
    ("cropMargins", None, |e| dispatch::edit_crop_margins(e, 1.0, 1.0, 1.0, 1.0).expect("crops")),
    ("convertToPdfA", None, |e| {
        dispatch::edit_convert_to_pdf_a(e, 2, &CancelCheck::none()).expect("converts");
    }),
    ("setImageBounds", None, |e| {
        dispatch::edit_set_image_bounds(e, 0, &[], "Im0", 30.0, 30.0, 40.0, 40.0).expect("moves")
    }),
    ("addRedaction", None, mark_redaction),
    ("scrubMetadata", None, |e| dispatch::edit_scrub_metadata(e, &CancelCheck::none()).expect("scrubs")),
    ("removeFormField", None, |e| dispatch::edit_remove_form_field(e, "a").expect("removes")),
    ("setFormFieldReadOnly", None, |e| dispatch::edit_set_form_field_readonly(e, "a", true).expect("sets")),
    ("setFormFieldRequired", None, |e| dispatch::edit_set_form_field_required(e, "a", true).expect("sets")),
    ("setFormFieldTooltip", None, |e| dispatch::edit_set_form_field_tooltip(e, "a", Some("t")).expect("sets")),
    ("setFormFieldBounds", None, |e| {
        dispatch::edit_set_form_field_bounds(e, "a", 1.0, 1.0, 50.0, 20.0).expect("sets")
    }),
    ("setFormFieldMaxLength", None, |e| {
        dispatch::edit_set_form_field_max_length(e, "a", Some(8)).expect("sets")
    }),
    ("setFormFieldAlignment", None, |e| {
        dispatch::edit_set_form_field_alignment(e, "a", "right").expect("sets")
    }),
    ("setFormFieldBackgroundColor", None, |e| {
        dispatch::edit_set_form_field_background_color(e, "a", Some([1.0, 0.0, 0.0])).expect("sets")
    }),
    ("setFormFieldBorderColor", None, |e| {
        dispatch::edit_set_form_field_border_color(e, "a", Some([1.0, 0.0, 0.0])).expect("sets")
    }),
    ("setFormFieldBorderWidth", None, |e| {
        dispatch::edit_set_form_field_border_width(e, "a", 2.0).expect("sets")
    }),
    ("setFormFieldAppearance", None, |e| {
        dispatch::edit_set_form_field_appearance(e, "a", "Helv", 10.0, 0.0, 0.0, 0.0).expect("sets")
    }),
    ("setFormFieldFlags", None, |e| dispatch::edit_set_form_field_flags(e, "a", 1).expect("sets")),
];

/// The `editOp` names the wire's dispatch matches.
fn wire_ops() -> Vec<&'static str> {
    let source = include_str!("../ops/editor.rs");
    let arms = source.split("match edit_op {").nth(1).expect("the dispatch");
    let arms = arms.split("unknown editOp").next().expect("the last arm");
    arms.lines()
        .filter(|line| line.starts_with("        \""))
        .map(|line| {
            // An arm written any other way is one this scrape would miss.
            line.strip_prefix("        \"")
                .and_then(|arm| arm.strip_suffix("\" => {"))
                .filter(|name| !name.contains('"'))
                .unwrap_or_else(|| panic!("an arm this scrape cannot read: {line}"))
        })
        .collect()
}

/// Every op of the wire is listed, so an op that is added is proven with the
/// others: it drops what a flatten read, unless it is one of the two flattens,
/// which keep it.
///
/// The reading is state inside the editor. A Dart battery would see a stale
/// one only for an edit that changes what an annotation draws, and most of
/// these change none today.
#[test]
fn every_edit_after_a_flatten_drops_what_it_read() {
    let mut listed: Vec<&str> = OPS.iter().map(|(name, ..)| *name).collect();
    let mut wire = wire_ops();
    listed.sort_unstable();
    wire.sort_unstable();
    assert_eq!(listed, wire, "an op of the wire is not listed here, or one here is no op");

    let mut wrong = Vec::new();
    for (name, before, edit) in OPS {
        // Each is refused without its feature, so it edits nothing there.
        if cfg!(not(feature = "rendering")) && name == "reduceImages"
            || cfg!(not(all(feature = "pdfa", feature = "rendering"))) && name == "convertToPdfA"
        {
            continue;
        }
        let mut editor = open_editor_from_bytes(&rich(), "flatten_reading");
        if let Some(before) = before {
            before(&mut editor);
        }
        dispatch::edit_flatten_annotations(&mut editor, Some(&[0])).expect("flattens");
        assert!(editor.has_flatten_reading(), "{name}: nothing was read");
        edit(&mut editor);
        let keeps = matches!(name, "flattenForms" | "flattenAnnotations");
        if editor.has_flatten_reading() != keeps {
            wrong.push(name);
        }
    }
    assert!(wrong.is_empty(), "the reading survived, or a flatten dropped it: {wrong:?}");
}

/// No Dart call shows what an editor holds of an earlier flatten, and none
/// takes a mark back.
#[test]
fn a_mark_taken_back_drops_what_was_read() {
    let mut editor = open_editor_from_bytes(&document(3), "flatten_reading");
    dispatch::edit_flatten_annotations(&mut editor, None).expect("flattens");
    editor.unmark_page_for_flatten(0);
    assert!(!editor.has_flatten_reading());
}

/// A second flatten reads only the pages it marks and merges them into what the
/// first read: the file is the one the same edits give with one flatten.
#[test]
fn flattens_page_by_page_save_what_one_flatten_saves() {
    let apart = {
        let mut editor = open_editor_from_bytes(&rich(), "flatten_reading");
        dispatch::edit_flatten_forms(&mut editor, Some(&[0])).expect("flattens");
        dispatch::edit_set_form_field_value(&mut editor, "b", "new").expect("sets");
        dispatch::edit_flatten_forms(&mut editor, Some(&[1])).expect("flattens");
        save(&mut editor)
    };
    let together = {
        let mut editor = open_editor_from_bytes(&rich(), "flatten_reading");
        dispatch::edit_set_form_field_value(&mut editor, "b", "new").expect("sets");
        dispatch::edit_flatten_forms(&mut editor, Some(&[0, 1])).expect("flattens");
        save(&mut editor)
    };
    assert_eq!(apart, together);
}

/// The file [`rich`] saves after `flattens`, with no edit between them.
fn saved_after(flattens: &[(bool, &[usize])]) -> Vec<u8> {
    let mut editor = open_editor_from_bytes(&rich(), "flatten_reading");
    for &(forms, pages) in flattens {
        if forms {
            dispatch::edit_flatten_forms(&mut editor, Some(pages)).expect("flattens");
        } else {
            dispatch::edit_flatten_annotations(&mut editor, Some(pages)).expect("flattens");
        }
    }
    save(&mut editor)
}

/// The file of `document(3)` after `flattens` of its annotations, with no edit
/// between them, and the annotations the calls and the save parsed.
fn parsed_after(flattens: &[&[usize]]) -> (Vec<u8>, usize) {
    let mut editor = open_editor_from_bytes(&document(3), "flatten_reading");
    let before = editor.source().annotation_parses.load(Ordering::Relaxed);
    for pages in flattens {
        dispatch::edit_flatten_annotations(&mut editor, Some(pages)).expect("flattens");
    }
    let bytes = save(&mut editor);
    (bytes, editor.source().annotation_parses.load(Ordering::Relaxed) - before)
}

/// The readings of two calls merge: with no edit between them, the save draws
/// from both, so it parses no annotation again and writes what one call for
/// both pages writes.
#[test]
fn flattens_with_no_edit_between_save_what_one_flatten_saves() {
    assert_eq!(parsed_after(&[&[0], &[1]]), parsed_after(&[&[0, 1]]));
}

/// An annotation flatten draws the widgets of its pages too, so a form flatten
/// of the same page adds nothing, whichever comes first.
#[test]
fn the_two_flattens_of_one_page_save_what_the_annotation_flatten_saves() {
    let alone = saved_after(&[(false, &[0])]);
    assert_eq!(saved_after(&[(false, &[0]), (true, &[0])]), alone);
    assert_eq!(saved_after(&[(true, &[0]), (false, &[0])]), alone);
}

/// `pages` pages of one annotation each, flattened a page at a time: the
/// annotations parsed by the calls and the save.
fn parses_page_by_page(pages: usize) -> usize {
    let kids: String = (0..pages).map(|i| format!("{} 0 R ", 10 + i)).collect();
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, &format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>")),
        (5, stream_object(5, "/Type /XObject /Subtype /Form /BBox [0 0 100 20]", b"0 0 m S")),
    ];
    for i in 0..pages {
        objects.push(obj(10 + i as u32, &format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Annots [{} 0 R] >>", 100 + i)));
        objects.push(obj(100 + i as u32, "<< /Type /Annot /Subtype /Square /F 4 /Rect [20 40 60 80] /AP << /N 5 0 R >> >>"));
    }
    let mut editor = open_editor_from_bytes(&write_pdf(&objects), "flatten_reading");
    let before = editor.source().annotation_parses.load(Ordering::Relaxed);
    for page in 0..pages {
        dispatch::edit_flatten_annotations(&mut editor, Some(&[page])).expect("flattens");
    }
    save(&mut editor);
    editor.source().annotation_parses.load(Ordering::Relaxed) - before
}

/// No Dart battery can count the parses: the saved file is the same however
/// many pages were read.
#[test]
fn a_flatten_reads_the_pages_it_marks_and_no_others() {
    assert_eq!(parses_page_by_page(20), 2 * parses_page_by_page(10));
}

/// Two pages, each with a text field: `a` with a value and an appearance, `b`
/// with `value` and no appearance, so that a flatten builds it.
fn unbuilt(value: &str) -> Vec<u8> {
    let second = format!(
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (b) /V {value} /F 4 /Rect [10 10 110 30] >>"
    );
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [8 0 R 9 0 R] /DA (/Helv 10 Tf 0 g) >> >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Annots [8 0 R] >>"),
        obj(4, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Annots [9 0 R] >>"),
        (5, stream_object(5, "/Type /XObject /Subtype /Form /BBox [0 0 100 20]", b"0 0 m S")),
        obj(8, "<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /V (one) /F 4 /Rect [10 10 110 30] /AP << /N 5 0 R >> >>"),
        obj(9, &second),
    ])
}

#[cfg(feature = "rendering")]
/// What a flatten builds to check it can be drawn is thrown away, and so are
/// the object ids it took.
#[test]
fn a_flatten_call_takes_no_object_id() {
    // Greek is in the standard sans and in no standard encoding, so the
    // appearance takes a font of its own.
    let pdf = unbuilt("<FEFF03A9>");
    let next = |flatten: bool| {
        let mut editor = open_editor_from_bytes(&pdf, "flatten_reading");
        if flatten {
            dispatch::edit_flatten_forms(&mut editor, None).expect("flattens");
        }
        editor.alloc_id()
    };
    assert_eq!(next(true), next(false));
}

/// A form flatten marks the pages the editor shows: not a deleted page whose
/// index a merged page took.
#[test]
fn a_form_flatten_does_not_read_a_page_that_is_not_in_the_output() {
    let other = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>"),
    ]);
    let mut editor = open_editor_from_bytes(&unbuilt("(two)"), "flatten_reading");
    dispatch::edit_delete_pages(&mut editor, &[1]).expect("deletes");
    dispatch::edit_merge(&mut editor, &[other]).expect("merges");
    let before = editor.source().annotation_parses.load(Ordering::Relaxed);
    dispatch::edit_flatten_forms(&mut editor, None).expect("flattens");
    let parsed = editor.source().annotation_parses.load(Ordering::Relaxed) - before;
    assert_eq!(parsed, 1, "the widget of the deleted page is read");
}

/// The polls a flatten of `squares` annotations on one page makes.
fn polls(squares: usize) -> usize {
    let mut editor = open_editor_from_bytes(&document(squares), "flatten_reading");
    let counting = CancelCheck::tripping_at(usize::MAX);
    let _job = crate::cancel::enter(&counting);
    dispatch::edit_flatten_annotations(&mut editor, Some(&[0])).expect("flattens");
    counting.polls()
}

/// No Dart battery can count the polls of a job, and a cancel timed from
/// outside cannot be aimed inside one page.
#[test]
fn a_flatten_asks_to_stop_for_every_annotation_of_a_page() {
    assert!(polls(100) - polls(10) >= 90, "{} and {} polls", polls(10), polls(100));
}

/// The same state, after an undo and after a save: no Dart call shows it.
#[test]
fn an_undone_edit_and_a_save_drop_what_was_read() {
    let mut editor = open_editor_from_bytes(&document(3), "flatten_reading");
    dispatch::edit_flatten_annotations(&mut editor, None).expect("flattens");
    let failed: crate::error::Result<()> = editor.undoable(|e| {
        e.set_modified(true);
        Err(crate::error::Error::InvalidOperation("undone".to_string()))
    });
    assert!(failed.is_err());
    assert!(!editor.has_flatten_reading());
    dispatch::edit_flatten_annotations(&mut editor, None).expect("flattens");
    save(&mut editor);
    assert!(!editor.has_flatten_reading());
}
