//! The faces of the fonts a PDF names without embedding them, and the
//! retrofit of such a simple font for PDF/A.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! A PDF that names Helvetica, Times or Courier without embedding a program
//! relies on the reader to have it. The renderer draws it with a Liberation
//! face of the same metrics (`faces`) unless `PdfConfig.fonts` names a face
//! for it. PDF/A forbids the reliance, so the converter gives such a font a program of its
//! own: the glyphs its encoding names, cut from the same faces, written as a
//! simple TrueType font (`retrofit`) whose codes are mapped by a Macintosh
//! Roman cmap (`sfnt`). A font whose contents draw a code its encoding names
//! no character for is refused: `usage` reads the codes the contents draw.

// Without rendering the faces themselves are used by nothing, so their bytes
// are not linked; only the rules that read a font's name are.
#[cfg_attr(not(feature = "rendering"), allow(dead_code, unused_imports))]
mod faces;
#[cfg(feature = "pdfa")]
mod retrofit;
/// A program with its glyphs scaled to the widths a font was laid out with.
#[cfg(feature = "pdfa")]
mod scaled;
#[cfg(feature = "pdfa")]
mod sfnt;
#[cfg(all(test, feature = "pdfa"))]
pub(crate) use sfnt::{mac_cmap, with_cmap};
#[cfg(feature = "pdfa")]
mod usage;

#[cfg(any(feature = "test-support", test))]
pub(crate) use faces::standard_text_face;
pub(crate) use faces::{class_of, style_of, FaceClass};
#[cfg(feature = "rendering")]
pub(crate) use faces::{index_of, shared, CATALOGUE};
#[cfg(test)]
pub(crate) use faces::{decodes_by_this_thread, BUNDLED};
#[cfg(feature = "pdfa")]
pub(crate) use retrofit::{codes_from, retrofit, Codes, Retrofit};
#[cfg(feature = "pdfa")]
pub(crate) use usage::drawn_codes;
