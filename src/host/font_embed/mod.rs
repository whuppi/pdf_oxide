//! The engine's font-embedding module; today it holds the retrofit of a
//! non-embedded simple font.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! A PDF that names Helvetica, Times or Courier without embedding a program
//! relies on the reader to have it. PDF/A forbids that, so the converter gives
//! such a font a program of its own: the glyphs its encoding names, cut from
//! a Liberation face of the same metrics (`faces`), written as a simple
//! TrueType font (`retrofit`) whose codes are mapped by a Macintosh Roman
//! cmap (`sfnt`). A font whose contents draw a code its encoding names no
//! character for is refused: `usage` reads the codes the contents draw.

mod faces;
mod retrofit;
mod sfnt;
mod usage;

#[allow(unused_imports)]
pub(crate) use faces::{index_of, shared, standard_text_face, FaceClass, CATALOGUE};
#[cfg(test)]
pub(crate) use faces::decodes_by_this_thread;
pub(crate) use retrofit::{codes_from, retrofit, Codes, Retrofit};
pub(crate) use usage::drawn_codes;
