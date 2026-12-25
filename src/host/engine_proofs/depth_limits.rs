//! Proofs that no file decides how deep, or how often, the engine recurses.

use std::sync::mpsc;
use std::time::Duration;

use super::support::{stream_object, write_pdf};
use crate::document::PdfDocument;

/// The nesting of the hostile fixtures.
const DEEP: u32 = 100_000;
/// The stack of an executor thread.
const STACK: usize = 2 * 1024 * 1024;

/// Runs `work` on a thread with an executor's stack. A stack overflow ends the
/// test process, and a walk that never ends fails the time bound.
fn on_job_stack<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, result) = mpsc::channel();
    let thread = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || done.send(work()))
        .expect("thread");
    let value = result
        .recv_timeout(Duration::from_secs(120))
        .expect("the walk ends");
    thread.join().expect("joined").expect("sent");
    value
}

fn object(id: u32, body: impl AsRef<str>) -> (u32, Vec<u8>) {
    super::support::obj(id, body.as_ref())
}

fn nested(open: &str, close: &str, levels: u32) -> String {
    open.repeat(levels as usize) + &close.repeat(levels as usize)
}

/// A catalog, one page, and whatever `more` adds to the catalog and the file.
fn with_catalog(entries: &str, mut more: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    let mut objects = vec![
        object(1, format!("<< /Type /Catalog /Pages 2 0 R {entries} >>")),
        object(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        object(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"),
    ];
    objects.append(&mut more);
    write_pdf(&objects)
}

/// `levels` objects from `first`, each made by `link` with the id of the next.
fn chain(first: u32, levels: u32, link: impl Fn(u32) -> String, last: &str) -> Vec<(u32, Vec<u8>)> {
    let mut objects: Vec<_> = (first..first + levels)
        .map(|id| object(id, link(id + 1)))
        .collect();
    objects.push(object(first + levels, last));
    objects
}

/// Battery: a stack overflow ends the process under any observer.
#[test]
fn the_object_parser_stops_at_the_depth_limit() {
    for (open, close) in [("[", "]"), ("<< /A ", " >>")] {
        for levels in [100, 10_000, 1_000_000] {
            let text = if open == "[" {
                nested(open, close, levels)
            } else {
                open.repeat(levels as usize) + "0" + &close.repeat(levels as usize)
            };
            let parsed = on_job_stack(move || crate::parser::parse_object(text.as_bytes()).is_ok());
            assert_eq!(parsed, levels <= 256, "{levels} levels of {open:?}");
        }
    }
}

/// Battery: a stack overflow ends the process under any observer.
#[test]
fn a_content_stream_does_not_build_objects_deeper_than_the_limit() {
    for (open, close) in [("[", "]"), ("<< /A ", " >>")] {
        let content = open.repeat(DEEP as usize) + &close.repeat(DEEP as usize) + " Do q Q";
        on_job_stack(move || {
            let operators = crate::content::parser::parse_content_stream(content.as_bytes());
            drop(operators);
            let lexer = crate::host::content::operators::Operators::<_>::of(
                content.as_bytes(),
                crate::host::content::operators::Mode::Full,
            );
            drop(lexer.collect::<Vec<_>>());
        });
    }
}

/// Battery: a stack overflow ends the process under any observer.
#[test]
fn an_object_that_nests_too_deep_is_refused_when_the_file_is_opened() {
    let brackets = nested("[", "]", DEEP);
    let in_catalog = with_catalog(&format!("/Junk {brackets}"), Vec::new());
    let in_object = with_catalog("/Junk 4 0 R", vec![object(4, &brackets)]);
    let trailer = {
        let pdf = with_catalog("", Vec::new());
        let text = String::from_utf8(pdf).expect("ascii");
        text.replace("trailer\n<<", &format!("trailer\n<< /Junk {brackets}"))
            .into_bytes()
    };
    let stream_member = {
        let body = format!("4 0 {brackets}");
        let mut objects = vec![
            object(1, "<< /Type /Catalog /Pages 2 0 R /Junk 4 0 R >>"),
            object(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            object(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"),
        ];
        objects.push((5, stream_object(5, "/Type /ObjStm /N 1 /First 4", body.as_bytes())));
        let pdf = write_pdf(&objects);
        String::from_utf8(pdf).expect("ascii").into_bytes()
    };
    for bytes in [in_catalog, in_object, trailer, stream_member] {
        on_job_stack(move || {
            if let Ok(doc) = PdfDocument::from_bytes(bytes) {
                let catalog = doc.catalog();
                if let Some(junk) = catalog.ok().and_then(|c| c.as_dict()?.get("Junk").cloned()) {
                    if let Some(r) = junk.as_reference() {
                        let _ = doc.load_object(r);
                    }
                }
                let _ = doc.page_count();
            }
        });
    }
}

/// Battery: a stack overflow ends the process under any observer.
#[test]
fn a_page_tree_deeper_than_the_limit_is_refused() {
    let mut pages = chain(
        3,
        DEEP,
        |next| format!("<< /Type /Pages /Kids [{next} 0 R] /Count 1 >>"),
        "<< /Type /Page /MediaBox [0 0 10 10] >>",
    );
    let mut objects = vec![
        object(1, "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot << /K 2 0 R >> >>"),
        object(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
    ];
    objects.append(&mut pages);
    let bytes = write_pdf(&objects);
    on_job_stack(move || {
        let doc = PdfDocument::from_bytes(bytes).expect("opens");
        let _ = doc.page_count();
        let _ = doc.get_page_content_data(0);
        assert!(doc.get_page_ref(0).is_err());
        assert!(matches!(
            doc.all_page_refs(),
            Err(crate::error::Error::RecursionLimitExceeded(_))
        ));
        let _ = crate::structure::parse_structure_tree(&doc);
    });
}

#[cfg(feature = "rendering")]
/// Battery: a stack overflow ends the process under any observer.
#[test]
fn colour_spaces_and_functions_that_refer_to_themselves_end() {
    let content =
        "/CS0 cs 0.5 scn 0 0 5 5 re f /CS1 cs 0.5 scn 0 0 5 5 re f /Sh0 sh /GS0 gs 0 0 5 5 re f";
    let resources = "<< /ColorSpace << /CS0 5 0 R /CS1 /CS2 /CS2 /CS1 >> \
                     /Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 9 9] /Function 6 0 R >> >> \
                     /ExtGState << /GS0 << /SMask << /S /Alpha /G 7 0 R /TR 6 0 R >> >> >> >>";
    let objects = vec![
        object(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        object(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        object(
            3,
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Resources {resources} /Contents 4 0 R >>"),
        ),
        (4, stream_object(4, "", content.as_bytes())),
        object(5, "[/Indexed 5 0 R 1 <0000>]"),
        object(6, "<< /FunctionType 3 /Domain [0 1] /Functions [6 0 R] /Bounds [] /Encode [0 1] >>"),
        (
            7,
            stream_object(
                7,
                "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Group << /S /Transparency >>",
                b"0 0 9 9 re f",
            ),
        ),
    ];
    let bytes = write_pdf(&objects);
    on_job_stack(move || {
        let doc = PdfDocument::from_bytes(bytes).expect("opens");
        let options = crate::rendering::RenderOptions::default();
        let _ = crate::rendering::render_page(&doc, 0, &options);
        let _ = crate::rendering::render_separations(&doc, 0, 72);
    });
}

/// Battery: a stack overflow ends the process, and a loop never ends.
#[test]
fn a_bookmark_tree_deeper_than_the_limit_is_refused_and_a_loop_ends() {
    let deep = with_catalog(
        "/Outlines 4 0 R",
        chain(
            4,
            DEEP,
            |next| format!("<< /Title (a) /First {next} 0 R >>"),
            "<< /Title (last) >>",
        ),
    );
    let own_child = with_catalog("/Outlines 4 0 R", vec![object(4, "<< /First 4 0 R >>")]);
    let own_next = with_catalog(
        "/Outlines 4 0 R",
        vec![
            object(4, "<< /First 5 0 R >>"),
            object(5, "<< /Title (a) /Next 5 0 R >>"),
        ],
    );
    for bytes in [deep, own_child, own_next] {
        on_job_stack(move || {
            let doc = PdfDocument::from_bytes(bytes).expect("opens");
            let _ = doc.get_outline();
        });
    }
}

/// Battery: a stack overflow ends the process, and a loop never ends.
#[test]
fn a_named_destination_that_names_itself_ends() {
    let bytes =
        with_catalog("/Dests << /a << /D (a) >> /b << /D /c >> /c << /D /b >> >>", Vec::new());
    on_job_stack(move || {
        let doc = PdfDocument::from_bytes(bytes).expect("opens");
        assert!(doc.resolve_named_destination("a").is_err());
        assert!(doc.resolve_named_destination("b").is_err());
    });
}

fn signature_fields(entries: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    with_catalog("/AcroForm << /Fields [4 0 R] >>", entries)
}

/// Battery: a stack overflow ends the process, and a fan-out never ends.
#[test]
fn a_field_tree_is_walked_once_and_no_deeper_than_the_limit() {
    let deep = signature_fields(chain(
        4,
        DEEP,
        |next| format!("<< /T (a) /Kids [{next} 0 R] >>"),
        "<< /FT /Sig /T (s) >>",
    ));
    let own_kid = signature_fields(vec![object(4, "<< /T (a) /Kids [4 0 R] >>")]);
    let two_kids = signature_fields(chain(
        4,
        60,
        |next| format!("<< /T (a) /Kids [{next} 0 R {next} 0 R] >>"),
        "<< /FT /Sig /T (s) >>",
    ));
    for bytes in [deep, own_kid, two_kids] {
        on_job_stack(move || {
            let mut doc = PdfDocument::from_bytes(bytes).expect("opens");
            let _ = crate::signatures::enumerate_signatures(&mut doc);
            let _ = crate::extractors::forms::FormExtractor::extract_fields(&doc);
        });
    }
}

/// Battery: a stack overflow ends the process, and a fan-out never ends.
#[test]
fn a_name_tree_is_walked_once() {
    let tree = chain(
        4,
        30,
        |next| format!("<< /Kids [{next} 0 R {next} 0 R {next} 0 R {next} 0 R] >>"),
        "<< /Names [] >>",
    );
    let bytes = with_catalog("/Names << /EmbeddedFiles 4 0 R >>", tree);
    on_job_stack(move || {
        let doc = PdfDocument::from_bytes(bytes).expect("opens");
        let _ = crate::host::attachments::list_attachments(&doc);
    });
}

/// Battery: a hang has no typed error to observe.
#[test]
fn an_optional_content_expression_that_repeats_one_child_ends() {
    let refs = "4 0 R ".repeat(40);
    let bytes = with_catalog("", vec![object(4, format!("[/And {refs}]"))]);
    on_job_stack(move || {
        let doc = PdfDocument::from_bytes(bytes).expect("opens");
        let expression = crate::object::Object::Reference(crate::object::ObjectRef::new(4, 0));
        let _ = crate::optional_content::evaluate_visibility_expression(
            &expression,
            &doc,
            &Default::default(),
        );
    });
}
