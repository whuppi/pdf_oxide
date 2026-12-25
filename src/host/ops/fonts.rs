// The fonts of an instance: `PdfConfig.fonts` reaches each lane as one job that
// replaces the lane's font env. Core — always built; the fonts themselves arrive
// at runtime.

use crate::host::binary_codec::{Request, ResponseWriter};
use crate::host::bridge_api::BoxedReader;
use crate::host::font_env::{FontEnv, FontSet, StandardFaces};
use crate::host::ops::op_unit;
use crate::host::ops::support::read_all_from_reader;
use std::sync::Arc;

op_unit!(
    CONFIGURE_FONTS,
    "configureFonts",
    pdf_op_configure_fonts_anchor,
    |ctx| {
        let source = ctx.take_source(0);
        handle_configure_fonts(ctx.req, ctx.source_bytes, source)
    }
);

/// The role a font plays in the env: a face of a standard class, of a family
/// the caller named, or a fallback.
const STANDARD_SANS: i32 = 0;
const STANDARD_SERIF: i32 = 1;
const STANDARD_MONO: i32 = 2;
const FAMILY: i32 = 3;
const FALLBACK: i32 = 4;

fn handle_configure_fonts(
    req: &Request<'_>,
    source_bytes: Option<&[u8]>,
    source_reader: Option<BoxedReader>,
) -> Vec<u8> {
    let all: Vec<u8> = if let Some(bytes) = source_bytes {
        bytes.to_vec()
    } else if let Some(mut reader) = source_reader {
        match read_all_from_reader(&mut reader) {
            Ok(buf) => buf,
            Err(e) => return ResponseWriter::error(&format!("reading the fonts: {e}")),
        }
    } else {
        Vec::new()
    };
    match configure_fonts(req, &all) {
        Ok(env) => {
            crate::host::font_env::install(env);
            ResponseWriter::ok().finish()
        },
        Err(Refused::Request(why)) => ResponseWriter::error(&why),
        Err(Refused::Unreadable(why)) => ResponseWriter::error_of(&crate::Error::Io(std::io::Error::other(why))),
    }
}

/// Why a `configureFonts` request installs nothing.
enum Refused {
    /// The request itself does not hold together.
    Request(String),
    /// A font's bytes cannot be read as a font.
    Unreadable(String),
}

impl From<&str> for Refused {
    fn from(why: &str) -> Self {
        Self::Request(why.into())
    }
}

impl From<String> for Refused {
    fn from(why: String) -> Self {
        Self::Request(why)
    }
}

/// What the caller calls the font in `role` and style `slot`.
fn face_name(role: i32, slot: i32, owner: i32, names: &[&str], fallbacks: usize) -> String {
    let style = ["regular", "bold", "italic", "bold italic"].get(slot as usize).copied().unwrap_or("unknown");
    match role {
        STANDARD_SANS => format!("the {style} face of the standard sans fonts"),
        STANDARD_SERIF => format!("the {style} face of the standard serif fonts"),
        STANDARD_MONO => format!("the {style} face of the standard mono fonts"),
        FAMILY => {
            let family = usize::try_from(owner).ok().and_then(|o| names.get(o)).copied().unwrap_or_default();
            format!("the {style} face of the family \"{family}\"")
        },
        _ => format!("fallback {}", fallbacks + 1),
    }
}

/// The env a `configureFonts` request names. `fonts` holds every font of the
/// request one after the other; the parallel lists say where each one ends,
/// what it is and which style slot it fills.
fn configure_fonts(req: &Request<'_>, fonts: &[u8]) -> Result<FontEnv, Refused> {
    let standard = req.get_str("standard").unwrap_or("bundled");
    let lengths = req.get_int_list("lengths").unwrap_or(&[]);
    let roles = req.get_int_list("roles").unwrap_or(&[]);
    let slots = req.get_int_list("slots").unwrap_or(&[]);
    let owners = req.get_int_list("owners").unwrap_or(&[]);
    let names = req.get_string_list("names").unwrap_or_default();
    if roles.len() != lengths.len() || slots.len() != lengths.len() || owners.len() != lengths.len() {
        return Err("the font lists of the request differ in length".into());
    }
    let (mut sans, mut serif, mut mono) = (FontSet::default(), FontSet::default(), FontSet::default());
    let mut families: Vec<(String, FontSet)> = names.iter().map(|n| (n.to_string(), FontSet::default())).collect();
    let mut fallbacks: Vec<Arc<[u8]>> = Vec::new();
    let mut at = 0usize;
    for i in 0..lengths.len() {
        let len = lengths[i].max(0) as usize;
        let end = at.checked_add(len).filter(|e| *e <= fonts.len()).ok_or("a font runs past the bytes sent")?;
        let face: Arc<[u8]> = Arc::from(&fonts[at..end]);
        at = end;
        if ttf_parser::Face::parse(&face, 0).is_err() {
            return Err(Refused::Unreadable(format!(
                "{} is not a font file",
                face_name(roles[i], slots[i], owners[i], &names, fallbacks.len()),
            )));
        }
        let nameless = (0..ttf_parser::fonts_in_collection(&face).unwrap_or(1)).any(|index| {
            ttf_parser::Face::parse(&face, index).is_ok() && crate::host::font_env::postscript_name(&face, index).is_none()
        });
        if nameless {
            return Err(Refused::Unreadable(format!(
                "{} has no name: its name table gives no PostScript name, full name or family name that can be read",
                face_name(roles[i], slots[i], owners[i], &names, fallbacks.len()),
            )));
        }
        let slot_of = |set: &mut FontSet, slot: i32| -> Result<(), String> {
            let into = match slot {
                0 => &mut set.regular,
                1 => &mut set.bold,
                2 => &mut set.italic,
                3 => &mut set.bold_italic,
                other => return Err(format!("unknown font style slot {other}")),
            };
            *into = Some(face.clone());
            Ok(())
        };
        match roles[i] {
            STANDARD_SANS => slot_of(&mut sans, slots[i])?,
            STANDARD_SERIF => slot_of(&mut serif, slots[i])?,
            STANDARD_MONO => slot_of(&mut mono, slots[i])?,
            FAMILY => {
                let owner = usize::try_from(owners[i]).ok().filter(|o| *o < families.len());
                let owner = owner.ok_or("a font names a family the request does not")?;
                slot_of(&mut families[owner].1, slots[i])?;
            },
            FALLBACK => fallbacks.push(face),
            other => return Err(format!("unknown font role {other}").into()),
        }
    }
    let standard = match standard {
        "bundled" => StandardFaces::Bundled,
        "none" => StandardFaces::None,
        "custom" => StandardFaces::Custom { sans, serif, mono },
        other => return Err(format!("unknown standard faces '{other}' (expected bundled, none or custom)").into()),
    };
    Ok(FontEnv::new(standard, families, fallbacks))
}
