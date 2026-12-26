//! What a build leaves out, said in the package's words: the app picks the
//! engine's capabilities under `keep:`, and never a cargo feature.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).

/// The refusal of `what`, which the capability `keep` brings.
#[allow(dead_code)] // a build with every capability leaves nothing out
pub(crate) fn left_out(what: &str, keep: &str) -> String {
    format!("this build of the engine leaves out {what}; add `{keep}` under `keep:` in the app's pubspec.yaml")
}
