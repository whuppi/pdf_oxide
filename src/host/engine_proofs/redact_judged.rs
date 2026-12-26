//! What the redaction pass may take as known, and what it must not guess: the
//! width a font states, the resources a stream reads, the ink of a glyph and
//! the picture a pattern or a shading paints. What it cannot tell is refused,
//! never kept. Then the reads and edits of a session between the redaction and
//! its save.

use super::redact_leftovers::{data, pages, IMAGE, TEXT};
use super::redact_path_save::{assert_absent_everywhere, save, RED};
use super::redact_save::{obj, stream};
use super::support::{contains, open_editor_from_bytes};
use crate::editor::DocumentEditor;
use crate::error::{Error, Result};
use crate::object::{Object, ObjectRef};
use crate::PdfDocument;

fn redact(source: &[u8], rect: [f32; 4]) -> Result<Vec<u8>> {
    let mut editor = open_editor_from_bytes(source, "redact_judged");
    editor.add_redaction(0, rect, Some(RED))?;
    editor.apply_redactions_destructive(Default::default())?;
    Ok(save(&mut editor, true))
}

fn assert_refused(case: &str, source: &[u8], rect: [f32; 4]) {
    match redact(source, rect) {
        Err(Error::Unsupported(why)) => assert!(why.contains("page 0"), "{case}: {why}"),
        Err(other) => panic!("{case}: {other}"),
        Ok(_) => panic!("{case}: redacted without a word"),
    }
}

/// One line of `A`, thirty spaces the font lists no width for, and a word.
fn spaced(font: &str) -> Vec<u8> {
    let content = format!("BT /F9 12 Tf 1 0 0 1 20 150 Tm (A{}QXZ) Tj ET\n{TEXT}", " ".repeat(30));
    let widths = ["700"; 26].join(" ");
    let keys = format!(
        "/Resources << /Font << /F1 5 0 R /F9 << /Type /Font /Subtype /TrueType \
         /Encoding /WinAnsiEncoding {font} >> >> >>"
    );
    let keys = keys.replace("@", &format!("/FirstChar 65 /LastChar 90 /Widths [{widths}]"));
    pages("", "", &[(&keys, &content.replacen("1 0 0 1 20 150 Tm (QXZ)", "1 0 0 1 20 250 Tm (KEPT)", 1))], vec![])
}

/// A code outside `/Widths` has the width the font states for one it leaves
/// out, and without that none is known: never the width of a standard face the
/// font is named like. The word after thirty such codes is judged where a reader
/// draws it, or the page is refused.
#[test]
fn a_code_outside_widths_is_not_as_wide_as_a_standard_face() {
    // 20 + 12 * (0.7 + 30 * 0.5): the space of Helvetica puts it 80 points left.
    let word = [207.0, 145.0, 240.0, 165.0];
    for name in ["Helvetica", "ABCDEF+Helvetica", "Arial", "ArialMT", "TimesNewRoman", "CourierNew"] {
        let stated = format!("/BaseFont /{name} @ /FontDescriptor << /Type /FontDescriptor /MissingWidth 500 >>");
        let out = redact(&spaced(&stated), word).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(!contains(&out, b"QXZ"), "{name}: the word after the spaces is left");
        assert_refused(name, &spaced(&format!("/BaseFont /{name} @")), word);
        // With no widths at all only a true standard font has any.
        let bare = spaced(&format!("/BaseFont /{name}"));
        if name == "Helvetica" {
            redact(&bare, word).unwrap();
        } else {
            assert_refused(name, &bare, word);
        }
    }
}

/// A form without resources reads those of the stream that draws it. The image
/// it draws under the box is cut; a name that stream does not hold either is
/// refused, since a reader may find it elsewhere.
#[test]
fn a_form_without_resources_reads_those_of_the_form_that_draws_it() {
    let picture = |inner: &str| {
        pages(
            "",
            "",
            &[("/Resources << /Font << /F1 5 0 R >> /XObject << /F1 8 0 R >> >>", &format!("/F1 Do {TEXT}"))],
            vec![
                data(8, &format!("/Type /XObject /Subtype /Form /BBox [0 0 300 300] {inner}"), b"/F2 Do"),
                data(
                    9,
                    "/Type /XObject /Subtype /Form /BBox [0 0 300 300]",
                    b"q 100 0 0 20 20 145 cm /Im0 Do Q 0 0 5 5 re f",
                ),
                data(10, IMAGE, b"SECRETIMAG"),
            ],
        )
    };
    let rect = [10.0, 140.0, 140.0, 170.0];
    let out = redact(&picture("/Resources << /XObject << /F2 9 0 R /Im0 10 0 R >> >>"), rect).unwrap();
    assert!(!contains(&out, b"SECRETIMAG"));
    assert_refused("a name nothing holds", &picture("/Resources << /XObject << /F2 9 0 R >> >>"), rect);
}

/// The order the fields of a form are calculated in names them again: a field
/// whose every widget went is written for no list.
#[test]
fn a_field_that_goes_leaves_the_calculation_order() {
    let source = pages(
        "/AcroForm << /Fields [7 0 R 9 0 R] /CO [7 0 R 9 0 R] >>",
        "",
        &[("/Resources << /Font << /F1 5 0 R >> >> /Annots [8 0 R 10 0 R]", TEXT)],
        vec![
            obj(7, "<< /FT /Tx /T (total) /V (SECRETV) /RV (SECRETRV) /Kids [8 0 R] >>"),
            obj(8, "<< /Type /Annot /Subtype /Widget /Parent 7 0 R /Rect [20 140 120 165] >>"),
            obj(9, "<< /FT /Tx /T (other) /V (PUBLICV) /Kids [10 0 R] >>"),
            obj(10, "<< /Type /Annot /Subtype /Widget /Parent 9 0 R /Rect [20 20 120 45] >>"),
        ],
    );
    let out = redact(&source, [15.0, 135.0, 130.0, 170.0]).unwrap();
    assert_absent_everywhere(&out, b"SECRET", true);
    assert!(contains(&out, b"PUBLICV") && contains(&out, b"/CO [9 0 R]"));
}

const BOX: [f32; 4] = [15.0, 135.0, 130.0, 170.0];

/// A shading that is a function of the place can be a picture. Painted under
/// the box, by itself or through a pattern, it refuses the page. A gradient
/// along a line or between circles shows no word and passes, and so does a
/// picture away from the box.
#[test]
fn a_shading_that_can_be_a_picture_is_refused_under_the_box() {
    let function = |id| data(id, "/FunctionType 0 /Domain [0 1 0 1] /Range [0 1] /Size [2 2] /BitsPerSample 8", b"SECR");
    let picture = "/ShadingType 1 /ColorSpace /DeviceGray /Function 9 0 R /Matrix [100 0 0 30";
    let axial = "/ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 300 300] /Function << /FunctionType 2 /Domain [0 1] /N 1 >>";
    let with = |shading: &str, content: &str| {
        let keys = "/Resources << /Font << /F1 5 0 R >> /Shading << /S0 8 0 R >> \
                    /Pattern << /P0 << /PatternType 2 /Shading 8 0 R >> /P1 7 0 R >> >>";
        pages(
            "",
            "",
            &[(keys, &format!("{content}\n{TEXT}"))],
            vec![
                obj(7, "<< /PatternType 2 /Shading 8 0 R >>"),
                obj(8, &format!("<< {shading} >>")),
                function(9),
            ],
        )
    };
    let over = format!("{picture} 20 140]");
    for content in [
        "/S0 sh",
        "/Pattern cs /P0 scn 0 0 300 300 re f",
        "/Pattern cs /P1 scn 0 0 300 300 re f",
    ] {
        assert_refused(content, &with(&over, content), BOX);
        redact(&with(axial, content), BOX).unwrap_or_else(|e| panic!("a gradient, {content}: {e}"));
    }
    redact(&with(&format!("{picture} 180 20]"), "/S0 sh"), BOX).unwrap();
    // A kind that cannot be read is not taken for one that passes.
    assert_refused("no kind", &with("/ColorSpace /DeviceGray /ShadingType /None", "/S0 sh"), BOX);
}

/// A pattern's cell and a soft mask are not rewritten, so what they show under
/// the box refuses the page: an image, an inline one, letters drawn as paths.
/// The hatching of a chart, whose cell repeats under the box, does not.
#[test]
fn a_picture_in_a_pattern_or_a_mask_is_refused_under_the_box() {
    let glyph = "20 140 m 30 160 l 40 140 l 35 140 l 30 150 l 25 140 l h f 50 140 m 50 160 60 160 60 140 c f";
    let resources = "/Resources << /XObject << /Im0 9 0 R >> >>";
    let inline = "q 200 0 0 200 0 100 cm BI /W 2 /H 2 /CS /G /BPC 8 ID ABCD EI Q";
    let image = "q 200 0 0 200 0 100 cm /Im0 Do Q";
    let cell = |step: u32, content: &str| {
        data(
            8,
            &format!("/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 {step} {step}] /XStep {step} /YStep {step} {resources}"),
            content.as_bytes(),
        )
    };
    let painted = |pattern: (u32, Vec<u8>)| {
        pages(
            "",
            "",
            &[(
                "/Resources << /Font << /F1 5 0 R >> /Pattern << /P0 8 0 R >> >>",
                &format!("/Pattern cs /P0 scn 0 0 300 300 re f\n0 g {TEXT}"),
            )],
            vec![pattern, data(9, IMAGE, b"SECRETIMAG")],
        )
    };
    for (case, content) in [("an image", image), ("an inline image", inline), ("letters as paths", glyph)] {
        assert_refused(case, &painted(cell(300, content)), BOX);
    }
    redact(&painted(cell(6, "0 0 m 6 6 l S")), BOX).unwrap();
    let masked = |content: &str| {
        pages(
            "",
            "",
            &[(
                "/Resources << /Font << /F1 5 0 R >> /ExtGState << /G0 << /SMask << /S /Luminosity /G 8 0 R >> >> >> >>",
                &format!("q /G0 gs 0 0 300 300 re f Q\n{TEXT}"),
            )],
            vec![
                data(8, &format!("/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Group << /S /Transparency /CS /DeviceGray >> {resources}"), content.as_bytes()),
                data(9, IMAGE, b"SECRETIMAG"),
            ],
        )
    };
    for (case, content) in [("a mask of an image", image), ("a mask of an inline image", inline), ("a mask of letters", glyph)] {
        assert_refused(case, &masked(content), BOX);
    }
    redact(&masked("1 g 0 0 300 300 re f"), BOX).unwrap();
    // A pattern that cannot be read is not taken for one that passes.
    let unread = pages(
        "",
        "",
        &[(
            "/Resources << /Font << /F1 5 0 R >> /Pattern << /P0 << /PatternType 9 >> >> >>",
            &format!("/Pattern cs /P0 scn 0 0 300 300 re f\n0 g {TEXT}"),
        )],
        vec![],
    );
    assert_refused("an unknown pattern", &unread, BOX);
}

/// A glyph that states no box of its own (`d0`) is as large as what it draws,
/// whatever the font's box says. One that draws what cannot be measured is
/// refused near the box.
#[test]
fn a_glyph_that_states_no_box_is_measured() {
    let font = |glyph: &str| {
        pages(
            "",
            "",
            &[(
                "/Resources << /Font << /F1 5 0 R /T3 7 0 R >> >>",
                &format!("BT /T3 12 Tf 1 0 0 1 60 120 Tm (a) Tj ET\n{TEXT}"),
            )],
            vec![
                obj(
                    7,
                    "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.001 0 0 0.001 0 0] /FirstChar 97 \
                     /LastChar 97 /Widths [1000] /Encoding << /Differences [97 /a] >> /CharProcs << /a 8 0 R >> /Resources << >> >>",
                ),
                stream(8, glyph.as_bytes()),
            ],
        )
    };
    // The glyph stands at y 120 and its ink reaches 36 points up, into the box.
    for glyph in [
        "1000 0 d0 0 0 1000 3000 re f % SECRETGLYPH",
        "1000 0 d0 q 1 0 0 3 0 0 cm 0 0 m 500 1000 l 1000 0 l f Q % SECRETGLYPH",
        "1000 0 d0 q 1000 0 0 3000 0 0 cm BI /W 1 /H 1 /IM true /D [1 0] ID \\x00 EI Q % SECRETGLYPH",
    ] {
        let out = redact(&font(glyph), BOX).unwrap_or_else(|e| panic!("{glyph}: {e}"));
        assert_absent_everywhere(&out, b"SECRETGLYPH", true);
    }
    assert_refused("a form in a glyph", &font("1000 0 d0 /X0 Do"), BOX);
}

/// Letters that are stroked reach half a line's width past their outline, and a
/// line with square ends reaches past its last point.
#[test]
fn a_stroke_is_judged_with_its_width_and_its_ends() {
    // The letters stand on y 118 and end at 126.6; twenty points of line reach 136.6.
    let letters = "20 w 1 Tr BT /F1 12 Tf 1 0 0 1 20 118 Tm (QXZ) Tj ET 0 Tr 1 w\n\
                   BT /F1 12 Tf 1 0 0 1 20 60 Tm (PUBLIC) Tj ET\n";
    let source = pages("", "", &[("/Resources << /Font << /F1 5 0 R >> >>", letters)], vec![]);
    let out = redact(&source, BOX).unwrap();
    assert!(!contains(&out, b"QXZ"), "a stroked letter that reaches the box is left");
    // A diagonal line of width 20 with projecting ends reaches 14.1 up from 122.
    let line = format!("20 w 2 J 41.25 101.5 m 61.75 122 l S 0 J\n{TEXT}");
    let source = pages("", "", &[("/Resources << /Font << /F1 5 0 R >> >>", &line)], vec![]);
    let out = redact(&source, BOX).unwrap();
    assert!(!contains(&out, b"61.75 122 l"), "the line whose end reaches the box is left whole");
}

const MARKED: &str = "/Span << /MCID 0 >> BDC BT /F1 12 Tf 1 0 0 1 20 150 Tm (QXZ) Tj ET EMC\n\
    BT /F1 12 Tf 1 0 0 1 20 60 Tm (PUBLIC) Tj ET\n";

fn tagged(content: &str, keys: &str, element: &str, root: &str, extra: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    let mut objects = vec![
        obj(7, &format!("<< /Type /StructTreeRoot /K 8 0 R {root} >>")),
        obj(8, &format!("<< /Type /StructElem /S /P /P 7 0 R {element} >>")),
    ];
    objects.extend(extra);
    let keys = format!("/Resources << /Font << /F1 5 0 R >> /XObject << /Fm0 9 0 R /Im0 10 0 R >> >> {keys}");
    pages("/StructTreeRoot 7 0 R", "", &[(&keys, content)], objects)
}

/// The structure loses its text when the mark that owned it stood in a form that
/// went whole, when no element says which page it is on, and when it owns an
/// image or a form that went or was cut. Its identifier and the properties an
/// author gave it go too.
#[test]
fn structure_text_goes_however_the_structure_names_its_content() {
    let form = |id| data(id, "/Type /XObject /Subtype /Form /BBox [0 0 100 30] /StructParents 5 /Resources << /Font << /F1 5 0 R >> >>", MARKED.replace("20 150", "2 5").replace("20 60", "2 20").as_bytes());
    let image = |id| data(id, IMAGE, b"SECRETIMAG");
    let strings = "/ActualText (SECRETACTUAL) /Alt (SECRETALT)";
    let whole = format!("q 1 0 0 1 20 140 cm /Fm0 Do Q\n{TEXT}");
    let drawn = format!("q 100 0 0 20 20 145 cm /Im0 Do Q\n{TEXT}");
    let partly = format!("q 100 0 0 200 20 0 cm /Im0 Do Q\n{TEXT}");
    for (case, content, element) in [
        ("in a form that went whole", whole.as_str(), format!("/Pg 3 0 R /K << /Type /MCR /Pg 3 0 R /Stm 9 0 R /MCID 0 >> {strings}")),
        ("on no page", MARKED, format!("/K 0 {strings}")),
        ("a form that went", &whole, format!("/Pg 3 0 R /K << /Type /OBJR /Obj 9 0 R >> {strings}")),
        ("an image that went", &drawn, format!("/Pg 3 0 R /K << /Type /OBJR /Obj 10 0 R >> {strings}")),
        ("an image that was cut", &partly, format!("/Pg 3 0 R /K << /Type /OBJR /Obj 10 0 R >> {strings}")),
        (
            "an identifier and properties",
            MARKED,
            "/Pg 3 0 R /K 0 /ID (SECRETID) /A << /O /UserProperties /P [<< /N (SECRETN) /V (SECRETV) /F (SECRETF) >>] >>".to_string(),
        ),
    ] {
        let source = tagged(content, "", &element, "/IDTree << /Names [(SECRETID) 8 0 R] >>", vec![form(9), image(10)]);
        let out = redact(&source, BOX).unwrap_or_else(|e| panic!("{case}: {e}"));
        let left = String::from_utf8_lossy(&out).into_owned();
        for secret in ["SECRETACTUAL", "SECRETALT", "SECRETN", "SECRETV", "SECRETF"] {
            assert!(!left.contains(secret), "{case}: {secret}");
        }
        assert!(case != "an identifier and properties" || !left.contains("SECRETID"), "{case}");
    }
}

/// Every refusal says which page it is about: a caller marks many at once.
#[test]
fn a_refusal_names_its_page() {
    let bad = "/Resources << /Font << /F1 5 0 R /F9 << /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Odd >> >> >>";
    let good = "/Resources << /Font << /F1 5 0 R >> >>";
    let source = pages("", "", &[(good, TEXT), (bad, "BT /F9 12 Tf 1 0 0 1 20 150 Tm (QXZ) Tj ET")], vec![]);
    let mut editor = open_editor_from_bytes(&source, "redact_judged");
    for page in [0, 1] {
        editor.add_redaction(page, BOX, None).unwrap();
    }
    let refused = editor.apply_redactions_destructive(Default::default()).unwrap_err();
    assert!(refused.to_string().contains("page 1"), "{refused}");
}

/// The page's images as the session lists them after a redaction are those the
/// saved file has.
#[test]
fn the_images_of_a_redacted_page_are_those_that_are_left() {
    let content = format!("q 100 0 0 20 20 145 cm /Im0 Do Q q 100 0 0 200 20 0 cm /Im1 Do Q q 9 0 0 9 200 20 cm /Im2 Do Q {TEXT}");
    let keys = "/Resources << /Font << /F1 5 0 R >> /XObject << /Im0 8 0 R /Im1 9 0 R /Im2 9 0 R >> >>";
    let source = pages("", "", &[(keys, &content)], vec![data(8, IMAGE, b"SECRETIMAG"), data(9, IMAGE, b"PUBLICIMAG")]);
    let mut editor = open_editor_from_bytes(&source, "redact_judged");
    let places = |editor: &mut DocumentEditor| {
        let images = editor.get_page_image_placements(0).unwrap();
        images.iter().map(|image| image.bounds.map(|v| v.round() as i32)).collect::<Vec<_>>()
    };
    assert_eq!(places(&mut editor).len(), 3);
    editor.add_redaction(0, BOX, Some(RED)).unwrap();
    editor.apply_redactions_destructive(Default::default()).unwrap();
    let shown = places(&mut editor);
    let mut saved = open_editor_from_bytes(&save(&mut editor, true), "redact_judged");
    assert_eq!(shown, places(&mut saved));
    assert_eq!(shown, [[20, 0, 100, 200], [200, 20, 9, 9]]);
}

/// An edit that draws under the box after the redaction does not cost the
/// session its save: what it drew there goes with the rest.
#[test]
fn an_edit_that_draws_under_the_box_later_can_be_saved() {
    let source = pages("", "", &[("/Resources << /Font << /F1 5 0 R >> >>", TEXT)], vec![]);
    for layer in ["background", "foreground"] {
        let mut editor = open_editor_from_bytes(&source, "redact_judged");
        editor.add_redaction(0, [0.0, 100.0, 300.0, 200.0], Some(RED)).unwrap();
        editor.apply_redactions_destructive(Default::default()).unwrap();
        crate::host::dispatch::edit_watermark(&mut editor, None, "DRAFT", 24.0, 0.0, 1.0, 0.5, 0.5, 0.5, layer, crate::host::dispatch::WatermarkPosition::Centre).unwrap();
        let out = editor.save_to_bytes().unwrap_or_else(|e| panic!("{layer}: {e}"));
        let text = PdfDocument::from_bytes(out).unwrap().extract_text(0).unwrap();
        assert!(text.contains("PUBLIC") && !text.contains("QXZ"), "{layer}: {text:?}");
    }
}

/// The `/Redact` annotations a redaction applies are those the page has now: one
/// an edit of the session took out is not applied, and does not fail the call.
#[test]
fn the_marks_applied_are_those_the_session_left() {
    let source = pages(
        "",
        "",
        &[("/Resources << /Font << /F1 5 0 R >> >> /Annots [8 0 R]", TEXT)],
        vec![obj(8, "<< /Type /Annot /Subtype /Redact /Rect [15 135 130 170] >>")],
    );
    let mut editor = open_editor_from_bytes(&source, "redact_judged");
    assert_eq!(editor.redaction_count(0).unwrap(), 1);
    let mark = PdfDocument::from_bytes(source.clone()).unwrap();
    let Object::Dictionary(mut link) = mark.load_object(ObjectRef::new(8, 0)).unwrap() else {
        panic!("the mark is a dictionary");
    };
    link.insert("Subtype".to_string(), Object::Name("Link".to_string()));
    editor.insert_modified(8, Object::Dictionary(link));
    assert_eq!(editor.redaction_count(0).unwrap(), 0);
    let report = editor.apply_redactions_destructive(Default::default()).unwrap();
    assert_eq!(report.regions, 0);
    let out = save(&mut editor, true);
    assert!(contains(&out, b"QXZ"));

    // One written into the page's own array is a mark as any other.
    let inline = pages(
        "",
        "",
        &[(
            "/Resources << /Font << /F1 5 0 R >> >> \
             /Annots [<< /Type /Annot /Subtype /Redact /Rect [15 135 130 170] >>]",
            TEXT,
        )],
        vec![],
    );
    let mut editor = open_editor_from_bytes(&inline, "redact_judged");
    assert_eq!(editor.redaction_count(0).unwrap(), 1);
    editor.apply_redactions_destructive(Default::default()).unwrap();
    assert!(!contains(&save(&mut editor, true), b"QXZ"));
}

/// A page turned by `/Rotate` and one whose crop box starts away from the
/// origin: the box of a search hit, given back as it came, takes the hit.
#[test]
fn the_box_of_a_search_hit_takes_the_hit_on_a_turned_or_cropped_page() {
    let options = crate::search::SearchOptions::default();
    for keys in ["/Rotate 90", "/Rotate 180", "/Rotate 270", "/CropBox [10 40 290 290]", "/Rotate 90 /CropBox [10 40 290 290]"] {
        let keys = format!("/Resources << /Font << /F1 5 0 R >> >> {keys}");
        let source = pages("", "", &[(&keys, TEXT)], vec![]);
        let doc = PdfDocument::from_bytes(source.clone()).unwrap();
        let hits = crate::search::TextSearcher::search(&doc, "QXZ", &options).unwrap();
        assert_eq!(hits.len(), 1, "{keys}");
        let b = hits[0].bbox;
        let out = redact(&source, [b.x, b.y, b.x + b.width, b.y + b.height]).unwrap();
        assert!(!contains(&out, b"QXZ") && contains(&out, b"PUBLIC"), "{keys}");
    }
    // A landscape page drawn sideways and turned upright, as most are written.
    for (turn, matrix) in [(90, "0 1 -1 0 150 20"), (270, "0 -1 1 0 150 280"), (180, "-1 0 0 -1 280 150")] {
        let content = format!("BT /F1 12 Tf {matrix} Tm (QXZ) Tj 1 0 0 1 20 60 Tm (PUBLIC) Tj ET");
        let keys = format!("/Resources << /Font << /F1 5 0 R >> >> /Rotate {turn}");
        let source = pages("", "", &[(&keys, &content)], vec![]);
        let doc = PdfDocument::from_bytes(source.clone()).unwrap();
        let hits = crate::search::TextSearcher::search(&doc, "QXZ", &options).unwrap();
        let b = hits[0].bbox;
        let out = redact(&source, [b.x, b.y, b.x + b.width, b.y + b.height]).unwrap();
        assert!(!contains(&out, b"QXZ") && contains(&out, b"PUBLIC"), "drawn sideways, turned {turn}");
    }
}
