//! Content-stream text-redaction engine (#231, T4 + the text path of
//! T11 — guarantees G1 "no recoverable text" and G2 "no width/shift
//! side channel").
//!
//! [`super::text_prune`] holds the *pure segmentation* logic over an
//! abstract [`super::text_prune::Glyph`]. This module is the piece that
//! reconstructs those glyphs from a real operator stream: it walks the
//! operators with the shared [`GraphicsStateStack`], whose text state and
//! advances are the extractor's own, computes each
//! glyph's page-space box via the ISO 32000-1:2008 §9.4.4 text-rendering
//! matrix, prunes the run, and re-emits survivors with a fresh **absolute**
//! `Tm` and no inter-glyph offsets (kills the Bland-2023 side channel).
//!
//! Coordinate-space correctness is the worst failure mode for redaction
//! (feature plan §9 risk 1: a mis-composed matrix silently *under*-redacts
//! a glyph that visually sits in the region). Mitigations encoded here:
//! the §9.4.4 matrix `T_fs·T_h / T_fs / T_rise → T_m → CTM` is built
//! exactly per spec; the glyph box uses a conservative ascent/descent
//! envelope; any font whose encoding this module cannot resolve to
//! single-byte codes is treated as **one opaque mark spanning its whole
//! advance** — over-redaction, never under. Pure: a [`FontMetrics`]
//! trait abstracts width/encoding so the security-critical logic is
//! exhaustively unit-testable without a real document.

// ── pdf_manipulator patch: the codes each font showed or lost ──
use super::font_scrub::FontCodes;
// ── end pdf_manipulator patch ──
use super::region::RegionSet;
use super::text_prune::{prune_run, Glyph, TextPruneResult};
// ── pdf_manipulator patch: the codes each font showed or lost ──
use std::collections::BTreeMap;
// ── end pdf_manipulator patch ──
use crate::content::graphics_state::{GraphicsState, GraphicsStateStack, Matrix};
use crate::content::operators::{Operator, TextElement};
use crate::fonts::ink::GlyphInk;
use crate::geometry::Rect;

/// Glyph metrics + encoding for the fonts referenced by a content stream.
///
/// Implemented by the engine over the real `FontInfo` (T11/T12); a stub
/// implementation drives the unit tests. All widths are in **glyph-space
/// units**, the PDF `/Widths` convention (ISO 32000-1 §9.2.4).
pub trait FontMetrics {
    /// Advance width of `code` in the font, or `None` when the file states
    /// none: what a show draws after such a glyph cannot be placed.
    fn width(&self, font: &str, code: u32) -> Option<f32>;

    /// What a width is multiplied by to reach text space: a thousandth, but in
    /// a Type 3 font, whose `/FontMatrix` says it.
    fn glyph_to_text(&self, _font: &str) -> f32 {
        0.001
    }

    /// The box `code` may ink, in ems from its origin, when it advances
    /// `advance` ems. `None` when nothing bounds it. A superset is safe, a box
    /// too small under-redacts. It may not depend on what else a show shows.
    fn glyph_box(&self, _font: &str, _code: u32, advance: f32) -> Option<Rect> {
        Some(GlyphInk::EM.placed(advance))
    }

    /// Split a show string into `(code, source_bytes)` pairs in order.
    ///
    /// Simple fonts map one byte to one code; the default does exactly
    /// that. Composite (Type0/CID) fonts override this; a font whose
    /// encoding is unknown should return a **single** pair spanning the
    /// whole string so the caller treats it as one opaque mark
    /// (conservative — never under-redact).
    fn decode(&self, _font: &str, s: &[u8]) -> Vec<(u32, Vec<u8>)> {
        s.iter().map(|&b| (b as u32, vec![b])).collect()
    }

    /// `true` if `code` is the single-byte space (only then does `Tw`
    /// apply, ISO 32000-1 §9.3.3). Default: ASCII space.
    fn is_word_space(&self, _font: &str, code: u32) -> bool {
        code == 32
    }

    /// The width and the ink of each code of `codes` in `font`, given to `each`
    /// in order: what [`Self::width`] and [`Self::glyph_box`] say, and `None`
    /// for the ink where only the latter knows the box.
    fn measure(
        &self,
        font: &str,
        codes: &[(u32, Vec<u8>)],
        each: &mut dyn FnMut(Option<f32>, Option<GlyphInk>),
    ) {
        for (code, _) in codes {
            each(self.width(font, *code), None);
        }
    }

    /// Whether per-glyph boxes for `font` can be reconstructed reliably
    /// (single-byte simple fonts). Composite/Type0/CID or unknown fonts
    /// return `false`: the engine then **refuses** the redaction rather
    /// than risk a silent under-redaction from a mis-decoded multi-byte
    /// string (feature plan §9 risk 6 — fail closed, never under-redact).
    /// Default `true` (the stub/simple case).
    fn is_simple(&self, _font: &str) -> bool {
        true
    }

    /// Whether the engine can prune individual glyphs for `font` reliably
    /// enough to redact it. A superset of [`Self::is_simple`]: a real
    /// implementation may also support a multi-byte encoding whose
    /// code→glyph→box mapping it can reconstruct deterministically (e.g.
    /// Identity-H, whose 2-byte codes equal their CIDs, ISO 32000-1
    /// §9.7.5.2). Anything this returns `false` for is **refused** (fail
    /// closed). Default delegates to `is_simple` so existing single-byte
    /// behaviour is unchanged.
    fn can_prune(&self, font: &str) -> bool {
        self.is_simple(font)
    }

    /// Whether one show string is well-formed for `font` under the
    /// encoding the engine claims to support. For a fixed-width multi-byte
    /// encoding (Identity-H: 2 bytes per code) a string whose length is not
    /// a whole number of codes is malformed; pruning it could misalign code
    /// boundaries and silently under-redact, so the engine **refuses**.
    /// Default `true` (single-byte fonts have no alignment constraint).
    fn redaction_safe_show(&self, _font: &str, _bytes: &[u8]) -> bool {
        true
    }
}

/// One font's removed glyph codes, for `font_scrub` (G2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemovedGlyphs {
    /// `(font_resource_name_hash, code)` pairs removed, first-seen order.
    pub codes: Vec<(u32, u32)>,
}

/// Result of redacting a content stream's text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TextEngineResult {
    /// The rewritten operator sequence (text in regions removed).
    pub operators: Vec<Operator>,
    /// Total glyphs physically removed.
    pub glyphs_removed: usize,
    /// Show-string payload bytes physically removed (sum over redacted
    /// glyphs of their encoded source-byte length) — the meaningful
    /// "data removed" metric (re-serialization float-formatting makes a
    /// raw stream-length diff useless).
    pub bytes_removed: u64,
    /// Distinct `(font_hash, code)` removed, for font scrubbing.
    pub removed_codes: Vec<(u32, u32)>,
    // ── pdf_manipulator patch: the codes each font showed or lost ──
    /// By font resource name, the codes the stream removed and the codes it
    /// still shows.
    pub fonts: BTreeMap<String, FontCodes>,
    // ── end pdf_manipulator patch ──
    /// Set when a text show used a font whose per-glyph boxes cannot be
    /// reconstructed reliably (composite/Type0/unknown) *and* regions
    /// exist. The caller must treat this as a hard refusal — emitting the
    /// original stream would risk a silent under-redaction
    /// (feature plan §9 risk 6, fail closed).
    pub unsupported_font: bool,
}

/// Stable non-cryptographic hash of a font resource name → the `u32`
/// "resource id" the pruner records (font names are short; FNV-1a is
/// ample and deterministic across runs/platforms).
fn font_id(name: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in name.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// The most ems a glyph of no stated width is taken to advance. Readers give
/// such a glyph anything from nothing to the width in the font program.
const UNSTATED_EMS: f32 = 2.0;

/// Build the ISO 32000-1 §9.4.4 text-rendering matrix
/// `[[Tfs·Th,0],[0,Tfs],[0,Trise]] × Tm × CTM` (row-vector convention,
/// matching `Matrix::multiply`).
fn text_rendering_matrix(tfs: f32, th: f32, trise: f32, tm: &Matrix, ctm: &Matrix) -> Matrix {
    let params = Matrix {
        a: tfs * th,
        b: 0.0,
        c: 0.0,
        d: tfs,
        e: 0.0,
        f: trise,
    };
    params.multiply(tm).multiply(ctm)
}

// ── pdf_manipulator patch: the per-operator text decisions, shared by the redaction pass ──
/// The parameters of the text state a content stream drawn from another one
/// starts with. The font is not among them: its name means something in the
/// outer stream's resources alone, so a stream that shows text before it
/// selects a font refuses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextParameters {
    char_space: f32,
    word_space: f32,
    horizontal_scaling: f32,
    leading: f32,
    text_rise: f32,
}

impl TextParameters {
    /// Those of `state`.
    pub fn of(state: &GraphicsState) -> Self {
        Self {
            char_space: state.char_space,
            word_space: state.word_space,
            horizontal_scaling: state.horizontal_scaling,
            leading: state.leading,
            text_rise: state.text_rise,
        }
    }

    /// The parameters as a key: equal keys place the glyphs of a stream alike.
    pub fn bits(&self) -> [u32; 5] {
        [self.char_space, self.word_space, self.horizontal_scaling, self.leading, self.text_rise]
            .map(f32::to_bits)
    }
}

/// The text decisions of one content stream, one operator at a time, so a
/// caller can stream operators through them without holding the stream. The
/// text state is the graphics state's own, saved by `q` and restored by `Q`.
pub struct TextPass<'a> {
    regions: &'a RegionSet,
    min_padding: f32,
    fonts: &'a dyn FontMetrics,
    stack: GraphicsStateStack,
    /// How far before the text matrix, along the baseline in text space, the
    /// pen may be: what the glyphs of unstated width shown since the last
    /// operator that sets the position were taken to advance.
    slack: f32,
    /// `slack` as each open `q` saved it.
    saved_slack: Vec<f32>,
    /// The written stream has the text matrix and text line matrix of the
    /// source at this point. A show the pass rewrites ends that, and a show or
    /// a line move after it is written so that it does not read them.
    synced: bool,
    result: TextEngineResult,
}

impl<'a> TextPass<'a> {
    /// A pass over one content stream, starting from the default text and
    /// graphics state.
    pub fn new(regions: &'a RegionSet, min_padding: f32, fonts: &'a dyn FontMetrics) -> Self {
        Self {
            regions,
            min_padding,
            fonts,
            stack: GraphicsStateStack::new(),
            slack: 0.0,
            saved_slack: Vec::new(),
            synced: true,
            result: TextEngineResult::default(),
        }
    }

    /// Starts the pass at `ctm` instead of the identity: a form's content is
    /// read under the matrix that places the form on the page.
    pub fn with_ctm(mut self, ctm: Matrix) -> Self {
        self.stack.current_mut().ctm = ctm;
        self
    }

    /// Starts the pass with the text state a form is drawn under.
    pub fn with_text(mut self, text: &TextParameters) -> Self {
        let state = self.stack.current_mut();
        state.char_space = text.char_space;
        state.word_space = text.word_space;
        state.horizontal_scaling = text.horizontal_scaling;
        state.leading = text.leading;
        state.text_rise = text.text_rise;
        self
    }

    /// The totals so far. `operators` stays empty: the rewritten operators
    /// go to the `out` of [`Self::apply`].
    pub fn result(&self) -> &TextEngineResult {
        &self.result
    }

    /// The composed CTM at the position the pass has read to, the frame the
    /// text engine tracks for its glyph boxes; an image `Do` at the same
    /// position is classified against the same matrix.
    pub fn ctm(&self) -> Matrix {
        self.stack.current().ctm
    }

    /// The graphics state the pass is in: the stroke bound reads its line
    /// width, join and miter limit from here.
    pub fn gstate(&self) -> &GraphicsState {
        self.stack.current()
    }

    /// Sets the line style an ExtGState names; the entries it leaves out keep
    /// their value. The state is saved and restored with `q`/`Q` like the rest.
    pub fn set_line_style(&mut self, style: &crate::redaction::transform::LineStyle) {
        let gs = self.stack.current_mut();
        if let Some(width) = style.lw {
            gs.line_width = width;
        }
        if let Some(join) = style.lj {
            gs.line_join = join;
        }
        if let Some(limit) = style.ml {
            gs.miter_limit = limit;
        }
        if let Some(cap) = style.lc {
            gs.line_cap = cap;
        }
    }

    /// Sets the names of the patterns that fill and stroke; `None` leaves one
    /// as it is.
    pub fn set_tilings(&mut self, fill: Option<Option<String>>, stroke: Option<Option<String>>) {
        let state = self.stack.current_mut();
        if let Some(name) = fill {
            state.fill_pattern_name = name;
        }
        if let Some(name) = stroke {
            state.stroke_pattern_name = name;
        }
    }

    /// Selects the font `name` of the pass's metrics at `size`, as `Tf` and
    /// the `/Font` of an ExtGState do.
    pub fn select_font(&mut self, name: &str, size: f32) {
        let state = self.stack.current_mut();
        state.font_name = Some(name.to_string());
        state.font_size = size;
    }

    /// Appends the rewritten form of `op` to `out`.
    ///
    /// Non-text operators pass through unchanged; the graphics state is
    /// tracked so every glyph's box is computed in page space exactly per
    /// ISO 32000-1 §9.4.4. A show that loses a glyph is replaced by its
    /// survivors, each run at its own absolute `Tm` and with no offset that
    /// could tell what stood between them; a show that loses none keeps its
    /// bytes. `q`/`Q`/`cm` are never dropped.
    pub fn apply(&mut self, op: &Operator, out: &mut Vec<Operator>) {
        match op {
            Operator::SaveState
            | Operator::RestoreState
            | Operator::Cm { .. }
            | Operator::SetLineWidth { .. }
            | Operator::SetLineCap { .. }
            | Operator::SetLineJoin { .. }
            | Operator::SetMiterLimit { .. } => {
                super::classify::apply_ctm(&mut self.stack, op);
                match op {
                    Operator::SaveState => self.saved_slack.push(self.slack),
                    Operator::RestoreState => {
                        self.slack = self.saved_slack.pop().unwrap_or(self.slack);
                    },
                    _ => {},
                }
                if matches!(op, Operator::SaveState | Operator::RestoreState) {
                    // Inside a text object readers differ on whether `Q` gives
                    // the matrices back, so nothing written relies on it.
                    self.synced = false;
                }
                out.push(op.clone());
            },
            Operator::Tf { font, size } => {
                self.select_font(font, *size);
                out.push(op.clone());
            },
            Operator::BeginText | Operator::Tm { .. } => {
                self.stack.current_mut().apply_text(op);
                self.slack = 0.0;
                self.synced = true;
                out.push(op.clone());
            },
            Operator::Td { .. } | Operator::TD { .. } | Operator::TStar => {
                self.stack.current_mut().apply_text(op);
                self.slack = 0.0;
                if self.synced {
                    out.push(op.clone());
                    return;
                }
                if matches!(op, Operator::TD { .. }) {
                    out.push(Operator::TL { leading: self.stack.current().leading });
                }
                self.anchor(out);
                self.synced = true;
            },
            Operator::Tj { text } => self.show(op, &[Shown::Text(text)], out),
            Operator::Quote { text } => {
                self.stack.current_mut().next_line();
                self.slack = 0.0;
                self.show(op, &[Shown::Text(text)], out);
            },
            Operator::DoubleQuote { word_space, char_space, text } => {
                let state = self.stack.current_mut();
                state.word_space = *word_space;
                state.char_space = *char_space;
                state.next_line();
                self.slack = 0.0;
                self.show(op, &[Shown::Text(text)], out);
            },
            Operator::TJ { array } => {
                let shown: Vec<Shown> = array
                    .iter()
                    .map(|element| match element {
                        TextElement::String(text) => Shown::Text(text),
                        TextElement::Offset(offset) => Shown::Offset(*offset),
                    })
                    .collect();
                self.show(op, &shown, out);
            },
            other => {
                self.stack.current_mut().apply_text(other);
                out.push(other.clone());
            },
        }
    }

    /// The `Tm` of the text matrix the pass is at.
    fn anchor(&self, out: &mut Vec<Operator>) {
        let Matrix { a, b, c, d, e, f } = self.stack.current().text_matrix;
        out.push(Operator::Tm { a, b, c, d, e, f });
    }

    /// Decides the show `op`, whose strings and offsets are `shown`, from the
    /// text matrix the pass is at: the start of the next line for `'` and `"`.
    fn show(&mut self, op: &Operator, shown: &[Shown], out: &mut Vec<Operator>) {
        // The name is lent out of the state while the show moves its matrix.
        let font = self.stack.current_mut().font_name.take();
        self.show_in(font.as_deref().unwrap_or_default(), op, shown, out);
        self.stack.current_mut().font_name = font;
    }

    /// [`Self::show`] in the font `font`.
    fn show_in(&mut self, font: &str, op: &Operator, shown: &[Shown], out: &mut Vec<Operator>) {
        let start = self.stack.current().text_matrix;
        let placed = self.slack == 0.0;
        if !self.regions.is_empty() && !self.fonts.can_prune(font) {
            return self.refuse(op, out);
        }
        let mut pruned = TextPruneResult::default();
        let mut length = 0usize;
        for element in shown {
            match element {
                Shown::Text(text) => {
                    length += text.len();
                    match self.prune(font, text) {
                        Some(part) => pruned.absorb(part),
                        None => return self.refuse(op, out),
                    }
                },
                Shown::Offset(offset) => {
                    let state = self.stack.current_mut();
                    let advance = state.offset_advance(*offset);
                    state.advance_text_matrix(advance);
                },
            }
        }
        account(&mut self.result, font, length, &pruned);
        if pruned.glyphs_removed == 0 {
            if !self.synced && !placed {
                return self.refuse(op, out);
            }
            self.keep(op, start, out);
            return;
        }
        // What survives after a glyph of unstated width cannot be anchored.
        if self.slack != 0.0 && !pruned.runs.is_empty() {
            return self.refuse(op, out);
        }
        if let Operator::DoubleQuote { word_space, char_space, .. } = op {
            out.push(Operator::Tw { word_space: *word_space });
            out.push(Operator::Tc { char_space: *char_space });
        }
        emit_runs(out, &pruned);
        self.synced = false;
    }

    /// Writes the show `op` that loses no glyph and starts at the text matrix
    /// `start`.
    fn keep(&mut self, op: &Operator, start: Matrix, out: &mut Vec<Operator>) {
        if self.synced {
            out.push(op.clone());
            return;
        }
        let Matrix { a, b, c, d, e, f } = start;
        let anchor = Operator::Tm { a, b, c, d, e, f };
        match op {
            // A show that moves to its own line: the `Tm` is that move.
            Operator::Quote { text } => {
                out.push(anchor);
                out.push(Operator::Tj { text: text.clone() });
                self.synced = true;
            },
            Operator::DoubleQuote { word_space, char_space, text } => {
                out.push(Operator::Tw { word_space: *word_space });
                out.push(Operator::Tc { char_space: *char_space });
                out.push(anchor);
                out.push(Operator::Tj { text: text.clone() });
                self.synced = true;
            },
            _ => {
                out.push(anchor);
                out.push(op.clone());
            },
        }
    }

    /// Fail-closed: a show whose glyphs cannot be placed. The show is written
    /// as it is and the result flagged; the caller treats `unsupported_font`
    /// as a hard refusal and discards the output, so the unredacted bytes are
    /// never persisted.
    fn refuse(&mut self, op: &Operator, out: &mut Vec<Operator>) {
        self.result.unsupported_font = true;
        out.push(op.clone());
    }

    /// Prunes one string against the regions, moving the text matrix over each
    /// of its glyphs. `None` when a glyph cannot be placed: nothing bounds its
    /// ink, or a region meets the stretch of the baseline its pen may be on.
    fn prune(&mut self, font: &str, text: &[u8]) -> Option<TextPruneResult> {
        let fonts = self.fonts;
        let deciding = !self.regions.is_empty();
        if deciding && !fonts.redaction_safe_show(font, text) {
            return None;
        }
        let id = font_id(font);
        let glyph_to_text = fonts.glyph_to_text(font);
        let decoded = fonts.decode(font, text);
        let mut glyphs: Vec<Glyph> = Vec::with_capacity(decoded.len());
        let state = self.stack.current_mut();
        let advance = state.show_advance(glyph_to_text);
        // A stroked letter reaches half the line's width past its outline.
        let reach = if matches!(state.render_mode, 1 | 2 | 5 | 6) {
            let m = &state.ctm;
            let scale = (m.a.abs() + m.c.abs()).max(m.b.abs() + m.d.abs());
            state.line_width.abs() / 2.0 * scale
        } else {
            0.0
        };
        let stroked = |ink: Rect| {
            Rect::from_points(
                ink.left() - reach,
                ink.top() - reach,
                ink.right() + reach,
                ink.bottom() + reach,
            )
        };
        let mut measured: Vec<(Option<f32>, Option<GlyphInk>)> = Vec::with_capacity(decoded.len());
        if deciding {
            fonts.measure(font, &decoded, &mut |width, ink| measured.push((width, ink)));
        } else {
            // Without a region only the codes are asked for, not their places.
            measured.resize(decoded.len(), (Some(0.0), None));
        }
        for ((code, bytes), (stated, ink)) in decoded.into_iter().zip(measured) {
            let tm = state.text_matrix;
            let width = stated.unwrap_or(UNSTATED_EMS / glyph_to_text.abs());
            let bbox = if deciding {
                let rendering = text_rendering_matrix(
                    state.font_size,
                    state.horizontal_scaling / 100.0,
                    state.text_rise,
                    &tm,
                    &state.ctm,
                );
                let ink = match ink {
                    Some(ink) => ink.placed(width * glyph_to_text),
                    None => fonts.glyph_box(font, code, width * glyph_to_text)?,
                };
                let placed = stroked(super::classify::transform_bbox(&ink, &rendering));
                if self.slack != 0.0 {
                    let rendering = text_rendering_matrix(
                        state.font_size,
                        state.horizontal_scaling / 100.0,
                        state.text_rise,
                        &Matrix::translation(-self.slack, 0.0).multiply(&tm),
                        &state.ctm,
                    );
                    let earliest = stroked(super::classify::transform_bbox(&ink, &rendering));
                    if self.regions.any_intersects(&placed.union(&earliest), self.min_padding) {
                        return None;
                    }
                }
                placed
            } else {
                Rect::from_points(0.0, 0.0, 0.0, 0.0)
            };
            glyphs.push(Glyph {
                bytes,
                bbox,
                render_matrix: [tm.a, tm.b, tm.c, tm.d, tm.e, tm.f],
                code: (id, code),
            });
            state.advance_text_matrix(advance.horizontal(width, fonts.is_word_space(font, code)));
            if stated.is_none() {
                self.slack += advance.glyph(width);
            }
        }
        Some(prune_run(&glyphs, self.regions, self.min_padding))
    }
}

/// A part of a show: a string, or a number of a `TJ` array.
enum Shown<'a> {
    Text(&'a [u8]),
    Offset(f32),
}

/// Emit the pruned survivors of one show as `BT`-context operators: each
/// run gets an absolute `Tm` then a single `Tj` of its surviving bytes
/// (no `TJ` deltas — kills the width/shift side channel, G2).
fn emit_runs(out: &mut Vec<Operator>, res: &TextPruneResult) {
    for run in &res.runs {
        let [a, b, c, d, e, f] = run.anchor;
        out.push(Operator::Tm { a, b, c, d, e, f });
        out.push(Operator::Tj {
            text: run.bytes.clone(),
        });
    }
}

/// Every operator of `ops` through [`TextPass::apply`], in order: the
/// stream-level form the tests below read.
#[cfg(test)]
fn redact_text_stream(
    ops: &[Operator],
    regions: &RegionSet,
    min_padding: f32,
    fonts: &dyn FontMetrics,
) -> TextEngineResult {
    let mut pass = TextPass::new(regions, min_padding, fonts);
    let mut out = Vec::with_capacity(ops.len());
    for op in ops {
        pass.apply(op, &mut out);
    }
    TextEngineResult {
        operators: out,
        ..pass.result
    }
}
// ── end pdf_manipulator patch ──

/// Accumulate one show's prune result. `orig_len` is the original
/// show-string payload byte count; removed bytes = `orig_len` minus the
/// surviving runs' bytes (re-serialization float bloat makes a raw
/// stream-length diff meaningless, so the byte metric is computed here).
// ── pdf_manipulator patch: the codes each font showed or lost ──
fn account(result: &mut TextEngineResult, font: &str, orig_len: usize, res: &TextPruneResult) {
    if !res.removed_codes.is_empty() || !res.surviving_codes.is_empty() {
        let codes = result.fonts.entry(font.to_string()).or_default();
        for (_, code) in &res.removed_codes {
            codes.removed.insert(*code);
        }
        for (_, code) in &res.surviving_codes {
            codes.surviving.insert(*code);
        }
    }
    // ── end pdf_manipulator patch ──
    result.glyphs_removed += res.glyphs_removed;
    let kept: usize = res.runs.iter().map(|r| r.bytes.len()).sum();
    result.bytes_removed += orig_len.saturating_sub(kept) as u64;
    for c in &res.removed_codes {
        if !result.removed_codes.contains(c) {
            result.removed_codes.push(*c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::redaction::region::{RedactionRegion, RegionSet, DEFAULT_EDGE_PADDING};

    /// Fixed-pitch stub: every code is 500/1000 em wide, simple 1-byte.
    struct Stub;
    impl FontMetrics for Stub {
        fn width(&self, _f: &str, _c: u32) -> Option<f32> {
            Some(500.0)
        }
    }

    /// Composite-font stub: reports every font as non-simple.
    struct CompositeStub;
    impl FontMetrics for CompositeStub {
        fn width(&self, _f: &str, _c: u32) -> Option<f32> {
            Some(500.0)
        }
        fn is_simple(&self, _f: &str) -> bool {
            false
        }
    }

    /// Identity-H stub: full-em (1000) glyphs, 2-byte codes (CID = code),
    /// prunable, never a word space, odd-length shows refused — mirroring
    /// `FontInfoMetrics`'s real Identity-H behaviour so the engine's
    /// multi-byte pruning is testable in isolation.
    struct IdentityHStub;
    impl FontMetrics for IdentityHStub {
        fn width(&self, _f: &str, _c: u32) -> Option<f32> {
            Some(1000.0)
        }
        fn is_simple(&self, _f: &str) -> bool {
            false
        }
        fn can_prune(&self, _f: &str) -> bool {
            true
        }
        fn decode(&self, _f: &str, s: &[u8]) -> Vec<(u32, Vec<u8>)> {
            s.as_chunks::<2>()
                .0
                .iter()
                .map(|p| (u32::from(u16::from_be_bytes([p[0], p[1]])), p.to_vec()))
                .collect()
        }
        fn is_word_space(&self, _f: &str, _c: u32) -> bool {
            false
        }
        fn redaction_safe_show(&self, _f: &str, bytes: &[u8]) -> bool {
            bytes.len().is_multiple_of(2)
        }
    }

    fn regions(x0: f32, y0: f32, x1: f32, y1: f32) -> RegionSet {
        let mut rs = RegionSet::new(0);
        rs.push(RedactionRegion::from_rect(x0, y0, x1, y1, None));
        rs
    }

    /// Build `BT /F1 10 Tf <tm> Tm (text) Tj ET`.
    fn doc(tm: [f32; 6], text: &[u8]) -> Vec<Operator> {
        vec![
            Operator::BeginText,
            Operator::Tf {
                font: "F1".into(),
                size: 10.0,
            },
            Operator::Tm {
                a: tm[0],
                b: tm[1],
                c: tm[2],
                d: tm[3],
                e: tm[4],
                f: tm[5],
            },
            Operator::Tj {
                text: text.to_vec(),
            },
            Operator::EndText,
        ]
    }

    fn tj_text(ops: &[Operator]) -> Vec<Vec<u8>> {
        ops.iter()
            .filter_map(|o| match o {
                Operator::Tj { text } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn text_fully_in_region_is_removed_no_offset() {
        // 10pt font at (100,100); "SECRET" each glyph 5pt wide → x 100..130.
        let ops = doc([1.0, 0.0, 0.0, 1.0, 100.0, 100.0], b"SECRET");
        let r = regions(90.0, 95.0, 140.0, 115.0);
        let out = redact_text_stream(&ops, &r, DEFAULT_EDGE_PADDING, &Stub);
        assert_eq!(out.glyphs_removed, 6);
        // No Tj survives, no compensating offset/TJ emitted.
        assert!(tj_text(&out.operators).is_empty());
        assert!(!out
            .operators
            .iter()
            .any(|o| matches!(o, Operator::TJ { .. })));
        // BT/ET/Tf/Tm structure preserved.
        assert!(matches!(out.operators.first(), Some(Operator::BeginText)));
        assert!(matches!(out.operators.last(), Some(Operator::EndText)));
    }

    #[test]
    fn text_fully_outside_is_untouched() {
        let ops = doc([1.0, 0.0, 0.0, 1.0, 100.0, 100.0], b"PUBLIC");
        let r = regions(0.0, 0.0, 10.0, 10.0);
        let out = redact_text_stream(&ops, &r, DEFAULT_EDGE_PADDING, &Stub);
        assert_eq!(out.glyphs_removed, 0);
        assert_eq!(tj_text(&out.operators), vec![b"PUBLIC".to_vec()]);
    }

    #[test]
    fn straddle_splits_and_reanchors_absolutely() {
        // "PUBxSECRET" at 10pt, each glyph 5pt: P[100,105] U[105,110]
        // B[110,115] x[115,120] … Region starts at x=120 (padded left
        // 119.5) so B clearly survives and x onward is removed.
        let ops = doc([1.0, 0.0, 0.0, 1.0, 100.0, 100.0], b"PUBxSECRET");
        let r = regions(120.0, 95.0, 400.0, 115.0);
        let out = redact_text_stream(&ops, &r, DEFAULT_EDGE_PADDING, &Stub);
        assert!(out.glyphs_removed >= 7, "removed={}", out.glyphs_removed);
        let surv = tj_text(&out.operators);
        assert_eq!(surv, vec![b"PUB".to_vec()]);
        // The surviving run is preceded by an absolute Tm anchored at the
        // first glyph's position (x=100), not a relative offset.
        let tm = out
            .operators
            .iter()
            .find_map(|o| match o {
                Operator::Tm { e, f, .. } => Some((*e, *f)),
                _ => None,
            })
            .unwrap();
        assert!((tm.0 - 100.0).abs() < 1e-3 && (tm.1 - 100.0).abs() < 1e-3);
    }

    #[test]
    fn identity_h_middle_cid_removed_others_survive() {
        // Identity-H: three 2-byte CIDs (1, 2, 3) → bytes 00 01 00 02 00 03.
        // Full-em glyphs at 10pt from (100,100): CID1 [100,110], CID2
        // [110,120], CID3 [120,130]. A tight region inside CID2 must remove
        // exactly that CID's two bytes and keep CID1 and CID3 intact.
        let ops = doc([1.0, 0.0, 0.0, 1.0, 100.0, 100.0], &[0, 1, 0, 2, 0, 3]);
        let r = regions(113.0, 95.0, 117.0, 115.0);
        let out = redact_text_stream(&ops, &r, DEFAULT_EDGE_PADDING, &IdentityHStub);
        assert!(!out.unsupported_font, "Identity-H must be prunable, not refused");
        assert_eq!(out.glyphs_removed, 1, "only the middle CID is in the region");
        // CID1 and CID3 survive as their original 2-byte codes, in order.
        assert_eq!(tj_text(&out.operators), vec![vec![0u8, 1], vec![0u8, 3]]);
    }

    #[test]
    fn identity_h_fully_covered_run_removed() {
        let ops = doc([1.0, 0.0, 0.0, 1.0, 100.0, 100.0], &[0, 1, 0, 2, 0, 3]);
        let r = regions(90.0, 95.0, 140.0, 115.0); // covers all three CIDs
        let out = redact_text_stream(&ops, &r, DEFAULT_EDGE_PADDING, &IdentityHStub);
        assert!(!out.unsupported_font);
        assert_eq!(out.glyphs_removed, 3);
        assert!(tj_text(&out.operators).is_empty(), "no target bytes may survive");
    }

    #[test]
    fn identity_h_odd_length_show_is_refused_fail_closed() {
        // A malformed 5-byte Identity-H show (not a whole number of 2-byte
        // codes) must be refused rather than mis-decoded — fail closed.
        let ops = doc([1.0, 0.0, 0.0, 1.0, 100.0, 100.0], &[0, 1, 0, 2, 9]);
        let r = regions(90.0, 95.0, 140.0, 115.0);
        let out = redact_text_stream(&ops, &r, DEFAULT_EDGE_PADDING, &IdentityHStub);
        assert!(out.unsupported_font, "odd-length Identity-H show must refuse");
        // The original (unredacted) show is emitted unchanged; the caller
        // discards the whole result on refusal, so nothing is persisted.
        assert_eq!(tj_text(&out.operators), vec![vec![0u8, 1, 0, 2, 9]]);
    }

    #[test]
    fn ctm_scaled_block_still_caught_no_under_redaction() {
        // Regression for §9 risk 1: text drawn under `q 10 0 0 10 0 0 cm`
        // at text (10,10) → page (100,100). A page-space region at
        // 90..200 must still remove it.
        let mut ops = vec![
            Operator::SaveState,
            Operator::Cm {
                a: 10.0,
                b: 0.0,
                c: 0.0,
                d: 10.0,
                e: 0.0,
                f: 0.0,
            },
        ];
        ops.extend(doc([1.0, 0.0, 0.0, 1.0, 10.0, 10.0], b"HIDE"));
        ops.push(Operator::RestoreState);
        let r = regions(90.0, 90.0, 300.0, 300.0);
        let out = redact_text_stream(&ops, &r, DEFAULT_EDGE_PADDING, &Stub);
        assert_eq!(out.glyphs_removed, 4);
        assert!(tj_text(&out.operators).is_empty());
        // q/Q preserved (stack balance).
        assert!(matches!(out.operators.first(), Some(Operator::SaveState)));
        assert!(matches!(out.operators.last(), Some(Operator::RestoreState)));
    }

    #[test]
    fn tj_array_with_offsets_redacted_drops_deltas() {
        // [(AB) -200 (CD)] TJ at (100,100). Region covers everything.
        let ops = vec![
            Operator::BeginText,
            Operator::Tf {
                font: "F1".into(),
                size: 10.0,
            },
            Operator::Tm {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: 1.0,
                e: 100.0,
                f: 100.0,
            },
            Operator::TJ {
                array: vec![
                    TextElement::String(b"AB".to_vec()),
                    TextElement::Offset(-200.0),
                    TextElement::String(b"CD".to_vec()),
                ],
            },
            Operator::EndText,
        ];
        let r = regions(90.0, 95.0, 300.0, 115.0);
        let out = redact_text_stream(&ops, &r, DEFAULT_EDGE_PADDING, &Stub);
        assert_eq!(out.glyphs_removed, 4);
        // No TJ survives → no residual offset array that could encode
        // removed-glyph advances (G2).
        assert!(!out
            .operators
            .iter()
            .any(|o| matches!(o, Operator::TJ { .. })));
        assert!(tj_text(&out.operators).is_empty());
    }

    #[test]
    fn untouched_tj_array_emitted_byte_identical() {
        let ops = vec![
            Operator::BeginText,
            Operator::Tf {
                font: "F1".into(),
                size: 10.0,
            },
            Operator::Tm {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: 1.0,
                e: 100.0,
                f: 100.0,
            },
            Operator::TJ {
                array: vec![
                    TextElement::String(b"AB".to_vec()),
                    TextElement::Offset(-200.0),
                    TextElement::String(b"CD".to_vec()),
                ],
            },
            Operator::EndText,
        ];
        let r = regions(0.0, 0.0, 5.0, 5.0); // far away
        let out = redact_text_stream(&ops, &r, DEFAULT_EDGE_PADDING, &Stub);
        assert_eq!(out.glyphs_removed, 0);
        // Original TJ preserved verbatim.
        let tj = out
            .operators
            .iter()
            .filter(|o| matches!(o, Operator::TJ { .. }))
            .count();
        assert_eq!(tj, 1);
    }

    #[test]
    fn composite_font_with_regions_refuses_and_keeps_original() {
        // Fail-closed (§9 risk 6): a Type0/composite font we cannot
        // reliably decode must NOT be silently passed through as redacted.
        let ops = doc([1.0, 0.0, 0.0, 1.0, 100.0, 100.0], b"SECRET");
        let r = regions(0.0, 0.0, 1000.0, 1000.0);
        let out = redact_text_stream(&ops, &r, DEFAULT_EDGE_PADDING, &CompositeStub);
        assert!(out.unsupported_font, "must flag refusal");
        assert_eq!(out.glyphs_removed, 0);
        // Original show emitted unchanged (caller discards on refusal).
        assert_eq!(tj_text(&out.operators), vec![b"SECRET".to_vec()]);
    }

    #[test]
    fn composite_font_without_regions_is_not_a_refusal() {
        // No regions ⇒ nothing to redact ⇒ no refusal even for Type0.
        let ops = doc([1.0, 0.0, 0.0, 1.0, 100.0, 100.0], b"hello");
        let out =
            redact_text_stream(&ops, &RegionSet::new(0), DEFAULT_EDGE_PADDING, &CompositeStub);
        assert!(!out.unsupported_font);
        assert_eq!(tj_text(&out.operators), vec![b"hello".to_vec()]);
    }

    #[test]
    fn empty_and_no_region_are_safe() {
        let out = redact_text_stream(&[], &RegionSet::new(0), DEFAULT_EDGE_PADDING, &Stub);
        assert_eq!(out, TextEngineResult::default());
        let ops = doc([1.0, 0.0, 0.0, 1.0, 10.0, 10.0], b"abc");
        let out = redact_text_stream(&ops, &RegionSet::new(0), DEFAULT_EDGE_PADDING, &Stub);
        assert_eq!(out.glyphs_removed, 0);
        assert_eq!(tj_text(&out.operators), vec![b"abc".to_vec()]);
    }

    #[test]
    fn text_rendering_matrix_matches_spec_9_4_4() {
        // Tfs=12 Th=1 Trise=0, Tm=translate(50,60), CTM=identity.
        // A glyph-space point (0,0) → page (50,60); (1,0) → (62,60)
        // because x scales by Tfs·Th=12.
        let trm = text_rendering_matrix(
            12.0,
            1.0,
            0.0,
            &Matrix {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: 1.0,
                e: 50.0,
                f: 60.0,
            },
            &Matrix::identity(),
        );
        let o = trm.transform_point(0.0, 0.0);
        let x1 = trm.transform_point(1.0, 0.0);
        assert!((o.x - 50.0).abs() < 1e-3 && (o.y - 60.0).abs() < 1e-3);
        assert!((x1.x - 62.0).abs() < 1e-3 && (x1.y - 60.0).abs() < 1e-3);
    }

    #[test]
    fn unbalanced_q_and_malformed_do_not_panic() {
        // Adversarial: stray Q, Tj before BT, no font set.
        let ops = vec![
            Operator::RestoreState,
            Operator::Tj {
                text: b"x".to_vec(),
            },
            Operator::RestoreState,
        ];
        let r = regions(0.0, 0.0, 1000.0, 1000.0);
        let _ = redact_text_stream(&ops, &r, DEFAULT_EDGE_PADDING, &Stub);
    }
}
