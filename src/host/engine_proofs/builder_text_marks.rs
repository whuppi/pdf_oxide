//! Text a builder draws is composed first, a character that draws nothing needs
//! no glyph, and plain text asks no face for anything.

use crate::error::Error;
use crate::host::builder_fonts::{check_text, text_width, Router};
#[cfg(feature = "rendering")]
use crate::host::font_embed::decodes_by_this_thread;
use crate::writer::ContentStreamOp;

fn shown(text: &str) -> Vec<String> {
    Router::new()
        .route(vec![ContentStreamOp::ShowText(text.to_string())], &mut |_, run| {
            Ok(("F9".to_string(), vec![1; run.chars().count()]))
        })
        .unwrap()
        .into_iter()
        .filter_map(|op| match op {
            ContentStreamOp::ShowText(text) => Some(text),
            ContentStreamOp::ShowEmbeddedText { glyph_ids, .. } => Some(format!("<{}>", glyph_ids.len())),
            _ => None,
        })
        .collect()
}

#[cfg(feature = "rendering")]
/// Measuring plain text decodes no bundled face: on the web that would be a
/// fetch for a page of English.
#[test]
fn measuring_plain_text_decodes_no_face() {
    assert_eq!(decodes_by_this_thread(), 0, "nothing is decoded at start");
    assert!(text_width("hello", "Helvetica", 12.0) > 0.0);
    assert_eq!(decodes_by_this_thread(), 0);
}

#[cfg(feature = "rendering")]
/// A variation selector, a joiner, a zero-width space and a byte-order mark
/// draw nothing, so no font has to hold them, and they leave the text.
#[test]
fn a_character_that_draws_nothing_needs_no_glyph() {
    for text in ["\u{3b1}\u{fe0f}", "a\u{200b}b", "\u{feff}x", "\u{3b1}\u{200e}"] {
        check_text(text, "Helvetica", "text").unwrap();
    }
    assert_eq!(shown("a\u{200b}b"), ["ab"]);
    assert_eq!(shown("\u{3b1}\u{fe0f}"), ["<1>"]);
}

/// Text in decomposed form, as macOS gives it, is the composed text.
#[test]
fn decomposed_text_is_drawn_composed() {
    assert_eq!(shown("cafe\u{301}"), ["caf\u{e9}"]);
}

/// Composing puts a letter and its mark together and changes no character:
/// compatibility ideographs, which NFC would replace, stay as they are written.
#[test]
fn composing_keeps_compatibility_ideographs() {
    for text in ["\u{fa0e}", "\u{fa10}", "\u{fa19}", "\u{212b}"] {
        let missing = match check_text(text, "Helvetica", "text") {
            Err(Error::FontMissing { sample_text, .. }) => sample_text,
            other => panic!("{other:?}"),
        };
        assert_eq!(missing, text);
    }
    assert_eq!(shown("cafe\u{301}"), ["caf\u{e9}"]);
}

/// A joiner between emoji makes one picture of them, which needs shaping.
#[test]
fn an_emoji_sequence_needs_shaping() {
    let refused = check_text("\u{1f468}\u{200d}\u{1f469}", "Helvetica", "text");
    assert!(matches!(&refused, Err(Error::Unsupported(why)) if why.contains("shaping")), "{refused:?}");
}
