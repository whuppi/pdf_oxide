//! Proofs that no size a page sets decides what the renderer holds or how long
//! it walks before the first pixel. No Dart battery can observe these: the
//! file that shows each would cost the gigabytes or the hours it refuses.

use std::sync::mpsc;
use std::time::Duration;

use super::support::{stream_object, write_pdf};
use crate::document::PdfDocument;
use crate::error::Error;
use crate::rendering::{render_page, RenderOptions};

fn object(id: u32, body: impl AsRef<str>) -> (u32, Vec<u8>) {
    super::support::obj(id, body.as_ref())
}

/// One page of `media` with `resources`, drawing `content`, plus `more`.
fn page(media: &str, resources: &str, content: &str, mut more: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    let mut objects = vec![
        object(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        object(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        object(
            3,
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [{media}] /Resources {resources} /Contents 4 0 R >>"),
        ),
        (4, stream_object(4, "", content.as_bytes())),
    ];
    objects.append(&mut more);
    write_pdf(&objects)
}

/// Renders the first page at 72 dpi.
fn rendered(bytes: Vec<u8>) -> crate::error::Result<()> {
    let doc = PdfDocument::from_bytes(bytes).expect("opens");
    let options = RenderOptions { dpi: 72, ..RenderOptions::default() };
    render_page(&doc, 0, &options).map(|_| ())
}

fn refused(result: crate::error::Result<()>, what: &str) {
    assert!(matches!(result, Err(Error::ResourceLimit(_))), "{what}: {result:?}");
}

/// Battery: the lattice it names would take 2^62 vertices a row.
#[test]
fn a_lattice_row_past_the_limit_is_refused_and_never_a_panic() {
    let shading = "/ShadingType 5 /ColorSpace /DeviceGray /BitsPerCoordinate 8 /BitsPerComponent 8 \
                   /Decode [0 10 0 10 0 1] /VerticesPerRow 4611686018427387904";
    let bytes = page(
        "0 0 10 10",
        "<< /Shading << /Sh0 5 0 R >> >>",
        "/Sh0 sh",
        vec![(5, stream_object(5, shading, &[1; 64]))],
    );
    refused(rendered(bytes), "a lattice of 2^62 vertices a row");
}

/// Forms one inside the next, each listed under four names by the one above it.
fn forms_under_four_names() -> Vec<u8> {
    let forms = (5..21).map(|id| {
        let next = if id < 20 {
            format!("<< /XObject << /A {0} 0 R /B {0} 0 R /C {0} 0 R /D {0} 0 R >> >>", id + 1)
        } else {
            "<< >>".to_string()
        };
        let dict = format!("/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources {next}");
        (id, stream_object(id, &dict, b""))
    });
    page("0 0 10 10", "<< /XObject << /A 5 0 R >> >>", "", forms.collect())
}

/// Battery: a render that never returns has no result to observe.
#[test]
fn the_group_depth_walk_reads_each_form_once() {
    let bytes = forms_under_four_names();
    let (done, result) = mpsc::channel();
    std::thread::spawn(move || done.send(rendered(bytes).is_ok()));
    assert!(
        result.recv_timeout(Duration::from_secs(60)).expect("the render ends"),
        "the page renders"
    );
}

/// Battery: no job can cancel a walk that runs before its first band.
#[test]
fn a_cancel_reaches_the_group_depth_walk() {
    let doc = PdfDocument::from_bytes(forms_under_four_names()).expect("opens");
    let resources = doc.get_page_resources(0).expect("resources");
    let check = crate::cancel::CancelCheck::tripping_at(1);
    let _job = crate::cancel::enter(&check);
    assert!(crate::rendering::band::group_depth(&doc, &resources).is_err());
}

/// Battery: it would hold 100 MB of masks to show what one mask holds.
#[test]
fn a_saved_state_shares_its_clip_and_nesting_past_the_limit_is_refused() {
    let saved = |levels: usize| {
        page("0 0 100 100", "<< >>", &format!("0 0 50 50 re W n {}0 0 9 9 re f", "q ".repeat(levels)), Vec::new())
    };
    let bytes = saved(10_000);
    let (result, growth) = crate::host::heap::growth(|| rendered(bytes));
    result.expect("10,000 saved states render");
    assert!(growth < 48 * 1024 * 1024, "10,000 saved states held {growth} bytes");
    refused(rendered(saved(70_000)), "70,000 saved states");
}

/// Forms one inside the next, each drawn four times by the one above it: 4^15
/// draws from a few hundred bytes, more than any run finishes.
fn forms_drawn_four_times() -> Vec<u8> {
    let forms = (5..21).map(|id| {
        let (resources, content) = if id < 20 {
            (format!("<< /XObject << /A {} 0 R >> >>", id + 1), "/A Do /A Do /A Do /A Do")
        } else {
            ("<< >>".to_string(), "0 0 1 1 re f")
        };
        let dict = format!("/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources {resources}");
        (id, stream_object(id, &dict, content.as_bytes()))
    });
    page("0 0 10 10", "<< /XObject << /A 5 0 R >> >>", "/A Do", forms.collect())
}

/// Battery: a render that never returns has no result to observe.
#[test]
fn a_cancel_ends_forms_that_multiply() {
    let bytes = forms_drawn_four_times();
    let (done, result) = mpsc::channel();
    std::thread::spawn(move || {
        let check = crate::cancel::CancelCheck::tripping_at(2_000);
        let _job = crate::cancel::enter(&check);
        done.send(rendered(bytes).is_err())
    });
    assert!(
        result.recv_timeout(Duration::from_secs(60)).expect("the render ends"),
        "cancelled, not finished"
    );
}

/// Battery: a render that never returns has no result to observe.
#[test]
fn forms_that_multiply_are_refused_without_a_cancel() {
    let bytes = forms_drawn_four_times();
    let (done, result) = mpsc::channel();
    std::thread::spawn(move || done.send(rendered(bytes)));
    refused(result.recv_timeout(Duration::from_secs(60)).expect("the render ends"), "4^15 draws");
}

/// A form that draws another `times` times, and the page that draws it once.
fn a_form_that_draws(times: usize) -> Vec<u8> {
    let outer = format!(
        "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources << /XObject << /B 6 0 R >> >>"
    );
    let inner = "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources << >>";
    page(
        "0 0 10 10",
        "<< /XObject << /A 5 0 R >> >>",
        "/A Do",
        vec![
            (5, stream_object(5, &outer, "/B Do ".repeat(times).as_bytes())),
            (6, stream_object(6, inner, b"0 0 1 1 re f")),
        ],
    )
}

/// No Dart battery can observe it: it takes the smaller budget of a test build, on both sides of it.
#[test]
fn draws_inside_forms_up_to_the_limit_render() {
    rendered(a_form_that_draws(20_000)).expect("at the limit");
    refused(rendered(a_form_that_draws(20_001)), "one past the limit");
}

/// Battery: the plan would hold too few group buffers, and no page shows it.
#[test]
fn a_form_first_reached_at_the_depth_limit_is_read_again_on_a_shorter_path() {
    // A chain of 15 forms ends in F, which draws a group. The walk reaches F
    // through the chain first, where it may not look inside it, and then
    // through a soft mask.
    let form = |id: u32, resources: String, group: &str| {
        let dict = format!("/Type /XObject /Subtype /Form /BBox [0 0 9 9] {group} /Resources {resources}");
        (id, stream_object(id, &dict, b""))
    };
    let mut more: Vec<(u32, Vec<u8>)> = (5..20)
        .map(|id| form(id, format!("<< /XObject << /A {} 0 R >> >>", id + 1), ""))
        .collect();
    more.push(form(20, "<< /XObject << /B 21 0 R >> >>".to_string(), ""));
    more.push(form(21, "<< >>".to_string(), "/Group << /S /Transparency >>"));
    let bytes = page(
        "0 0 10 10",
        "<< /XObject << /A 5 0 R >> /ExtGState << /G << /SMask << /G 20 0 R >> >> >> >>",
        "",
        more,
    );
    let doc = PdfDocument::from_bytes(bytes).expect("opens");
    let resources = doc.get_page_resources(0).expect("resources");
    assert_eq!(crate::rendering::band::group_depth(&doc, &resources).expect("walks"), 2);
}

/// Battery: the row it refuses is 1.6 GB.
#[test]
fn a_page_wider_than_a_row_may_be_is_refused() {
    refused(rendered(page("0 0 400000000 10", "<< >>", "0 0 9 9 re f", Vec::new())), "a row of 1.6 GB");
}
