//! Builder text the standard fonts cannot encode is drawn with the executor's
//! fallbacks: the call that writes it refuses what no fallback covers, a
//! paragraph wraps by the width of each character in the face that draws it,
//! the built document names the embedded face by its own PostScript name, and
//! the router holds one copy of a fallback.
//!
//! No Dart battery can observe the widths of a wrapped line or the heap the
//! router holds: the extracted text is the same either way.

#![cfg(all(feature = "rendering", feature = "cjk-form-fonts"))]

use crate::document::PdfDocument;
use crate::error::Error;
use crate::fonts::form_fallback::{font_bytes, Fallback};
use crate::host::builder_fonts::{check_text, wrap_paragraph, Router};
use crate::host::dispatch::{apply_page_op, builder_save, PageOp};
use crate::host::engine_state::EngineState;
use crate::host::font_env::{self, FontEnv, StandardFaces};
use crate::host::heap;
use crate::writer::{CellAlign, ContentStreamOp, DocumentBuilder, PageSize, TextAlign};
use std::sync::Arc;

/// An env whose one fallback is the bundled CJK face.
fn install_cjk_fallback() {
    font_env::install(FontEnv::new(
        StandardFaces::Bundled,
        Vec::new(),
        vec![Arc::from(font_bytes(Fallback::Cjk))],
    ));
}

fn page_in(font: &str, size: f32) -> DocumentBuilder {
    let mut builder = DocumentBuilder::new();
    builder.begin_page(PageSize::A4);
    apply_page_op(&mut builder, PageOp::Font(font.to_string(), size)).unwrap();
    builder
}

const JAPANESE: &str = "東京都渋谷区の住所と電話番号を書きます。";

/// A line the standard layout would write as `?`s is drawn in the fallback,
/// and the built file names the face by the writer's subset name, a generated
/// tag and the PostScript name of the face, never a name of ours.
#[test]
fn a_line_of_japanese_is_drawn_in_the_fallback_and_named_by_the_face() {
    let _lane = EngineState::new();
    install_cjk_fallback();
    let mut builder = page_in("Helvetica", 12.0);
    apply_page_op(&mut builder, PageOp::Paragraph(format!("Address: {JAPANESE}"))).unwrap();
    let bytes = builder_save(builder.compress_streams(false)).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("Pdfox"), "a name of ours is in the file");
    assert!(!text.contains("fallback:"), "the lookup key is in the file");
    let subset = text
        .match_indices("/BaseFont /")
        .map(|(at, _)| text[at + 11..].split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or(""))
        .find(|name| name.contains('+') && !name.starts_with("Helvetica"))
        .unwrap_or_else(|| panic!("no subset font in the file: {text}"));
    let (tag, face) = subset.split_once('+').unwrap();
    assert_eq!(tag.len(), 6, "{subset}");
    assert!(tag.bytes().all(|b| b.is_ascii_uppercase()), "{subset}");
    assert!(face.starts_with("DroidSans"), "the face's own PostScript name: {subset}");
    assert!(!text.contains("+Unknown"), "a font is named Unknown");
    let doc = PdfDocument::from_bytes(bytes).unwrap();
    let extracted = doc.extract_text(0).unwrap();
    assert!(extracted.contains("東京都渋谷区"), "the Japanese is text again: {extracted:?}");
    assert!(extracted.contains("Address"), "{extracted:?}");
}

/// A paragraph of Japanese has no spaces, so a standard layout would put it on
/// one line past the margin. It breaks between characters, each line within
/// the width, and the lines are the text.
#[test]
fn a_paragraph_without_spaces_wraps_by_the_width_of_each_character() {
    let _lane = EngineState::new();
    install_cjk_fallback();
    let text = JAPANESE.repeat(8);
    let lines = wrap_paragraph(&text, "Helvetica", 12.0, 300.0);
    assert!(lines.len() > 3, "{} lines", lines.len());
    for (line, width) in &lines {
        assert!(*width <= 300.0 + 12.0, "a line of {width} points is past the 300 of the box: {line}");
        assert!(!line.is_empty());
    }
    assert_eq!(lines.iter().map(|(l, _)| l.as_str()).collect::<String>(), text, "no character is lost");
    // The widths are those of the face: a character of the face is not the
    // 500 units the standard layout assumes.
    let one = lines[0].1 / lines[0].0.chars().count() as f32;
    assert!((one - 12.0).abs() < 2.0, "a Han character is about an em wide, not {one}");
}

/// Latin words wrap at their spaces as before, and a space stays between
/// words that fit one line.
#[test]
fn latin_and_japanese_words_wrap_at_spaces_and_between_characters() {
    let _lane = EngineState::new();
    install_cjk_fallback();
    let lines = wrap_paragraph("one two 東京 three", "Helvetica", 12.0, 1000.0);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].0, "one two 東京 three");
}

/// A character no fallback covers fails the call that writes it, naming the
/// font with its exact style and the characters; a face whose licence forbids
/// a subset is no fallback.
#[test]
fn a_character_no_fallback_covers_fails_the_call_with_the_font_and_the_characters() {
    let _lane = EngineState::new();
    font_env::install(FontEnv::new(StandardFaces::Bundled, Vec::new(), Vec::new()));
    let mut builder = page_in("Helvetica-BoldOblique", 12.0);
    let err = apply_page_op(&mut builder, PageOp::Text("Hi 東京".to_string())).unwrap_err();
    match err {
        Error::FontMissing { op, font_name, bold, italic, sample_text } => {
            assert_eq!(op, "text");
            assert_eq!(font_name, "Helvetica-BoldOblique");
            assert!(bold && italic, "the style is the table's: bold {bold}, italic {italic}");
            assert_eq!(sample_text, "東京");
        },
        other => panic!("{other:?}"),
    }
    let err = apply_page_op(&mut page_in("Times-Roman", 12.0), PageOp::Heading(1, "東".to_string()));
    match err.unwrap_err() {
        Error::FontMissing { op, bold, italic, .. } => {
            assert_eq!(op, "heading");
            assert!(!bold && !italic, "Times-Roman is plain");
        },
        other => panic!("{other:?}"),
    }
    // A cmap that maps a character to glyph 0 maps it to the missing-glyph box:
    // no face covers U+FFFF, so it is refused, never drawn as a box.
    assert!(matches!(check_text("\u{FFFF}", "Helvetica", "text"), Err(Error::FontMissing { .. })));
    // A restricted face is no fallback.
    let mut restricted = font_bytes(Fallback::Cjk).to_vec();
    let tables = u16::from_be_bytes([restricted[4], restricted[5]]) as usize;
    for i in 0..tables {
        let record = 12 + 16 * i;
        if &restricted[record..record + 4] == b"OS/2" {
            let offset =
                u32::from_be_bytes(restricted[record + 8..record + 12].try_into().unwrap()) as usize;
            restricted[offset + 8..offset + 10].copy_from_slice(&2u16.to_be_bytes());
        }
    }
    font_env::install(FontEnv::new(StandardFaces::Bundled, Vec::new(), vec![Arc::from(restricted)]));
    assert!(matches!(
        check_text("東京", "Helvetica", "paragraph"),
        Err(Error::FontMissing { .. })
    ));
}

/// Greek, Cyrillic and Latin Extended need no fallback of the caller's: the
/// standard sans covers them, and the built file embeds it by its own name.
#[test]
fn greek_and_cyrillic_are_drawn_with_the_standard_sans_when_no_fallback_is_set() {
    let _lane = EngineState::new();
    font_env::install(FontEnv::new(StandardFaces::Bundled, Vec::new(), Vec::new()));
    let mut builder = page_in("Helvetica", 12.0);
    apply_page_op(&mut builder, PageOp::Paragraph("Привет, κόσμε — Łódź".to_string())).unwrap();
    let bytes = builder_save(builder.compress_streams(false)).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    let names: Vec<&str> = text
        .match_indices("/BaseFont /")
        .map(|(at, _)| text[at + 11..].split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or(""))
        .collect();
    assert!(names.iter().any(|n| n.contains("+LiberationSans")), "the standard sans is embedded as a subset: {names:?}");
    assert!(!names.iter().any(|n| n.contains("Unknown")), "a font is named Unknown: {names:?}");
    let doc = PdfDocument::from_bytes(bytes).unwrap();
    let extracted = doc.extract_text(0).unwrap();
    for word in ["Привет", "κόσμε", "Łódź"] {
        assert!(extracted.contains(word), "{word} in {extracted:?}");
    }
    // An env with no standard faces has nothing to draw it with.
    font_env::install(FontEnv::new(StandardFaces::None, Vec::new(), Vec::new()));
    assert!(matches!(check_text("Привет", "Helvetica", "text"), Err(Error::FontMissing { .. })));
}

/// A script that needs shaping is refused by name rather than drawn as a
/// glyph for each character in the wrong order and forms.
#[test]
fn a_script_that_needs_shaping_is_refused_by_name_and_nothing_is_written() {
    let _lane = EngineState::new();
    install_cjk_fallback();
    for (text, script) in [("مرحبا", "Arabic"), ("שלום", "Hebrew"), ("नमस्ते", "Devanagari"), ("สวัสดี", "Thai")] {
        let mut builder = page_in("Helvetica", 12.0);
        match apply_page_op(&mut builder, PageOp::Paragraph(text.to_string())) {
            Err(Error::Unsupported(message)) => {
                assert!(message.contains(script), "{message}");
                assert!(message.contains("paragraph"), "{message}");
            },
            other => panic!("{script}: {other:?}"),
        }
        let bytes = builder_save(builder.compress_streams(false)).unwrap();
        let doc = PdfDocument::from_bytes(bytes).unwrap();
        assert!(doc.extract_text(0).unwrap().trim().is_empty(), "{script}: a refused call wrote text");
    }
}

/// A `ShowText` the font cannot encode splits into runs: the font's own stay
/// `ShowText`, the others are shown from the face that covers them with the
/// font set before and put back after, so what follows is in the font it was.
#[test]
fn a_show_text_splits_into_runs_and_puts_the_font_back() {
    let _lane = EngineState::new();
    install_cjk_fallback();
    let router = Router::new();
    let mut registered = Vec::new();
    let ops = vec![
        ContentStreamOp::SetFont("Helvetica-Bold".to_string(), 14.0),
        ContentStreamOp::ShowText("ab東京cd".to_string()),
        ContentStreamOp::ShowText("plain".to_string()),
    ];
    let routed = router
        .route(ops, &mut |candidate, run| {
            registered.push((candidate, run.to_string()));
            Ok(("EF7".to_string(), vec![1, 2]))
        })
        .unwrap();
    assert_eq!(registered, [(0, "東京".to_string())], "one run, from the one candidate");
    let shown: Vec<String> = routed
        .iter()
        .map(|op| match op {
            ContentStreamOp::SetFont(name, size) => format!("font {name} {size}"),
            ContentStreamOp::ShowText(text) => format!("show {text}"),
            ContentStreamOp::ShowEmbeddedText { font_name, glyph_ids } => format!("embedded {font_name} {glyph_ids:?}"),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        shown,
        [
            "font Helvetica-Bold 14",
            "show ab",
            "font EF7 14",
            "embedded EF7 [1, 2]",
            "font Helvetica-Bold 14",
            "show cd",
            "show plain",
        ]
    );
}

/// A graphics state restore puts back the font the state had, so a run that
/// follows a restore returns to that font and not to the one set inside.
#[test]
fn the_font_a_restore_puts_back_is_the_one_a_routed_run_returns_to() {
    let _lane = EngineState::new();
    install_cjk_fallback();
    let router = Router::new();
    let ops = vec![
        ContentStreamOp::SetFont("Times-Roman".to_string(), 10.0),
        ContentStreamOp::SaveState,
        ContentStreamOp::SetFont("Courier".to_string(), 8.0),
        ContentStreamOp::RestoreState,
        ContentStreamOp::ShowText("x東".to_string()),
    ];
    let routed = router.route(ops, &mut |_, _| Ok(("EF1".to_string(), vec![9]))).unwrap();
    let last_font = routed
        .iter()
        .rev()
        .find_map(|op| match op {
            ContentStreamOp::SetFont(name, size) => Some((name.clone(), *size)),
            _ => None,
        })
        .unwrap();
    assert_eq!(last_font, ("Times-Roman".to_string(), 10.0));
}

/// Saving a page of Han holds about one copy of the fallback above what a
/// plain page holds: the writer's embedded copy, which the subsetter then cuts
/// down. A second whole copy of a 4 MB face would show as 8 MB.
#[test]
fn a_save_with_a_fallback_holds_about_one_copy_of_it() {
    let _lane = EngineState::new();
    install_cjk_fallback();
    let face = font_bytes(Fallback::Cjk).len();
    let build = |text: &str| {
        let mut builder = page_in("Helvetica", 12.0);
        apply_page_op(&mut builder, PageOp::Paragraph(text.to_string())).unwrap();
        builder.end_page();
        let before = heap::live();
        heap::reset_peak();
        builder_save(builder).unwrap();
        heap::peak().saturating_sub(before)
    };
    let plain = build("plain text only");
    let routed = build(&JAPANESE.repeat(4));
    eprintln!("face {face}, plain peak {plain}, with the fallback {routed}");
    assert!(
        routed.saturating_sub(plain) < face + face / 2,
        "a save with the fallback reached {} bytes over a plain one, for a face of {face}",
        routed.saturating_sub(plain)
    );
}


/// Every builder path that draws text with a font routes it the same way: with
/// a covering fallback the characters are drawn from it and extract back; with
/// none, saving fails naming the font and the character, never writing `?`.
/// A sticky note's contents and a radio group's export names are PDF strings
/// a viewer shows in its own popup or never draws, so they are not in this table.
#[test]
fn every_path_that_draws_text_uses_the_fallback_or_refuses_the_save() {
    let han = "東".to_string();
    let cases: Vec<(&str, Vec<PageOp>)> = vec![
        ("text", vec![PageOp::Text(han.clone())]),
        ("inline", vec![PageOp::Inline(han.clone())]),
        ("styled", vec![PageOp::StyledText { text: han.clone(), font: None, size: None, bold: false, italic: false, color: None, inline: false }]),
        ("textInRect", vec![PageOp::TextInRect { x: 72.0, y: 600.0, w: 200.0, h: 40.0, text: han.clone(), align: crate::writer::TextAlign::Left }]),
        ("footnote", vec![PageOp::Footnote { ref_mark: "1".into(), note_text: han.clone() }]),
        ("columns", vec![PageOp::Columns { column_count: 2, gap_pt: 10.0, text: han.clone() }]),
        ("watermark", vec![PageOp::Watermark(han.clone())]),
        ("freeText", vec![PageOp::FreeText { x: 72.0, y: 500.0, w: 200.0, h: 40.0, text: han.clone() }]),
        ("textField", vec![PageOp::TextField { name: "f".into(), x: 72.0, y: 400.0, w: 100.0, h: 20.0, default_value: Some(han.clone()), read_only: false }]),
        ("comboBox", vec![PageOp::ComboBox { name: "c".into(), x: 72.0, y: 400.0, w: 100.0, h: 20.0, options: vec![han.clone()], selected: Some(han.clone()), read_only: false }]),
        ("pushButton", vec![PageOp::PushButton { name: "b".into(), x: 72.0, y: 400.0, w: 100.0, h: 20.0, caption: han.clone(), read_only: false }]),
        ("streamingTable", vec![PageOp::StreamingTableBlock { config_columns: vec![(han.clone(), None, crate::writer::CellAlign::Left)], repeat_header: false, has_header: true, rows: vec![vec![(han.clone(), 1)]], mode: "fixed".into(), sample_rows: 1, min_col_width_pt: 20.0, max_col_width_pt: 200.0, max_rowspan: 1 }]),
    ];
    let mut failures: Vec<String> = Vec::new();
    for (name, ops) in cases {
        for covered in [true, false] {
            let _lane = EngineState::new();
            let fallbacks = if covered { vec![Arc::from(font_bytes(Fallback::Cjk))] } else { Vec::new() };
            font_env::install(FontEnv::new(StandardFaces::Bundled, Vec::new(), fallbacks));
            let mut builder = DocumentBuilder::new();
            builder.begin_page(PageSize::A4);
            // A call that writes the text refuses it at once; a path the writer lays
            // out later refuses at the save. Either way names the font and the character.
            let mut refused = None;
            for op in ops.iter().cloned() {
                if let Err(e) = apply_page_op(&mut builder, op) {
                    refused = Some(Err(e));
                    break;
                }
            }
            let saved = match refused {
                Some(refusal) => refusal,
                None => {
                    let mut builder = builder.compress_streams(false);
                    builder.end_page();
                    builder_save(builder)
                },
            };
            if let Err(failure) = check_save(name, covered, saved) {
                failures.push(format!("{name} ({}): {failure}", if covered { "covered" } else { "uncovered" }));
            }
        }
    }
    assert!(failures.is_empty(), "paths that do not follow the rule:\n{}", failures.join("\n"));
}

/// The header and footer of a page template are text too; they are laid out by
/// the writer, with no op of the host to call.
#[test]
fn a_header_and_a_footer_use_the_fallback_or_refuse_the_save() {
    use crate::writer::{Artifact, PageTemplate};
    for covered in [true, false] {
        let _lane = EngineState::new();
        let fallbacks = if covered { vec![Arc::from(font_bytes(Fallback::Cjk))] } else { Vec::new() };
        font_env::install(FontEnv::new(StandardFaces::Bundled, Vec::new(), fallbacks));
        let template = PageTemplate::new()
            .header(Artifact::center("東"))
            .footer(Artifact::center("東"));
        let mut builder = DocumentBuilder::new().compress_streams(false).template(template);
        builder.begin_page(PageSize::A4);
        apply_page_op(&mut builder, PageOp::Text("x".to_string())).unwrap();
        builder.end_page();
        check_save("header and footer", covered, builder_save(builder)).unwrap();
    }
}

/// A covered path saves with the face embedded by its own name, the character
/// extracts back where the page has an extractable text layer, and no `?` is
/// written for it; an uncovered one fails with the font and the character.
fn check_save(name: &str, covered: bool, saved: crate::error::Result<Vec<u8>>) -> Result<(), String> {
    if !covered {
        return match saved {
            Err(Error::FontMissing { font_name, sample_text, .. }) => {
                if font_name.is_empty() || !sample_text.contains('東') {
                    return Err(format!("the error names {font_name:?} and {sample_text:?}"));
                }
                Ok(())
            },
            other => Err(format!("with no covering fallback the save gave {:?}", other.map(|b| b.len()))),
        };
    }
    let bytes = saved.map_err(|e| e.to_string())?;
    if !contains(&bytes, b"+DroidSans") {
        return Err("the face is not embedded".to_string());
    }
    if contains(&bytes, "東".as_bytes()) {
        return Err("raw UTF-8 written into a string".to_string());
    }
    if contains(&bytes, b"(?) Tj") {
        return Err("a `?` was written".to_string());
    }
    // Annotations, widgets and watermarks draw from an appearance stream, which
    // the page text layer does not hold.
    if !["watermark", "freeText", "textField", "comboBox", "pushButton"].contains(&name) {
        let doc = PdfDocument::from_bytes(bytes).unwrap();
        if !doc.extract_text(0).unwrap().contains('東') {
            return Err("does not extract back".to_string());
        }
    }
    Ok(())
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}


/// A field a user can edit names a whole face in its `DA` and in the form's
/// resources, so a character typed later has a glyph; its appearance draws the
/// current value from a subset. A read-only field needs the subset only.
#[test]
fn an_editable_field_embeds_the_whole_face_and_a_read_only_one_a_subset() {
    let size_with = |read_only: bool| -> usize {
        let _lane = EngineState::new();
        install_cjk_fallback();
        let mut builder = DocumentBuilder::new();
        builder.begin_page(PageSize::A4);
        apply_page_op(
            &mut builder,
            PageOp::TextField { name: "f".into(), x: 72.0, y: 400.0, w: 100.0, h: 20.0, default_value: Some("東".into()), read_only: false },
        )
        .unwrap();
        if read_only {
            builder.page_mut(0).read_only();
        }
        builder.end_page();
        builder_save(builder).unwrap().len()
    };
    let face = font_bytes(Fallback::Cjk).len();
    let editable = size_with(false);
    let read_only = size_with(true);
    eprintln!("face {face}, editable field file {editable}, read-only field file {read_only}");
    assert!(editable > face / 2, "an editable field's file is {editable} bytes, for a face of {face}");
    assert!(read_only < face / 20, "a read-only field's file is {read_only} bytes: it embedded more than a subset");
}

/// A field's default value is the value it opens with: the file holds it as the
/// field's value as well as its reset value, or a viewer shows an empty field.
#[test]
fn a_text_field_opens_with_its_default_value() {
    let _lane = EngineState::new();
    install_cjk_fallback();
    let mut builder = DocumentBuilder::new();
    builder.begin_page(PageSize::A4);
    apply_page_op(
        &mut builder,
        PageOp::TextField { name: "f".into(), x: 72.0, y: 400.0, w: 100.0, h: 20.0, default_value: Some("Hello".into()), read_only: false },
    )
    .unwrap();
    builder.end_page();
    let bytes = builder_save(builder.compress_streams(false)).unwrap();
    assert!(contains(&bytes, b"/DV (Hello)"), "the reset value is missing");
    assert!(contains(&bytes, b"/V (Hello)"), "the field has no value of its own");
}
