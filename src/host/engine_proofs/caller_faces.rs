//! A face of the caller's is parsed once for its env and never copied,
//! however large it is and however many glyphs it draws.
//!
//! No Dart battery can observe this: the pixels are the same either way, and
//! the parses and the copies are the engine's own counts.

#![cfg(feature = "rendering")]

use std::sync::Arc;

use super::own_process::alone;
use crate::host::engine_state::EngineState;
use crate::host::font_embed::{index_of, shared};
use crate::host::font_env::{self, FontEnv, StandardFaces};
use crate::host::heap;
use crate::rendering::TextRasterizer;

const MIB: usize = 1024 * 1024;

/// `face` with a table of `bytes` zeros added under a tag no reader looks for.
fn padded(face: &[u8], bytes: usize) -> Vec<u8> {
    let tables = u16::from_be_bytes([face[4], face[5]]) as usize;
    let directory = 12 + 16 * tables;
    let mut out = face[..4].to_vec();
    out.extend_from_slice(&(tables as u16 + 1).to_be_bytes());
    out.extend_from_slice(&face[6..12]);
    for record in face[12..directory].chunks_exact(16) {
        out.extend_from_slice(&record[..8]);
        let offset = u32::from_be_bytes(record[8..12].try_into().expect("four bytes"));
        out.extend_from_slice(&(offset + 16).to_be_bytes());
        out.extend_from_slice(&record[12..]);
    }
    let pad_at = (face.len() + 16).next_multiple_of(4);
    out.extend_from_slice(b"zzPd");
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(pad_at as u32).to_be_bytes());
    out.extend_from_slice(&(bytes as u32).to_be_bytes());
    out.extend_from_slice(&face[directory..]);
    out.resize(pad_at + bytes, 0);
    out
}

/// A fallback of 12 MiB draws a thousand glyphs the standard sans lacks: the
/// face is parsed once beside the sans, and no copy of it is made.
#[test]
fn a_large_fallback_is_parsed_once_and_never_copied() {
    alone(module_path!(), "a_large_fallback_is_parsed_once_and_never_copied", || {
        let _lane = EngineState::new();
        let dingbats = shared(index_of("ZapfDingbats").expect("catalogued")).expect("a face");
        let face: Arc<[u8]> = Arc::from(padded(&dingbats, 12 * MIB));
        font_env::install(FontEnv::new(StandardFaces::Bundled, Vec::new(), vec![face]));
        let rasterizer = TextRasterizer::new();

        let before = heap::process_live();
        heap::process_reset_peak();
        let inked = rasterizer
            .draw_text_runs("Helvetica", "\u{2701}\u{2702}", 500)
            .expect("drawn");
        let grown = heap::process_peak() - before;

        assert!(inked, "the fallback drew nothing, so the test proves nothing");
        // The sans and the fallback, once each; a copy of the face would show
        // in what drawing held.
        let parses = TextRasterizer::parses_by_this_thread();
        assert!(parses == 2 && grown < 4 * MIB, "{parses} parses, {grown} bytes held by drawing");
    });
}
