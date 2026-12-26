//! The names a font gives its glyphs, after a redaction: a subset numbered in
//! the order its letters were used spells the removed word in `/Differences`,
//! and `/CharSet` and `/CIDSet` list the same glyphs. A code only the secret
//! showed loses its name; one other text shows keeps it.

use super::redact_path_save::{save, RED};
use super::redact_save::{obj, stream, write_pdf};
use super::support::{contains, open_editor_from_bytes, stream_object};
use crate::object::ObjectRef;
use crate::PdfDocument;

const BOX: [f32; 4] = [15.0, 135.0, 130.0, 170.0];

/// Codes 1 to 9 spell `John Smit`; page 1 shows `Jo` in the same font.
fn fixture(encoding: &str, extra: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    let page = |id: u32, contents: u32| {
        obj(
            id,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] \
                 /Resources << /Font << /F1 5 0 R >> >> /Contents {contents} 0 R >>"
            ),
        )
    };
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
        page(3, 6),
        page(4, 7),
        obj(
            5,
            &format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /ABCDEF+Custom /FirstChar 1 /LastChar 9 \
                 /Widths [500 500 500 500 500 500 500 500 500] /FontDescriptor 8 0 R \
                 /Encoding {encoding} >>"
            ),
        ),
        stream(6, b"BT /F1 12 Tf 1 0 0 1 20 150 Tm <010203040506070809> Tj ET\n"),
        stream(7, b"BT /F1 12 Tf 1 0 0 1 20 150 Tm <0102> Tj ET\n"),
        obj(
            8,
            "<< /Type /FontDescriptor /FontName /ABCDEF+Custom /Flags 4 \
             /CharSet (/J/o/h/n/space/S/m/i/t) >>",
        ),
    ];
    objects.extend(extra);
    write_pdf(&objects)
}

fn redact(source: &[u8], garbage_collect: bool) -> Vec<u8> {
    let mut editor = open_editor_from_bytes(source, "redact_glyph_names");
    editor.add_redaction(0, BOX, Some(RED)).unwrap();
    editor.apply_redactions_destructive(Default::default()).unwrap();
    save(&mut editor, garbage_collect)
}

const DIFFERENCES: &str = "[1 /J /o /h /n /space /S /m /i /t]";

/// The names of the letters only the secret used leave the file, wherever the
/// encoding and its array are written; those of `Jo` stay.
#[test]
fn glyph_names_only_the_removed_text_used_leave_the_font() {
    let direct = format!("<< /Type /Encoding /Differences {DIFFERENCES} >>");
    for (case, encoding, extra) in [
        ("direct", direct.as_str(), vec![]),
        ("shared encoding", "9 0 R", vec![obj(9, &direct)]),
        (
            "shared array",
            "9 0 R",
            vec![obj(9, "<< /Type /Encoding /Differences 10 0 R >>"), obj(10, DIFFERENCES)],
        ),
    ] {
        let source = fixture(encoding, extra);
        for garbage_collect in [true, false] {
            let out = redact(&source, garbage_collect);
            for name in ["/h", "/n", "/S", "/m", "/i", "/t"] {
                for end in [" ", "/", "]", ")"] {
                    let spelled = format!("{name}{end}");
                    assert!(
                        !contains(&out, spelled.as_bytes()),
                        "{case}, gc={garbage_collect}: {spelled:?} is in the file"
                    );
                }
            }
            let doc = PdfDocument::from_bytes(out).unwrap();
            assert_eq!(doc.extract_text(1).unwrap().trim(), "Jo", "{case}, gc={garbage_collect}");
        }
    }
}

/// An encoding another font shares is left as it is for that font, and the
/// redacted font takes its own.
#[test]
fn an_encoding_two_fonts_share_is_split() {
    let encoding = format!("<< /Type /Encoding /Differences {DIFFERENCES} >>");
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
        obj(9, &encoding),
    ];
    for (page, font, contents, codes) in
        [(3, 5, 6, "010203040506070809"), (4, 10, 7, "060708")]
    {
        objects.push(obj(
            page,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] \
                 /Resources << /Font << /F1 {font} 0 R >> >> /Contents {contents} 0 R >>"
            ),
        ));
        objects.push(obj(
            font,
            "<< /Type /Font /Subtype /Type1 /BaseFont /ABCDEF+Custom /FirstChar 1 /LastChar 9 \
             /Widths [500 500 500 500 500 500 500 500 500] /Encoding 9 0 R >>",
        ));
        objects.push(stream(
            contents,
            format!("BT /F1 12 Tf 1 0 0 1 20 150 Tm <{codes}> Tj ET\n").as_bytes(),
        ));
    }
    let source = write_pdf(&objects);
    for garbage_collect in [true, false] {
        let out = redact(&source, garbage_collect);
        let doc = PdfDocument::from_bytes(out).unwrap();
        assert_eq!(doc.extract_text(1).unwrap().trim(), "Smi", "gc={garbage_collect}");
        let page = doc.load_object(doc.get_page_ref(0).unwrap()).unwrap();
        let resources = doc.resolve_object(&page.as_dict().unwrap()["Resources"]).unwrap();
        let fonts = doc.resolve_object(&resources.as_dict().unwrap()["Font"]).unwrap();
        let font = doc.resolve_object(&fonts.as_dict().unwrap()["F1"]).unwrap();
        let encoding = doc.resolve_object(&font.as_dict().unwrap()["Encoding"]).unwrap();
        let names = doc.resolve_object(&encoding.as_dict().unwrap()["Differences"]).unwrap();
        let named = names.as_array().unwrap().iter().filter(|item| item.as_name().is_some()).count();
        assert_eq!(named, 0, "gc={garbage_collect}: {names:?}");
    }
}

/// The set of the CIDs a subset holds goes with the first of them it loses.
#[test]
fn the_cid_set_of_a_scrubbed_font_leaves_it() {
    let source = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] \
             /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        ),
        stream(
            4,
            b"BT /F1 12 Tf 1 0 0 1 20 150 Tm <00020003> Tj 1 0 0 1 20 60 Tm <0001> Tj ET\n",
        ),
        obj(
            5,
            "<< /Type /Font /Subtype /Type0 /BaseFont /ABCDEF+Custom /Encoding /Identity-H \
             /DescendantFonts [6 0 R] >>",
        ),
        obj(
            6,
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /ABCDEF+Custom \
             /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
             /DW 1000 /FontDescriptor 7 0 R >>",
        ),
        obj(7, "<< /Type /FontDescriptor /FontName /ABCDEF+Custom /Flags 4 /CIDSet 8 0 R >>"),
        stream(8, b"CIDSETBYTES"),
    ]);
    for garbage_collect in [true, false] {
        let out = redact(&source, garbage_collect);
        assert!(!contains(&out, b"CIDSETBYTES"), "gc={garbage_collect}: the set is in the file");
        assert!(!contains(&out, b"/CIDSet"), "gc={garbage_collect}: the set is named");
        let doc = PdfDocument::from_bytes(out.clone()).unwrap();
        let kept = (1..40).any(|id| {
            doc.load_object(ObjectRef::new(id, 0))
                .ok()
                .and_then(|o| o.as_dict().map(|d| d.get("CIDSystemInfo").is_some()))
                .unwrap_or(false)
        });
        assert!(kept, "gc={garbage_collect}: the font went with its set");
    }
}

/// A font written into the resources of a form that is drawn twice: each copy
/// of the form loses another letter, and the font keeps the widths of both.
#[test]
fn a_direct_font_of_two_form_copies_keeps_what_either_shows() {
    let form = stream_object(
        5,
        "/Type /XObject /Subtype /Form /BBox [-5 -5 60 20] /Resources << /Font << /F1 << \
         /Type /Font /Subtype /TrueType /BaseFont /ABCDEF+Custom /FirstChar 65 /LastChar 66 \
         /Widths [611 723] >> >> >>",
        b"BT /F1 12 Tf 0 0 Td (A) Tj 30 0 Td (B) Tj ET\n",
    );
    let source = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R \
             /Resources << /XObject << /Fm0 5 0 R >> >> >>",
        ),
        stream(4, b"q 1 0 0 1 20 200 cm /Fm0 Do Q q 1 0 0 1 20 100 cm /Fm0 Do Q\n"),
        (5, form),
    ]);
    let mut editor = open_editor_from_bytes(&source, "redact_glyph_names");
    editor.add_redaction(0, [18.0, 198.0, 30.0, 212.0], Some(RED)).unwrap();
    editor.add_redaction(0, [48.0, 98.0, 60.0, 112.0], Some(RED)).unwrap();
    let report = editor.apply_redactions_destructive(Default::default()).unwrap();
    assert_eq!((report.glyphs_removed, report.xobjects_specialized), (2, 2));
    let out = save(&mut editor, true);
    let doc = PdfDocument::from_bytes(out).unwrap();
    let widths: Vec<(char, f32)> =
        doc.extract_chars(0).unwrap().iter().map(|c| (c.char, c.advance_width)).collect();
    assert_eq!(widths.len(), 2, "{widths:?}");
    for (c, units) in [('A', 611.0), ('B', 723.0)] {
        let width = widths.iter().find(|(found, _)| *found == c).map(|(_, width)| *width);
        assert!(width.is_some_and(|w| (w - units * 0.012).abs() < 0.01), "{c}: {widths:?}");
    }
}
