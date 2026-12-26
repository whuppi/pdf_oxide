//! The faces a non-embedded standard text font is drawn with, and the
//! catalogue that names them.
//!
//! The faces are stored brotli-compressed: the twelve Liberation TrueType files
//! take 4.4 MB, their compressed forms 1.9 MB; the ZapfDingbats face takes
//! 38 KB, 23 KB compressed. The catalogue says, without
//! loading a face, which face stands for a name (family, weight, style), the
//! file it is kept in and the SHA-256 of that file.
//!
//! Where the stored files live depends on the target. A native engine has them
//! compiled in. The web engine has none in its wasm: they are files beside the
//! worker (`fonts/<file>`), fetched by a synchronous import the first time a
//! face is needed, and checked against the catalogue's hash before they are
//! used, so a wrong or short file is never decoded. A face is decoded when a
//! font needs it and dropped after its glyphs are cut out; the face database
//! of an env decodes a face once for the process, on its first use.

use crate::erased_sort::SortErased as _;
use std::borrow::Cow;
use std::io::Read;
use std::sync::{Arc, OnceLock};

/// Which family a face belongs to: the class a name falls into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FaceClass {
    /// Liberation Sans, the metrics of Helvetica and Arial.
    Sans,
    /// Liberation Serif, the metrics of Times.
    Serif,
    /// Liberation Mono, the metrics of Courier.
    Mono,
    /// PdfManipulator Dingbats, for ZapfDingbats alone; no other name falls into it.
    Dingbats,
}

/// One shipped face, as the catalogue knows it before it is loaded.
#[derive(Debug)]
pub(crate) struct FaceInfo {
    /// The standard font it stands for: its `/BaseFont`.
    pub name: &'static str,
    /// The file it is kept in, brotli-compressed, beside the worker on web.
    pub file: &'static str,
    /// The family name the face gives itself.
    pub family: &'static str,
    /// The class of the font names it answers.
    pub class: FaceClass,
    /// Whether it is the bold weight.
    pub bold: bool,
    /// Whether it is the italic style.
    pub italic: bool,
    /// The SHA-256 of the stored file, in lower-case hex. Read where the file is
    /// fetched, on web, and by the catalogue test.
    #[cfg(any(test, all(target_arch = "wasm32", target_os = "unknown")))]
    pub sha256: &'static str,
    /// The size of the stored file in bytes, read where the hash is.
    #[cfg(any(test, all(target_arch = "wasm32", target_os = "unknown")))]
    pub stored_bytes: usize,
}

const fn face(
    name: &'static str,
    file: &'static str,
    family: &'static str,
    class: FaceClass,
    (bold, italic): (bool, bool),
    _stored_bytes: usize,
    _sha256: &'static str,
) -> FaceInfo {
    FaceInfo {
        name,
        file,
        family,
        class,
        bold,
        italic,
        #[cfg(any(test, all(target_arch = "wasm32", target_os = "unknown")))]
        sha256: _sha256,
        #[cfg(any(test, all(target_arch = "wasm32", target_os = "unknown")))]
        stored_bytes: _stored_bytes,
    }
}

/// The standard fonts with a bundled face, twelve text fonts and ZapfDingbats.
/// The Liberation face that stands in for each text font: Helvetica, Times and Courier have the metrics of Liberation Sans,
/// Serif and Mono, so a line keeps its width. ZapfDingbats has its own face,
/// built to its advances. The test below proves every row against its file.
pub(crate) const CATALOGUE: [FaceInfo; 13] = [
    face("Helvetica", "LiberationSans-Regular.face", "Liberation Sans", FaceClass::Sans, (false, false), 169061, "085d296741389387c1c384832082d2496f13ff693dc6e0dfd56508bd9f07dc37"),
    face("Helvetica-Bold", "LiberationSans-Bold.face", "Liberation Sans", FaceClass::Sans, (true, false), 170316, "8d97bd03eb3bdca6c17ac608f29bd3c2fcdb02fd0f040241b815f910d8203cfb"),
    face("Helvetica-Oblique", "LiberationSans-Italic.face", "Liberation Sans", FaceClass::Sans, (false, true), 176566, "9b228f0a1567282ec76daad35e5740541d1c2eae056f9669a5136eade1ef517c"),
    face("Helvetica-BoldOblique", "LiberationSans-BoldItalic.face", "Liberation Sans", FaceClass::Sans, (true, true), 174207, "c020065b0b1c336dd977b82f4bcd8fb8e003a0d86186d2dec6db8d8f48b9362d"),
    face("Times-Roman", "LiberationSerif-Regular.face", "Liberation Serif", FaceClass::Serif, (false, false), 173370, "10176ab87a37bd407757170b42e7aff40bd383f2ed18e6db18132888beca1616"),
    face("Times-Bold", "LiberationSerif-Bold.face", "Liberation Serif", FaceClass::Serif, (true, false), 166862, "a65c99fe3b7e2b1fd91981f372e695200132a5015221707cf207120988e5ba20"),
    face("Times-Italic", "LiberationSerif-Italic.face", "Liberation Serif", FaceClass::Serif, (false, true), 175187, "bf9c68c97c3c5ad4bbbf6ed28873182dde8fdd95e0900550e5eb366f94788481"),
    face("Times-BoldItalic", "LiberationSerif-BoldItalic.face", "Liberation Serif", FaceClass::Serif, (true, true), 175277, "f530f5b17b5cfde833c8356715be9345d1f728eb1087a2411069153be7cd4fd4"),
    face("Courier", "LiberationMono-Regular.face", "Liberation Mono", FaceClass::Mono, (false, false), 147255, "49770ba3234d7e7f5c4efc8e5eb791a9b904cf56b9f1f931216794f5673d6218"),
    face("Courier-Bold", "LiberationMono-Bold.face", "Liberation Mono", FaceClass::Mono, (true, false), 144696, "c396ad2f46a248f3010acc94ae1d5cc99a5a263f52eab3e4e05e54a84c2d1c5f"),
    face("Courier-Oblique", "LiberationMono-Italic.face", "Liberation Mono", FaceClass::Mono, (false, true), 137044, "303f9584c503e795fce6611fdae0d052710f927840cd8d0adf52a348d8d9dcb5"),
    face("Courier-BoldOblique", "LiberationMono-BoldItalic.face", "Liberation Mono", FaceClass::Mono, (true, true), 139423, "3d8b370b3cd2bcbd09b2ae4231ebec9f9973ee3321be392b5e02b767da3bd02b"),
    face("ZapfDingbats", "PdfManipulatorDingbats-Regular.face", "PdfManipulator Dingbats", FaceClass::Dingbats, (false, false), 22762, "241fe901322b782baf56924ebad38049ee428f0130faf9c0be06f267574bd410"),
];

/// The stored files of an engine outside the browser, in catalogue order. The
/// browser engine (`wasm32-unknown-unknown`) has its files beside the worker.
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
const STORED: [&[u8]; 13] = [
    include_bytes!("../../compliance/fonts/LiberationSans-Regular.face"),
    include_bytes!("../../compliance/fonts/LiberationSans-Bold.face"),
    include_bytes!("../../compliance/fonts/LiberationSans-Italic.face"),
    include_bytes!("../../compliance/fonts/LiberationSans-BoldItalic.face"),
    include_bytes!("../../compliance/fonts/LiberationSerif-Regular.face"),
    include_bytes!("../../compliance/fonts/LiberationSerif-Bold.face"),
    include_bytes!("../../compliance/fonts/LiberationSerif-Italic.face"),
    include_bytes!("../../compliance/fonts/LiberationSerif-BoldItalic.face"),
    include_bytes!("../../compliance/fonts/LiberationMono-Regular.face"),
    include_bytes!("../../compliance/fonts/LiberationMono-Bold.face"),
    include_bytes!("../../compliance/fonts/LiberationMono-Italic.face"),
    include_bytes!("../../compliance/fonts/LiberationMono-BoldItalic.face"),
    include_bytes!("../../compliance/fonts/PdfManipulatorDingbats-Regular.face"),
];

/// The catalogue index of the standard text font `base_font` (a subset tag,
/// six capital letters and `+`, is ignored). Symbol and every other name have
/// none.
pub(crate) fn index_of(base_font: &str) -> Option<usize> {
    let name = strip_subset_tag(base_font);
    CATALOGUE.iter().position(|face| face.name == name)
}

/// The stored (compressed) file of the face at `index`. On web it is fetched
/// from beside the worker and refused unless it is the catalogue's file.
fn stored(index: usize) -> Result<Cow<'static, [u8]>, &'static str> {
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    return Ok(Cow::Borrowed(STORED[index]));
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    {
        use sha2::{Digest, Sha256};
        let info = &CATALOGUE[index];
        let bytes = crate::host::wasm::js_faces::fetch(info.file).ok_or("it could not be fetched")?;
        let hex: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
        if bytes.len() != info.stored_bytes || hex != info.sha256 {
            return Err("it is not the file the engine was built with");
        }
        Ok(Cow::Owned(bytes))
    }
}

/// The TrueType file of the face at `index`, decoded. A face that cannot be
/// loaded ends the operation with an I/O error that names its file, never
/// with a font reported as missing.
fn decode(index: usize) -> Option<Vec<u8>> {
    // A job whose source already failed asks the host for nothing more: each
    // text run would otherwise ask for the same missing face again.
    if crate::host::bridge_api::source_failure().is_some() {
        return None;
    }
    let loaded = stored(index).and_then(|stored| {
        let mut face = Vec::new();
        brotli::Decompressor::new(&*stored, 4096)
            .read_to_end(&mut face)
            .map(|_| face)
            .map_err(|_| "it does not decode")
    });
    match loaded {
        Ok(face) => Some(face),
        Err(why) => {
            let file = CATALOGUE[index].file;
            crate::host::bridge_api::fail_source(&format!("the font file fonts/{file} cannot be used: {why}"));
            None
        },
    }
}

/// The bundled face of a standard font, by its `/BaseFont`
/// (a subset tag, six capital letters and `+`, is ignored): the TrueType file,
/// decoded. Symbol and every other name have no stand-in here.
#[cfg(any(feature = "test-support", test))]
pub(crate) fn standard_text_face(base_font: &str) -> Option<Vec<u8>> {
    decode(index_of(base_font)?)
}

/// The face at `index`, decoded once for the process and shared by every env
/// that holds it. Built outside the count of the lane that asked first, since
/// it serves every lane. `None` when it cannot be loaded; a later call tries
/// again.
pub(crate) fn shared(index: usize) -> Option<Arc<Vec<u8>>> {
    static DECODED: [OnceLock<Arc<Vec<u8>>>; CATALOGUE.len()] =
        [const { OnceLock::new() }; CATALOGUE.len()];
    if let Some(face) = DECODED[index].get() {
        return Some(face.clone());
    }
    #[cfg(test)]
    DECODES.with(|n| n.set(n.get() + 1));
    let face = crate::host::heap::process_owned(|| decode(index).map(Arc::new))?;
    Some(DECODED[index].get_or_init(|| face).clone())
}

#[cfg(test)]
thread_local! {
    static DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many faces this thread has decoded for [`shared`], as proof that a
/// face is read when something draws with it and not before.
#[cfg(test)]
pub(crate) fn decodes_by_this_thread() -> usize {
    DECODES.with(std::cell::Cell::get)
}

/// The class of a font name: monospaced, serif or sans.
pub(crate) fn class_of(name: &str) -> FaceClass {
    // "Monotype" is a foundry's name, not a typewriter face.
    let lower = strip_subset_tag(name).to_lowercase().replace("monotype", "");
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    if has(&["courier", "mono", "consolas", "typewriter", "menlo", "fixed", "lucida console"]) {
        FaceClass::Mono
    } else if has(&[
        "times", "roman", "serif", "georgia", "garamond", "palatino", "palladio", "bookman",
        "century", "minion", "cambria", "didot", "cmr", "cmbx", "cmti", "nimbusrom",
    ]) && !has(&["sans"])
    {
        FaceClass::Serif
    } else {
        FaceClass::Sans
    }
}

/// Whether a font name asks for the bold weight, and for the slanted style.
pub(crate) fn style_of(name: &str) -> (bool, bool) {
    let lower = strip_subset_tag(name).to_lowercase();
    let bold = lower.contains("bold") || lower.contains("black") || lower.contains("heavy");
    let italic = lower.contains("italic") || lower.contains("oblique");
    (bold, italic)
}

fn strip_subset_tag(name: &str) -> &str {
    match name.split_once('+') {
        Some((tag, rest)) if tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()) => rest,
        _ => name,
    }
}

/// The face each name stands for, by the SHA-256 of the TrueType file it was
/// compressed from: of the Liberation 2.1.5 release, and the one the fork's
/// `tools/dingbats_face.py` builds.
#[cfg(test)]
pub(crate) const BUNDLED: [(&str, &str); 13] = [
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
    ("ZapfDingbats", "928927f23dede5e0d79650b6c0db4112c0325526be56d47b6de4f8171396a540"),
];

#[cfg(test)]
mod tests {
    #[allow(unused_imports)] use crate::erased_sort::SortErased as _;
    use super::*;
    use sha2::{Digest, Sha256};

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn the_bundled_names_and_their_subset_forms_resolve() {
        let mut faces = Vec::new();
        for (name, _) in BUNDLED {
            let face = standard_text_face(name).unwrap_or_else(|| panic!("{name}"));
            let tagged = standard_text_face(&format!("ABCDEF+{name}")).unwrap();
            assert_eq!(face, tagged, "{name}");
            ttf_parser::Face::parse(&face, 0).unwrap();
            faces.push(face);
        }
        faces.sort_erased();
        faces.dedup();
        assert_eq!(faces.len(), 13, "each name has a face of its own");
    }

    /// Each compressed face decodes to the exact file the licence notice names. No Dart battery can observe this: a
    /// face that decoded to other bytes would still embed and validate.
    #[test]
    fn every_face_decodes_to_the_liberation_file_it_was_made_from() {
        for (name, digest) in BUNDLED {
            let face = standard_text_face(name).unwrap();
            assert_eq!(hex(&Sha256::digest(&face)), digest, "{name}");
        }
    }

    /// Every row of the catalogue is true of the file it names and of the
    /// face inside it: the hash and size of the stored file, the name, family,
    /// weight and style the face gives itself. The web engine trusts the
    /// catalogue to pick and to verify a file it has never seen.
    #[test]
    fn every_catalogue_row_is_true_of_its_file() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/compliance/fonts");
        assert_eq!(CATALOGUE.len(), BUNDLED.len());
        for (info, (name, _)) in CATALOGUE.iter().zip(BUNDLED) {
            assert_eq!(info.name, name);
            let stored = std::fs::read(dir.join(info.file)).unwrap_or_else(|e| panic!("{}: {e}", info.file));
            assert_eq!(stored.len(), info.stored_bytes, "{}: size", info.file);
            assert_eq!(hex(&Sha256::digest(&stored)), info.sha256, "{}: sha256", info.file);

            let face = standard_text_face(info.name).unwrap();
            let parsed = ttf_parser::Face::parse(&face, 0).unwrap();
            let family = parsed
                .names()
                .into_iter()
                .find(|n| n.name_id == ttf_parser::name_id::FAMILY && n.is_unicode())
                .and_then(|n| n.to_string())
                .unwrap();
            assert_eq!(family, info.family, "{}: family", info.file);
            assert_eq!(parsed.is_bold(), info.bold, "{}: bold", info.file);
            assert_eq!(parsed.is_italic(), info.italic, "{}: italic", info.file);
            assert_eq!(parsed.is_monospaced(), info.class == FaceClass::Mono, "{}: monospaced", info.file);
            let class = if info.family.ends_with("Sans") {
                FaceClass::Sans
            } else if info.family.ends_with("Serif") {
                FaceClass::Serif
            } else if info.family.ends_with("Dingbats") {
                FaceClass::Dingbats
            } else {
                FaceClass::Mono
            };
            assert_eq!(class, info.class, "{}: class", info.file);
        }
    }

    /// The directory holds the stored files and nothing else the web
    /// build would have to ship or forget.
    #[test]
    fn the_catalogue_names_every_stored_file() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/compliance/fonts");
        let mut on_disk: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.ends_with(".face"))
            .collect();
        on_disk.sort_erased();
        let mut listed: Vec<String> = CATALOGUE.iter().map(|f| f.file.to_string()).collect();
        listed.sort_erased();
        assert_eq!(on_disk, listed);
    }

    #[test]
    fn symbol_and_other_names_do_not() {
        for name in [
            "Symbol",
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

    /// The faces take under 2.1 MB of the binary, 2.4 MB less than the TrueType
    /// files they stand for. The binary of a native engine carries
    /// what is compiled in here; a web engine carries none of it.
    /// No Dart battery can observe this: the embedded fonts are the same
    /// bytes either way, and only the engine's own table knows what it holds.
    #[test]
    fn the_compiled_in_faces_stay_under_two_megabytes_and_a_tenth() {
        let compiled: usize = STORED.iter().map(|stored| stored.len()).sum();
        assert!(compiled < 2_100_000, "the faces take {compiled} bytes of the binary");
    }

    /// A face is decoded once for the process, however many envs ask.
    #[test]
    fn a_shared_face_is_decoded_once() {
        let a = shared(0).unwrap();
        let b = shared(0).unwrap();
        assert!(Arc::ptr_eq(&a, &b));
    }
}
