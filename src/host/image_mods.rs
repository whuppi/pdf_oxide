//! Image bounds edits on the belt: a stage that sits between the operators of
//! a page and the stream the save writes, and moves the images the caller
//! named.
//!
//! The stage holds the last `cm` since the last operator. A `Do` of a modified
//! image is wrapped in `q`, a `cm` that draws it where asked, and `Q`, and the
//! held `cm` follows, so nothing after the draw moves. Every other operator is
//! written as it was read. It holds one matrix and the matrix stack, never the
//! content, and every error goes to the save.

use super::ImageModification;
use crate::content::operators::Operator;
use crate::host::content::{InlineImages, Mode, Operators};
use crate::redaction::serialize::serialize_operator;
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};

pub(super) type M = [f32; 6];

pub(super) const IDENTITY: M = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `m` applied first, then `n` (row-vector convention).
pub(super) fn mul(m: M, n: M) -> M {
    [
        m[0] * n[0] + m[1] * n[2],
        m[0] * n[1] + m[1] * n[3],
        m[2] * n[0] + m[3] * n[2],
        m[2] * n[1] + m[3] * n[3],
        m[4] * n[0] + m[5] * n[2] + n[4],
        m[4] * n[1] + m[5] * n[3] + n[5],
    ]
}

fn inverse(m: M) -> Option<M> {
    let det = m[0] * m[3] - m[1] * m[2];
    if det.abs() < f32::EPSILON {
        return None;
    }
    let (a, b, c, d) = (m[3] / det, -m[1] / det, -m[2] / det, m[0] / det);
    Some([a, b, c, d, -(m[4] * a + m[5] * c), -(m[4] * b + m[5] * d)])
}

/// The matrix that places an image where `modification` wants it: the
/// modification is made on `composed`, the matrix in force at its `Do`.
fn wanted(composed: M, modification: &ImageModification) -> M {
    let mut wanted = composed;
    if let Some(width) = modification.width {
        let len = (composed[0] * composed[0] + composed[1] * composed[1]).sqrt();
        if len > f32::EPSILON {
            wanted[0] = composed[0] / len * width;
            wanted[1] = composed[1] / len * width;
        }
    }
    if let Some(height) = modification.height {
        let len = (composed[2] * composed[2] + composed[3] * composed[3]).sqrt();
        if len > f32::EPSILON {
            wanted[2] = composed[2] / len * height;
            wanted[3] = composed[3] / len * height;
        }
    }
    if let Some(x) = modification.x {
        wanted[4] = x;
    }
    if let Some(y) = modification.y {
        wanted[5] = y;
    }
    wanted
}

/// What the stage does to one operator after another: the matrix in force, and
/// the `cm` it holds since the last operator. The operators it gives are what
/// the save writes and what the walk of a moved page reads.
pub(super) struct Stage<'a> {
    mods: &'a HashMap<String, ImageModification>,
    ctm: M,
    saved: Vec<M>,
    held: Option<M>,
}

/// Where the stage puts the operators it gives.
type Emit<'e> = dyn FnMut(&Operator) -> io::Result<()> + 'e;

fn cm([a, b, c, d, e, f]: M) -> Operator {
    Operator::Cm { a, b, c, d, e, f }
}

impl<'a> Stage<'a> {
    /// A stage over a content whose own space sits at `outer` in page space:
    /// the identity for a page's, a form's place for a form's. The
    /// modifications are asked for in page space, so they are made on the
    /// composed matrix and mapped back through `outer` and the content's own
    /// transforms.
    pub(super) fn new(mods: &'a HashMap<String, ImageModification>, outer: M) -> Self {
        Self { mods, ctm: outer, saved: Vec::new(), held: None }
    }

    /// Gives the held `cm` as it was read.
    fn flush_held(&mut self, emit: &mut Emit) -> io::Result<()> {
        if let Some(m) = self.held.take() {
            emit(&cm(m))?;
            self.ctm = mul(m, self.ctm);
        }
        Ok(())
    }

    /// Takes one operator of the content.
    fn step(&mut self, op: &Operator, emit: &mut Emit) -> io::Result<()> {
        match op {
            Operator::Cm { a, b, c, d, e, f } => {
                self.flush_held(emit)?;
                self.held = Some([*a, *b, *c, *d, *e, *f]);
            },
            // Only the draw is moved: the content's own operators stay, and
            // a `q` ... `Q` of its own keeps the move from what follows.
            Operator::Do { name } if self.mods.contains_key(name.as_str()) => {
                // The `cm` right before the `Do` belongs to the draw: the
                // moved draw replaces it, and it is given after the `Q` for
                // whatever follows.
                let composed = self.held.map_or(self.ctm, |held| mul(held, self.ctm));
                let wanted = wanted(composed, &self.mods[name.as_str()]);
                let Some(back) = inverse(self.ctm) else {
                    return Err(io::Error::other(crate::error::Error::Unsupported(format!(
                        "the image {name:?} is drawn with a matrix that has no inverse, so it cannot be moved"
                    ))));
                };
                emit(&Operator::SaveState)?;
                emit(&cm(mul(wanted, back)))?;
                emit(op)?;
                emit(&Operator::RestoreState)?;
                self.flush_held(emit)?;
            },
            other => {
                self.flush_held(emit)?;
                match other {
                    Operator::SaveState => self.saved.push(self.ctm),
                    Operator::RestoreState => {
                        if let Some(saved) = self.saved.pop() {
                            self.ctm = saved;
                        }
                    },
                    _ => {},
                }
                emit(other)?;
            },
        }
        Ok(())
    }
}

/// The operators of a content with its images moved, one at a time, so a moved
/// page is read without ever being written out whole.
pub(super) struct Moved<'a, R: Read> {
    stage: Stage<'a>,
    ops: Operators<R>,
    queued: VecDeque<Operator>,
    ended: bool,
}

impl<'a, R: Read> Moved<'a, R> {
    pub(super) fn new(ops: Operators<R>, stage: Stage<'a>) -> Self {
        let ops = ops.with_inline_images(InlineImages::Collect);
        Self { stage, ops, queued: VecDeque::new(), ended: false }
    }

    /// Feeds the stage until it gives an operator or the content ends.
    fn fill(&mut self) -> crate::error::Result<()> {
        use crate::encryption::stream::from_io;
        let queued = &mut self.queued;
        let mut emit = |op: &Operator| {
            queued.push_back(op.clone());
            Ok(())
        };
        match self.ops.next() {
            Some(op) => self.stage.step(&op?, &mut emit).map_err(from_io),
            None => {
                self.ended = true;
                if !self.ops.damage().is_clean() {
                    return Err(damaged());
                }
                self.stage.flush_held(&mut emit).map_err(from_io)
            },
        }
    }
}

impl<R: Read> Iterator for Moved<'_, R> {
    type Item = crate::error::Result<Operator>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(op) = self.queued.pop_front() {
                return Some(Ok(op));
            }
            if self.ended {
                return None;
            }
            if let Err(e) = self.fill() {
                self.ended = true;
                return Some(Err(e));
            }
        }
    }
}

/// The refusal of a content whose operators cannot be read in full.
pub(super) fn damaged() -> crate::error::Error {
    crate::error::Error::Unsupported(
        "the content stream is damaged; refusing to move an image in a stream whose operators \
         cannot be read in full"
            .to_string(),
    )
}

/// The stage over a writer. It is a [`Write`] over operator-aligned chunks (the
/// redaction pass writes one operator at a time) and takes operators directly
/// through [`Self::push`].
pub(super) struct ImageModStage<'a, W: Write> {
    stage: Stage<'a>,
    out: W,
    bytes: Vec<u8>,
}

impl<'a, W: Write> ImageModStage<'a, W> {
    pub fn new(mods: &'a HashMap<String, ImageModification>, out: W) -> Self {
        Self::within(mods, out, IDENTITY)
    }

    /// [`Stage::new`] writing to `out`.
    pub fn within(mods: &'a HashMap<String, ImageModification>, out: W, outer: M) -> Self {
        Self { stage: Stage::new(mods, outer), out, bytes: Vec::new() }
    }

    /// Takes one operator of the page.
    pub fn push(&mut self, op: &Operator) -> io::Result<()> {
        let (out, bytes) = (&mut self.out, &mut self.bytes);
        self.stage.step(op, &mut |given| write_operator(out, bytes, given))
    }

    /// Writes what the stage still holds. Called once, after the last operator.
    pub fn finish(&mut self) -> io::Result<()> {
        let (out, bytes) = (&mut self.out, &mut self.bytes);
        self.stage.flush_held(&mut |given| write_operator(out, bytes, given))?;
        self.out.flush()
    }

    /// Takes every operator of `chunk`, a run of whole operators.
    fn push_chunk(&mut self, chunk: &[u8]) -> io::Result<()> {
        let mut ops = Operators::new(chunk, Mode::Full).with_inline_images(InlineImages::Collect);
        for item in ops.by_ref() {
            crate::cancel::poll_io()?;
            let op = item.map_err(io::Error::other)?;
            self.push(&op)?;
        }
        if !ops.damage().is_clean() {
            return Err(io::Error::other(damaged()));
        }
        Ok(())
    }
}

fn write_operator(out: &mut impl Write, bytes: &mut Vec<u8>, op: &Operator) -> io::Result<()> {
    bytes.clear();
    serialize_operator(bytes, op);
    out.write_all(bytes)
}

impl<W: Write> Write for ImageModStage<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.push_chunk(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
