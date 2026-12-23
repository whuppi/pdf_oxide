//! Which face draws a font the PDF does not embed, on a machine whose font
//! database holds nothing for it: the bundled Liberation face of the name's
//! class and style, decoded once. Pixels cannot settle this, since a text set
//! in any face ends where the PDF's widths put it, so the proof names the
//! face by its bytes.

use std::sync::Arc;

use sha2::{Digest, Sha256};

use super::own_process::alone;
use crate::content::GraphicsState;
use crate::host::font_embed::{decodes_by_this_thread, shared, TWELVE};
use crate::rendering::TextRasterizer;

/// A rasterizer whose machine has no font at all.
fn without_fonts() -> TextRasterizer {
    TextRasterizer::with_fontdb(Arc::new(fontdb::Database::new()))
}

/// The standard font whose face `rasterizer` draws `name` with.
fn face_of(rasterizer: &TextRasterizer, name: &str) -> &'static str {
    let (face, _) = rasterizer
        .face_for(name)
        .unwrap_or_else(|| panic!("{name}: no face"));
    let digest: String = Sha256::digest(&*face)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    TWELVE
        .iter()
        .find(|(_, sha256)| *sha256 == digest)
        .map(|(standard, _)| *standard)
        .unwrap_or_else(|| panic!("{name}: the face is none of the twelve"))
}

/// No Dart battery can observe which face drew a line: a text set in any face
/// ends where the PDF's widths put it, and the machine that runs a battery has
/// its own fonts.
#[test]
fn each_standard_name_draws_with_its_own_face() {
    let rasterizer = without_fonts();
    for (name, _) in TWELVE {
        assert_eq!(face_of(&rasterizer, name), name);
    }
}

/// No Dart battery can observe it, for the reason above, and it takes a
/// machine with no fonts at all, which no runner is.
#[test]
fn other_names_draw_with_the_face_of_their_class_and_style() {
    let rasterizer = without_fonts();
    for (name, standard) in [
        ("ArialMT", "Helvetica"),
        ("Arial-BoldMT", "Helvetica-Bold"),
        ("TimesNewRomanPS-ItalicMT", "Times-Italic"),
        ("CourierNewPSMT", "Courier"),
        ("CourierNewPS-BoldItalicMT", "Courier-BoldOblique"),
        ("ABCDEF+Helvetica", "Helvetica"),
        ("Frutiger-Light", "Helvetica"),
        ("DejaVuSansMono", "Courier"),
        // "Monotype" names a foundry, not a typewriter face.
        ("MonotypeCorsiva", "Helvetica"),
        ("MonotypeSorts", "Helvetica"),
    ] {
        assert_eq!(face_of(&rasterizer, name), standard, "{name}");
    }
}

/// A rasterizer whose machine holds only the faces of `family` in the
/// given weights. Each is told apart from the bundled face its name would
/// get by holding the bytes of another one.
fn with_faces(family: &str, weights: &[(fontdb::Weight, usize)]) -> TextRasterizer {
    let mut db = fontdb::Database::new();
    for &(weight, stand_in) in weights {
        db.push_face_info(fontdb::FaceInfo {
            id: fontdb::ID::dummy(),
            source: fontdb::Source::Binary(Arc::new(shared(stand_in).expect("a face").to_vec())),
            index: 0,
            families: vec![(family.to_string(), fontdb::Language::English_UnitedStates)],
            post_script_name: family.to_string(),
            style: fontdb::Style::Normal,
            weight,
            stretch: fontdb::Stretch::Normal,
            monospaced: false,
        });
    }
    TextRasterizer::with_fontdb(Arc::new(db))
}

/// No Dart battery can observe it: every name gets a face, so a run with none
/// is reached only when a face fails to load.
#[test]
fn a_run_with_no_face_paints_nothing_and_advances() {
    let mut pixmap = tiny_skia::Pixmap::new(64, 64).expect("pixmap");
    let mut gs = GraphicsState::new();
    gs.font_size = 12.0;

    let advance = without_fonts()
        .run_without_a_face(&mut pixmap, "AB C", &gs)
        .expect("advance");

    assert!(pixmap.data().iter().all(|&byte| byte == 0), "a block was painted");
    assert!((advance - 4.0 * 7.2).abs() < 0.01, "got {advance}");
}

// Each of these runs in a process of its own: the bytes of a machine font are
// cached by its id, which another database hands out again.

/// A face of the machine's that is a true stand-in is preferred over the
/// bundled one, so a machine that has Helvetica draws what it drew before.
#[test]
fn a_machine_face_wins_over_the_bundled_one() {
    alone(module_path!(), "a_machine_face_wins_over_the_bundled_one", || {
        let rasterizer = with_faces("Helvetica", &[(fontdb::Weight::NORMAL, 8)]);
        assert_eq!(face_of(&rasterizer, "Helvetica"), "Courier");
    });
}

/// A face of another class is not a stand-in, whatever the query would fall
/// back on.
#[test]
fn a_machine_face_of_another_class_is_not_taken() {
    alone(module_path!(), "a_machine_face_of_another_class_is_not_taken", || {
        let rasterizer = with_faces("Times New Roman", &[(fontdb::Weight::NORMAL, 4)]);
        assert_eq!(face_of(&rasterizer, "Helvetica-Bold"), "Helvetica-Bold");
        assert_eq!(face_of(&rasterizer, "Courier-Oblique"), "Courier-Oblique");
        assert_eq!(face_of(&rasterizer, "Helvetica"), "Helvetica");
    });
}

/// Nor is the regular face for a bold name, and the bold face of the same
/// family is taken when the machine has it.
#[test]
fn a_machine_face_of_another_weight_is_not_taken() {
    alone(module_path!(), "a_machine_face_of_another_weight_is_not_taken", || {
        let regular = with_faces("Helvetica", &[(fontdb::Weight::NORMAL, 8)]);
        assert_eq!(face_of(&regular, "Helvetica"), "Courier");
        assert_eq!(face_of(&regular, "Helvetica-Bold"), "Helvetica-Bold");
        assert_eq!(face_of(&regular, "Helvetica-Oblique"), "Helvetica-Oblique");
    });
}

/// The bold face of the family a standard name belongs to is a stand-in.
#[test]
fn a_machine_bold_face_of_the_family_is_taken() {
    alone(module_path!(), "a_machine_bold_face_of_the_family_is_taken", || {
        let rasterizer = with_faces(
            "Courier",
            &[(fontdb::Weight::NORMAL, 0), (fontdb::Weight::BOLD, 1)],
        );
        assert_eq!(face_of(&rasterizer, "Courier-Bold"), "Helvetica-Bold");
    });
}

/// A bundled face is parsed once for the process, however many text runs and
/// renderers draw with it: on web every unembedded font takes this path.
///
/// No Dart battery can observe it, and in a process of its own, since the
/// parsed faces are the process's.
#[test]
fn a_bundled_face_is_parsed_once_for_every_text_run() {
    alone(module_path!(), "a_bundled_face_is_parsed_once_for_every_text_run", || {
        assert!(without_fonts().draw_runs("Helvetica", 100).expect("drawn"), "no ink");
        assert!(without_fonts().draw_runs("Helvetica", 100).expect("drawn"), "no ink");
        assert_eq!(TextRasterizer::parses_by_this_thread(), 1);
    });
}

/// A face is decoded when a font first draws with it, once, and every
/// renderer shares that one copy.
///
/// In a process of its own: the decoded faces are the process's, so a test
/// that decoded one first would hide the decode this one counts.
#[test]
fn a_face_is_decoded_once_and_only_when_drawn_with() {
    alone(module_path!(), "a_face_is_decoded_once_and_only_when_drawn_with", || {
        let rasterizer = without_fonts();
        assert_eq!(decodes_by_this_thread(), 0, "nothing is decoded at start");
        let (first, _) = rasterizer.face_for("Helvetica").expect("a face");
        let (again, _) = without_fonts().face_for("Helvetica").expect("a face");
        assert_eq!(decodes_by_this_thread(), 1);
        assert!(Arc::ptr_eq(&first, &again), "the face is held once");
    });
}
