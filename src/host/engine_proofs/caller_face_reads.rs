//! A caller's face is read from the env's own bytes and parsed once, however
//! large it is.

use super::filter_readers::{HELD, PEAK};
use super::own_process::alone;
use super::support::{pdf_from_objects, stream_object};
use crate::document::PdfDocument;
use crate::host::engine_state::EngineState;
use crate::host::font_env::{self, FontEnv, FontSet, StandardFaces};
use crate::rendering::{PageRenderer, RenderOptions, TextRasterizer};
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// The size of a CJK face.
const FACE: usize = 9 * 1024 * 1024;
const PAGES: usize = 50;

fn plain(id: usize, body: String) -> Vec<u8> {
    format!("{id} 0 obj\n{body}\nendobj\n").into_bytes()
}

/// A bundled face made `FACE` bytes long, as its own allocation.
fn large_face(name: &str) -> Arc<[u8]> {
    let mut bytes = crate::host::font_embed::standard_text_face(name).expect("a bundled face").to_vec();
    bytes.resize(FACE, 0);
    Arc::from(bytes)
}

/// The names of ten families of the caller's.
const FAMILIES: [&str; 10] =
    ["Brand0", "Brand1", "Brand2", "Brand3", "Brand4", "Brand5", "Brand6", "Brand7", "Brand8", "Brand9"];

/// `PAGES` pages, each showing a run in each of the unembedded `fonts`.
fn document(fonts: &[&str]) -> Vec<u8> {
    let kids: String = (0..PAGES).map(|p| format!("{} 0 R ", 20 + p)).collect();
    let content: String = (0..fonts.len())
        .map(|i| format!("BT /F{i} 6 Tf 20 {} Td (Hello) Tj ET\n", 5 + 9 * i))
        .collect();
    let names: String = (0..fonts.len()).map(|i| format!("/F{i} {} 0 R ", 4 + i)).collect();
    let mut objects = vec![
        plain(1, "<< /Type /Catalog /Pages 2 0 R >>".into()),
        plain(2, format!("<< /Type /Pages /Kids [{kids}] /Count {PAGES} >>")),
        stream_object(3, "", content.as_bytes()),
    ];
    for (i, name) in fonts.iter().enumerate() {
        objects.push(plain(4 + i, format!("<< /Type /Font /Subtype /TrueType /BaseFont /{name} >>")));
    }
    for p in 0..PAGES {
        objects.push(plain(
            20 + p,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 3 0 R \
                 /Resources << /Font << {names}>> >> >>"
            ),
        ));
    }
    pdf_from_objects(&objects)
}

/// Ten faces of the caller's, each a family of its own.
fn faces() -> Vec<Arc<[u8]>> {
    (0..FAMILIES.len()).map(|_| large_face("Helvetica")).collect()
}

/// An env of one family for each of `faces`.
fn env_of(faces: &[Arc<[u8]>]) -> FontEnv {
    let families = FAMILIES
        .iter()
        .zip(faces)
        .map(|(name, face)| (name.to_string(), FontSet { regular: Some(face.clone()), ..FontSet::default() }))
        .collect();
    FontEnv::new(StandardFaces::Bundled, families, Vec::new())
}

/// Renders every page of a document showing the first `n` families, and returns
/// the faces parsed, the most the process held above where it began, and what
/// it holds more once the renderer is gone.
fn render(n: usize, faces: &[Arc<[u8]>]) -> (usize, usize, usize) {
    font_env::install(env_of(faces));
    let doc = PdfDocument::from_bytes(document(&FAMILIES[..n])).unwrap();
    // The env's database is built before the count begins.
    drop(font_env::current().db());
    let parsed = TextRasterizer::parses_by_this_thread();
    let base = HELD.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let mut renderer = PageRenderer::new(RenderOptions::with_dpi(72));
    for p in 0..PAGES {
        renderer.render_page(&doc, p).unwrap();
    }
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    drop(renderer);
    let kept = HELD.load(Ordering::Relaxed).saturating_sub(base);
    (TextRasterizer::parses_by_this_thread() - parsed, peak, kept)
}

/// One, three and ten faces of 9 MiB shown in turn on fifty pages are each
/// parsed once and none of their bytes are copied: a copy would take 9 MiB
/// again. No Dart battery can observe this: the pages are the same however
/// often a face is read.
#[test]
fn the_callers_faces_are_parsed_once_each_and_never_copied() {
    let name = "the_callers_faces_are_parsed_once_each_and_never_copied";
    alone(module_path!(), name, || {
        for n in [1, 3, 10] {
            // Each env has a serial of its own, so each count starts from nothing.
            let _lane = EngineState::new();
            let faces = faces();
            let (parsed, peak, kept) = render(n, &faces);
            println!("{n} faces of {FACE} bytes: {parsed} parses, peak {peak} bytes, {kept} kept after");
            assert_eq!(parsed, n, "{n} faces");
            assert!(peak < FACE / 2, "{n} faces: rendering held {peak} bytes more");
        }
    });
}

/// An env that goes takes its parsed faces with it: the caller's bytes are
/// held by the caller alone again. No Dart battery can observe this: it reads
/// the reference count.
#[test]
fn an_env_that_goes_leaves_no_face_behind() {
    let _lane = EngineState::new();
    let faces = faces();
    render(1, &faces);
    assert!(Arc::strong_count(&faces[0]) > 1, "the env holds the face");
    font_env::install(FontEnv::new(StandardFaces::Bundled, Vec::new(), Vec::new()));
    assert_eq!(Arc::strong_count(&faces[0]), 1);
}
