//! What a sanitize promises, place by place: every script, every piece of
//! metadata and every attached file or media goes with its own switch, and
//! what no switch names stays. It holds wherever the call stands among the
//! edits of a session, and what is saved is a whole document.

use super::redact_save::{render, write_pdf};
use super::support::{contains, open_editor_from_bytes, stream_object};
use crate::editor::{DocumentEditor, DocumentInfo, EncryptionConfig, SaveOptions};
use crate::error::{Error, Result};
use crate::host::dispatch::{
    convert_xfa_to_acroform, edit_merge, edit_sanitize, edit_set_form_field_value, edit_set_metadata,
    sanitize_count, SANITIZE_CATEGORIES,
};
use crate::object::{Object, ObjectRef};
use crate::redaction::SanitizeCounts;
use crate::PdfDocument;
use std::time::Duration;

fn text(id: u32, body: &str) -> (u32, Vec<u8>) {
    (id, format!("{id} 0 obj\n{body}\nendobj\n").into_bytes())
}

fn data(id: u32, dict: &str, body: &[u8]) -> (u32, Vec<u8>) {
    (id, stream_object(id, dict, body))
}

/// Every string, name and decoded stream of the saved file, read on a thread
/// with a bound, so a read that never ends fails the proof.
pub(super) fn everything(pdf: Vec<u8>) -> std::result::Result<String, &'static str> {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        fn walk(o: &Object, out: &mut Vec<u8>) {
            match o {
                Object::String(s) => out.extend(s.iter().chain(b"\n")),
                Object::Name(n) => out.extend(n.bytes().chain(*b"\n")),
                Object::Array(a) => a.iter().for_each(|o| walk(o, out)),
                Object::Dictionary(d) => d.iter().for_each(|(k, o)| {
                    out.extend(k.bytes().chain(*b" "));
                    walk(o, out)
                }),
                Object::Stream { dict, .. } => {
                    dict.values().for_each(|o| walk(o, out));
                    out.extend(o.decode_stream_data().unwrap_or_default());
                    out.push(b'\n');
                },
                _ => {},
            }
        }
        // The raw bytes too: an object nothing names is still in the file.
        let mut out = pdf.clone();
        if let Ok(doc) = PdfDocument::from_bytes(pdf) {
            for id in doc.all_object_ids() {
                if let Ok(o) = doc.load_object(ObjectRef::new(id, 0)) {
                    walk(&o, &mut out);
                }
            }
        }
        let _ = send.send(String::from_utf8_lossy(&out).into_owned());
    });
    receive.recv_timeout(Duration::from_secs(40)).map_err(|_| "no answer in 40 s")
}

/// The file as the package's own save writes it: packed into object streams.
fn packed(editor: &mut DocumentEditor) -> Vec<u8> {
    editor
        .save_to_bytes_with_options(SaveOptions {
            compress: true,
            garbage_collect: true,
            object_streams: true,
            ..SaveOptions::full_rewrite()
        })
        .unwrap()
}

fn save(editor: &mut DocumentEditor) -> Result<Vec<u8>> {
    editor.save_to_bytes_with_options(SaveOptions {
        compress: false,
        garbage_collect: true,
        object_streams: false,
        ..SaveOptions::full_rewrite()
    })
}

const LINES: &str = "BT /F1 12 Tf 72 700 Td (kept) Tj ET";

fn file(content: &str, catalog: &str, page: &str, resources: &str, objects: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    let mut all = vec![
        text(1, &format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        text(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        text(
            3,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R {page} \
                 /Resources << /Font << /F1 5 0 R >> {resources} >> >>"
            ),
        ),
        data(4, "", content.as_bytes()),
        text(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ];
    all.extend(objects);
    write_pdf(&all)
}

/// The `SECRET-x` marks in `pdf`, each once, sorted.
fn marks(pdf: &[u8]) -> Vec<String> {
    let all = everything(pdf.to_vec()).expect("the file is read in time");
    let mut marks: Vec<String> = all
        .match_indices("SECRET-")
        .map(|(at, _)| {
            all[at + 7..]
                .chars()
                .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '-')
                .collect()
        })
        .collect();
    marks.sort();
    marks.dedup();
    marks
}

/// A document with every place a script, metadata or a file can stand, each
/// with a mark of its kind: `JS`, `META`, `PIECE` (an application's own data),
/// `FILE`, and `ACT` for an action that is none of these.
fn sanitize_source() -> Vec<u8> {
    let js = |tag: &str| format!("<< /S /JavaScript /JS (SECRET-JS-{tag}) >>");
    let action = |kind: &str, tag: &str, entry: &str| format!("<< /S /{kind} {entry} (SECRET-ACT-{tag}) >>");
    let link = |id: u32, a: &str| text(id, &format!("<< /Type /Annot /Subtype /Link /Rect [10 {} 50 {}] {a} >>", id, id + 5));
    let annots: Vec<String> = (100..125).chain([132, 133, 135]).map(|id| format!("{id} 0 R")).collect();
    file(
        "BT /F1 12 Tf 72 700 Td (kept) Tj ET q 9 0 0 9 9 9 cm /Im0 Do Q /Fm0 Do",
        &format!(
            "/StructTreeRoot 136 0 R /OpenAction {} /AA << /WC {} >> /Names << /JavaScript << /Names [(a) 20 0 R] >> \
             /EmbeddedFiles << /Names [(f) 50 0 R] >> /Renditions << /Names [(r) 21 0 R] >> \
             /Templates << /Names [(t) 22 0 R] >> >> /AcroForm << /Fields [30 0 R 34 0 R] /XFA [(template) 31 0 R (datasets) 33 0 R (xmpmeta) 137 0 R] >> \
             /Outlines 60 0 R /Metadata 70 0 R /PieceInfo << /App << /Private (SECRET-PIECE-CATALOG) >> >> \
             /Collection << /D (f) /Schema << /X << /N (SECRET-STAY-COLLECTION) /Subtype /S >> >> >> \
             /OCProperties << /OCGs [80 0 R] /D << /OFF [80 0 R] >> >> /SpiderInfo << /V 1 /C [<< /URL (SECRET-STAY-SPIDER) >>] >> \
             /Lang (en) /Perms << >> /URI << /Base (SECRET-STAY-URIBASE) >>",
            js("OPENACTION"),
            js("CATALOGAA")
        ),
        &format!(
            "/AA << /O {} >> /Annots [{}] /PieceInfo << /App << /Private (SECRET-PIECE-PAGE) >> >> /LastModified (SECRET-STAY-LASTMODIFIED) \
             /Metadata 71 0 R /Thumb 72 0 R",
            js("PAGEAA"),
            annots.join(" ")
        ),
        "/XObject << /Im0 73 0 R /Fm0 74 0 R >>",
        vec![
            text(20, &js("NAMED")),
            text(21, "<< /S /MR /N (r) /C << /S /MCD /D << /Type /Filespec /F (SECRET-PLAY-RENDITION) >> >> >>"),
            text(22, &format!("<< /Type /Template /MediaBox [0 0 9 9] /AA << /O {} >> >>", js("TEMPLATEAA"))),
            text(30, &format!("<< /FT /Tx /T (f) /V (v) /Kids [100 0 R] /AA << /K {} /V {} >> >>", js("FIELDK"), js("FIELDV"))),
            data(31, "", b"<template><subform><event><script contentType=\"application/x-javascript\">SECRET-JS-XFASCRIPT</script></event></subform></template>"),
            data(33, "", b"<xfa:datasets>formdata</xfa:datasets>"),
            text(34, "<< /FT /Tx /T (g) /V (w) /Type /Annot /Subtype /Widget /Rect [10 400 50 410] >>"),
            text(50, "<< /Type /Filespec /F (a.txt) /EF << /F 51 0 R >> /Desc (SECRET-FILE-DESC) >>"),
            data(51, "/Type /EmbeddedFile", b"SECRET-FILE-NAMED"),
            text(60, "<< /Type /Outlines /First 61 0 R /Last 62 0 R /Count 2 >>"),
            text(61, &format!("<< /Title (one) /Parent 60 0 R /Next 62 0 R /A {} >>", js("OUTLINE"))),
            text(62, &format!("<< /Title (two) /Parent 60 0 R /Prev 61 0 R /A {} >>", action("Launch", "OUTLINELAUNCH", "/F"))),
            data(70, "/Type /Metadata /Subtype /XML", b"SECRET-META-XMP"),
            data(71, "/Type /Metadata /Subtype /XML", b"SECRET-META-PAGEXMP"),
            data(72, "/Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"SECRET-STAY-THUMB"),
            data(
                73,
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode /Metadata 75 0 R",
                b"\xff\xd8\xff\xe1\x00\x1aExif\0\0SECRET-META-EXIF\xff\xd9",
            ),
            data(74, "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /PieceInfo << /App << /Private (SECRET-PIECE-FORM) >> >> /Metadata 76 0 R /AF [50 0 R]", b"0 0 1 1 re f"),
            data(75, "/Type /Metadata /Subtype /XML", b"SECRET-META-IMAGEXMP"),
            data(76, "/Type /Metadata /Subtype /XML", b"SECRET-META-FORMXMP"),
            text(80, "<< /Type /OCG /Name (SECRET-STAY-LAYERNAME) >>"),
            text(100, &format!("<< /Type /Annot /Subtype /Widget /Parent 30 0 R /Rect [10 100 50 110] /AA << /E {} >> /A {} >>", js("WIDGETAA"), js("WIDGETA"))),
            link(101, &format!("/A {}", js("LINKA"))),
            link(102, &format!("/PA {}", js("LINKPA"))),
            link(103, &format!("/A << /S /GoTo /D [3 0 R /Fit] /Next {} >>", js("NEXT"))),
            link(104, &format!("/A << /S /GoTo /D [3 0 R /Fit] /Next [{} << /S /GoTo /D [3 0 R /Fit] /Next {} >>] >>", js("NEXTLIST"), js("NEXTDEEP"))),
            link(105, "/A << /S /Rendition /OP 0 /JS (SECRET-JS-RENDITION) >>"),
            link(106, "/A << /S /URI /URI (javascript:SECRET-JS-JSURI) >>"),
            link(107, "/PA << /S /URI /URI (SECRET-WEB-PAURI) >>"),
            link(108, &format!("/A {}", "<< /S /URI /URI (SECRET-WEB-URI) >>")),
            link(109, &format!("/A {}", action("Launch", "LAUNCH", "/F"))),
            link(110, &format!("/A {}", action("SubmitForm", "SUBMIT", "/F"))),
            link(111, &format!("/A {}", action("ImportData", "IMPORT", "/F"))),
            link(112, &format!("/A {}", action("GoToR", "GOTOR", "/F"))),
            link(113, &format!("/A {}", action("GoToE", "GOTOE", "/F"))),
            text(114, "<< /Type /Annot /Subtype /RichMedia /Rect [10 114 50 119] /RichMediaContent << /Assets << /Names [(m) 138 0 R] >> \
                       /Configurations [<< /Instances [<< /Params << /FlashVars (SECRET-PLAY-FLASHVARS) >> >>] >>] >> >>"),
            text(115, "<< /Type /Annot /Subtype /3D /Rect [10 115 50 120] /3DD 126 0 R >>"),
            text(116, "<< /Type /Annot /Subtype /FileAttachment /Rect [10 116 50 121] /FS << /Type /Filespec /F (b) /EF << /F 127 0 R >> >> >>"),
            text(117, "<< /Type /Annot /Subtype /Movie /Rect [10 117 50 122] /Movie << /F (SECRET-PLAY-MOVIE) >> >>"),
            text(118, "<< /Type /Annot /Subtype /Screen /Rect [10 118 50 123] /AA << /PO << /S /JavaScript /JS (SECRET-JS-SCREEN) >> >> >>"),
            text(119, "<< /Type /Annot /Subtype /Sound /Rect [10 119 50 124] /Sound 128 0 R >>"),
            link(120, "/A 129 0 R"),
            link(121, "/A << /S /JavaScript /JS 130 0 R >>"),
            link(122, "/A << /S /Hide /T (x) >>"),
            link(123, "/A << /S /Named /N /NextPage >>"),
            text(132, "<< /Type /Annot /Subtype /Popup /Parent 119 0 R /Rect [60 119 90 124] >>"),
            link(133, "/A << /S /Sound /Sound 134 0 R >>"),
            data(134, "/R 8000", b"SECRET-PLAY-ACTIONSOUND"),
            link(135, "/A << /S /URI /URI (\\n JavaScript:SECRET-JS-BLANKURI) >>"),
            text(136, "<< /Type /StructTreeRoot /K << /Type /StructElem /S /Annot /K << /Type /OBJR /Obj 119 0 R >> >> >>"),
            text(138, "<< /Type /Filespec /F (m) /EF << /F 139 0 R >> >>"),
            data(139, "/Type /EmbeddedFile", b"SECRET-PLAY-ASSET"),
            data(137, "/Type /Metadata /Subtype /XML", b"<x:xmpmeta>SECRET-META-XFAXMP</x:xmpmeta>"),
            link(124, "/PieceInfo << /App << /Private (SECRET-PIECE-ANNOT) >> >>"),
            data(126, "/Type /3D /Subtype /U3D /OnInstantiate 131 0 R", b"SECRET-PLAY-MODEL"),
            data(127, "/Type /EmbeddedFile", b"SECRET-FILE-ANNOT"),
            data(128, "/R 8000", b"SECRET-PLAY-SOUND"),
            text(129, &js("LINKREF")),
            data(130, "", b"SECRET-JS-STREAM"),
            data(131, "", b"SECRET-JS-3DINSTANTIATE"),
            text(140, "<< /Title (SECRET-META-TITLE) /Custom (SECRET-META-CUSTOMINFO) >>"),
        ],
    )
}

fn with_info(pdf: Vec<u8>) -> Vec<u8> {
    let at = pdf.windows(7).rposition(|w| w == b"trailer").unwrap();
    let mut out = pdf[..at].to_vec();
    let tail = String::from_utf8_lossy(&pdf[at..]).replacen("/Root", "/Info 140 0 R /Root", 1);
    out.extend(tail.bytes());
    out
}

fn source() -> Vec<u8> {
    with_info(sanitize_source())
}

fn sanitize(editor: &mut DocumentEditor, categories: &[&str]) -> Result<SanitizeCounts> {
    edit_sanitize(editor, categories, &crate::cancel::CancelCheck::none())
}

/// What `sanitize()` and its three switches took before.
const FIVE: [&str; 5] = ["metadata", "applicationData", "scripts", "attachments", "multimedia"];

/// Whether a sanitize of `categories` takes the mark `mark`: its category is
/// asked for, or that of what it is written in.
fn goes(mark: &str, categories: &[&str]) -> bool {
    let own = match mark.split('-').next().unwrap_or_default() {
        "META" => "metadata",
        "PIECE" => "applicationData",
        "JS" => "scripts",
        "FILE" => "attachments",
        "PLAY" => "multimedia",
        "WEB" => "webLinks",
        "ACT" => "externalActions",
        "STAY" => return false,
        other => panic!("a mark of no kind: {other}"),
    };
    let within = match mark {
        // A script in a model, a screen or an action that plays.
        "JS-3DINSTANTIATE" | "JS-SCREEN" | "JS-RENDITION" => "multimedia",
        // A link to a script's address is a link.
        "JS-JSURI" | "JS-BLANKURI" => "webLinks",
        // The XFA layer goes whole when it holds a script.
        "META-XFAXMP" => "scripts",
        // A file that rich media plays is an embedded file.
        "PLAY-ASSET" => "attachments",
        _ => own,
    };
    categories.contains(&own) || categories.contains(&within)
}

fn left_by(source: &[u8], categories: &[&str]) -> Vec<String> {
    let mut left = marks(source);
    left.retain(|mark| !goes(mark, categories));
    left
}

/// Every category alone, some together, and all.
fn asked() -> Vec<Vec<&'static str>> {
    let mut asked: Vec<Vec<&str>> =
        SANITIZE_CATEGORIES.iter().map(|category| vec![*category]).collect();
    asked.extend([
        vec!["metadata", "scripts"],
        vec!["attachments", "webLinks"],
        FIVE.to_vec(),
        SANITIZE_CATEGORIES.to_vec(),
    ]);
    asked
}

/// Each category takes its own marks, wherever they stand, and leaves the rest,
/// and says that it took some. No category takes nothing.
#[test]
fn each_category_takes_what_it_names_and_nothing_else() {
    let source = source();
    for categories in asked() {
        let mut editor = open_editor_from_bytes(&source, "sanitize_places");
        let counts = sanitize(&mut editor, &categories).unwrap();
        for category in SANITIZE_CATEGORIES {
            let counted = sanitize_count(&counts, category) > 0;
            assert_eq!(counted, categories.contains(&category), "{categories:?}: {category}");
        }
        let expected = left_by(&source, &categories);
        assert_eq!(marks(&save(&mut editor).unwrap()), expected, "{categories:?}");
        assert_eq!(marks(&packed(&mut editor)), expected, "{categories:?}, packed");
    }
    let mut editor = open_editor_from_bytes(&source, "sanitize_places");
    assert_eq!(sanitize(&mut editor, &[]).unwrap(), SanitizeCounts::default());
    assert!(!editor.is_modified() && editor.incremental_refusal().is_none());
    sanitize(&mut editor, &["everything"]).unwrap_err();
}

/// The counts of a document whose content is known: each script, file and link
/// is one.
#[test]
fn a_sanitize_counts_what_it_removes() {
    let source = file(
        LINES,
        "/Names << /JavaScript << /Names [(a) 20 0 R (b) 21 0 R] >> /EmbeddedFiles << /Names [(f) 50 0 R] >> >> /Metadata 70 0 R",
        "/Annots [100 0 R 101 0 R 102 0 R 103 0 R 106 0 R]",
        "",
        vec![
            text(20, "<< /S /JavaScript /JS (a) >>"),
            text(21, "<< /S /JavaScript /JS (b) >>"),
            text(50, "<< /Type /Filespec /F (a) /EF << /F 51 0 R >> >>"),
            data(51, "/Type /EmbeddedFile", b"a"),
            data(70, "/Type /Metadata /Subtype /XML", b"xmp"),
            text(100, "<< /Type /Annot /Subtype /Link /Rect [9 9 50 20] /A << /S /URI /URI (https://a.example) >> >>"),
            text(101, "<< /Type /Annot /Subtype /Link /Rect [9 29 50 40] /A << /S /URI /URI (mailto:a@example.com) >> >>"),
            text(102, "<< /Type /Annot /Subtype /FileAttachment /Rect [9 49 50 60] /FS 104 0 R >>"),
            text(103, "<< /Type /Annot /Subtype /Link /Rect [9 69 50 80] /A << /S /Launch /F (x) >> >>"),
            text(104, "<< /Type /Filespec /F (b) /EF << /F 105 0 R >> >>"),
            data(105, "/Type /EmbeddedFile", b"b"),
            // This one writes its file specification inside the annotation.
            text(106, "<< /Type /Annot /Subtype /FileAttachment /Rect [9 89 50 99] /FS << /Type /Filespec /F (c) /EF << /F 107 0 R >> >> >>"),
            data(107, "/Type /EmbeddedFile", b"c"),
        ],
    );
    let mut editor = open_editor_from_bytes(&source, "sanitize_places");
    let counts = sanitize(&mut editor, &SANITIZE_CATEGORIES).unwrap();
    let counted = SANITIZE_CATEGORIES.map(|category| sanitize_count(&counts, category));
    assert_eq!(counted, [1, 0, 2, 3, 0, 2, 1]);
}

fn value_of(pdf: &[u8], name: &str) -> String {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).unwrap();
    let fields = crate::extractors::forms::FormExtractor::extract_fields(&doc).unwrap();
    let field = fields.iter().find(|field| field.full_name == name).expect("the field is there");
    format!("{:?}", field.value)
}

/// A field filled before or after the sanitize, or between two saves, keeps
/// its value, and nothing that was stripped comes back.
#[test]
fn a_field_is_filled_before_or_after_a_sanitize() {
    let source = source();
    let expected = {
        let mut editor = open_editor_from_bytes(&source, "sanitize_places");
        sanitize(&mut editor, &FIVE).unwrap();
        marks(&save(&mut editor).unwrap())
    };
    for order in ["fill, sanitize", "sanitize, fill", "sanitize, save, fill", "fill, save, sanitize"] {
        let mut editor = open_editor_from_bytes(&source, "sanitize_places");
        for step in order.split(", ") {
            match step {
                "fill" => edit_set_form_field_value(&mut editor, "g", "typed").unwrap(),
                "sanitize" => drop(sanitize(&mut editor, &FIVE).unwrap()),
                _ => drop(save(&mut editor).unwrap()),
            }
        }
        let out = save(&mut editor).unwrap_or_else(|e| panic!("{order}: {e}"));
        assert_eq!(marks(&out), expected, "{order}");
        assert_eq!(marks(&packed(&mut editor)), expected, "{order}, packed");
        assert!(value_of(&out, "g").contains("typed"), "{order}");
    }
}

/// Pages that come from another document, before the call or after it, are
/// saved as clean as the document's own.
#[test]
fn pages_merged_before_or_after_a_sanitize_are_clean() {
    let host = file(LINES, "", "", "", vec![]);
    let source = source();
    for categories in asked() {
        let mut saved = Vec::new();
        for order in ["merge, sanitize", "sanitize, merge", "merge, sanitize, merge"] {
            let mut editor = open_editor_from_bytes(&host, "sanitize_places");
            for step in order.split(", ") {
                match step {
                    "merge" => edit_merge(&mut editor, &[source.clone()]).unwrap(),
                    _ => drop(sanitize(&mut editor, &categories).unwrap()),
                }
            }
            let left = marks(&save(&mut editor).unwrap());
            assert_eq!(marks(&packed(&mut editor)), left, "{categories:?}, {order}, packed");
            let allowed = left_by(&source, &categories);
            for mark in &left {
                assert!(allowed.contains(mark), "{categories:?}, {order}: {mark}");
            }
            saved.push(left);
        }
        assert!(saved.iter().all(|left| *left == saved[0]), "{categories:?}: {saved:?}");
        // What stays of the pages is there: a web link.
        let kept = saved[0].iter().any(|mark| mark == "WEB-URI");
        assert_eq!(kept, !categories.contains(&"webLinks"), "{categories:?}");
    }
}

/// What a caller sets after the sanitize is the caller's own and stays; what
/// was set before it goes with the rest.
#[test]
fn what_is_set_after_a_sanitize_stays() {
    let title = |title: &str| DocumentInfo { title: Some(title.to_string()), ..Default::default() };
    let mut editor = open_editor_from_bytes(&source(), "sanitize_places");
    edit_set_metadata(&mut editor, title("SET-BEFORE")).unwrap();
    editor.embed_file("before.txt", b"FILE-BEFORE".to_vec()).unwrap();
    sanitize(&mut editor, &FIVE).unwrap();
    edit_set_metadata(&mut editor, title("SET-AFTER")).unwrap();
    editor.embed_file("after.txt", b"FILE-AFTER".to_vec()).unwrap();
    let all = everything(save(&mut editor).unwrap()).unwrap();
    assert!(!all.contains("SET-BEFORE") && !all.contains("FILE-BEFORE"));
    assert!(all.contains("SET-AFTER") && all.contains("FILE-AFTER"));
}

/// A save that appends keeps every original byte, so a sanitized document
/// refuses one, even when the call only changed objects in place.
#[test]
fn a_sanitized_document_is_not_saved_by_appending() {
    let source = file(LINES, "", "/AA << /O << /S /JavaScript /JS (SECRET-JS-PAGE) >> >>", "", vec![]);
    let mut editor = open_editor_from_bytes(&source, "sanitize_places");
    sanitize(&mut editor, &["scripts"]).unwrap();
    assert!(editor.incremental_refusal().is_some());
}

const TEMPLATE: &str = "<xdp:xdp xmlns:xdp=\"http://ns.adobe.com/xdp/\">\
    <template xmlns=\"http://www.xfa.org/schema/xfa-template/3.3/\">\
    <subform name=\"form1\"><field name=\"given\"><ui><textEdit/></ui>\
    <event activity=\"exit\"><script contentType=\"application/x-javascript\">SECRET-JS-XFA</script></event>\
    </field></subform></template></xdp:xdp>";

/// A form with fields beside a scripted XFA layer loses the layer; one that is
/// XFA alone is refused with the call that goes first, and is left as it was;
/// that call and then the sanitize give the fields and no script.
#[test]
fn a_scripted_xfa_layer_goes_and_a_form_of_nothing_else_is_refused() {
    let form = |fields: &str| {
        file(
            LINES,
            &format!("/NeedsRendering true /AcroForm << /Fields [{fields}] /XFA 31 0 R >>"),
            "",
            "",
            vec![text(30, "<< /FT /Tx /T (given) /V (v) >>"), data(31, "", TEMPLATE.as_bytes())],
        )
    };
    let hybrid = form("30 0 R");
    let mut editor = open_editor_from_bytes(&hybrid, "sanitize_places");
    sanitize(&mut editor, &["scripts"]).unwrap();
    let out = save(&mut editor).unwrap();
    assert!(marks(&out).is_empty() && !contains(&out, b"/XFA") && !contains(&out, b"NeedsRendering"));
    assert!(value_of(&out, "given").contains('v'));

    let alone = form("");
    let mut editor = open_editor_from_bytes(&alone, "sanitize_places");
    let refused = sanitize(&mut editor, &["scripts"]).unwrap_err();
    assert!(
        matches!(&refused, Error::Unsupported(why)
            if why.contains("XFA only") && why.contains("convertXfaToAcroForm")),
        "{refused:?}"
    );
    assert_eq!(marks(&save(&mut editor).unwrap()), ["JS-XFA"]);
    // Without the scripts there is nothing to refuse.
    sanitize(&mut editor, &["metadata", "attachments"]).unwrap();

    let mut converted = Vec::new();
    let mut doc = PdfDocument::from_bytes(alone).unwrap();
    convert_xfa_to_acroform(&mut doc, &mut converted).unwrap();
    let mut editor = open_editor_from_bytes(&converted, "sanitize_places");
    sanitize(&mut editor, &["metadata", "scripts"]).unwrap();
    let out = save(&mut editor).unwrap();
    assert!(marks(&out).is_empty());
    let doc = PdfDocument::from_bytes(out).unwrap();
    let fields = crate::extractors::forms::FormExtractor::extract_fields(&doc).unwrap();
    assert!(fields.iter().any(|field| field.full_name.contains("given")), "{fields:?}");
}

/// A real JPEG and the same file with metadata put into it.
fn jpeg() -> (Vec<u8>, Vec<u8>) {
    let picture = image::RgbImage::from_fn(48, 32, |x, y| image::Rgb([x as u8 * 5, y as u8 * 7, 90]));
    let mut plain = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut plain, 90)
        .encode_image(&picture)
        .unwrap();
    let mut marked = plain[..2].to_vec();
    for (marker, body) in [
        (0xE1u8, &b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0SECRET-META-EXIF"[..]),
        (0xE1, b"http://ns.adobe.com/xap/1.0/\0SECRET-META-JPEGXMP"),
        (0xED, b"Photoshop 3.0\0SECRET-META-IPTC"),
        (0xFE, b"SECRET-META-COMMENT"),
    ] {
        marked.extend([0xFF, marker]);
        marked.extend((body.len() as u16 + 2).to_be_bytes());
        marked.extend(body);
    }
    marked.extend(&plain[2..]);
    (plain, marked)
}

fn pictured(keys: &str, stored: &[u8]) -> Vec<u8> {
    file(
        "q 200 0 0 200 20 20 cm /Im0 Do Q",
        "",
        "",
        "/XObject << /Im0 73 0 R >>",
        vec![data(
            73,
            &format!(
                "/Type /XObject /Subtype /Image /Width 48 /Height 32 /ColorSpace /DeviceRGB \
                 /BitsPerComponent 8 {keys}"
            ),
            stored,
        )],
    )
}

/// The metadata inside a JPEG goes without a new encoding: the file that is
/// left is the one the encoder wrote, byte for byte, and the page renders as
/// it did. So it is under another filter, in an encrypted document and under
/// each kind of save.
#[test]
fn the_metadata_of_a_jpeg_goes_and_its_picture_is_untouched() {
    let (plain, marked) = jpeg();
    let flat = deflated(&marked);
    let direct = pictured("/Filter /DCTDecode", &marked);
    let locked = {
        let mut editor = open_editor_from_bytes(&direct, "sanitize_places");
        let encryption = Some(EncryptionConfig {
            user_password: String::new(),
            owner_password: "owner".to_string(),
            ..Default::default()
        });
        editor
            .save_to_bytes_with_options(SaveOptions { encryption, ..SaveOptions::full_rewrite() })
            .unwrap()
    };
    let parameters = "/Filter [/FlateDecode /DCTDecode] /DecodeParms [null << /ColorTransform 1 >>]";
    for (case, source) in [
        ("alone", direct.clone()),
        ("deflated", pictured("/Filter [/FlateDecode /DCTDecode]", &flat)),
        ("with parameters", pictured(parameters, &flat)),
        ("encrypted", locked),
    ] {
        for packed in [false, true] {
            let mut editor = open_editor_from_bytes(&source, "sanitize_places");
            sanitize(&mut editor, &["metadata"]).unwrap();
            let out = editor
                .save_to_bytes_with_options(SaveOptions {
                    compress: packed,
                    garbage_collect: true,
                    object_streams: packed,
                    ..SaveOptions::full_rewrite()
                })
                .unwrap();
            assert!(contains(&out, &plain), "{case}, packed {packed}: the picture's bytes changed");
            assert!(!contains(&out, b"SECRET-META"), "{case}, packed {packed}");
            assert!(render(&out) == render(&direct), "{case}, packed {packed}: another picture");
        }
    }
}

fn deflated(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut packer = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    packer.write_all(data).unwrap();
    packer.finish().unwrap()
}

/// An image that a merge brings in after the call is stripped too, and a
/// sanitize that does not name metadata keeps an image as it is.
#[test]
fn a_jpeg_that_comes_in_after_a_sanitize_is_stripped() {
    let (plain, marked) = jpeg();
    let source = pictured("/Filter /DCTDecode", &marked);
    let mut editor = open_editor_from_bytes(&file(LINES, "", "", "", vec![]), "sanitize_places");
    sanitize(&mut editor, &["metadata"]).unwrap();
    edit_merge(&mut editor, &[source.clone()]).unwrap();
    let out = save(&mut editor).unwrap();
    assert!(contains(&out, &plain) && marks(&out).is_empty());
    let mut editor = open_editor_from_bytes(&source, "sanitize_places");
    sanitize(&mut editor, &["scripts", "attachments"]).unwrap();
    assert!(contains(&save(&mut editor).unwrap(), &marked));
}

/// Every action that a category names, with that category.
const REMOVABLE: [(&str, &str); 10] = [
    ("Launch", "externalActions"),
    ("SubmitForm", "externalActions"),
    ("ImportData", "externalActions"),
    ("GoToR", "externalActions"),
    ("GoToE", "externalActions"),
    ("URI", "webLinks"),
    ("Sound", "multimedia"),
    ("Movie", "multimedia"),
    ("Rendition /OP 0", "multimedia"),
    ("RichMediaExecute", "multimedia"),
];

/// Actions no category names: they act inside the open document.
const INSIDE: [&str; 12] = [
    "GoTo",
    "Named /N /NextPage",
    "Named /N /PrevPage",
    "Named /N /FirstPage",
    "Named /N /LastPage",
    "Hide",
    "ResetForm",
    "SetOCGState",
    "Trans",
    "GoToDp",
    "Thread",
    "GoTo3DView",
];

/// A document with one action of `kind` at every place that can hold one, each
/// under a mark that names the place, in the entry `entry`. Every chain ends in
/// an action that stays.
fn placed(kind: &str, entry: &str) -> Vec<u8> {
    let action = |place: &str| {
        let address = if kind == "URI" { "/URI (https://example.com)" } else { "" };
        format!("<< /S /{kind} {address} /{entry} (SECRET-{place}) >>")
    };
    let chain = |place: &str| {
        format!(
            "<< /S /GoTo /D [3 0 R /Fit] /Next << /S /{kind} /{entry} (SECRET-{place}) /Next [\
             << /S /Named /N /NextPage /Note (SECRET-STAY-{place}) >> {}] >> >>",
            action(&format!("{place}LAST"))
        )
    };
    let link = |id: u32, keys: &str| {
        text(id, &format!("<< /Type /Annot /Subtype /Link /Rect [10 {id} 50 {}] {keys} >>", id + 5))
    };
    file(
        LINES,
        &format!(
            "/OpenAction {} /AA << /WC {} /WS {} >> /Outlines 60 0 R /AcroForm << /Fields [30 0 R] >>",
            chain("OPEN"),
            action("CATALOGAA"),
            chain("CATALOGCHAIN"),
        ),
        &format!("/AA << /O {} /C 40 0 R >> /Annots [100 0 R 101 0 R 102 0 R 103 0 R 104 0 R]", action("PAGEAA")),
        "",
        vec![
            text(30, &format!("<< /FT /Tx /T (f) /V (v) /Kids [104 0 R] /AA << /K {} >> >>", action("FIELDAA"))),
            text(40, &action("PAGEAAREF")),
            text(41, &action("LINKREF")),
            text(60, "<< /Type /Outlines /First 61 0 R /Last 62 0 R /Count 2 >>"),
            text(61, &format!("<< /Title (one) /Parent 60 0 R /Next 62 0 R /A {} >>", action("OUTLINE"))),
            text(62, &format!("<< /Title (two) /Parent 60 0 R /Prev 61 0 R /A {} >>", chain("OUTLINECHAIN"))),
            link(100, &format!("/Contents (SECRET-DEAD-LINK) /A {}", action("LINK"))),
            link(101, "/A 41 0 R"),
            link(102, &format!("/A {}", chain("LINKCHAIN"))),
            link(103, &format!("/Dest [3 0 R /Fit] /PA {}", action("LINKPA"))),
            text(
                104,
                &format!(
                    "<< /Type /Annot /Subtype /Widget /Parent 30 0 R /Rect [10 104 50 110] /A {} /AA << /E {} >> >>",
                    action("WIDGET"),
                    action("WIDGETAA")
                ),
            ),
        ],
    )
}

/// Every action a category names goes from every place with that category, and
/// what a chain runs beside it stays, in the document's own pages and in merged
/// ones. The other categories leave it. An action that acts inside the document
/// stays with all of them. A link whose only action went goes, so no viewer
/// shows a link that does nothing.
#[test]
fn an_action_goes_from_every_place_with_its_category_alone() {
    let host = file(LINES, "", "", "", vec![]);
    let cases = REMOVABLE
        .iter()
        .map(|(kind, category)| (*kind, "F", Some(*category)))
        .chain(INSIDE.iter().map(|kind| (*kind, "Note", None)));
    for (kind, entry, category) in cases {
        let source = placed(kind, entry);
        let all = marks(&source);
        assert_eq!(all.len(), 23, "{kind}: {all:?}");
        let staying: Vec<String> =
            all.iter().filter(|mark| mark.starts_with("STAY-")).cloned().collect();
        let others: Vec<&str> =
            SANITIZE_CATEGORIES.into_iter().filter(|other| Some(*other) != category).collect();
        let own: Vec<&str> = category.into_iter().collect();
        for (categories, left) in [(&others, &all), (&own, &staying)] {
            let left = if category.is_none() { &all } else { left };
            let mut editor = open_editor_from_bytes(&source, "sanitize_places");
            let counts = sanitize(&mut editor, categories).unwrap();
            assert_eq!(marks(&save(&mut editor).unwrap()), *left, "{kind}, {categories:?}");
            if let ([category], Some(_)) = (categories.as_slice(), category) {
                assert_eq!(sanitize_count(&counts, category), 18, "{kind}");
            }
            let mut editor = open_editor_from_bytes(&host, "sanitize_places");
            sanitize(&mut editor, categories).unwrap();
            edit_merge(&mut editor, &[source.clone()]).unwrap();
            let merged = marks(&save(&mut editor).unwrap());
            let expected = left.iter().filter(|mark| merged_too(mark)).cloned().collect::<Vec<_>>();
            assert_eq!(merged, expected, "{kind}, merged, {categories:?}");
        }
    }
}

/// Whether the mark stands on the page or its fields, which a merge takes along.
fn merged_too(mark: &str) -> bool {
    ["CATALOG", "OPEN", "OUTLINE"].iter().all(|place| !mark.contains(place))
}

/// The scripts take a link to a script's address and leave one to a page of the
/// web; the web links take both.
#[test]
fn a_script_address_goes_as_a_script_and_as_a_link() {
    let link = |id: u32, uri: &str| {
        text(
            id,
            &format!(
                "<< /Type /Annot /Subtype /Link /Rect [9 {id} 50 {}] /A << /S /URI /URI ({uri}) >> >>",
                id + 5
            ),
        )
    };
    let source = file(
        LINES,
        "",
        "/Annots [100 0 R 101 0 R]",
        "",
        vec![link(100, "javascript:SECRET-SCRIPT"), link(101, "https://example.com/SECRET-PAGE")],
    );
    for (categories, left) in [(["scripts"], &["PAGE"][..]), (["webLinks"], &[])] {
        let mut editor = open_editor_from_bytes(&source, "sanitize_places");
        sanitize(&mut editor, &categories).unwrap();
        assert_eq!(marks(&save(&mut editor).unwrap()), left, "{categories:?}");
    }
}

/// Metadata and files that another tool only let go of stand in the file with
/// nothing that names them. A sanitize writes no such object, whatever the save
/// is asked to collect.
#[test]
fn an_object_nothing_names_does_not_survive_a_sanitize() {
    let source = file(
        LINES,
        "",
        "",
        "",
        vec![
            data(8, "/Type /Metadata /Subtype /XML", b"SECRET-META-ORPHAN"),
            data(9, "/Type /EmbeddedFile", b"SECRET-FILE-ORPHAN"),
            text(10, "<< /S /Launch /F (SECRET-ACT-ORPHAN) >>"),
        ],
    );
    let mut editor = open_editor_from_bytes(&source, "sanitize_places");
    sanitize(&mut editor, &SANITIZE_CATEGORIES).unwrap();
    let out = editor
        .save_to_bytes_with_options(SaveOptions {
            compress: false,
            garbage_collect: false,
            ..SaveOptions::full_rewrite()
        })
        .unwrap();
    assert!(marks(&out).is_empty(), "{:?}", marks(&out));
}

/// `pdf` with object 7 in its first generation after a reuse, as `7 1 obj`.
fn reused(pdf: &[u8]) -> Vec<u8> {
    let text = String::from_utf8(pdf.to_vec()).unwrap();
    let text = text.replace("7 0 obj", "7 1 obj").replace("7 0 R", "7 1 R");
    let at = format!("{:010} 00000 n", text.find("7 1 obj").unwrap());
    assert_eq!(text.matches(&at).count(), 1);
    text.replace(&at, &at.replace("00000 n", "00001 n")).into_bytes()
}

/// A script stands in an object of another generation, or in one that does not
/// parse. Whatever the save would write, the sanitize has seen: the script is
/// gone, or the call or the save is refused and names the object.
#[test]
fn an_object_the_sanitize_cannot_read_is_never_written() {
    let linked = |body: &str| {
        file(
            LINES,
            "",
            "/Annots [6 0 R]",
            "",
            vec![
                text(6, "<< /Type /Annot /Subtype /Link /Rect [9 9 50 50] /A 7 0 R >>"),
                (7, format!("7 0 obj\n{body}\nendobj\n").into_bytes()),
            ],
        )
    };
    let script = "<< /S /JavaScript /JS (SECRET-JS-SEVEN) >>";
    for (case, source) in [
        ("another generation", reused(&linked(script))),
        ("no end of the dictionary", linked("<< /S /JavaScript /JS (SECRET-JS-SEVEN)")),
        ("no end of the string", linked("<< /S /JavaScript /JS (SECRET-JS-SEVEN")),
        ("a stray token", linked("<< /S /JavaScript ]] /JS (SECRET-JS-SEVEN) >>")),
        ("a stream of an unreadable length", linked("<< /S /JavaScript /JS (SECRET-JS-SEVEN) /Length 99999 >>\nstream\nx\nendstream")),
    ] {
        for collect in [true, false] {
            let mut editor = open_editor_from_bytes(&source, "sanitize_places");
            let saved = sanitize(&mut editor, &FIVE).and_then(|_| {
                editor.save_to_bytes_with_options(SaveOptions {
                    compress: false,
                    garbage_collect: collect,
                    ..SaveOptions::full_rewrite()
                })
            });
            match saved {
                Ok(out) => assert!(!contains(&out, b"SECRET"), "{case}, collect {collect}: written"),
                Err(refused) => assert!(refused.to_string().contains('7'), "{case}: {refused}"),
            }
        }
    }
}

/// A media clip whose data is a stream, played by a button, goes with the
/// button's action.
#[test]
fn media_that_an_action_plays_goes_with_the_action() {
    let source = file(
        LINES,
        "",
        "/Annots [6 0 R 7 0 R]",
        "",
        vec![
            text(6, "<< /Type /Annot /Subtype /Widget /FT /Btn /T (play) /Rect [9 9 50 50] /A << /S /Rendition /OP 0 /AN 7 0 R /R 8 0 R /Next << /S /Named /N /NextPage /Note (SECRET-STAY-KEPT) >> >> >>"),
            text(7, "<< /Type /Annot /Subtype /Screen /Rect [60 9 90 50] >>"),
            text(8, "<< /Type /Rendition /S /MR /C 9 0 R >>"),
            text(9, "<< /Type /MediaClip /S /MCD /CT (video/mp4) /D 10 0 R >>"),
            data(10, "", b"SECRET-PLAY-CLIP"),
        ],
    );
    let mut editor = open_editor_from_bytes(&source, "sanitize_places");
    sanitize(&mut editor, &["multimedia"]).unwrap();
    assert_eq!(marks(&save(&mut editor).unwrap()), ["STAY-KEPT"]);
}

/// A sanitize that is cancelled, wherever it is, leaves the session as it was:
/// the save after it writes what it would have written without the call.
#[test]
fn a_cancelled_sanitize_changes_nothing() {
    let source = source();
    let opened = || {
        let mut editor = open_editor_from_bytes(&source, "sanitize_places");
        edit_merge(&mut editor, &[source.clone()]).unwrap();
        editor.embed_file("queued.txt", b"SECRET-FILE-QUEUED".to_vec()).unwrap();
        editor
    };
    let before = marks(&save(&mut opened()).unwrap());
    assert!(before.iter().any(|mark| mark == "FILE-QUEUED"));
    let run = |editor: &mut DocumentEditor, cancel: &crate::cancel::CancelCheck| {
        let _job = crate::cancel::enter(cancel);
        edit_sanitize(editor, &SANITIZE_CATEGORIES, cancel)
    };
    // How often it asks, then cancelled at the first, the last and some between.
    let counting = crate::cancel::CancelCheck::tripping_at(usize::MAX);
    run(&mut opened(), &counting).unwrap();
    let last = counting.polls();
    assert!(last > 100, "{last}");
    for at in (1..last).step_by((last / 12).max(1)).chain([last]) {
        let mut editor = opened();
        run(&mut editor, &crate::cancel::CancelCheck::tripping_at(at)).unwrap_err();
        assert_eq!(marks(&save(&mut editor).unwrap()), before, "cancelled at {at} of {last}");
    }
}
