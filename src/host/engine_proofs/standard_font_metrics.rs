//! What the standard 14 fonts measure, where a file names one without embedding
//! it: the vertical extents, the overhangs and the advances above ASCII, held
//! against Adobe's AFM files and against the bundled faces that stand in.
//!
//! No Dart battery can see these numbers: it sees only where a box falls.

#[cfg(feature = "rendering")]
use crate::fonts::font_dict::standard_encoding_lookup;
use crate::fonts::ink::{standard_overhang_of as overhang, standard_vertical};
#[cfg(feature = "rendering")]
use crate::fonts::ink::{standard_fonts, InkExtent};
#[cfg(feature = "rendering")]
use crate::fonts::{std14_width, Std14Face};
#[cfg(feature = "rendering")]
use ttf_parser::Face;

/// Adobe's Core 14 AFM files, by face: `Ascender`, `Descender` (none in the
/// two symbol fonts), and the second and fourth numbers of `FontBBox`.
const AFM: [(&str, Option<(f32, f32)>, (f32, f32)); 14] = [
    ("Courier", Some((629.0, -157.0)), (-250.0, 805.0)),
    ("Courier-Bold", Some((629.0, -157.0)), (-250.0, 801.0)),
    ("Courier-Oblique", Some((629.0, -157.0)), (-250.0, 805.0)),
    ("Courier-BoldOblique", Some((629.0, -157.0)), (-250.0, 801.0)),
    ("Helvetica", Some((718.0, -207.0)), (-225.0, 931.0)),
    ("Helvetica-Bold", Some((718.0, -207.0)), (-228.0, 962.0)),
    ("Helvetica-Oblique", Some((718.0, -207.0)), (-225.0, 931.0)),
    ("Helvetica-BoldOblique", Some((718.0, -207.0)), (-228.0, 962.0)),
    ("Times-Roman", Some((683.0, -217.0)), (-218.0, 898.0)),
    ("Times-Bold", Some((683.0, -217.0)), (-218.0, 935.0)),
    ("Times-Italic", Some((683.0, -217.0)), (-217.0, 883.0)),
    ("Times-BoldItalic", Some((683.0, -217.0)), (-218.0, 921.0)),
    ("Symbol", None, (-293.0, 1010.0)),
    ("ZapfDingbats", None, (-143.0, 820.0)),
];

/// No Dart call reads a standard font's metrics.
#[test]
fn the_standard_fonts_have_the_vertical_metrics_of_their_afm_files() {
    for (name, stated, (bottom, top)) in AFM {
        let font = standard_vertical(name).unwrap();
        let (ascent, descent) = stated.unwrap_or((top, bottom));
        assert_eq!((font.ascent, font.descent), (ascent / 1000.0, descent / 1000.0), "{name}");
        assert!(font.all().bottom <= bottom / 1000.0 && font.all().top >= top / 1000.0, "{name}");
        assert!(font.ascii().join(font.all()) == font.all(), "{name}: ASCII reaches out of the box");
    }
}

#[cfg(feature = "rendering")]
/// The bundled face that stands in for each font inks inside its extents,
/// over every character the PDF encodings name.
#[test]
fn the_bundled_faces_ink_inside_the_standard_extents() {
    let mut outside = Vec::new();
    for font in standard_fonts().iter().filter(|font| font.name() != "Symbol") {
        let program = crate::host::font_embed::standard_text_face(font.name()).unwrap();
        let face = Face::parse(&program, 0).unwrap();
        let em = f32::from(face.units_per_em());
        let mut chars = std::collections::BTreeSet::new();
        for encoding in ["WinAnsiEncoding", "MacRomanEncoding", "StandardEncoding"] {
            for code in 0..=255 {
                chars.extend(standard_encoding_lookup(encoding, code).iter().flat_map(|s| s.chars()));
            }
        }
        if font.name() == "ZapfDingbats" {
            chars = ('\u{2701}'..='\u{27BE}').collect();
        }
        for c in chars {
            let Some(ink) = face.glyph_index(c).and_then(|glyph| face.glyph_bounding_box(glyph)) else {
                continue;
            };
            let ink = InkExtent { bottom: f32::from(ink.y_min) / em, top: f32::from(ink.y_max) / em };
            let box_of = if c.is_ascii_graphic() { font.ascii() } else { font.all() };
            if box_of.join(ink) != box_of {
                outside.push((font.name(), c, ink));
            }
        }
    }
    assert!(outside.is_empty(), "{outside:?}");
}

/// Glyphs of each kind from the AFM files, by face: the first and third
/// numbers of `B`. The table holds at least that, and not much more.
#[test]
fn the_standard_overhangs_are_those_of_the_afm_files() {
    for (name, c, (left, right)) in [
        ("Times-Italic", 'f', (-147.0, 424.0)),
        ("Times-Italic", 'j', (-124.0, 276.0)),
        ("Times-Italic", 'n', (0.0, 0.0)),
        ("Times-Roman", 'f', (0.0, 383.0)),
        ("Times-BoldItalic", 'f', (-169.0, 446.0)),
        ("Helvetica-Oblique", 'f', (0.0, 416.0)),
        ("Helvetica-BoldOblique", 'f', (0.0, 469.0)),
        ("Helvetica", 'n', (0.0, 0.0)),
        ("Helvetica", '\u{2044}', (-166.0, 333.0)),
        ("Courier-Oblique", 'f', (0.0, 662.0)),
        ("Symbol", '\u{2044}', (-180.0, 340.0)),
        ("ZapfDingbats", '\u{2701}', (0.0, 0.0)),
    ] {
        let (got_left, got_right) = overhang(name, c);
        let (got_left, got_right) = (got_left * 1000.0, got_right * 1000.0);
        assert!(got_left <= left + 0.01 && got_left > left - 40.0, "{name} {c}: left {got_left}");
        assert!(got_right >= right - 0.01 && got_right < right + 40.0, "{name} {c}: right {got_right}");
    }
}

#[cfg(feature = "rendering")]
/// Along the line too, the bundled face inks inside the table or inside its
/// advance, to a unit of rounding.
#[test]
fn the_bundled_faces_ink_inside_the_standard_overhangs() {
    let mut outside = Vec::new();
    for font in standard_fonts().iter().filter(|font| !matches!(font.name(), "Symbol" | "ZapfDingbats")) {
        let program = crate::host::font_embed::standard_text_face(font.name()).unwrap();
        let face = Face::parse(&program, 0).unwrap();
        let em = f32::from(face.units_per_em());
        for c in ('!'..='\u{17F}').chain('\u{2010}'..='\u{2044}') {
            let Some(glyph) = face.glyph_index(c) else { continue };
            let Some(ink) = face.glyph_bounding_box(glyph) else { continue };
            // The characters no standard font has take no glyph of it.
            if std14_width(Std14Face::Helvetica, c).is_none() && !c.is_ascii() {
                continue;
            }
            let advance = f32::from(face.glyph_hor_advance(glyph).unwrap()) / em;
            let (left, right) = overhang(font.name(), c);
            let inked = (f32::from(ink.x_min) / em, f32::from(ink.x_max) / em);
            if inked.0 < left - 0.002 || inked.1 > right.max(advance) + 0.002 {
                outside.push((font.name(), c, inked, (left, right), advance));
            }
        }
    }
    assert!(outside.is_empty(), "{outside:?}");
}

/// Every glyph of Symbol that passes its advance, by its code: the first and
/// third numbers of `B`.
#[test]
fn the_codes_of_symbol_find_their_overhang() {
    #[rustfmt::skip]
    let afm: [(u8, i16, i16); 23] = [
        (67, -9, 704), (69, 0, 617), (71, 0, 609), (72, 0, 729), (82, 0, 563),
        (85, -8, 694), (90, 0, 636), (95, -2, 502), (96, 0, 1090), (103, 0, 484),
        (107, 0, 558), (110, -9, 475), (121, 0, 701), (161, -2, 610), (164, -180, 340),
        (178, 0, 413), (190, -60, 1050), (230, 0, 436), (232, 0, 436), (242, 0, 291),
        (246, 0, 466), (247, 0, 466), (248, 0, 466),
    ];
    let lost: Vec<_> = afm
        .iter()
        .filter(|(code, left, right)| {
            let want = (f32::from(*left) / 1000.0, f32::from(*right) / 1000.0);
            overhang("Symbol", char::from(*code)) != want
        })
        .collect();
    assert!(lost.is_empty(), "{lost:?}");
}

#[cfg(feature = "rendering")]
/// The bundled faces have the advances of the fonts they stand in for, so
/// they prove the letters of the table, to a unit of rounding.
#[test]
fn the_bundled_faces_advance_as_the_table_says() {
    for (name, table) in [
        ("Helvetica", Std14Face::Helvetica),
        ("Helvetica-Bold", Std14Face::HelveticaBold),
        ("Times-Roman", Std14Face::TimesRoman),
        ("Times-Bold", Std14Face::TimesBold),
        ("Times-Italic", Std14Face::TimesItalic),
        ("Times-BoldItalic", Std14Face::TimesBoldItalic),
    ] {
        let program = crate::host::font_embed::standard_text_face(name).unwrap();
        let face = ttf_parser::Face::parse(&program, 0).unwrap();
        let em = f32::from(face.units_per_em());
        for c in ('\u{00C0}'..='\u{00FF}').filter(|c| c.is_alphabetic()) {
            let advance = face.glyph_index(c).and_then(|glyph| face.glyph_hor_advance(glyph)).unwrap();
            let got = f32::from(advance) * 1000.0 / em;
            let want = std14_width(table, c).unwrap();
            assert!((got - want).abs() <= 1.0, "{name} {c}: {got}, not {want}");
        }
    }
}
