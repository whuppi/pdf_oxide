//! What a redacted page leaves in the file when the document writes it in a
//! place the page does not own: a field behind a widget written inside
//! `/Annots`, a structure element written inside its parent, a resource that
//! another page lists under a name nobody uses, and a viewport over the box.
//! Each holds the secret once and the saved file holds it nowhere. A blank
//! Type 3 glyph without a box is no reason to refuse a page.

use super::redact_path_save::{assert_absent_everywhere, save, RED};
use super::redact_save::{obj, stream, write_pdf};
use super::sanitize_places::everything;
use super::support::{contains, open_editor_from_bytes, stream_object};
use crate::editor::SaveOptions;
use crate::object::{Object, ObjectRef};
use crate::PdfDocument;

const BOX: [f32; 4] = [15.0, 135.0, 130.0, 170.0];
pub(super) const TEXT: &str = "BT /F1 12 Tf 1 0 0 1 20 150 Tm (QXZ) Tj ET\nBT /F1 12 Tf 1 0 0 1 20 60 Tm (PUBLIC) Tj ET\n";

/// A document of pages 3, 13, 23 and so on, each `(keys, content)`, with the
/// font as object 5.
pub(super) fn pages(catalog: &str, tree: &str, pages: &[(&str, &str)], extra: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    let kids: Vec<String> = (0..pages.len()).map(|at| format!("{} 0 R", at * 10 + 3)).collect();
    let mut objects = vec![
        obj(1, &format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        obj(2, &format!("<< /Type /Pages /Kids [{}] /Count {} {tree} >>", kids.join(" "), pages.len())),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ];
    for (at, (keys, content)) in pages.iter().enumerate() {
        let id = at as u32 * 10 + 3;
        objects.push(obj(
            id,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents {} 0 R {keys} >>",
                id + 1
            ),
        ));
        objects.push(stream(id + 1, content.as_bytes()));
    }
    objects.extend(extra);
    objects.sort_by_key(|(id, _)| *id);
    write_pdf(&objects)
}

fn redact(source: &[u8], redacted: &[usize], garbage_collect: bool) -> Vec<u8> {
    let mut editor = open_editor_from_bytes(source, "redact_leftovers");
    for &page in redacted {
        editor.add_redaction(page, BOX, Some(RED)).unwrap();
    }
    editor.apply_redactions_destructive(Default::default()).unwrap();
    save(&mut editor, garbage_collect)
}

/// The redacted file as the package's own save writes it: its objects packed
/// into object streams.
fn packed(source: &[u8], redacted: &[usize]) -> Vec<u8> {
    let mut editor = open_editor_from_bytes(source, "redact_leftovers");
    for &page in redacted {
        editor.add_redaction(page, BOX, Some(RED)).unwrap();
    }
    editor.apply_redactions_destructive(Default::default()).unwrap();
    editor
        .save_to_bytes_with_options(SaveOptions {
            compress: true,
            garbage_collect: true,
            object_streams: true,
            ..SaveOptions::full_rewrite()
        })
        .unwrap()
}

fn assert_left(case: &str, source: &[u8], redacted: &[usize], gone: &[&str], kept: &[&str]) {
    for garbage_collect in [true, false] {
        let out = redact(source, redacted, garbage_collect);
        for secret in gone {
            println!("{case}: {secret}");
            assert_absent_everywhere(&out, secret.as_bytes(), garbage_collect);
        }
        for public in kept {
            assert!(contains(&out, public.as_bytes()), "{case}, gc={garbage_collect}: {public} went");
        }
        let doc = PdfDocument::from_bytes(out).unwrap();
        for page in 0..doc.page_count().unwrap() {
            let text = doc.extract_text(page).unwrap();
            assert!(text.contains("PUBLIC"), "{case}, page {page}: {text:?}");
        }
    }
    // Every object of the packed file, those in its object streams included.
    let all = everything(packed(source, redacted)).expect("the packed file is read in time");
    for secret in gone {
        assert!(!all.contains(secret), "{case}, packed: {secret} is left");
    }
    for public in kept {
        assert!(all.contains(public), "{case}, packed: {public} went");
    }
}

const FONT: &str = "/Resources << /Font << /F1 5 0 R >> >>";
const UNDER: &str = "/Rect [20 140 120 165]";
const AWAY: &str = "/Rect [20 40 120 65]";

fn widget(keys: &str) -> String {
    format!("<< /Type /Annot /Subtype /Widget {keys} >>")
}

/// A widget written inside `/Annots` names its field by `/Parent` alone. The
/// field goes with it: `/V`, `/DV` and all, and so does a field above it that
/// is left with nothing.
#[test]
fn the_field_of_a_widget_written_inside_annots_goes_with_it() {
    let field = "/FT /Tx /T (name) /V (SECRETV) /DV (SECRETDV)";
    for (case, fields, objects) in [
        ("no kids", "[7 0 R]", vec![obj(7, &format!("<< {field} >>"))]),
        ("empty kids", "[7 0 R]", vec![obj(7, &format!("<< {field} /Kids [] >>"))]),
        (
            "a copy among the kids",
            "[7 0 R]",
            vec![obj(7, &format!("<< {field} /Kids [{}] >>", widget(&format!("/Parent 7 0 R {UNDER}"))))],
        ),
        (
            "under another field",
            "[8 0 R]",
            vec![
                obj(7, &format!("<< {field} /Parent 8 0 R >>")),
                obj(8, "<< /T (SECRETGROUP) /V (SECRETABOVE) /Kids [7 0 R] >>"),
            ],
        ),
        ("listed nowhere", "[]", vec![obj(7, &format!("<< {field} >>"))]),
    ] {
        let source = pages(
            &format!("/AcroForm << /Fields {fields} >>"),
            "",
            &[(&format!("{FONT} /Annots [{}]", widget(&format!("/Parent 7 0 R {UNDER}"))), TEXT)],
            objects,
        );
        let gone = ["SECRETV", "SECRETDV", "SECRETGROUP", "SECRETABOVE"];
        assert_left(case, &source, &[0], &gone, &[]);
    }
}

/// A field that another widget still shows keeps its value.
#[test]
fn a_field_another_widget_shows_keeps_its_value() {
    let under = widget(&format!("/Parent 7 0 R {UNDER}"));
    let away = widget(&format!("/Parent 7 0 R {AWAY}"));
    let field = |kids: &str| obj(7, &format!("<< /FT /Tx /T (name) /V (SHOWNV) {kids} >>"));
    let form = "/AcroForm << /Fields [7 0 R] >>";
    let inside = pages(form, "", &[(&format!("{FONT} /Annots [{under} {away}]"), TEXT)], vec![field("")]);
    assert_left("both inside", &inside, &[0], &[], &["SHOWNV"]);
    let object = pages(
        form,
        "",
        &[(&format!("{FONT} /Annots [{under} 8 0 R]"), TEXT)],
        vec![field("/Kids [8 0 R]"), obj(8, &away)],
    );
    assert_left("the other an object", &object, &[0], &[], &["SHOWNV"]);
}

const MARKED: &str = "/Span << /MCID 0 >> BDC BT /F1 12 Tf 1 0 0 1 20 150 Tm (QXZ) Tj ET EMC\n\
    /Span << /MCID 1 >> BDC BT /F1 12 Tf 1 0 0 1 20 60 Tm (PUBLIC) Tj ET EMC\n";
const STRINGS: &str = "/ActualText (SECRETACTUAL) /Alt (SECRETALT) /E (SECRETE) /T (SECRETT) \
    /A << /O /Table /Summary (SECRETSUMMARY) >>";
const SECRETS: [&str; 5] = ["SECRETACTUAL", "SECRETALT", "SECRETE", "SECRETT", "SECRETSUMMARY"];

/// The strings of an element written inside its parent go when a mark below it
/// goes: in the parent's `/K`, in a list that is an object, below another such
/// element, above an element that is an object, and in the tree's root. Its
/// neighbour outside the box keeps its own.
#[test]
fn an_element_written_inside_its_parent_loses_its_strings() {
    let kid = format!("<< /S /Span /K 0 {STRINGS} >>");
    let near = "<< /S /Span /K 1 /Alt (NEARALT) >>";
    let element = |k: &str| obj(8, &format!("<< /Type /StructElem /S /P /P 7 0 R /Pg 3 0 R /K {k} >>"));
    let root = |k: &str| obj(7, &format!("<< /Type /StructTreeRoot /K {k} >>"));
    let marked = format!(
        "<< /S /Span /K << /Type /MCR /Pg 3 0 R /MCID 0 >> {STRINGS} >>"
    );
    for (case, objects) in [
        ("in the parent", vec![root("8 0 R"), element(&format!("[{kid} {near}]"))]),
        ("alone", vec![root("8 0 R"), element(&format!("[<< /S /L /K {kid} /Alt (SECRETALT) >> {near}]"))]),
        ("a marked content reference", vec![root("8 0 R"), element(&format!("[{marked} {near}]"))]),
        (
            "in a list object",
            vec![root("8 0 R"), element("9 0 R"), obj(9, &format!("[{kid} {near}]"))],
        ),
        (
            "above an element object",
            vec![
                root("8 0 R"),
                element(&format!("[<< /S /Sect /K [10 0 R] {STRINGS} >> {near}]")),
                obj(10, "<< /Type /StructElem /S /Span /P 8 0 R /Pg 3 0 R /K 0 >>"),
            ],
        ),
        (
            "in the root",
            vec![root(&format!("[<< /S /P /Pg 3 0 R /K [{kid} {near}] /Alt (SECRETALT) >>]"))],
        ),
    ] {
        let source = pages("/StructTreeRoot 7 0 R", "", &[(FONT, MARKED)], objects);
        assert_left(case, &source, &[0], &SECRETS, &["NEARALT"]);
    }
    // The parent tree names the element that is an object.
    let source = pages(
        "/StructTreeRoot 7 0 R",
        "",
        &[(&format!("{FONT} /StructParents 0"), MARKED)],
        vec![
            obj(7, "<< /Type /StructTreeRoot /K 8 0 R /ParentTree << /Nums [0 [8 0 R 8 0 R]] >> >>"),
            element(&format!("[{kid} {near}]")),
        ],
    );
    assert_left("named by the parent tree", &source, &[0], &SECRETS, &["NEARALT"]);
}

/// An element written inside its parent that owns a dropped annotation loses
/// its strings too.
#[test]
fn an_element_inside_its_parent_that_owns_a_dropped_annotation_loses_its_strings() {
    let link = format!("<< /Type /Annot /Subtype /Link {UNDER} >>");
    let source = pages(
        "/StructTreeRoot 7 0 R",
        "",
        &[(&format!("{FONT} /Annots [9 0 R]"), TEXT)],
        vec![
            obj(7, "<< /Type /StructTreeRoot /K 8 0 R >>"),
            obj(
                8,
                &format!(
                    "<< /Type /StructElem /S /P /P 7 0 R /Pg 3 0 R \
                     /K [<< /S /Link /K << /Type /OBJR /Obj 9 0 R >> {STRINGS} >>] >>"
                ),
            ),
            obj(9, &link),
        ],
    );
    assert_left("a dropped link", &source, &[0], &SECRETS, &[]);
}

/// Each page shows its own secret in its own marked content, whose list both
/// pages hold.
fn listed(at: usize) -> String {
    format!(
        "/Span /MC{at} BDC BT /F1 12 Tf 1 0 0 1 20 150 Tm (QXZ) Tj ET EMC\n\
         BT /F1 12 Tf 1 0 0 1 20 60 Tm (PUBLIC) Tj ET\n"
    )
}

const LISTS: &str = "/Font << /F1 5 0 R >> /Properties << /MC0 << /ActualText (SECRETONE) >> \
    /MC1 << /ActualText (SECRETTWO) >> >>";

/// Two redacted pages name their lists in one dictionary: neither carries the
/// other's under a name it does not use, whether the dictionary is an object,
/// inherited, or written on each page.
#[test]
fn two_redacted_pages_carry_no_property_list_of_each_other() {
    let own = format!("/Resources << {LISTS} >>");
    let object = vec![obj(8, &format!("<< {LISTS} >>"))];
    for (case, tree, keys, extra) in [
        ("one object", "", "/Resources 8 0 R", object.clone()),
        ("inherited", "/Resources 8 0 R", "", object),
        ("inherited, direct", own.as_str(), "", vec![]),
        ("written on each", "", own.as_str(), vec![]),
    ] {
        let source = pages("", tree, &[(keys, &listed(0)), (keys, &listed(1))], extra);
        assert_left(case, &source, &[0, 1], &["SECRETONE", "SECRETTWO"], &[]);
    }
}

/// What becomes of the objects themselves in a packed save, none of them a
/// stream: a field that goes leaves its number to nothing, a structure element
/// is written again under its own, and the shared resources stay under theirs
/// only for a page that still names them, without the list.
#[test]
fn an_object_that_held_a_secret_goes_or_is_written_again_under_its_number() {
    let annot = widget(&format!("/Parent 7 0 R {UNDER}"));
    let source = pages(
        "/AcroForm << /Fields [7 0 R] >> /StructTreeRoot 9 0 R",
        "",
        &[
            (&format!("/Resources 8 0 R /Annots [{annot}]"), &format!("{MARKED}{}", listed(0))),
            ("/Resources 8 0 R", &listed(1)),
        ],
        vec![
            obj(7, "<< /FT /Tx /T (name) /V (SECRETV) >>"),
            obj(8, &format!("<< {LISTS} >>")),
            obj(9, "<< /Type /StructTreeRoot /K 10 0 R >>"),
            obj(
                10,
                "<< /Type /StructElem /S /P /P 9 0 R /Pg 3 0 R /K [<< /S /Span /K 0 /Alt (SECRETALT) >>] >>",
            ),
        ],
    );
    let object = |saved: &[u8], id: u32| {
        let doc = PdfDocument::from_bytes(saved.to_vec()).unwrap();
        doc.load_object(ObjectRef::new(id, 0)).unwrap_or(Object::Null)
    };
    let one = packed(&source, &[0]);
    assert_eq!(object(&one, 7), Object::Null, "the field");
    let element = format!("{:?}", object(&one, 10));
    assert!(element.contains("Span") && !element.contains("Alt"), "{element}");
    let resources = format!("{:?}", object(&one, 8));
    assert!(resources.contains("MC1") && !resources.contains("MC0"), "{resources}");
    assert_eq!(object(&packed(&source, &[0, 1]), 8), Object::Null, "resources no page names");
}

pub(super) const IMAGE: &str =
    "/Type /XObject /Subtype /Image /Width 10 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8";
const FORM: &str = "/Type /XObject /Subtype /Form /BBox [0 0 100 40]";

pub(super) fn data(id: u32, dict: &str, body: &[u8]) -> (u32, Vec<u8>) {
    (id, stream_object(id, dict, body))
}

/// The same holds of a page the redaction does not touch: a list of resources
/// that every page shares must not carry what the redacted page alone drew
/// under the box. It keeps what the page does use.
#[test]
fn an_untouched_page_carries_nothing_only_the_redacted_page_drew() {
    let all = "/Font << /F1 5 0 R >> /XObject << /Im0 8 0 R /Im1 9 0 R /Fm0 10 0 R >> \
        /Properties << /MC0 << /ActualText (SECRETLIST) >> >>";
    let first = format!(
        "{}q 40 0 0 20 20 140 cm /Im0 Do Q q 1 0 0 1 20 140 cm /Fm0 Do Q\n",
        listed(0)
    );
    let second = "BT /F1 12 Tf 1 0 0 1 20 60 Tm (PUBLIC) Tj ET q 40 0 0 20 20 140 cm /Im1 Do Q\n";
    let own = format!("/Resources << {all} >>");
    let shared = obj(12, &format!("<< {all} >>"));
    for (case, tree, keys, mut extra) in [
        ("one object", "", "/Resources 12 0 R", vec![shared.clone()]),
        ("inherited", "/Resources 12 0 R", "", vec![shared]),
        ("inherited, direct", own.as_str(), "", vec![]),
        ("written on each", "", own.as_str(), vec![]),
    ] {
        extra.extend([
            data(8, IMAGE, b"SECRETIMAG"),
            data(9, IMAGE, b"PUBLICIMAG"),
            data(10, FORM, b"0 0 30 10 re f % SECRETFORM\n"),
        ]);
        let source = pages("", tree, &[(keys, &first), (keys, second)], extra);
        assert_left(
            case,
            &source,
            &[0],
            &["SECRETIMAG", "SECRETFORM", "SECRETLIST"],
            &["PUBLICIMAG"],
        );
    }
}

/// A page whose edits the save draws over it is no exception.
#[test]
fn an_edited_page_carries_nothing_only_the_redacted_page_drew() {
    let source = pages(
        "",
        "",
        &[
            ("/Resources 12 0 R", &format!("{TEXT} q 40 0 0 20 20 140 cm /Im0 Do Q\n")),
            ("/Resources 12 0 R", TEXT),
        ],
        vec![
            data(8, IMAGE, b"SECRETIMAG"),
            obj(12, "<< /Font << /F1 5 0 R >> /XObject << /Im0 8 0 R >> >>"),
        ],
    );
    let mut editor = open_editor_from_bytes(&source, "redact_leftovers");
    editor.add_redaction(0, BOX, Some(RED)).unwrap();
    editor.apply_redactions_destructive(Default::default()).unwrap();
    editor.erase_region(1, [200.0, 200.0, 220.0, 220.0]).unwrap();
    let out = save(&mut editor, true);
    assert_absent_everywhere(&out, b"SECRETIMAG", true);
}

/// What the kept content of a redacted page resolves through something else
/// stays: a form, a Type 3 glyph and an appearance without resources of their
/// own, and a colour space named by another.
#[test]
fn a_redacted_page_keeps_what_its_content_reaches_through_a_form() {
    let content = format!(
        "{TEXT} q 1 0 0 1 20 20 cm /Fm0 Do Q BT /T3 10 Tf 1 0 0 1 200 60 Tm (a) Tj ET /CS0 cs 1 sc 0 0 1 1 re f\n"
    );
    let keys = format!(
        "/Annots [14 0 R] /Resources << /Font << /F1 5 0 R /T3 15 0 R /F9 17 0 R >> /XObject << /Fm0 8 0 R /Im1 9 0 R \
         /Im2 10 0 R /Im3 11 0 R /Im4 12 0 R >> /ColorSpace << /CS0 [/Indexed /CS1 0 <00>] /CS1 [/CalGray << /WhitePoint [1 1 1] /Gamma 1.7 >>] \
         /CS9 [/CalGray << /WhitePoint [1 1 1] /Gamma 9.9 >>] >> /ExtGState << /GS0 << /CA 0.123 >> >> >>"
    );
    let source = pages(
        "",
        "",
        &[(&keys, &content)],
        vec![
            data(8, FORM, b"/Im1 Do"),
            data(9, IMAGE, b"FORMIMAGE."),
            data(10, IMAGE, b"GLYPHIMAGE"),
            data(11, IMAGE, b"LOOKIMAGE."),
            data(12, IMAGE, b"UNUSEDIMAG"),
            obj(14, &format!("<< /Type /Annot /Subtype /Stamp {AWAY} /AP << /N 16 0 R >> >>")),
            obj(
                15,
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] \
                 /FirstChar 97 /LastChar 97 /Widths [1000] /Encoding << /Differences [97 /a] >> /CharProcs << /a 18 0 R >> >>",
            ),
            data(16, FORM, b"/Im3 Do"),
            obj(17, "<< /Type /Font /Subtype /Type1 /BaseFont /Unusedface >>"),
            stream(18, b"1000 0 d0 /Im2 Do"),
        ],
    );
    assert_left(
        "through a form",
        &source,
        &[0],
        &["UNUSEDIMAG", "Unusedface", "9.9", "0.123"],
        &["FORMIMAGE.", "GLYPHIMAGE", "LOOKIMAGE.", "1.7"],
    );
}

/// A viewport over the box goes with its name and its measure; one away from
/// it stays. One whose box cannot be read goes.
#[test]
fn a_viewport_the_box_meets_is_dropped() {
    let viewport = |rect: &str, name: &str| {
        format!("<< /Type /Viewport /BBox {rect} /Name ({name}) /Measure << /Subtype /RL /R ({name}MEASURE) >> >>")
    };
    let over = viewport("[10 130 140 180]", "SECRETVIEW");
    let away = viewport("[10 30 140 80]", "PUBLICVIEW");
    for (case, vp, extra) in [
        ("written on the page", format!("[{over} {away} << /Name (SECRETNOBOX) >>]"), vec![]),
        (
            "objects",
            "7 0 R".to_string(),
            vec![obj(7, "[8 0 R 9 0 R]"), obj(8, &over), obj(9, &away)],
        ),
    ] {
        let source = pages("", "", &[(&format!("{FONT} /VP {vp}"), TEXT)], extra);
        assert_left(case, &source, &[0], &["SECRETVIEW", "SECRETNOBOX"], &["PUBLICVIEW", "PUBLICVIEWMEASURE"]);
    }
}

/// A Type 3 font without a box shows a letter with one and a space without:
/// the space has no ink, so the page is redacted, under the box and away.
#[test]
fn a_blank_glyph_without_a_box_refuses_no_page() {
    for space in ["500 0 d0", "500 0 0 0 0 0 d1", "500 0 d0 q Q"] {
        let content = "BT /T3 12 Tf 1 0 0 1 20 150 Tm (a a) Tj 1 0 0 1 20 60 Tm (b b) Tj ET \
             BT /F1 12 Tf 1 0 0 1 20 40 Tm (PUBLIC) Tj ET";
        let source = pages(
            "",
            "",
            &[("/Resources << /Font << /F1 5 0 R /T3 7 0 R >> >>", content)],
            vec![
                obj(
                    7,
                    "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 0 0] /FontMatrix [0.001 0 0 0.001 0 0] /FirstChar 32 \
                     /LastChar 98 /Widths [500 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 \
                     0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1000 1000] /Encoding << /Differences [32 /space 97 /a /b] >> \
                     /CharProcs << /space 8 0 R /a 9 0 R /b 10 0 R >> >>",
                ),
                stream(8, space.as_bytes()),
                stream(9, b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f % SECRETGLYPH"),
                stream(10, b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f % PUBLICGLYPH"),
            ],
        );
        assert_left(space, &source, &[0], &["SECRETGLYPH"], &["PUBLICGLYPH"]);
    }
}

/// A template is a page no page tree holds. The redaction works on the pages
/// of the tree, so a copy of the content in one stays, and the report says that
/// the document has such a page.
#[test]
fn a_hidden_page_keeps_its_copy_and_the_report_says_so() {
    let copy = "BT /F1 12 Tf 1 0 0 1 20 150 Tm (SECRETCOPY) Tj ET";
    let template = "<< /Type /Template /MediaBox [0 0 300 300] /Contents 8 0 R /Resources << /Font << /F1 5 0 R >> >> >>";
    let extra = || vec![obj(7, template), stream(8, copy.as_bytes()), obj(9, "<< /Names [(t) 7 0 R] >>")];
    for (case, names, hidden) in [
        ("a template", "/Names << /Templates << /Names [(t) 7 0 R] >> >>", true),
        ("below a node", "/Names << /Templates << /Kids [9 0 R] >> >>", true),
        ("a named page of no tree", "/Names << /Pages << /Names [(t) 7 0 R] >> >>", true),
        ("a named page of the tree", "/Names << /Pages << /Names [(t) 3 0 R] >> >>", false),
        ("no names", "", false),
    ] {
        let source = pages(names, "", &[(FONT, TEXT)], extra());
        let mut editor = open_editor_from_bytes(&source, "redact_leftovers");
        editor.add_redaction(0, BOX, Some(RED)).unwrap();
        let report = editor.apply_redactions_destructive(Default::default()).unwrap();
        assert_eq!(report.has_hidden_pages, hidden, "{case}");
        assert_eq!(contains(&save(&mut editor, true), b"SECRETCOPY"), hidden, "{case}");
    }
}

/// A flatten writes resources of its own on the page it draws over. A page that
/// inherited its resources goes on showing its text with them: it no longer
/// inherits any.
#[test]
fn a_flattened_page_keeps_the_resources_it_inherited() {
    for tree in ["/Resources << /Font << /F1 5 0 R >> >>", "/Resources 9 0 R"] {
        let source = pages(
            "/AcroForm << /Fields [8 0 R] >>",
            tree,
            &[("/Annots [7 0 R 8 0 R]", TEXT)],
            vec![
                obj(7, &format!("<< /Type /Annot /Subtype /Stamp {AWAY} /F 4 /AP << /N 10 0 R >> >>")),
                obj(8, &widget(&format!("/FT /Tx /T (f) /V (v) /F 4 {AWAY} /AP << /N 10 0 R >>"))),
                obj(9, "<< /Font << /F1 5 0 R >> >>"),
                data(10, FORM, b"0 0 9 9 re f"),
            ],
        );
        for forms in [false, true] {
            let mut editor = open_editor_from_bytes(&source, "redact_leftovers");
            if forms {
                crate::host::dispatch::edit_flatten_forms(&mut editor, None).unwrap();
            } else {
                crate::host::dispatch::edit_flatten_annotations(&mut editor, None).unwrap();
            }
            let doc = PdfDocument::from_bytes(save(&mut editor, true)).unwrap();
            let page = doc.load_object(ObjectRef::new(3, 0)).unwrap();
            let resources = page.as_dict().unwrap().get("Resources").expect("resources of its own");
            let resources = resources.as_dict().unwrap();
            assert!(resources.contains_key("Font"), "{tree}, forms {forms}: {resources:?}");
            assert!(resources.contains_key("XObject"), "{tree}, forms {forms}: {resources:?}");
        }
    }
}

/// One page, or two, under a tree node `depth` levels up that holds the only
/// resources; each page draws `content`.
fn inheriting(depth: usize, resources: &str, contents: &[&str], extra: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    let count = contents.len();
    let mut objects = vec![
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ];
    // The root is 2, the nodes below it 50, 51 and so on.
    let node = |level: usize| if level == 0 { 2 } else { 49 + level as u32 };
    let kids: Vec<String> = (0..count).map(|at| format!("{} 0 R", 3 + at * 10)).collect();
    for level in 0..=depth {
        let below = if level == depth { kids.join(" ") } else { format!("{} 0 R", node(level + 1)) };
        let own = if level == 0 { format!("/Resources {resources}") } else { String::new() };
        let parent = if level == 0 { String::new() } else { format!("/Parent {} 0 R", node(level - 1)) };
        objects.push(obj(
            node(level),
            &format!("<< /Type /Pages /Kids [{below}] /Count {count} {parent} {own} >>"),
        ));
    }
    for (at, content) in contents.iter().enumerate() {
        let id = 3 + at as u32 * 10;
        objects.push(obj(
            id,
            &format!(
                "<< /Type /Page /Parent {} 0 R /MediaBox [0 0 300 300] /Contents {} 0 R >>",
                node(depth),
                id + 1
            ),
        ));
        objects.push(stream(id + 1, content.as_bytes()));
    }
    objects.extend(extra);
    objects.sort_by_key(|(id, _)| *id);
    write_pdf(&objects)
}

/// What a page draws by a name it inherits is taken out of the file with it:
/// the page gets resources of its own, and no node of the tree above keeps the
/// original for it, however far up the resources stand.
#[test]
fn what_a_redacted_page_inherited_leaves_the_file() {
    let form = (
        8,
        stream_object(
            8,
            "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /Font << /F1 5 0 R >> >>",
            b"BT /F1 12 Tf 1 0 0 1 20 150 Tm (TOPSECRET) Tj 1 0 0 1 20 60 Tm (PUBLIC) Tj ET",
        ),
    );
    let forms = "<< /XObject << /Fm 8 0 R >> >>";
    for depth in [0, 1, 2] {
        for (held, extra) in [(forms, vec![form.clone()]), ("9 0 R", vec![form.clone(), obj(9, forms)])] {
            let case = format!("{depth} levels, {held}");
            let one = inheriting(depth, held, &["/Fm Do"], extra.clone());
            assert_left(&case, &one, &[0], &["TOPSECRET"], &["PUBLIC"]);
            // Another page that is not redacted draws the form, and goes on.
            let two = inheriting(depth, held, &["/Fm Do", "/Fm Do"], extra.clone());
            for saved in [redact(&two, &[0], true), redact(&two, &[0], false), packed(&two, &[0])] {
                let doc = PdfDocument::from_bytes(saved).unwrap();
                let text = |page| doc.extract_text(page).unwrap();
                assert!(!text(0).contains("SECRET") && text(0).contains("PUBLIC"), "{case}");
                assert!(text(1).contains("TOPSECRET") && text(1).contains("PUBLIC"), "{case}");
            }
            assert_left(&case, &two, &[0, 1], &["TOPSECRET"], &["PUBLIC"]);
        }
    }
}

/// The same of a font whose glyphs are drawn by the file, and of a pattern the
/// redacted page alone paints with. A soft mask that shows text under the box
/// is refused, inherited or not.
#[test]
fn an_inherited_font_pattern_or_mask_leaves_no_copy() {
    let glyphs = vec![
        obj(
            7,
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /FirstChar 97 /LastChar 98 \
             /Widths [1000 1000] /Encoding << /Differences [97 /a /b] >> /CharProcs << /a 8 0 R /b 9 0 R >> /Resources << >> >>",
        ),
        stream(8, b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f % SECRETGLYPH"),
        stream(9, b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f % PUBLICGLYPH"),
    ];
    let shown = format!("BT /T3 12 Tf 1 0 0 1 20 150 Tm (a) Tj 1 0 0 1 20 40 Tm (b) Tj ET\n{TEXT}");
    let fonts = "<< /Font << /F1 5 0 R /T3 7 0 R >> >>";
    let mesh = "/ShadingType 4 /ColorSpace /DeviceGray /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 300 0 300 0 1]";
    // One triangle under the box, and a comment no reader takes for one.
    let triangle: Vec<u8> = [[0u8, 20, 120, 9], [0, 60, 120, 9], [0, 40, 140, 9]].concat();
    let painted = format!("/Pattern cs /P0 scn 0 0 300 300 re f 0 g\n{TEXT}");
    let patterns = "<< /Font << /F1 5 0 R >> /Pattern << /P0 << /PatternType 2 /Shading 7 0 R >> >> >>";
    for depth in [0, 2] {
        let source = inheriting(depth, fonts, &[&shown], glyphs.clone());
        assert_left("a font", &source, &[0], &["SECRETGLYPH"], &["PUBLICGLYPH"]);
        let source = inheriting(depth, patterns, &[&painted], vec![data(7, mesh, &triangle)]);
        let mut editor = open_editor_from_bytes(&source, "redact_leftovers");
        editor.add_redaction(0, BOX, Some(RED)).unwrap();
        match editor.apply_redactions_destructive(Default::default()) {
            Ok(_) => assert!(!contains(&save(&mut editor, true), &triangle), "a pattern"),
            Err(refused) => assert!(refused.to_string().contains("page 0"), "{refused}"),
        }
        let masked = format!("q /G0 gs 0 0 300 300 re f Q\n{TEXT}");
        let states = "<< /Font << /F1 5 0 R >> /ExtGState << /G0 << /SMask << /S /Luminosity /G 7 0 R >> >> >> >>";
        let mask = stream_object(
            7,
            "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Group << /S /Transparency /CS /DeviceGray >> /Resources << /Font << /F1 5 0 R >> >>",
            b"BT /F1 12 Tf 1 0 0 1 20 150 Tm (TOPSECRET) Tj ET",
        );
        let source = inheriting(depth, states, &[&masked], vec![(7, mask)]);
        let mut editor = open_editor_from_bytes(&source, "redact_leftovers");
        editor.add_redaction(0, BOX, Some(RED)).unwrap();
        editor.apply_redactions_destructive(Default::default()).unwrap_err();
    }
}
