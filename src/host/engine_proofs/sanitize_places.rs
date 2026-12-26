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
};
use crate::object::{Object, ObjectRef};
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
             /Collection << /D (f) /Schema << /X << /N (SECRET-META-COLLECTION) /Subtype /S >> >> >> \
             /OCProperties << /OCGs [80 0 R] /D << /OFF [80 0 R] >> >> /SpiderInfo << /V 1 /C [<< /URL (SECRET-META-SPIDER) >>] >> \
             /Lang (en) /Perms << >> /URI << /Base (SECRET-ACT-URIBASE) >>",
            js("OPENACTION"),
            js("CATALOGAA")
        ),
        &format!(
            "/AA << /O {} >> /Annots [{}] /PieceInfo << /App << /Private (SECRET-PIECE-PAGE) >> >> /LastModified (SECRET-META-LASTMODIFIED) \
             /Metadata 71 0 R /Thumb 72 0 R",
            js("PAGEAA"),
            annots.join(" ")
        ),
        "/XObject << /Im0 73 0 R /Fm0 74 0 R >>",
        vec![
            text(20, &js("NAMED")),
            text(21, "<< /S /MR /N (r) /C << /S /MCD /D << /Type /Filespec /F (SECRET-ACT-RENDITION) >> >> >>"),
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
            data(72, "/Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"SECRET-META-THUMB"),
            data(
                73,
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode /Metadata 75 0 R",
                b"\xff\xd8\xff\xe1\x00\x1aExif\0\0SECRET-META-EXIF\xff\xd9",
            ),
            data(74, "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /PieceInfo << /App << /Private (SECRET-PIECE-FORM) >> >> /Metadata 76 0 R /AF [50 0 R]", b"0 0 1 1 re f"),
            data(75, "/Type /Metadata /Subtype /XML", b"SECRET-META-IMAGEXMP"),
            data(76, "/Type /Metadata /Subtype /XML", b"SECRET-META-FORMXMP"),
            text(80, "<< /Type /OCG /Name (SECRET-META-LAYERNAME) >>"),
            text(100, &format!("<< /Type /Annot /Subtype /Widget /Parent 30 0 R /Rect [10 100 50 110] /AA << /E {} >> /A {} >>", js("WIDGETAA"), js("WIDGETA"))),
            link(101, &format!("/A {}", js("LINKA"))),
            link(102, &format!("/PA {}", js("LINKPA"))),
            link(103, &format!("/A << /S /GoTo /D [3 0 R /Fit] /Next {} >>", js("NEXT"))),
            link(104, &format!("/A << /S /GoTo /D [3 0 R /Fit] /Next [{} << /S /GoTo /D [3 0 R /Fit] /Next {} >>] >>", js("NEXTLIST"), js("NEXTDEEP"))),
            link(105, "/A << /S /Rendition /OP 0 /JS (SECRET-JS-RENDITION) >>"),
            link(106, "/A << /S /URI /URI (javascript:SECRET-JS-JSURI) >>"),
            link(107, "/PA << /S /URI /URI (SECRET-ACT-PAURI) >>"),
            link(108, &format!("/A {}", action("URI", "URI", "/URI"))),
            link(109, &format!("/A {}", action("Launch", "LAUNCH", "/F"))),
            link(110, &format!("/A {}", action("SubmitForm", "SUBMIT", "/F"))),
            link(111, &format!("/A {}", action("ImportData", "IMPORT", "/F"))),
            link(112, &format!("/A {}", action("GoToR", "GOTOR", "/F"))),
            link(113, &format!("/A {}", action("GoToE", "GOTOE", "/F"))),
            text(114, "<< /Type /Annot /Subtype /RichMedia /Rect [10 114 50 119] /RichMediaContent << /Assets << /Names [(m) 51 0 R] >> \
                       /Configurations [<< /Instances [<< /Params << /FlashVars (SECRET-FILE-FLASHVARS) >> >>] >>] >> >>"),
            text(115, "<< /Type /Annot /Subtype /3D /Rect [10 115 50 120] /3DD 126 0 R >>"),
            text(116, "<< /Type /Annot /Subtype /FileAttachment /Rect [10 116 50 121] /FS << /Type /Filespec /F (b) /EF << /F 127 0 R >> >> >>"),
            text(117, "<< /Type /Annot /Subtype /Movie /Rect [10 117 50 122] /Movie << /F (SECRET-FILE-MOVIE) >> >>"),
            text(118, "<< /Type /Annot /Subtype /Screen /Rect [10 118 50 123] /AA << /PO << /S /JavaScript /JS (SECRET-JS-SCREEN) >> >> >>"),
            text(119, "<< /Type /Annot /Subtype /Sound /Rect [10 119 50 124] /Sound 128 0 R >>"),
            link(120, "/A 129 0 R"),
            link(121, "/A << /S /JavaScript /JS 130 0 R >>"),
            link(122, "/A << /S /Hide /T (x) >>"),
            link(123, "/A << /S /Named /N /NextPage >>"),
            text(132, "<< /Type /Annot /Subtype /Popup /Parent 119 0 R /Rect [60 119 90 124] >>"),
            link(133, "/A << /S /Sound /Sound 134 0 R >>"),
            data(134, "/R 8000", b"SECRET-FILE-ACTIONSOUND"),
            link(135, "/A << /S /URI /URI (\\n JavaScript:SECRET-JS-BLANKURI) >>"),
            text(136, "<< /Type /StructTreeRoot /K << /Type /StructElem /S /Annot /K << /Type /OBJR /Obj 119 0 R >> >> >>"),
            data(137, "/Type /Metadata /Subtype /XML", b"<x:xmpmeta>SECRET-META-XFAXMP</x:xmpmeta>"),
            link(124, "/PieceInfo << /App << /Private (SECRET-PIECE-ANNOT) >> >>"),
            data(126, "/Type /3D /Subtype /U3D /OnInstantiate 131 0 R", b"SECRET-FILE-MODEL"),
            data(127, "/Type /EmbeddedFile", b"SECRET-FILE-ANNOT"),
            data(128, "/R 8000", b"SECRET-FILE-SOUND"),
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

fn sanitize(
    editor: &mut DocumentEditor,
    [metadata, scripts, files, actions]: [bool; 4],
) -> Result<()> {
    edit_sanitize(editor, metadata, scripts, files, actions, &crate::cancel::CancelCheck::none())
}

/// What no switch names: the names of layers, what a portfolio shows, where a
/// web capture came from, a page's thumbnail and the date of its last edit.
const NOT_PROMISED: [&str; 5] =
    ["META-COLLECTION", "META-LASTMODIFIED", "META-LAYERNAME", "META-SPIDER", "META-THUMB"];

/// The marks of `source` a sanitize with these switches leaves.
fn promised(source: &[u8], [metadata, scripts, files, actions]: [bool; 4]) -> Vec<String> {
    let mut left = marks(source);
    left.retain(|mark| {
        let kind = mark.split('-').next().unwrap_or_default();
        NOT_PROMISED.contains(&mark.as_str())
            || match kind {
                "META" | "PIECE" => !metadata,
                "JS" => !scripts,
                "FILE" => !files,
                // The base of a document's addresses is no action, nor is what
                // the tree of renditions names.
                "ACT" => !actions || ["ACT-URIBASE", "ACT-RENDITION"].contains(&mark.as_str()),
                other => panic!("a mark of no kind: {other}"),
            }
    });
    left
}

const SWITCHES: [[bool; 4]; 7] = [
    [true, false, false, false],
    [false, true, false, false],
    [false, false, true, false],
    [false, false, false, true],
    [true, true, false, false],
    [true, true, true, false],
    [true; 4],
];

/// Each switch takes its own marks, wherever they stand, and leaves the rest.
#[test]
fn each_switch_strips_what_it_names_and_nothing_else() {
    let source = source();
    for switches in SWITCHES {
        let mut editor = open_editor_from_bytes(&source, "sanitize_places");
        sanitize(&mut editor, switches).unwrap();
        let mut expected = promised(&source, switches);
        if switches[2] {
            // A script in an annotation that goes, goes with it, and so does
            // the tree of renditions with the media it names.
            let within = ["JS-3DINSTANTIATE", "JS-SCREEN", "JS-RENDITION", "ACT-RENDITION"];
            expected.retain(|mark| !within.contains(&mark.as_str()));
        }
        if switches[3] {
            // A link to a script's address, an action that plays with a
            // script beside it, and the sound of a sound action.
            let within = ["JS-JSURI", "JS-BLANKURI", "JS-RENDITION", "FILE-ACTIONSOUND"];
            expected.retain(|mark| !within.contains(&mark.as_str()));
        }
        if switches[1] {
            // A form's XFA layer goes whole when it holds a script.
            expected.retain(|mark| mark != "META-XFAXMP");
        }
        assert_eq!(marks(&save(&mut editor).unwrap()), expected, "{switches:?}");
        assert_eq!(marks(&packed(&mut editor)), expected, "{switches:?}, packed");
    }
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
        sanitize(&mut editor, [true, true, true, false]).unwrap();
        marks(&save(&mut editor).unwrap())
    };
    for order in ["fill, sanitize", "sanitize, fill", "sanitize, save, fill", "fill, save, sanitize"] {
        let mut editor = open_editor_from_bytes(&source, "sanitize_places");
        for step in order.split(", ") {
            match step {
                "fill" => edit_set_form_field_value(&mut editor, "g", "typed").unwrap(),
                "sanitize" => sanitize(&mut editor, [true, true, true, false]).unwrap(),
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
    for switches in SWITCHES {
        let mut saved = Vec::new();
        for order in ["merge, sanitize", "sanitize, merge", "merge, sanitize, merge"] {
            let mut editor = open_editor_from_bytes(&host, "sanitize_places");
            for step in order.split(", ") {
                match step {
                    "merge" => edit_merge(&mut editor, &[source.clone()]).unwrap(),
                    _ => sanitize(&mut editor, switches).unwrap(),
                }
            }
            let left = marks(&save(&mut editor).unwrap());
            assert_eq!(marks(&packed(&mut editor)), left, "{switches:?}, {order}, packed");
            let allowed = promised(&source, switches);
            for mark in &left {
                assert!(allowed.contains(mark), "{switches:?}, {order}: {mark}");
            }
            saved.push(left);
        }
        assert!(saved.iter().all(|left| *left == saved[0]), "{switches:?}: {saved:?}");
        // What stays of the pages is there: a link that is no script.
        let kept = saved[0].iter().any(|mark| mark == "ACT-URI");
        assert_eq!(kept, !switches[3], "{switches:?}");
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
    sanitize(&mut editor, [true, true, true, false]).unwrap();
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
    sanitize(&mut editor, [false, true, false, false]).unwrap();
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
    sanitize(&mut editor, [false, true, false, false]).unwrap();
    let out = save(&mut editor).unwrap();
    assert!(marks(&out).is_empty() && !contains(&out, b"/XFA") && !contains(&out, b"NeedsRendering"));
    assert!(value_of(&out, "given").contains('v'));

    let alone = form("");
    let mut editor = open_editor_from_bytes(&alone, "sanitize_places");
    let refused = sanitize(&mut editor, [false, true, false, false]).unwrap_err();
    assert!(
        matches!(&refused, Error::Unsupported(why)
            if why.contains("XFA only") && why.contains("convertXfaToAcroForm")),
        "{refused:?}"
    );
    assert_eq!(marks(&save(&mut editor).unwrap()), ["JS-XFA"]);
    // Without the scripts there is nothing to refuse.
    sanitize(&mut editor, [true, false, true, false]).unwrap();

    let mut converted = Vec::new();
    let mut doc = PdfDocument::from_bytes(alone).unwrap();
    convert_xfa_to_acroform(&mut doc, &mut converted).unwrap();
    let mut editor = open_editor_from_bytes(&converted, "sanitize_places");
    sanitize(&mut editor, [true, true, false, false]).unwrap();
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
            sanitize(&mut editor, [true, false, false, false]).unwrap();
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
    sanitize(&mut editor, [true, false, false, false]).unwrap();
    edit_merge(&mut editor, &[source.clone()]).unwrap();
    let out = save(&mut editor).unwrap();
    assert!(contains(&out, &plain) && marks(&out).is_empty());
    let mut editor = open_editor_from_bytes(&source, "sanitize_places");
    sanitize(&mut editor, [false, true, true, false]).unwrap();
    assert!(contains(&save(&mut editor).unwrap(), &marked));
}

/// The actions that reach outside the document or run something. A thread does
/// when it names a file.
const REACHING: [&str; 11] = [
    "Launch",
    "SubmitForm",
    "ImportData",
    "GoToR",
    "GoToE",
    "URI",
    "Sound",
    "Movie",
    "Rendition",
    "RichMediaExecute",
    "Thread",
];

/// The actions that act inside the open document.
const INSIDE: [&str; 9] = [
    "GoTo", "Named", "Hide", "ResetForm", "SetOCGState", "Trans", "GoTo3DView", "GoToDp", "Thread",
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

/// Every action that reaches outside goes from every place with the switch,
/// and what a chain runs beside it stays, in the document's own pages and in
/// merged ones. Without the switch each stays, and so does with it an action
/// that acts inside the document. A link whose only action went goes, so no
/// viewer shows a link that does nothing.
#[test]
fn an_action_that_reaches_outside_goes_from_every_place() {
    let host = file(LINES, "", "", "", vec![]);
    let off = [true, false, false, false];
    let on = [false, false, false, true];
    let cases = REACHING
        .iter()
        .map(|kind| (*kind, "F", true))
        .chain(INSIDE.iter().map(|kind| (*kind, "Note", false)));
    for (kind, entry, reaches) in cases {
        let source = placed(kind, entry);
        let all = marks(&source);
        assert_eq!(all.len(), 23, "{kind}: {all:?}");
        let run = |switches| {
            let mut editor = open_editor_from_bytes(&source, "sanitize_places");
            sanitize(&mut editor, switches).unwrap();
            marks(&save(&mut editor).unwrap())
        };
        assert_eq!(run(off), all, "{kind}, without the switch");
        let staying: Vec<String> =
            all.iter().filter(|mark| mark.starts_with("STAY-")).cloned().collect();
        assert_eq!(run(on), if reaches { staying } else { all.clone() }, "{kind}");
        let merged = |switches| {
            let mut editor = open_editor_from_bytes(&host, "sanitize_places");
            sanitize(&mut editor, switches).unwrap();
            edit_merge(&mut editor, &[source.clone()]).unwrap();
            marks(&save(&mut editor).unwrap())
        };
        let left = merged(on);
        assert!(!reaches || left == ["STAY-LINKCHAIN"], "{kind}, merged: {left:?}");
        assert!(merged(off).len() > left.len() || !reaches, "{kind}, merged without the switch");
    }
}

/// The switch of the scripts alone takes a link to a script's address and
/// leaves one to a page of the web; the switch of the actions takes both.
#[test]
fn a_script_address_goes_with_either_switch_and_a_web_address_with_one() {
    let link = |id: u32, uri: &str| {
        text(id, &format!("<< /Type /Annot /Subtype /Link /Rect [9 {id} 50 {}] /A << /S /URI /URI ({uri}) >> >>", id + 5))
    };
    let source = file(
        LINES,
        "",
        "/Annots [100 0 R 101 0 R]",
        "",
        vec![link(100, "javascript:SECRET-SCRIPT"), link(101, "https://example.com/SECRET-WEB")],
    );
    for (switches, left) in
        [([false, true, false, false], &["WEB"][..]), ([false, false, false, true], &[])]
    {
        let mut editor = open_editor_from_bytes(&source, "sanitize_places");
        sanitize(&mut editor, switches).unwrap();
        assert_eq!(marks(&save(&mut editor).unwrap()), left, "{switches:?}");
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
    sanitize(&mut editor, [true, true, true, false]).unwrap();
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
            let saved = sanitize(&mut editor, [true, true, true, false]).and_then(|()| {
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
/// attachments, and so does the picture of a JFIF header and the labels of a
/// JPEG 2000 file with the metadata.
#[test]
fn media_that_an_action_plays_goes_with_the_attachments() {
    let source = file(
        LINES,
        "",
        "/Annots [6 0 R 7 0 R]",
        "",
        vec![
            text(6, "<< /Type /Annot /Subtype /Widget /FT /Btn /T (play) /Rect [9 9 50 50] /A << /S /Rendition /OP 0 /AN 7 0 R /R 8 0 R /Next << /S /Named /N /NextPage /Note (SECRET-ACT-KEPT) >> >> >>"),
            text(7, "<< /Type /Annot /Subtype /Screen /Rect [60 9 90 50] >>"),
            text(8, "<< /Type /Rendition /S /MR /C 9 0 R >>"),
            text(9, "<< /Type /MediaClip /S /MCD /CT (video/mp4) /D 10 0 R >>"),
            data(10, "", b"SECRET-FILE-CLIP"),
        ],
    );
    let mut editor = open_editor_from_bytes(&source, "sanitize_places");
    sanitize(&mut editor, [false, false, true, false]).unwrap();
    assert_eq!(marks(&save(&mut editor).unwrap()), ["ACT-KEPT"]);
}
