//! A face of the caller's is parsed once for its env and never copied,
//! however large it is and however many glyphs it draws.
//!
//! No Dart battery can observe this: the pixels are the same either way, and
//! the parses and the copies are the engine's own counts.

#![cfg(all(feature = "rendering", feature = "pdfa", feature = "test-support"))]

use std::sync::Arc;

use super::own_process::alone;
use crate::host::engine_state::EngineState;
use crate::host::font_env::{self, FontEnv, StandardFaces};
use crate::host::heap;
use crate::host::probe::padded_face;
use crate::rendering::TextRasterizer;

const MIB: usize = 1024 * 1024;

/// A fallback of 12 MiB draws a thousand glyphs the standard sans lacks: the
/// face is parsed once beside the sans, and no copy of it is made.
#[test]
fn a_large_fallback_is_parsed_once_and_never_copied() {
    alone(module_path!(), "a_large_fallback_is_parsed_once_and_never_copied", || {
        let _lane = EngineState::new();
        let face: Arc<[u8]> = Arc::from(padded_face("ZapfDingbats", 12 * MIB).expect("bundled"));
        font_env::install(FontEnv::new(StandardFaces::Bundled, Vec::new(), vec![face]));
        let rasterizer = TextRasterizer::new();

        let before = heap::process_live();
        heap::process_reset_peak();
        let inked = rasterizer
            .draw_text_runs("Helvetica", "\u{2701}\u{2702}", 500)
            .expect("drawn");
        let grown = heap::process_peak() - before;

        // The sans and the fallback, once each; a copy of the face would show
        // in what drawing held.
        let parses = TextRasterizer::parses_by_this_thread();
        assert!(inked, "the fallback drew nothing, so the test proves nothing");
        assert!(parses == 2 && grown < 4 * MIB, "{parses} parses, {grown} bytes held by drawing");
    });
}
