//! The faces a non-embedded standard text font is drawn with.
//!
//! The twelve Liberation faces are compiled in brotli-compressed: a TrueType
//! file takes 4.4 MB of the binary, its compressed form 1.9 MB. A face is
//! decoded when a font needs it and dropped after its glyphs are cut out.

use std::io::Read;

/// The twelve standard text fonts and the compressed Liberation face that
/// stands in for each. Helvetica, Times and Courier have the metrics of
/// Liberation Sans, Serif and Mono, so a line keeps its width.
const FACES: [(&str, &[u8]); 12] = [
    ("Helvetica", include_bytes!("../../compliance/fonts/LiberationSans-Regular.ttf.br")),
    ("Helvetica-Bold", include_bytes!("../../compliance/fonts/LiberationSans-Bold.ttf.br")),
    ("Helvetica-Oblique", include_bytes!("../../compliance/fonts/LiberationSans-Italic.ttf.br")),
    (
        "Helvetica-BoldOblique",
        include_bytes!("../../compliance/fonts/LiberationSans-BoldItalic.ttf.br"),
    ),
    ("Times-Roman", include_bytes!("../../compliance/fonts/LiberationSerif-Regular.ttf.br")),
    ("Times-Bold", include_bytes!("../../compliance/fonts/LiberationSerif-Bold.ttf.br")),
    ("Times-Italic", include_bytes!("../../compliance/fonts/LiberationSerif-Italic.ttf.br")),
    (
        "Times-BoldItalic",
        include_bytes!("../../compliance/fonts/LiberationSerif-BoldItalic.ttf.br"),
    ),
    ("Courier", include_bytes!("../../compliance/fonts/LiberationMono-Regular.ttf.br")),
    ("Courier-Bold", include_bytes!("../../compliance/fonts/LiberationMono-Bold.ttf.br")),
    ("Courier-Oblique", include_bytes!("../../compliance/fonts/LiberationMono-Italic.ttf.br")),
    (
        "Courier-BoldOblique",
        include_bytes!("../../compliance/fonts/LiberationMono-BoldItalic.ttf.br"),
    ),
];

/// The face that stands in for a standard text font, by its `/BaseFont`
/// (a subset tag, six capital letters and `+`, is ignored): the TrueType file,
/// decoded. Symbol, ZapfDingbats and every other name have no stand-in here.
pub(crate) fn standard_text_face(base_font: &str) -> Option<Vec<u8>> {
    let name = strip_subset_tag(base_font);
    let (_, stored) = FACES.iter().find(|(face, _)| *face == name)?;
    let mut face = Vec::new();
    // The bytes are ours and proved at every build by the test below; a
    // stream that does not decode is a face this build does not have.
    brotli::Decompressor::new(*stored, 4096).read_to_end(&mut face).ok()?;
    Some(face)
}

fn strip_subset_tag(name: &str) -> &str {
    match name.split_once('+') {
        Some((tag, rest)) if tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()) => rest,
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    /// The face each name stands for, by the SHA-256 of the TrueType file of
    /// the Liberation 2.1.5 release it was compressed from.
    const TWELVE: [(&str, &str); 12] = [
        ("Helvetica", "76d04c18ea243f426b7de1f3ad208e927008f961dc5945e5aad352d0dfde8ee8"),
        ("Helvetica-Bold", "788abee4c806d660e8aee46689dd8540cd4bb98da03dcc9d171ce3efd99a9173"),
        ("Helvetica-Oblique", "e5bae5c4cde31f22142753855f4f8fb86da6ff39955ed3c0a11248b0d16948b0"),
        ("Helvetica-BoldOblique", "698da70fc191cc5f33ad4d6d3fe830fe4624b898ea2e3169955928b7c491f1ee"),
        ("Times-Roman", "058ea80864aef09a23f45cbec2bb5400bc3dfbdea01c3f10538a21fcb497fb74"),
        ("Times-Bold", "d754ba427cfe0bca54ae052384baa8f842da5bd6550ad4da024ac441e7a7d5ce"),
        ("Times-Italic", "0e3dea9f8d613e006ccfa62201f33e265d19167bd0907725c3e145368b04fc2e"),
        ("Times-BoldItalic", "f17db8af71e24d2066b587546021d4f0b296be389512b658dec3c09affeb11a7"),
        ("Courier", "f2b83c763e8afd21709333370bed4774337fae82267937e2b5aea7e2fbd922c1"),
        ("Courier-Bold", "bd62a0672d0b9b6710b01df434c80ad54fa5f0835207eb7b17b7a761463067bb"),
        ("Courier-Oblique", "605c01c711b44480a7508d349dfbf3264e81fa43d69e61cfa7d10b86e764c4d1"),
        ("Courier-BoldOblique", "79451f3c09fe25116098853b7a2ca6e2436220ccc11af022979adbcf195be130"),
    ];

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn the_twelve_names_and_their_subset_forms_resolve() {
        let mut faces = Vec::new();
        for (name, _) in TWELVE {
            let face = standard_text_face(name).unwrap_or_else(|| panic!("{name}"));
            let tagged = standard_text_face(&format!("ABCDEF+{name}")).unwrap();
            assert_eq!(face, tagged, "{name}");
            ttf_parser::Face::parse(&face, 0).unwrap();
            faces.push(face);
        }
        faces.sort();
        faces.dedup();
        assert_eq!(faces.len(), 12, "each name has a face of its own");
    }

    /// Each compressed face decodes to the exact file of the Liberation
    /// release the licence notice names. No Dart battery can observe this: a
    /// face that decoded to other bytes would still embed and validate.
    #[test]
    fn every_face_decodes_to_the_liberation_file_it_was_made_from() {
        for (name, digest) in TWELVE {
            let face = standard_text_face(name).unwrap();
            assert_eq!(hex(&Sha256::digest(&face)), digest, "{name}");
        }
    }

    #[test]
    fn symbol_zapf_and_other_names_do_not() {
        for name in [
            "Symbol",
            "ZapfDingbats",
            "Arial",
            "Helvetica-Light",
            "ABCDE+Helvetica",
            "abcdef+Helvetica",
            "ABCDEFG+Helvetica",
            "",
        ] {
            assert!(standard_text_face(name).is_none(), "{name:?}");
        }
    }

    /// The twelve faces take under 2.1 MB of the binary, 2.4 MB less than the
    /// TrueType files they stand for. The binary of every engine that embeds
    /// them (a web user downloads it) carries what is compiled in here.
    /// No Dart battery can observe this: the embedded fonts are the same
    /// bytes either way, and only the engine's own table knows what it holds.
    #[test]
    fn the_compiled_in_faces_stay_under_two_megabytes_and_a_tenth() {
        let compiled: usize = FACES.iter().map(|(_, stored)| stored.len()).sum();
        assert!(compiled < 2_100_000, "the faces take {compiled} bytes of the binary");
    }
}
