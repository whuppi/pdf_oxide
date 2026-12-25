//! An unembedded font is drawn with a face of the executor's font env, and
//! with nothing else: the machine's fonts play no part, an env that holds no
//! standard faces draws no standard font, and the fallbacks the caller listed
//! supply a glyph the face lacks, in the order it listed them.
//!
//! No Dart battery can observe this: a battery that renders an unembedded
//! font on a machine with fonts installed gets the same pixels whether the
//! engine read those fonts or not, and only an env that holds no face shows
//! that nothing else was consulted.

#![cfg(feature = "rendering")]

use super::band_proof::{Fixture, HELVETICA};
use crate::document::PdfDocument;
use crate::host::font_env::{self, FontEnv, FontSet, StandardFaces};
use crate::host::engine_state::EngineState;
use crate::rendering::{render_page, RenderOptions, TextRasterizer};
use std::sync::Arc;

/// Pixels of a 72 dpi render of `H` in an unembedded Helvetica that are not
/// white.
fn ink() -> usize {
    let mut fixture = Fixture::new("font env", "0 0 0 rg BT /F1 120 Tf 20 40 Td (H) Tj ET\n");
    fixture.resources = HELVETICA.to_string();
    let doc = PdfDocument::from_bytes(fixture.pdf()).expect("fixture parses");
    let rendered = render_page(&doc, 0, &RenderOptions::with_dpi(72)).expect("renders");
    let page = image::load_from_memory(&rendered.data).expect("PNG decodes").to_rgba8();
    page.pixels().filter(|p| p.0[..3].iter().any(|&c| c < 128)).count()
}

fn face(name: &str) -> Arc<[u8]> {
    Arc::from(crate::host::font_embed::standard_text_face(name).expect("a bundled face"))
}

/// The bundled env draws the page with Liberation Sans; an env with no
/// standard faces draws nothing, though the machine has fonts; an env whose
/// custom sans is another face draws that one, and the render differs.
#[test]
fn an_unembedded_font_is_drawn_from_the_env_alone() {
    let _lane = EngineState::new();
    let bundled = ink();
    assert!(bundled > 500, "the bundled sans drew {bundled} pixels");

    font_env::install(FontEnv::new(StandardFaces::None, Vec::new(), Vec::new()));
    assert!(
        TextRasterizer::unembedded_face("Helvetica").is_none(),
        "an env with no standard face still gave Helvetica a face"
    );
    // A font with no face paints nothing.
    assert_eq!(ink(), 0, "an env with no standard face drew something");

    let mono = FontSet { regular: Some(face("Courier")), ..FontSet::default() };
    font_env::install(FontEnv::new(
        StandardFaces::Custom { sans: mono, serif: FontSet::default(), mono: FontSet::default() },
        Vec::new(),
        Vec::new(),
    ));
    let custom = ink();
    assert!(custom > 500, "the custom sans drew {custom} pixels");
    assert_ne!(custom, bundled, "the custom face drew the same page as the bundled one");
}

/// The bundled database holds the twelve Liberation faces, the Dingbats face
/// and nothing the machine has; names resolve by family and style.
#[test]
fn the_bundled_database_holds_the_bundled_faces_and_resolves_names_by_class() {
    let _lane = EngineState::new();
    let env = font_env::current();
    let db = env.db();
    assert_eq!(db.faces().count(), 13, "the database holds more than the bundled faces");
    assert!(
        db.faces().all(|f| f.families.iter().any(|(name, _)| name.starts_with("Liberation") || name == "PdfManipulator Dingbats")),
        "a face of the database is not a bundled one"
    );
    let family = |name: &str| {
        let id = db.resolve(name).unwrap_or_else(|| panic!("{name} has no face"));
        db.face(id).unwrap().families[0].0.clone()
    };
    assert_eq!(family("Helvetica"), "Liberation Sans");
    assert_eq!(family("ABCDEF+Arial-BoldMT"), "Liberation Sans");
    assert_eq!(family("TimesNewRomanPSMT"), "Liberation Serif");
    assert_eq!(family("Courier-Oblique"), "Liberation Mono");
    assert_eq!(family("Consolas"), "Liberation Mono");
    assert_eq!(family("ZapfDingbats"), "PdfManipulator Dingbats");
    assert_eq!(family("ABCDEF+ZapfDingbats"), "PdfManipulator Dingbats");
    // Only the standard font's own name: another symbol font keeps the face of its class.
    assert_eq!(family("MonotypeSorts"), "Liberation Sans");
    let bold = db.resolve("Helvetica-Bold").unwrap();
    assert!(db.face(bold).unwrap().weight.0 >= 600);
}

/// A family of the caller's answers its own name, in the style asked for;
/// the fallbacks cover by cmap, in the order listed, and the exact lookup of
/// the PDF/A converter knows no stand-in for a name with other metrics.
#[test]
fn a_family_of_the_caller_answers_by_name_and_the_fallbacks_by_coverage() {
    let _lane = EngineState::new();
    let sans = face("Helvetica");
    let bold = face("Helvetica-Bold");
    let env = FontEnv::new(
        StandardFaces::Bundled,
        vec![("Brand Sans".to_string(), FontSet { regular: Some(sans.clone()), bold: Some(bold.clone()), ..Default::default() })],
        vec![face("Courier"), sans.clone()],
    );
    let db = env.db();
    let weight = |id| db.face(id).unwrap().weight.0;
    assert!(weight(db.resolve("BrandSans-Bold").expect("the family by name")) >= 600);
    assert!(weight(db.resolve("Brand Sans").expect("the family by name")) < 600);
    // A style the caller did not give takes the nearest one it did.
    assert!(weight(db.resolve("BrandSans-Italic").expect("the nearest style")) < 600);
    assert!(weight(db.resolve("BrandSans-BoldItalic").expect("the nearest style")) >= 600);
    assert!(db.resolve_exact("Garamond").is_none(), "a name with other metrics got a stand-in");
    assert!(db.resolve_exact("Arial").is_some());
    assert!(db.resolve_exact("Brand Sans").is_some());

    assert!(env.covering("Hello").is_some());
    assert!(env.covering("東京").is_none(), "no Liberation face has Han glyphs");
    assert_eq!(&*env.fallback_for('H').unwrap(), &*face("Courier"), "the first listed covers first");
}

/// Two executors alive together each draw with their own env: one installs
/// a custom sans, the other keeps the bundled faces, and neither sees the
/// other's. A process-wide env would give both pages the same ink.
#[test]
fn two_live_executors_draw_with_their_own_env() {
    use std::sync::Barrier;
    let baseline = {
        let _lane = EngineState::new();
        ink()
    };
    let installed = Barrier::new(2);
    let (custom, plain) = std::thread::scope(|s| {
        let a = s.spawn(|| {
            let _lane = EngineState::new();
            let mono = FontSet { regular: Some(face("Courier")), ..FontSet::default() };
            font_env::install(FontEnv::new(
                StandardFaces::Custom { sans: mono, serif: FontSet::default(), mono: FontSet::default() },
                Vec::new(),
                Vec::new(),
            ));
            installed.wait();
            ink()
        });
        let b = s.spawn(|| {
            let _lane = EngineState::new();
            installed.wait();
            ink()
        });
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_eq!(plain, baseline, "the executor that installed nothing drew another executor's face");
    assert_ne!(custom, baseline, "the executor that installed a custom sans drew the bundled one");
}

/// `face` with the `fsType` licence flags of its OS/2 table set to `flags`.
fn with_fs_type(face: &[u8], flags: u16) -> Vec<u8> {
    let mut out = face.to_vec();
    let tables = u16::from_be_bytes([out[4], out[5]]) as usize;
    for i in 0..tables {
        let record = 12 + 16 * i;
        if &out[record..record + 4] == b"OS/2" {
            let offset = u32::from_be_bytes(out[record + 8..record + 12].try_into().unwrap()) as usize;
            out[offset + 8..offset + 10].copy_from_slice(&flags.to_be_bytes());
            return out;
        }
    }
    panic!("the face has no OS/2 table");
}

/// A face may be embedded unless its OS/2 `fsType` says otherwise: restricted
/// licence forbids any embedding, the no-subsetting bit forbids only a
/// subset. The faces the build carries have no restriction.
#[test]
fn a_face_is_embeddable_unless_its_licence_flags_say_otherwise() {
    let sans = face("Helvetica");
    assert_eq!(font_env::embedding_refusal(&sans, false), None);
    assert_eq!(font_env::embedding_refusal(&sans, true), None);

    let restricted = with_fs_type(&sans, 0x0002);
    assert!(font_env::embedding_refusal(&restricted, false).is_some(), "restricted, whole");
    assert!(font_env::embedding_refusal(&restricted, true).is_some(), "restricted, subset");

    let no_subset = with_fs_type(&sans, 0x0100);
    assert_eq!(font_env::embedding_refusal(&no_subset, false), None, "whole is allowed");
    assert!(font_env::embedding_refusal(&no_subset, true).is_some(), "a subset is not");

    let print_only = with_fs_type(&sans, 0x0004);
    assert_eq!(font_env::embedding_refusal(&print_only, true), None, "preview and print embeds");

    #[cfg(feature = "cjk-form-fonts")]
    for kind in [crate::fonts::form_fallback::Fallback::Cjk, crate::fonts::form_fallback::Fallback::Emoji] {
        let bundled = crate::fonts::form_fallback::font_bytes(kind);
        assert_eq!(font_env::embedding_refusal(bundled, true), None, "{kind:?} is embeddable");
    }
}

/// The family name an error gives for a font the caller supplied.
#[test]
fn a_face_names_its_family() {
    assert_eq!(font_env::family_name(&face("Helvetica")), "Liberation Sans");
    assert_eq!(font_env::family_name(&face("Courier-Bold")), "Liberation Mono");
    assert_eq!(font_env::family_name(b"not a font"), "");
}

/// The bundled database is built from the catalogue and reads no face: a
/// face is decoded when something first draws with it. An eager database
/// would decode all of them, and on the web fetch every file, for one
/// line of Helvetica.
#[test]
fn the_bundled_database_reads_a_face_only_when_something_draws_with_it() {
    use crate::host::font_embed::decodes_by_this_thread;
    let _lane = EngineState::new();
    let before = decodes_by_this_thread();
    let db = font_env::current().db();
    assert_eq!(db.faces().count(), 13);
    assert_eq!(decodes_by_this_thread(), before, "building the database decoded a face");
    let drawn = ink();
    assert!(drawn > 500, "the bundled sans drew {drawn} pixels");
    let decoded = decodes_by_this_thread() - before;
    assert!(decoded <= 1, "a line of one font decoded {decoded} faces");
}

/// `face` with the `name` records of the ids `ids`, of the platform `platform`
/// or of every one, read as records of no known kind.
pub(super) fn without_names(face: &[u8], ids: &[u16], platform: Option<u16>) -> Vec<u8> {
    let mut out = face.to_vec();
    let word = |out: &[u8], at: usize| u16::from_be_bytes([out[at], out[at + 1]]);
    let record = (0..usize::from(word(&out, 4)))
        .map(|i| 12 + 16 * i)
        .find(|&record| &out[record..record + 4] == b"name")
        .expect("a name table");
    let table = u32::from_be_bytes(out[record + 8..record + 12].try_into().unwrap()) as usize;
    for i in 0..usize::from(word(&out, table + 2)) {
        let entry = table + 6 + 12 * i;
        if ids.contains(&word(&out, entry + 6)) && platform.is_none_or(|p| p == word(&out, entry)) {
            out[entry + 6..entry + 8].copy_from_slice(&999u16.to_be_bytes());
        }
    }
    out
}

/// A face is named by its PostScript name, the Windows record before the
/// Macintosh one, else by its full name, else by family and subfamily; one with
/// none of them has no name.
#[test]
fn a_face_is_named_by_what_it_says_of_itself() {
    let bold = face("Courier-Bold");
    let name = |face: &[u8]| font_env::postscript_name(face, 0);
    assert_eq!(name(&bold).as_deref(), Some("LiberationMono-Bold"));
    assert_eq!(name(&without_names(&bold, &[6], Some(3))).as_deref(), Some("LiberationMono-Bold"));
    assert_eq!(name(&without_names(&bold, &[6], None)).as_deref(), Some("LiberationMonoBold"));
    assert_eq!(name(&without_names(&bold, &[6, 4], None)).as_deref(), Some("LiberationMono-Bold"));
    assert_eq!(name(&without_names(&bold, &[6, 4, 2], None)).as_deref(), Some("LiberationMono"));
    assert_eq!(name(&without_names(&bold, &[6, 4, 1, 16], None)), None);
}
