//! Write-time redaction of one page's content.
//!
//! The page's operators stream through [`RedactPass`] one at a time: each is
//! decided by the text engine and its survivors are written at once, so the
//! rewritten content never exists whole in memory. The same pass runs into a
//! byte counter when a redaction is queued and into the file when it is
//! saved; both produce the same [`RedactionReport`].

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{Read, Write};

mod meshes;
mod paths;

pub use meshes::{MeshPattern, MeshSource};
#[cfg(feature = "rendering")]
pub(crate) use meshes::{filtered_dict, write_filtered};

use paths::{can_be_a_letter, is_path_op, paint_of, redact_path, PathRedaction};
use super::classify::{classify, Classification};
use super::font_scrub::FontCodes;
#[cfg(feature = "rendering")]
use super::image_prune::invert_affine;
use super::image_prune::classify_image_placement;
use super::options::{RedactionOptions, RedactionReport};
#[cfg(feature = "rendering")]
use super::overlay::resolved_fill;
use super::overlay::region_overlay_ops;
use super::region::RegionSet;
use super::serialize::serialize_operator;
use super::text_engine::{FontMetrics, TextParameters, TextPass};
use crate::content::operators::Operator;
use crate::content::graphics_state::Matrix;
use crate::error::{Error, Result};
use crate::geometry::Rect;
use crate::host::content::{InlineImages, Mode, Operators};
#[cfg(feature = "rendering")]
use crate::host::images::redact_copy::covered_span;
use crate::object::{Object, ObjectRef};

/// How deep forms may nest inside a redacted form. A deeper tree refuses at
/// the dry run, as a cycle does.
pub const MAX_FORM_DEPTH: usize = 24;

/// The page's image XObjects, by their resource name: the lookup a `Do`
/// decides from. A page whose resource dictionaries the engine cannot read
/// resolves to nothing: every `Do` passes through and nothing is redacted.
pub struct ImageResources {
    /// Resource name → the XObject's reference, for XObjects the engine
    /// reads as images (`/Subtype /Image` or `/ImageMask true`).
    pub images: HashMap<String, ObjectRef>,
    /// Resource name → the XObject's reference, for Form XObjects.
    pub forms: HashMap<String, ObjectRef>,
    /// The names of the XObjects that cannot be read or are of no known kind: a
    /// `Do` of one refuses.
    pub unread: HashSet<String>,
    /// Resource name → the mesh shading (types 4 to 7) a `sh` paints.
    pub meshes: HashMap<String, MeshSource>,
    /// Resource name → the shading pattern whose shading is a mesh.
    pub patterns: HashMap<String, MeshPattern>,
    /// Resource name → the box in user space of a shading that is a function of
    /// the place (type 1), which can be a picture. The gradients along a line
    /// or between circles (types 2 and 3) show no word and are in no table.
    pub pictures: HashMap<String, Rect>,
    /// The names of the shadings whose kind or place cannot be read.
    pub unread_shadings: HashSet<String>,
    /// Resource name → the tiling pattern.
    pub tilings: HashMap<String, Tiling>,
    /// The names of the patterns that paint a picture or cannot be read: a mark
    /// one paints under a region refuses.
    pub unread_patterns: HashSet<String>,
    /// Resource name → what the pass reads of an ExtGState the page names. A
    /// name whose dictionary cannot be read maps to `None`, and a `gs` of it
    /// refuses.
    pub states: HashMap<String, Option<StateEntries>>,
    /// Resource name → the `/MCID` of a marked-content property list the
    /// stream names with `BDC`.
    pub mcids: HashMap<String, u32>,
    /// Resource name → the marked-content property list a `BDC` names.
    pub properties: HashMap<String, PropertyList>,
}

/// A tiling pattern as the pass reads it.
#[derive(Clone, Copy, Debug)]
pub struct Tiling {
    /// The pattern, whose content is one cell.
    pub reference: ObjectRef,
    /// How far apart the cells stand, by the pattern's matrix; `None` when it
    /// cannot be read.
    pub step: Option<[f32; 2]>,
}

/// The entries of a page, a form or an image that hold its content a second
/// time: associated files, alternate images, metadata, a prepress proxy, an
/// application's private copy and a thumbnail. What a redaction rewrites is
/// written without them.
pub const BESIDE_CONTENT: [&str; 8] =
    ["AF", "Alternates", "Measure", "Metadata", "OPI", "PieceInfo", "PtData", "Thumb"];

/// The keys of a marked-content property list that hold text of the content
/// they mark.
pub const MARKED_STRINGS: [&str; 3] = ["ActualText", "Alt", "E"];

/// A `/Properties` entry.
#[derive(Clone, Debug)]
pub struct PropertyList {
    /// The list, its values as the resources hold them.
    pub dict: HashMap<String, Object>,
}

impl PropertyList {
    /// Whether the list carries any of [`MARKED_STRINGS`].
    fn has_strings(&self) -> bool {
        MARKED_STRINGS.iter().any(|key| self.dict.contains_key(*key))
    }

    /// The list without its text keys.
    fn without_strings(&self) -> HashMap<String, Object> {
        let mut dict = self.dict.clone();
        for key in MARKED_STRINGS {
            dict.remove(key);
        }
        dict
    }
}

/// The /Properties name a copy of the list `name` is written under: the
/// first `name_rp`, with `x` added while the resources already hold it.
fn property_copy_name(images: &ImageResources, name: &str) -> String {
    let mut copy = format!("{name}_rp");
    while images.properties.contains_key(&copy) {
        copy.push('x');
    }
    copy
}

/// What a stream that is not rewritten shows.
#[derive(Clone, Copy, Default)]
struct Shown {
    /// Text, an image or a shading that can be one.
    picture: bool,
    /// A path that can be a letter.
    letters: bool,
}

/// A marked-content sequence open at the operator being read.
struct MarkedSeq {
    mcid: Option<u32>,
    /// For a `BDC` that carries [`MARKED_STRINGS`]: its place among those
    /// `BDC`s of the stream, and the /Properties name when the list is named.
    strings: Option<(u32, Option<String>)>,
    /// Whether the sequence lost or changed a mark.
    tainted: bool,
}

impl ImageResources {
    /// An empty registry: every `Do` passes through unchanged, and a `gs`
    /// refuses, since no ExtGState can be read.
    pub fn none() -> Self {
        Self {
            images: HashMap::new(),
            forms: HashMap::new(),
            unread: HashSet::new(),
            meshes: HashMap::new(),
            patterns: HashMap::new(),
            pictures: HashMap::new(),
            unread_shadings: HashSet::new(),
            tilings: HashMap::new(),
            unread_patterns: HashSet::new(),
            states: HashMap::new(),
            mcids: HashMap::new(),
            properties: HashMap::new(),
        }
    }
}

/// A form XObject as the pass reads it.
pub struct FormView {
    /// The form's `/Matrix`.
    pub matrix: Matrix,
    /// The form's `/BBox`, in form space.
    pub bbox: Rect,
    /// The form's own resources, as the pass decides from them.
    pub resources: ImageResources,
    /// The metrics of the fonts the form's resources name.
    pub fonts: Box<dyn FontMetrics>,
    /// The resource dictionary itself: what a form it draws without one reads.
    pub dictionary: Object,
    /// Whether that dictionary is the form's own, not one it fell back to.
    pub own: bool,
}

/// Opens the forms a pass meets. The document supplies it; the pass holds no
/// document of its own.
pub trait FormLoader {
    /// The form's matrix, box, resources and fonts. A form without resources
    /// reads `enclosing`, those of the stream that draws it (`None` for the
    /// page).
    ///
    /// # Errors
    /// [`Error::Unsupported`] when the form cannot be read in full: a form
    /// that cannot be read cannot be shown to be outside a region.
    fn view(&self, form: ObjectRef, enclosing: Option<&Object>) -> Result<FormView>;

    /// The resources of a stream that need not be a form: a tiling pattern has
    /// no matrix a pass reads.
    ///
    /// # Errors
    /// When the resources cannot be read.
    fn resources(&self, stream: ObjectRef, enclosing: Option<&Object>) -> Result<ImageResources>;

    /// The form's content operators.
    ///
    /// # Errors
    /// When the form's stream cannot be opened.
    fn content(&self, form: ObjectRef) -> Result<Operators<Box<dyn Read>>>;
}

/// One overwritten image placement, recorded when the mark is called and
/// written after the page's content. `fills` are `(rect, rgb)` pairs in first
/// intersect-win order: which region's fill a covered pixel takes.
#[derive(Clone, Debug, PartialEq)]
pub struct ImagePlacement {
    /// The `/Name` the pass writes the copy under (never a source name).
    pub name: String,
    /// The source image XObject.
    pub source: ObjectRef,
    /// The covered rect, `u0 v0 u1 v1`, fractions of the image's unit
    /// square, lower-left origin in image space: `u0` and `v0` the lower
    /// left corner, `u1` and `v1` the upper right.
    pub u0: f32,
    /// See [`ImagePlacement::u0`].
    pub v0: f32,
    /// See [`ImagePlacement::u0`].
    pub u1: f32,
    /// See [`ImagePlacement::u0`].
    pub v1: f32,
    /// `((u0, v0, u1, v1), rgb)` for every region the placement covers.
    pub fills: Vec<([f32; 4], [f32; 3])>,
}

impl ImagePlacement {
    /// The placement's covered rect as `[u0, v0, u1, v1]`.
    pub fn covered_rect(&self) -> [f32; 4] {
        [self.u0, self.v0, self.u1, self.v1]
    }
}

/// One copy of a mesh shading with its covered primitives dropped.
#[derive(Clone, Debug, PartialEq)]
pub struct MeshCopy {
    /// The resource name the pass writes the copy under.
    pub name: String,
    /// The source shading stream.
    pub source: ObjectRef,
    /// The matrix from shading space to page space the primitives were
    /// decided under, and the save decides them again under.
    pub to_page: Matrix,
    /// How many primitives the copy keeps.
    pub kept: usize,
    /// How many primitives the copy drops.
    pub dropped: usize,
}

/// One copy of a shading pattern whose shading is a [`MeshCopy`].
#[derive(Clone, Debug, PartialEq)]
pub struct PatternCopy {
    /// The resource name the pass writes the copy under.
    pub name: String,
    /// The source pattern dictionary.
    pub source: ObjectRef,
    /// The index in [`Scope::meshes`] of the shading the copy names.
    pub mesh: usize,
}

/// One specialized copy of a form: its content redacted under the matrix
/// that places it on the page.
#[derive(Clone, Debug, PartialEq)]
pub struct FormCopy {
    /// The resource name the pass writes the copy under.
    pub name: String,
    /// The source form.
    pub source: ObjectRef,
    /// The resources of the form that draws it, which it reads when it has none
    /// of its own; `None` for a form the page draws.
    pub enclosing: Option<Object>,
    /// The form's matrix composed with the CTM at its `Do`: the matrix the
    /// form's content was decided under.
    pub ctm: Matrix,
    /// The line style the form is drawn under, which its content inherits.
    pub style: LineStyle,
    /// The text state the form is drawn under, which its content inherits.
    pub text: TextParameters,
    /// What the form's own pass queued.
    pub scope: Scope,
}

/// Redacts the content of the form copy `form`: the same pass the page's
/// dry run made over it, writing its operators to `out`.
///
/// # Errors
/// As [`RedactPass::run`].
pub fn redact_form<R: Read, W: Write>(
    regions: &RegionSet,
    opts: &RedactionOptions,
    view: &FormView,
    loader: &dyn FormLoader,
    form: &FormCopy,
    content: Operators<R>,
    out: &mut W,
) -> Result<PassOutcome> {
    RedactPass::new(regions, opts, &*view.fonts, &view.resources)
        .with_forms(loader)
        .reading(view)
        .with_marked_plan(&form.scope.tainted_marked)
        .starting(form.ctm, vec![form.source], &form.style, &form.text)
        .run_form(content, out)
}

/// Everything one content stream's pass queued and kept, which is the same
/// for the page and for each form copy.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scope {
    /// One per overwritten image copy, in decision order.
    pub placements: Vec<ImagePlacement>,
    /// One per mesh copy a `sh` or a shading pattern uses.
    pub meshes: Vec<MeshCopy>,
    /// One per shading pattern copy.
    pub patterns: Vec<PatternCopy>,
    /// One per form copy.
    pub forms: Vec<FormCopy>,
    /// The forms and images that went whole: the structure tree may name them,
    /// or marks inside a form, as what an element owns.
    pub dropped_forms: Vec<ObjectRef>,
    /// See [`Scope::dropped_forms`].
    pub dropped_images: Vec<ObjectRef>,
    /// The resource names the operators the stream keeps use, of every kind:
    /// the rewritten resources hold these and the copies, and nothing else.
    pub(crate) used: crate::host::resource_prune::KeptNames,
    /// Whether a name the stream used now names a copy, or nothing: another
    /// resource dictionary may still hold the original under a name no
    /// content uses.
    pub(crate) lost: bool,
    /// By font resource name, in name order, the codes the stream removed and
    /// the codes it still shows.
    pub fonts: Vec<(String, FontCodes)>,
    /// The `/MCID`s of the marked content that lost or changed a mark.
    pub mcids: BTreeSet<u32>,
    /// The places, among the stream's `BDC` operators that carry
    /// [`MARKED_STRINGS`], of those whose marked content lost or changed a
    /// mark. The save writes these without the strings.
    pub tainted_marked: BTreeSet<u32>,
    /// One per property list a tainted `BDC` named: the copy without the
    /// strings that the tainted `BDC`s name instead.
    pub properties: Vec<PropertyCopy>,
}

/// A marked-content property list written again without its text keys.
#[derive(Clone, Debug, PartialEq)]
pub struct PropertyCopy {
    /// The /Properties name the tainted `BDC`s use for the copy.
    pub name: String,
    /// The source list's name.
    pub source: String,
    /// The list without [`MARKED_STRINGS`].
    pub dict: HashMap<String, Object>,
}

impl Scope {
    /// Every image placement of this scope and of the forms below it.
    pub fn all_placements(&self) -> Vec<&ImagePlacement> {
        let mut out: Vec<&ImagePlacement> = self.placements.iter().collect();
        for form in &self.forms {
            out.extend(form.scope.all_placements());
        }
        out
    }
}

/// The line-style entries of an ExtGState the stroke bound reads: `/LW`,
/// `/LJ`, `/ML` and `/LC`. An entry the dictionary does not set is `None`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineStyle {
    /// Line width (`/LW`).
    pub lw: Option<f32>,
    /// Line join style (`/LJ`): 0 miter, 1 round, 2 bevel.
    pub lj: Option<u8>,
    /// Miter limit (`/ML`).
    pub ml: Option<f32>,
    /// Line cap style (`/LC`): 0 butt, 1 round, 2 projecting square.
    pub lc: Option<u8>,
}

/// What the pass reads of an ExtGState.
#[derive(Clone, Debug, PartialEq)]
pub struct StateEntries {
    /// Its line style.
    pub line: LineStyle,
    /// Its `/Font`: the name the pass's metrics hold the font under, and the
    /// size.
    pub font: Option<(String, f32)>,
    /// The form of its soft mask, when it sets one.
    pub mask: Option<ObjectRef>,
}

/// Rounds the u/v keys of a covered rect: two `Do`s of one source over the
/// same rect share one copy.
#[cfg(feature = "rendering")]
fn rect_key(u0: f32, v0: f32, u1: f32, v1: f32) -> u128 {
    (u0.to_bits() as u128) << 96
        | (v0.to_bits() as u128) << 64
        | (u1.to_bits() as u128) << 32
        | v1.to_bits() as u128
}

/// What the pass hands the caller instead of a decided operator.
enum Decision {
    /// The operator goes; nothing is written.
    Dropped,
    /// The operator is written as the rewritten one it carries.
    UsedAs(Operator),
}

/// What one run of the pass produced: its report and the queue the save
/// writes from.
#[derive(Clone, Debug, PartialEq)]
pub struct PassOutcome {
    /// The counts the call reports.
    pub report: RedactionReport,
    /// The copies queued and the names kept.
    pub scope: Scope,
}

impl PassOutcome {
    /// Whether the pass changed nothing: no mark removed or cut, no copy
    /// queued.
    pub fn is_unchanged(&self) -> bool {
        let report = RedactionReport {
            regions: self.report.regions,
            ..RedactionReport::default()
        };
        self.report == report
            && self.scope.placements.is_empty()
            && self.scope.meshes.is_empty()
            && self.scope.patterns.is_empty()
            && self.scope.forms.is_empty()
    }
}

/// A source's matrix as a key: two uses of one source under the same matrix
/// share one copy.
type CopyKey = (u32, [u32; 6]);

fn copy_key(source: ObjectRef, m: &Matrix) -> CopyKey {
    (
        source.id,
        [m.a, m.b, m.c, m.d, m.e, m.f].map(f32::to_bits),
    )
}

/// Redacts one page's operators into a writer.
pub struct RedactPass<'a> {
    regions: &'a RegionSet,
    opts: &'a RedactionOptions,
    text: TextPass<'a>,
    fonts: &'a dyn FontMetrics,
    images: &'a ImageResources,
    /// Opens the forms the stream draws; without it a form `Do` refuses.
    loader: Option<&'a dyn FormLoader>,
    /// The CTM the stream starts under: the page's identity, or the matrix
    /// a form copy is specialized for. Shading patterns map through it.
    base: Matrix,
    /// The resources of the form this pass reads, `None` for the page.
    dictionary: Option<Object>,
    /// Whether the form has none of its own: a name they do not hold may be one
    /// a reader finds elsewhere.
    borrows: bool,
    /// How many paths that can be letters lost something.
    letters_cut: usize,
    /// The forms being redacted above this stream, for the cycle guard.
    active: Vec<ObjectRef>,
    /// The copies the pass queues and the names it keeps.
    scope: Scope,
    /// `source → name → (rect, name)`: a copy already made of the same
    /// source over the same rect, which a second placement shares.
    #[cfg(feature = "rendering")]
    copies: HashMap<u32, HashMap<u128, String>>,
    /// Pattern copies already made, by source and matrix.
    #[cfg(feature = "rendering")]
    copy_names: HashMap<CopyKey, String>,
    /// Form copies already made, by source, matrix and the state the form is
    /// drawn under.
    form_names: HashMap<(CopyKey, [u32; 9]), String>,
    /// Mesh copies already made, by source and matrix, as indices in the scope.
    #[cfg(feature = "rendering")]
    mesh_copies: HashMap<CopyKey, usize>,
    /// The report totals of the forms below this stream.
    nested: RedactionReport,
    /// The soft masks checked so far, by form and matrix.
    masks_seen: HashSet<CopyKey>,
    /// By object id, what a pattern's cell or a mask's form shows.
    shown_streams: HashMap<u32, Shown>,
    /// The names handed out so far, so each copy's name is new.
    names_made: usize,
    imgs_removed: usize,
    imgs_modified: usize,
    inline_modified: usize,
    /// The rewritten form of the operator being decided, reused.
    ops: Vec<Operator>,
    /// The bytes of one rewritten operator, reused.
    bytes: Vec<u8>,
    /// The construction and clip operators of the path being read, held
    /// until its paint operator decides them.
    path: Vec<Operator>,
    paths_pruned: usize,
    specialized: usize,
    /// The marked-content sequences open at the operator being read.
    marked: Vec<MarkedSeq>,
    /// How many `BDC`s that carry [`MARKED_STRINGS`] the stream has shown.
    strings_seen: u32,
    /// The `BDC`s the save writes without their strings: the places the
    /// dry run recorded in [`Scope::tainted_marked`].
    marked_plan: Option<&'a BTreeSet<u32>>,
}

impl<'a> RedactPass<'a> {
    /// A pass that redacts `regions` with `opts`' padding and overlay, glyph
    /// widths from `fonts`, and the page's image XObjects by `images`.
    pub fn new(
        regions: &'a RegionSet,
        opts: &'a RedactionOptions,
        fonts: &'a dyn FontMetrics,
        images: &'a ImageResources,
    ) -> Self {
        Self {
            regions,
            opts,
            text: TextPass::new(regions, opts.edge_padding, fonts),
            fonts,
            images,
            loader: None,
            base: Matrix::identity(),
            dictionary: None,
            borrows: false,
            letters_cut: 0,
            active: Vec::new(),
            scope: Scope::default(),
            #[cfg(feature = "rendering")]
            copies: HashMap::new(),
            #[cfg(feature = "rendering")]
            copy_names: HashMap::new(),
            form_names: HashMap::new(),
            #[cfg(feature = "rendering")]
            mesh_copies: HashMap::new(),
            nested: RedactionReport::default(),
            masks_seen: HashSet::new(),
            shown_streams: HashMap::new(),
            names_made: 0,
            imgs_removed: 0,
            imgs_modified: 0,
            inline_modified: 0,
            ops: Vec::new(),
            bytes: Vec::new(),
            path: Vec::new(),
            paths_pruned: 0,
            specialized: 0,
            marked: Vec::new(),
            strings_seen: 0,
            marked_plan: None,
        }
    }

    /// Lets the pass redact the forms its content draws, opened by `loader`.
    pub fn with_forms(mut self, loader: &'a dyn FormLoader) -> Self {
        self.loader = Some(loader);
        self
    }

    /// Makes the pass one over the content of the form `view`.
    fn reading(mut self, view: &FormView) -> Self {
        self.dictionary = Some(view.dictionary.clone());
        self.borrows = !view.own;
        self
    }

    /// Makes the pass write the `BDC`s at the places of `plan`, the
    /// [`Scope::tainted_marked`] of a dry run over the same stream, without
    /// their [`MARKED_STRINGS`]. Without a plan every `BDC` is written as it
    /// was read.
    pub fn with_marked_plan(mut self, plan: &'a BTreeSet<u32>) -> Self {
        self.marked_plan = Some(plan);
        self
    }

    /// Starts the pass under `base` instead of the identity, as the content
    /// of a form placed on the page by that matrix; `active` are the forms
    /// being redacted around it. The line style and the text state the form is
    /// drawn under carry in with `style` and `text`.
    fn starting(
        mut self,
        base: Matrix,
        active: Vec<ObjectRef>,
        style: &LineStyle,
        text: &TextParameters,
    ) -> Self {
        self.text = TextPass::new(self.regions, self.opts.edge_padding, self.fonts)
            .with_ctm(base)
            .with_text(text);
        self.text.set_line_style(style);
        self.base = base;
        self.active = active;
        self
    }

    /// Writes the page's rewritten content to `out`: its operators inside
    /// `q … Q`, so the overlays cannot inherit a CTM the content left
    /// behind, then one overlay per region.
    ///
    /// # Errors
    /// - [`Error::Unsupported`] when the content is damaged, or shows text in
    ///   a font whose glyphs cannot be pruned, or holds an image whose
    ///   copy the engine cannot write. Whatever reached `out` before
    ///   the error is not a valid redaction; the caller discards it.
    /// - [`Error::Io`] when `out` fails.
    pub fn run<R: Read, W: Write>(
        self,
        content: Operators<R>,
        out: &mut W,
    ) -> Result<PassOutcome> {
        self.run_then(content, Operators::new(std::io::empty(), Mode::Full), out)
    }

    /// As [`Self::run`] over `content` followed by `then`: the page's own
    /// operators and the operators an edit appends to it (a flattened
    /// widget), which the pass decides as one stream.
    ///
    /// # Errors
    /// As [`Self::run`].
    pub fn run_then<R: Read, T: Read, W: Write>(
        mut self,
        content: Operators<R>,
        then: Operators<T>,
        out: &mut W,
    ) -> Result<PassOutcome> {
        out.write_all(b"q\n")?;
        self.process(content, out)?;
        self.process(then, out)?;
        out.write_all(b"Q\n")?;
        for region in &self.regions.regions {
            out.write_all(&region_overlay_ops(region, self.opts))?;
        }
        Ok(self.finish())
    }

    /// Writes a form's rewritten content to `out`: the operators alone, since
    /// the form is drawn inside the `q … Q` its `Do` implies, and no overlay,
    /// since the page draws them.
    fn run_form<R: Read, W: Write>(
        mut self,
        content: Operators<R>,
        out: &mut W,
    ) -> Result<PassOutcome> {
        self.process(content, out)?;
        Ok(self.finish())
    }

    /// Decides and writes every operator of `content`.
    fn process<R: Read, W: Write>(
        &mut self,
        content: Operators<R>,
        out: &mut W,
    ) -> Result<()> {
        let mut content = content.with_inline_images(InlineImages::Collect);
        for item in content.by_ref() {
            // ── pdf_manipulator patch: a cancel stops the pass within one operator ──
            crate::cancel::poll()?;
            // ── end pdf_manipulator patch ──
            let op = item?;
            if is_path_op(&op) {
                self.path.push(op);
                continue;
            }
            if paint_of(&op).is_some() {
                let pending = std::mem::take(&mut self.path);
                let decided = redact_path(
                    &pending,
                    &op,
                    self.text.gstate(),
                    &self.text.ctm(),
                    self.regions,
                    self.opts.edge_padding,
                )?;
                match decided {
                    PathRedaction::Keep => {
                        for held in &pending {
                            self.emit(out, held)?;
                        }
                        self.emit(out, &op)?;
                    },
                    PathRedaction::Rewritten(written) => {
                        self.check_tiling()?;
                        self.paths_pruned += 1;
                        self.letters_cut += usize::from(can_be_a_letter(&pending));
                        self.touch_marked();
                        for written in &written {
                            self.emit(out, written)?;
                        }
                    },
                }
                continue;
            }
            if !self.path.is_empty() {
                return Err(Error::Unsupported(
                    "a path is not ended by a paint operator; refusing to redact a path that \
                     cannot be read"
                        .to_string(),
                ));
            }
            match &op {
                Operator::BeginMarkedContent { .. } => self.marked.push(MarkedSeq {
                    mcid: None,
                    strings: None,
                    tainted: false,
                }),
                Operator::BeginMarkedContentDict { tag, properties } => {
                    let mcid = match &**properties {
                        Object::Dictionary(dict) => dict
                            .get("MCID")
                            .and_then(Object::as_integer)
                            .and_then(|mcid| u32::try_from(mcid).ok()),
                        Object::Name(name) => self.images.mcids.get(name.as_str()).copied(),
                        _ => None,
                    };
                    let strings = self.marked_strings(properties);
                    self.marked.push(MarkedSeq { mcid, strings, tainted: false });
                    if let Some(written) = self.rewrite_marked(tag, properties) {
                        self.emit(out, &written)?;
                        continue;
                    }
                },
                Operator::EndMarkedContent => {
                    if let Some(seq) = self.marked.pop() {
                        self.keep_properties_of(&seq);
                    }
                },
                _ => {},
            }
            if let Operator::SetExtGState { dict_name } = &op {
                match self.images.states.get(dict_name.as_str()) {
                    Some(Some(state)) => {
                        self.text.set_line_style(&state.line);
                        if let Some((font, size)) = &state.font {
                            self.text.select_font(font, *size);
                        }
                        if let Some(mask) = state.mask {
                            self.check_mask(mask)?;
                        }
                    },
                    _ => {
                        return Err(Error::Unsupported(format!(
                            "the ExtGState /{dict_name} cannot be read; refusing to redact a \
                             page whose line style or font is unknown"
                        )))
                    },
                }
            }
            self.track_tiling(&op);
            // An image `Do` and an inline image are decided here: the
            // placement, the overlay fill it carries, and the mechanics of
            // the copy. A `Do` of whatever else — a form (T6c), a glyph's
            // resource the pass cannot resolve — passes through and keeps
            // its name on the page. A form `Do`, a `sh` of a mesh and a
            // colour operator naming a mesh pattern are decided the same way.
            let replacement = match &op {
                Operator::Do { name } => {
                    if let Some(source) = self.images.images.get(name.as_str()).copied() {
                        self.decide_do(source, name.as_str())?
                    } else if let Some(source) = self.images.forms.get(name.as_str()).copied() {
                        self.decide_form(source, name.as_str())?
                    } else if self.images.unread.contains(name.as_str()) {
                        return Err(Error::Unsupported(format!(
                            "the XObject /{name} cannot be read; refusing to redact a page that \
                             may draw it under a redaction box"
                        )));
                    } else if self.borrows {
                        return Err(Error::Unsupported(format!(
                            "a form without resources draws the XObject /{name}, which the \
                             stream around it does not hold; refusing to redact a page where a \
                             reader may find it elsewhere"
                        )));
                    } else {
                        // A name of nothing draws nothing.
                        None
                    }
                },
                Operator::PaintShading { name } => self.decide_shading(name)?,
                Operator::SetFillColorN { components, name: Some(name) } => {
                    self.decide_pattern(name, |name| Operator::SetFillColorN {
                        components: components.clone(),
                        name: Some(Box::new(name)),
                    })?
                },
                Operator::SetStrokeColorN { components, name: Some(name) } => {
                    self.decide_pattern(name, |name| Operator::SetStrokeColorN {
                        components: components.clone(),
                        name: Some(Box::new(name)),
                    })?
                },
                Operator::InlineImage { dict, data } => self.decide_inline(dict, data)?,
                _ => None,
            };
            if replacement.is_some() && !matches!(op, Operator::InlineImage { .. }) {
                self.scope.lost = true;
            }
            match replacement {
                Some(Decision::Dropped) => {
                    self.touch_marked();
                    continue;
                },
                Some(Decision::UsedAs(written)) => {
                    self.touch_marked();
                    self.scope.used.record(&written);
                    self.bytes.clear();
                    serialize_operator(&mut self.bytes, &written);
                    out.write_all(&self.bytes)?;
                    continue;
                },
                None => {},
            }
            self.ops.clear();
            let glyphs_before = self.text.result().glyphs_removed;
            self.text.apply(&op, &mut self.ops);
            if self.text.result().glyphs_removed > glyphs_before {
                self.check_tiling()?;
                self.touch_marked();
            }
            // A list with strings is used when its sequence ends untouched.
            let undecided = matches!(op, Operator::BeginMarkedContentDict { .. })
                && self.marked.last().is_some_and(|seq| matches!(seq.strings, Some((_, Some(_)))));
            for written in &self.ops {
                if !undecided {
                    self.scope.used.record(written);
                }
                self.bytes.clear();
                serialize_operator(&mut self.bytes, written);
                out.write_all(&self.bytes)?;
            }
            if self.text.result().unsupported_font {
                return Err(unsupported_font());
            }
        }
        if !content.damage().is_clean() {
            return Err(Error::Unsupported(
                "the content stream is damaged; refusing to redact a stream whose \
                 operators cannot be read in full"
                    .to_string(),
            ));
        }
        if !self.path.is_empty() {
            return Err(Error::Unsupported(
                "a path is not ended by a paint operator; refusing to redact a path that \
                 cannot be read"
                    .to_string(),
            ));
        }
        Ok(())
    }

    /// The outcome of the stream the pass has read: its own counts plus those
    /// of the form copies it queued.
    fn finish(mut self) -> PassOutcome {
        for seq in std::mem::take(&mut self.marked) {
            self.keep_properties_of(&seq);
        }
        let totals = self.text.result();
        self.scope.fonts = totals
            .fonts
            .iter()
            .map(|(name, codes)| (name.clone(), codes.clone()))
            .collect();
        let scrubbed = self
            .scope
            .fonts
            .iter()
            .filter(|(_, codes)| codes.has_redaction_only_code())
            .count();
        PassOutcome {
            report: RedactionReport {
                regions: self.regions.len(),
                glyphs_removed: totals.glyphs_removed + self.nested.glyphs_removed,
                annotations_removed: 0,
                fonts_scrubbed: scrubbed + self.nested.fonts_scrubbed,
                bytes_removed: totals.bytes_removed + self.nested.bytes_removed,
                images_modified: self.imgs_modified
                    + self.inline_modified
                    + self.nested.images_modified,
                images_removed: self.imgs_removed + self.nested.images_removed,
                paths_pruned: self.paths_pruned + self.nested.paths_pruned,
                xobjects_specialized: self.specialized + self.nested.xobjects_specialized,
                ..RedactionReport::default()
            },
            scope: self.scope,
        }
    }

    /// Notes that every marked-content sequence open now lost or changed a
    /// mark, so the structure elements that own them lose their strings.
    fn touch_marked(&mut self) {
        let images = self.images;
        for seq in &mut self.marked {
            self.scope.mcids.extend(seq.mcid);
            if seq.tainted {
                continue;
            }
            seq.tainted = true;
            let Some((place, named)) = &seq.strings else { continue };
            self.scope.tainted_marked.insert(*place);
            let Some(name) = named else { continue };
            self.scope.lost = true;
            if self.scope.properties.iter().any(|copy| copy.source == *name) {
                continue;
            }
            if let Some(list) = images.properties.get(name) {
                self.scope.properties.push(PropertyCopy {
                    name: property_copy_name(images, name),
                    source: name.clone(),
                    dict: list.without_strings(),
                });
            }
        }
    }

    /// The place and the /Properties name of a `BDC` that carries
    /// [`MARKED_STRINGS`], counted among such `BDC`s; `None` for any other.
    fn marked_strings(&mut self, properties: &Object) -> Option<(u32, Option<String>)> {
        let named = match properties {
            Object::Dictionary(dict) => {
                if !MARKED_STRINGS.iter().any(|key| dict.contains_key(*key)) {
                    return None;
                }
                None
            },
            Object::Name(name) => {
                if !self.images.properties.get(name.as_str()).is_some_and(PropertyList::has_strings) {
                    return None;
                }
                Some(name.clone())
            },
            _ => return None,
        };
        let place = self.strings_seen;
        self.strings_seen += 1;
        Some((place, named))
    }

    /// The `BDC` the plan writes in place of the one just read: its strings
    /// dropped from an inline list, a named list replaced by its copy.
    fn rewrite_marked(&self, tag: &str, properties: &Object) -> Option<Operator> {
        let plan = self.marked_plan?;
        let (place, named) = self.marked.last()?.strings.as_ref()?;
        if !plan.contains(place) {
            return None;
        }
        let properties = match (properties, named) {
            (Object::Dictionary(dict), None) => {
                let mut dict = dict.clone();
                for key in MARKED_STRINGS {
                    dict.remove(key);
                }
                Object::Dictionary(dict)
            },
            (_, Some(name)) => Object::Name(property_copy_name(self.images, name)),
            _ => return None,
        };
        Some(Operator::BeginMarkedContentDict {
            tag: tag.to_string(),
            properties: Box::new(properties),
        })
    }

    /// Notes that a named list is still used by a sequence that lost nothing.
    fn keep_properties_of(&mut self, seq: &MarkedSeq) {
        if let (false, Some((_, Some(name)))) = (seq.tainted, &seq.strings) {
            self.scope.used.add_properties(name);
        }
    }

    /// A resource name for a copy of `name`, not one the stream's resources
    /// or the copies queued so far already hold: the first `name_rN` past
    /// the names made.
    fn fresh_name(&mut self, name: &str) -> String {
        let stem = name.trim_start_matches('/');
        loop {
            let candidate = format!("{stem}_r{}", self.names_made);
            self.names_made += 1;
            let taken = self.images.images.contains_key(&candidate)
                || self.images.forms.contains_key(&candidate)
                || self.images.meshes.contains_key(&candidate)
                || self.images.patterns.contains_key(&candidate)
                || self.scope.placements.iter().any(|p| p.name == candidate)
                || self.scope.meshes.iter().any(|m| m.name == candidate)
                || self.scope.patterns.iter().any(|p| p.name == candidate)
                || self.scope.forms.iter().any(|f| f.name == candidate);
            if !taken {
                return candidate;
            }
        }
    }

    /// Writes one operator to `out` through the pass's byte buffer.
    fn emit<W: Write>(&mut self, out: &mut W, op: &Operator) -> Result<()> {
        self.bytes.clear();
        serialize_operator(&mut self.bytes, op);
        out.write_all(&self.bytes)?;
        Ok(())
    }

    /// Decides one image `Do` against the regions through the composed CTM:
    /// the placement queued, and `None` when the `Do` passes through (the
    /// kept one is written byte for byte; the caller re-serialises it).
    #[cfg(feature = "rendering")]
    fn decide_do(&mut self, source: ObjectRef, name: &str) -> Result<Option<Decision>> {
        use super::image_prune::ImageRedaction;
        let ctm = self.text.ctm();
        match classify_image_placement(&ctm, self.regions, self.opts.edge_padding) {
            ImageRedaction::Keep => Ok(None),
            ImageRedaction::DeleteFull => {
                self.imgs_removed += 1;
                self.scope.dropped_images.push(source);
                Ok(Some(Decision::Dropped))
            },
            ImageRedaction::Overwrite { u0, v0, u1, v1 } => {
                let key = rect_key(u0, v0, u1, v1);
                // The same image over the same covered rect shares one copy;
                // a different rect is a copy of its own.
                let shared = self
                    .copies
                    .get(&source.id)
                    .and_then(|m| m.iter().find(|(k, _)| **k == key))
                    .map(|(_, n)| n.clone());
                let copy_name = match shared {
                    Some(n) => n,
                    None => {
                        let copy_name = self.fresh_name(name);
                        let fills = self.region_fills(&ctm)?;
                        self.scope.placements.push(ImagePlacement {
                            name: copy_name.clone(),
                            source,
                            u0,
                            v0,
                            u1,
                            v1,
                            fills,
                        });
                        self.imgs_modified += 1;
                        self.copies
                            .entry(source.id)
                            .or_default()
                            .insert(key, copy_name.clone());
                        copy_name
                    },
                };
                Ok(Some(Decision::UsedAs(Operator::Do {
                    name: copy_name,
                })))
            },
        }
    }

    /// Decides one image `Do` in a build without rendering: an image that
    /// meets a region cannot be overwritten, so the pass refuses; one outside
    /// every region passes through.
    #[cfg(not(feature = "rendering"))]
    fn decide_do(&mut self, _source: ObjectRef, _name: &str) -> Result<Option<Decision>> {
        use super::image_prune::ImageRedaction;
        match classify_image_placement(&self.text.ctm(), self.regions, self.opts.edge_padding) {
            ImageRedaction::Keep => Ok(None),
            _ => Err(rendering_left_out("an image")),
        }
    }

    /// Decides one form `Do` through the composed matrix of the form and the
    /// CTM: outside its box the `Do` passes, inside it is dropped, and across
    /// it the form is redacted as a copy specialized for that matrix. A form
    /// the copy would leave as it is passes unchanged.
    fn decide_form(&mut self, source: ObjectRef, name: &str) -> Result<Option<Decision>> {
        let Some(loader) = self.loader else {
            return Err(Error::Unsupported(
                "a form is drawn but no form can be opened; refusing to redact a page whose \
                 forms cannot be read"
                    .to_string(),
            ));
        };
        let view = loader.view(source, self.dictionary.as_ref())?;
        let composed = view.matrix.multiply(&self.text.ctm());
        match classify(&view.bbox, &composed, self.regions, self.opts.edge_padding) {
            Classification::Outside => Ok(None),
            Classification::Inside => {
                self.paths_pruned += 1;
                self.scope.dropped_forms.push(source);
                Ok(Some(Decision::Dropped))
            },
            Classification::Straddle => {
                self.check_tiling()?;
                let gs = self.text.gstate();
                let style = LineStyle {
                    lw: Some(gs.line_width),
                    lj: Some(gs.line_join),
                    ml: Some(gs.miter_limit),
                    lc: Some(gs.line_cap),
                };
                let text = TextParameters::of(gs);
                let [tc, tw, tz, tl, ts] = text.bits();
                let state = [
                    tc,
                    tw,
                    tz,
                    tl,
                    ts,
                    gs.line_width.to_bits(),
                    gs.miter_limit.to_bits(),
                    u32::from(gs.line_join),
                    u32::from(gs.line_cap),
                ];
                let key = (copy_key(source, &composed), state);
                if let Some(shared) = self.form_names.get(&key) {
                    return Ok(Some(Decision::UsedAs(Operator::Do { name: shared.clone() })));
                }
                if self.active.contains(&source) {
                    return Err(Error::Unsupported(
                        "a form draws itself; refusing to redact a cycle of forms".to_string(),
                    ));
                }
                if self.active.len() >= MAX_FORM_DEPTH {
                    return Err(Error::Unsupported(format!(
                        "forms nest more than {MAX_FORM_DEPTH} deep; refusing to redact them"
                    )));
                }
                let mut active = self.active.clone();
                active.push(source);
                let inner = RedactPass::new(self.regions, self.opts, &*view.fonts, &view.resources)
                    .with_forms(loader)
                    .reading(&view)
                    .starting(composed, active, &style, &text)
                    .run_form(loader.content(source)?, &mut std::io::sink())?;
                if inner.is_unchanged() {
                    return Ok(None);
                }
                self.absorb(&inner.report);
                self.specialized += 1;
                let copy_name = self.fresh_name(name);
                self.form_names.insert(key, copy_name.clone());
                self.scope.forms.push(FormCopy {
                    name: copy_name.clone(),
                    source,
                    enclosing: self.dictionary.clone(),
                    ctm: composed,
                    style,
                    text,
                    scope: inner.scope,
                });
                Ok(Some(Decision::UsedAs(Operator::Do { name: copy_name })))
            },
        }
    }

    /// Refuses a soft mask whose form shows text, an image or a letter drawn as
    /// a path under a region: the mask is drawn as the shape of whatever is
    /// painted through it, and its form is not rewritten.
    fn check_mask(&mut self, mask: ObjectRef) -> Result<()> {
        let refusal = || {
            Error::Unsupported(
                "a soft mask shows text or a picture under a redaction box; refusing to redact a \
                 page whose mask would keep it"
                    .to_string(),
            )
        };
        let loader = self.loader.ok_or_else(refusal)?;
        let view = loader.view(mask, self.dictionary.as_ref())?;
        let composed = view.matrix.multiply(&self.text.ctm());
        if !self.masks_seen.insert(copy_key(mask, &composed)) {
            return Ok(());
        }
        if !classify(&view.bbox, &composed, self.regions, self.opts.edge_padding).is_affected() {
            return Ok(());
        }
        let shown = self.shows(mask, self.dictionary.clone(), 0)?;
        if !shown.picture && !shown.letters {
            return Ok(());
        }
        if self.active.len() >= MAX_FORM_DEPTH {
            return Err(refusal());
        }
        let mut active = self.active.clone();
        active.push(mask);
        let gs = self.text.gstate();
        let style = LineStyle { lw: None, lj: None, ml: None, lc: None };
        let mut inner = RedactPass::new(self.regions, self.opts, &*view.fonts, &view.resources)
            .with_forms(loader)
            .reading(&view)
            .starting(composed, active, &style, &TextParameters::of(gs));
        inner.process(loader.content(mask)?, &mut std::io::sink())?;
        let letters = inner.letters_cut;
        let inner = inner.finish();
        let report = &inner.report;
        if report.glyphs_removed + report.images_modified + report.images_removed + letters > 0
            || inner.scope.lost
        {
            return Err(refusal());
        }
        Ok(())
    }

    /// Follows which tiling pattern fills and which strokes, in the graphics
    /// state `q` saves.
    fn track_tiling(&mut self, op: &Operator) {
        let tiling = |name: &Option<Box<String>>| {
            name
                .as_ref()
                .filter(|name| {
                    self.images.tilings.contains_key(name.as_str())
                        || self.images.unread_patterns.contains(name.as_str())
                })
                .map(|name| (**name).clone())
        };
        match op {
            Operator::SetFillColorN { name, .. } => {
                let name = tiling(name);
                self.text.set_tilings(Some(name), None);
            },
            Operator::SetStrokeColorN { name, .. } => {
                let name = tiling(name);
                self.text.set_tilings(None, Some(name));
            },
            Operator::SetFillRgb { .. }
            | Operator::SetFillGray { .. }
            | Operator::SetFillCmyk { .. }
            | Operator::SetFillColor { .. }
            | Operator::SetFillColorSpace { .. } => self.text.set_tilings(Some(None), None),
            Operator::SetStrokeRgb { .. }
            | Operator::SetStrokeGray { .. }
            | Operator::SetStrokeCmyk { .. }
            | Operator::SetStrokeColor { .. }
            | Operator::SetStrokeColorSpace { .. } => self.text.set_tilings(None, Some(None)),
            _ => {},
        }
    }

    /// Refuses a mark that lost something to a region while a pattern that shows
    /// text or a picture paints it: the pattern's cell is not rewritten. A cell
    /// of paths repeats what a region hides unless one cell is as large as the
    /// region, and then a letter among them is refused.
    fn check_tiling(&mut self) -> Result<()> {
        let refusal = |what: &str| {
            Err(Error::Unsupported(format!(
                "a pattern that {what} is painted under a redaction box; refusing to redact a \
                 page whose pattern would keep it"
            )))
        };
        let gs = self.text.gstate();
        let named: Vec<String> = [&gs.fill_pattern_name, &gs.stroke_pattern_name]
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        for name in named {
            if self.images.unread_patterns.contains(&name) {
                return refusal("paints a picture or cannot be read");
            }
            let Some(tiling) = self.images.tilings.get(&name).copied() else { continue };
            let shown = self.shows(tiling.reference, self.dictionary.clone(), 0)?;
            if shown.picture {
                return refusal("shows text or an image");
            }
            if shown.letters && self.a_cell_hides_a_region(&tiling) {
                return refusal("draws letters");
            }
        }
        Ok(())
    }

    /// Whether one cell of `tiling` is as large as a region.
    fn a_cell_hides_a_region(&self, tiling: &Tiling) -> bool {
        let Some([x, y]) = tiling.step else { return true };
        let length = |a: f32, b: f32| (a * a + b * b).sqrt();
        let (x, y) = (x * length(self.base.a, self.base.b), y * length(self.base.c, self.base.d));
        !x.is_finite()
            || !y.is_finite()
            || self.regions.regions.iter().any(|region| {
                let [x0, y0, x1, y1] = region.bbox;
                (x1 - x0).abs() <= x && (y1 - y0).abs() <= y
            })
    }

    /// What the content of `stream` (a pattern's cell, a mask's form) shows,
    /// itself or in a form it draws. A stream that cannot be read is taken to
    /// show a picture.
    fn shows(&mut self, stream: ObjectRef, enclosing: Option<Object>, depth: usize) -> Result<Shown> {
        const PICTURE: Shown = Shown { picture: true, letters: true };
        if let Some(known) = self.shown_streams.get(&stream.id) {
            return Ok(*known);
        }
        let Some(loader) = self.loader else { return Ok(PICTURE) };
        if depth > MAX_FORM_DEPTH {
            return Ok(PICTURE);
        }
        // A stream met again below itself adds nothing to its own answer.
        self.shown_streams.insert(stream.id, Shown::default());
        let mut found = Shown::default();
        let mut drawn = Vec::new();
        let mut shadings = Vec::new();
        let mut path = Vec::new();
        let mut content = loader.content(stream)?;
        for op in content.by_ref() {
            crate::cancel::poll()?;
            match op {
                Ok(
                    Operator::Tj { .. }
                    | Operator::TJ { .. }
                    | Operator::Quote { .. }
                    | Operator::DoubleQuote { .. }
                    | Operator::InlineImage { .. },
                )
                | Err(_) => {
                    found = PICTURE;
                    break;
                },
                Ok(Operator::Do { name }) => drawn.push(name),
                Ok(Operator::PaintShading { name }) => shadings.push(name),
                Ok(op) if is_path_op(&op) => path.push(op),
                Ok(op) if paint_of(&op).is_some() => {
                    let clips = path.iter().any(|op| {
                        matches!(op, Operator::ClipNonZero | Operator::ClipEvenOdd)
                    });
                    let paints = clips || !matches!(op, Operator::EndPath);
                    found.letters |= paints && can_be_a_letter(&path);
                    path.clear();
                },
                Ok(_) => {},
            }
        }
        found.picture |= !content.damage().is_clean();
        if !found.picture && !(drawn.is_empty() && shadings.is_empty()) {
            let resources = loader.resources(stream, enclosing.as_ref())?;
            found.picture |= shadings.iter().any(|name| {
                resources.pictures.contains_key(name)
                    || resources.unread_shadings.contains(name)
                    || resources.meshes.contains_key(name)
            });
            for name in drawn {
                if resources.unread.contains(&name) || resources.images.contains_key(&name) {
                    found.picture = true;
                } else if let Some(form) = resources.forms.get(&name) {
                    // A form below without resources is read as the cell's own.
                    let below = self.shows(*form, enclosing.clone(), depth + 1)?;
                    found.picture |= below.picture;
                    found.letters |= below.letters;
                }
            }
        }
        self.shown_streams.insert(stream.id, found);
        Ok(found)
    }

    /// Adds the counts of a form copy's pass to this stream's totals.
    fn absorb(&mut self, report: &RedactionReport) {
        self.nested.glyphs_removed += report.glyphs_removed;
        self.nested.bytes_removed += report.bytes_removed;
        self.nested.images_modified += report.images_modified;
        self.nested.images_removed += report.images_removed;
        self.nested.paths_pruned += report.paths_pruned;
        self.nested.xobjects_specialized += report.xobjects_specialized;
        self.nested.fonts_scrubbed += report.fonts_scrubbed;
    }

    /// Refuses a `sh` that paints a picture, or what cannot be read, where a
    /// region may be. The clip it is drawn under is not asked: it may be wider
    /// than what the page shows of it.
    fn refuse_picture(&self, name: &str) -> Result<()> {
        let met = match self.images.pictures.get(name) {
            Some(place) => classify(place, &self.text.ctm(), self.regions, self.opts.edge_padding)
                .is_affected(),
            None => {
                self.images.unread_shadings.contains(name) && !self.regions.regions.is_empty()
            },
        };
        if met {
            return Err(Error::Unsupported(format!(
                "the shading /{name} paints a picture under a redaction box or cannot be read; \
                 refusing to redact a page that would keep it"
            )));
        }
        Ok(())
    }

    /// Decides a `sh` of the mesh `name` under the CTM: it passes when no
    /// primitive meets a region, is dropped when every one does, and
    /// otherwise names a copy without the primitives that do.
    #[cfg(feature = "rendering")]
    fn decide_shading(&mut self, name: &str) -> Result<Option<Decision>> {
        let images = self.images;
        self.refuse_picture(name)?;
        let Some(mesh) = images.meshes.get(name) else {
            return Ok(None);
        };
        let to_page = self.text.ctm();
        let found = meshes::filter(mesh, &to_page, self.regions, self.opts.edge_padding, &mut std::io::sink())?;
        if found.dropped == 0 {
            return Ok(None);
        }
        self.paths_pruned += 1;
        if found.kept == 0 {
            return Ok(Some(Decision::Dropped));
        }
        let index = self.mesh_copy(name, mesh.reference, to_page, found);
        Ok(Some(Decision::UsedAs(Operator::PaintShading {
            name: self.scope.meshes[index].name.clone(),
        })))
    }

    /// Decides a `sh` of the mesh `name` in a build without rendering: a mesh
    /// that may meet a region cannot be filtered, so the pass refuses; one
    /// outside every region passes.
    #[cfg(not(feature = "rendering"))]
    fn decide_shading(&mut self, name: &str) -> Result<Option<Decision>> {
        let images = self.images;
        self.refuse_picture(name)?;
        let Some(mesh) = images.meshes.get(name) else {
            return Ok(None);
        };
        meshes::refuse_if_met(mesh, &self.text.ctm(), self.regions, self.opts.edge_padding)?;
        Ok(None)
    }

    /// Decides a colour operator naming the pattern `name` in a build
    /// without rendering: a pattern whose mesh may meet a region refuses, any
    /// other passes.
    #[cfg(not(feature = "rendering"))]
    fn decide_pattern(
        &mut self,
        name: &str,
        _rename: impl FnOnce(String) -> Operator,
    ) -> Result<Option<Decision>> {
        let images = self.images;
        if let Some(pattern) = images.patterns.get(name) {
            let to_page = pattern.matrix.multiply(&self.base);
            meshes::refuse_if_met(&pattern.mesh, &to_page, self.regions, self.opts.edge_padding)?;
        }
        Ok(None)
    }

    /// Decides a colour operator naming the pattern `name`: a pattern whose
    /// mesh loses no primitive passes, any other names a copy of the pattern
    /// over a copy of the mesh, which may be empty. `rename` rebuilds the
    /// operator under the copy's name.
    #[cfg(feature = "rendering")]
    fn decide_pattern(
        &mut self,
        name: &str,
        rename: impl FnOnce(String) -> Operator,
    ) -> Result<Option<Decision>> {
        let images = self.images;
        let Some(pattern) = images.patterns.get(name) else {
            return Ok(None);
        };
        let to_page = pattern.matrix.multiply(&self.base);
        let found = meshes::filter(
            &pattern.mesh,
            &to_page,
            self.regions,
            self.opts.edge_padding,
            &mut std::io::sink(),
        )?;
        if found.dropped == 0 {
            return Ok(None);
        }
        let key = copy_key(pattern.reference, &to_page);
        let copy_name = match self.copy_names.get(&key) {
            Some(shared) => shared.clone(),
            None => {
                self.paths_pruned += 1;
                let mesh = self.mesh_copy(name, pattern.mesh.reference, to_page, found);
                let copy_name = self.fresh_name(name);
                self.copy_names.insert(key, copy_name.clone());
                self.scope.patterns.push(PatternCopy {
                    name: copy_name.clone(),
                    source: pattern.reference,
                    mesh,
                });
                self.specialized += 1;
                copy_name
            },
        };
        Ok(Some(Decision::UsedAs(rename(copy_name))))
    }

    /// The index in the scope of the copy of the mesh `source` filtered under
    /// `to_page`, made if the stream has none yet.
    #[cfg(feature = "rendering")]
    fn mesh_copy(
        &mut self,
        stem: &str,
        source: ObjectRef,
        to_page: Matrix,
        found: crate::rendering::mesh_shading::MeshFilter,
    ) -> usize {
        let key = copy_key(source, &to_page);
        if let Some(&index) = self.mesh_copies.get(&key) {
            return index;
        }
        let name = self.fresh_name(stem);
        self.scope.meshes.push(MeshCopy {
            name,
            source,
            to_page,
            kept: found.kept,
            dropped: found.dropped,
        });
        self.specialized += 1;
        self.mesh_copies.insert(key, self.scope.meshes.len() - 1);
        self.scope.meshes.len() - 1
    }

    /// Every region that meets the placement through `ctm`, as its covered
    /// rect in image u/v space and the overlay fill it carries; first hit
    /// wins for a pixel.
    #[cfg(feature = "rendering")]
    fn region_fills(&self, ctm: &Matrix) -> Result<Vec<([f32; 4], [f32; 3])>> {
        let Some(inv) = invert_affine(ctm) else {
            // The mapping is unreliable: the whole unit square is under one
            // fill, the same over-redaction the classifier's own singular
            // case takes (never under-redact).
            return Ok(vec![(
                [0.0, 0.0, 1.0, 1.0],
                resolved_fill(&self.regions.regions[0], self.opts).unwrap_or([0.0, 0.0, 0.0]),
            )]);
        };
        let unit = crate::geometry::Rect::from_points(0.0, 0.0, 1.0, 1.0);
        let footprint = super::classify::transform_bbox(&unit, ctm);
        let clamp01 = |v: f32| v.clamp(0.0, 1.0);
        let mut out = Vec::new();
        for (index, region) in self.regions.regions.iter().enumerate() {
            let padded = region.padded_rect(self.opts.edge_padding);
            if !padded.intersects(&footprint) {
                continue;
            }
            let mut u0 = f32::INFINITY;
            let mut v0 = f32::INFINITY;
            let mut u1 = f32::NEG_INFINITY;
            let mut v1 = f32::NEG_INFINITY;
            for (px, py) in [
                (padded.left(), padded.top()),
                (padded.right(), padded.top()),
                (padded.right(), padded.bottom()),
                (padded.left(), padded.bottom()),
            ] {
                let p = inv.transform_point(px, py);
                u0 = u0.min(p.x);
                v0 = v0.min(p.y);
                u1 = u1.max(p.x);
                v1 = v1.max(p.y);
            }
            out.push((
                [clamp01(u0), clamp01(v0), clamp01(u1), clamp01(v1)],
                self.region_fill(index),
            ));
        }
        Ok(out)
    }

    /// The overlay colour a region redacts under: the mark's `/IC` colour,
    /// else the configured default when overlay drawing is on, else black —
    /// the plan's "else sample zero" for the pixels a mark of no colour
    /// covers.
    #[cfg(feature = "rendering")]
    fn region_fill(&self, region: usize) -> [f32; 3] {
        resolved_fill(&self.regions.regions[region], self.opts).unwrap_or([0.0, 0.0, 0.0])
    }

    /// Decides one inline image in a build without rendering: as
    /// [`Self::decide_do`], an inline image that meets a region refuses.
    #[cfg(not(feature = "rendering"))]
    fn decide_inline(
        &mut self,
        _dict: &std::collections::HashMap<String, Object>,
        _data: &[u8],
    ) -> Result<Option<Decision>> {
        use super::image_prune::ImageRedaction;
        match classify_image_placement(&self.text.ctm(), self.regions, self.opts.edge_padding) {
            ImageRedaction::Keep => Ok(None),
            _ => Err(rendering_left_out("an inline image")),
        }
    }

    /// Decides one inline image: decode it whole (they are small), fill the
    /// covered pixels, re-emit the bytes the copy stores. The re-emit is
    /// raw when the source was, Flate when it was filtered.
    #[cfg(feature = "rendering")]
    fn decide_inline(
        &mut self,
        dict: &std::collections::HashMap<String, Object>,
        data: &[u8],
    ) -> Result<Option<Decision>> {
        use super::image_prune::ImageRedaction;
        let ctm = self.text.ctm();
        match classify_image_placement(&ctm, self.regions, self.opts.edge_padding) {
            ImageRedaction::Keep => Ok(None),
            ImageRedaction::DeleteFull => {
                self.imgs_removed += 1;
                Ok(Some(Decision::Dropped))
            },
            ImageRedaction::Overwrite { u0, v0, u1, v1 } => {
                let fills = self.region_fills(&ctm)?;
                let filled = fill_inline(dict, data, u0, v0, u1, v1, &fills)?;
                self.inline_modified += 1;
                Ok(Some(Decision::UsedAs(Operator::InlineImage {
                    dict: Box::new(filled.0),
                    data: filled.1,
                })))
            },
        }
    }
}

fn unsupported_font() -> Error {
    Error::Unsupported(
        "the page shows text in a font the engine cannot place glyph by glyph (a composite \
         encoding, a Type 3 matrix or box, an embedded program it cannot read, or a width it does \
         not state); refusing rather than risk leaving recoverable text"
            .to_string(),
    )
}

/// The refusal of a build without rendering: image and mesh redaction need
/// the codecs and the mesh reader that only rendering carries.
#[cfg(not(feature = "rendering"))]
pub(crate) fn rendering_left_out(what: &str) -> Error {
    Error::Unsupported(format!(
        "{}; refusing to redact a page where {what} meets a redaction box",
        crate::host::left_out::left_out("image and mesh redaction", "render")
    ))
}

/// An inline image's covered pixels filled: `(dict, data)` in the re-emitted
/// form. The pixels decode through the extractor the renderer paints them
/// with, the fill is the overlay colour the region under a pixel carries,
/// and the copy is the raster's own bytes: DeviceGray or DeviceRGB at 8
/// bits, `/Decode` dropped (the samples are the physical colour now), a raw
/// byte stream when the source was raw and a Flate one when it was filtered.
#[cfg(feature = "rendering")]
fn fill_inline(
    dict: &HashMap<String, Object>,
    data: &[u8],
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
    fills: &[([f32; 4], [f32; 3])],
) -> Result<(HashMap<String, Object>, Vec<u8>)> {
    let expanded = crate::extractors::images::expand_inline_image_dict(dict.clone());
    let filtered = !crate::object::extract_filter_names(expanded.get("Filter").unwrap_or(&Object::Null))
        .is_empty();
    let synthetic = Object::stream(expanded, bytes::Bytes::from(data.to_vec()));
    let image = crate::extractors::images::extract_image_from_xobject_at(
        None,
        &synthetic,
        None,
        None,
        None,
    )?;
    let dynamic = image.to_dynamic_image()?;
    let (w, h) = (dynamic.width(), dynamic.height());
    let (space, pixels) = match &dynamic {
        image::DynamicImage::ImageLuma8(plain) => ("DeviceGray", plain.to_vec()),
        other => ("DeviceRGB", other.to_rgb8().to_vec()),
    };
    let channels: usize = match space {
        "DeviceGray" => 1,
        _ => 3,
    };
    let (x0, x1, y0, y1) = covered_span(u0, v0, u1, v1, w, h);
    let mut out = pixels;
    let luma = |rgb: [f32; 3]| (0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2]).clamp(0.0, 1.0);
    for y in y0..y1 {
        for x in x0..x1 {
            let u = (x as f64 + 0.5) / w as f64;
            let v = 1.0 - (y as f64 + 0.5) / h as f64;
            // ── pdf_manipulator patch: the last region in drawing order is drawn on top ──
            let Some((_, rgb)) = fills.iter().rev().find(|(rect, _)| {
                let [ru0, rv0, ru1, rv1] = rect;
                f64::from(*ru0) <= u
                    && u < f64::from(*ru1)
                    && f64::from(*rv0) <= v
                    && v < f64::from(*rv1)
            }) else {
                continue;
            };
            // ── end pdf_manipulator patch ──
            let at = (y * w as usize + x) * channels;
            if channels == 1 {
                out[at] = (luma(*rgb) * 255.0).round() as u8;
            } else {
                out[at] = (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8;
                out[at + 1] = (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8;
                out[at + 2] = (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    }
    // The copy's dictionary names only what its raster needs: the size, the
    // colour space, 8 bits and its filter. The source's /Decode does not
    // carry over, since the samples are the physical colour now.
    let mut out_dict = HashMap::new();
    out_dict.insert("W".to_string(), Object::Integer(u64::from(w) as i64));
    out_dict.insert("H".to_string(), Object::Integer(u64::from(h) as i64));
    out_dict.insert("BPC".to_string(), Object::Integer(8));
    out_dict.insert("CS".to_string(), Object::Name(space.to_string()));
    if filtered {
        out_dict.insert("F".to_string(), Object::Name("FlateDecode".to_string()));
        let encoded = crate::host::images::encode::encode_flate_predicted(
            &out,
            w,
            h,
            u8::try_from(channels).map_err(|_| Error::Image("inline image channels".to_string()))?,
        )?;
        Ok((out_dict, encoded.bytes))
    } else {
        Ok((out_dict, out))
    }
}


