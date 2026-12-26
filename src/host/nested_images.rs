//! Images inside form XObjects: where a page draws them, and the edit that
//! moves one without touching the form the other pages draw.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! [`walk`] reads a page's operators and, at each `Do` of a form, the form's,
//! composing the transforms. A page with staged moves is read as the save
//! will write it ([`walk_edited`]). A form is named by its path: the resource names
//! that lead from the page to it. An edit of an image in a form is made on
//! copies: the page draws a copy of each form on the path, the last copy holds
//! the moved image, and the forms every other page draws stay as they are.
//! A form drawn more than once on the page, or reached by one path from
//! several `Do`s, is one form: the edit shows in every draw of it on that page.

use super::image_mods::{damaged, drawn_box, ImageModStage, Moved, Stage};
use super::{DocumentEditor, ImageModification};
use crate::document::PdfDocument;
use crate::error::{Error, Result};
use crate::host::content::InlineImages;
use crate::host::images::inventory::{inherited_resources, xobject_dict};
use crate::host::images::walk::{draws, Draw, FormKey, Visitor, Walker, IDENTITY, M};
use crate::object::{Object, ObjectRef};
use std::collections::HashMap;
use std::rc::Rc;


/// The deepest chain of forms a page's images are looked for in.
const MAX_DEPTH: usize = 8;

/// The most bytes of the content of one form an edit writes.
const MAX_FORM_BYTES: usize = 16 * 1024 * 1024;

/// One image drawn on a page, in the page's own content or through forms.
pub(super) struct Placement {
    /// The resource names of the forms between the page and the image.
    pub path: Vec<String>,
    /// The image's resource name in the content that draws it.
    pub name: String,
    /// The transform it is drawn with, in page space.
    pub matrix: M,
}

/// A form a page draws, found by its path.
pub(super) struct FormEntry {
    pub form: ObjectRef,
    /// Where the form's own space sits in page space where it is first drawn:
    /// its `/Matrix` composed with the transform in force at its `Do`.
    pub ctm: M,
    /// The resources its content is read with: its own, else its parent's.
    pub resources: HashMap<String, Object>,
}

#[derive(Default)]
pub(super) struct Walk {
    pub placements: Vec<Placement>,
    pub forms: HashMap<Vec<String>, FormEntry>,
}

/// Every image the page `page_index` (a source page) draws, and every form it
/// draws on the way to one.
pub(super) fn walk(source: &PdfDocument, page_index: usize) -> Result<Walk> {
    walk_edited(source, page_index, Staged::default())
}

/// The moves of a page that are staged and not yet saved.
#[derive(Default, Clone, Copy)]
struct Staged<'a> {
    /// The editor that holds the moves, which reads the page as it stages it.
    editor: Option<&'a DocumentEditor>,
    /// The moves of the images the page's own content draws.
    page: Option<&'a HashMap<String, ImageModification>>,
    /// The moves of the images drawn by the form at each path.
    forms: Option<&'a HashMap<Vec<String>, HashMap<String, ImageModification>>>,
}

/// [`walk`] over the content the save writes for `staged`: a content with a
/// move is rewritten and read, every other one is read from the source.
fn walk_edited(source: &PdfDocument, page_index: usize, staged: Staged<'_>) -> Result<Walk> {
    let page_ref = source.get_page_ref(page_index)?;
    let resources = match staged.editor {
        Some(editor) => editor.page_resources_staged(&editor.staged_page(page_index)?, page_ref)?,
        None => inherited_resources(source, page_ref)?.unwrap_or_default(),
    };
    let resources = Rc::new(resources);
    let operators = match staged.editor {
        Some(editor) => editor.staged_page_operators(page_index)?,
        None => source.page_operators(page_index)?,
    };
    let page = match staged.page {
        Some(mods) => {
            draws(source, Moved::new(operators, Stage::new(mods, IDENTITY)), &resources, None, false, false)?
        },
        None => draws(source, operators, &resources, None, false, false)?,
    };
    let mut listing = Listing { source, staged, out: Walk::default() };
    Walker::new(source, MAX_DEPTH, false, false).walk(&page, &resources, &mut listing)?;
    Ok(listing.out)
}

/// The content of the form `form`, whose space sits at `ctm` in page space,
/// with `mods` applied: what the copy of the form holds. The copy is held to be
/// staged, so writing it stops at the limit, not after it.
fn moved_form_content(
    source: &PdfDocument,
    form: ObjectRef,
    ctm: M,
    mods: &HashMap<String, ImageModification>,
    path: &[String],
) -> Result<Vec<u8>> {
    let mut content = Limited { bytes: Vec::new(), path };
    {
        let mut stage = ImageModStage::within(mods, &mut content, ctm);
        let mut ops = source.form_operators(form)?.with_inline_images(InlineImages::Collect);
        let mut stride = crate::cancel::Stride::job();
        for item in ops.by_ref() {
            stride.tick()?;
            stage.push(&item?).map_err(crate::encryption::stream::from_io)?;
        }
        if !ops.damage().is_clean() {
            return Err(damaged());
        }
        stage.finish().map_err(crate::encryption::stream::from_io)?;
    }
    Ok(content.bytes)
}

/// A form's copy, refused as soon as it passes [`MAX_FORM_BYTES`].
struct Limited<'a> {
    bytes: Vec<u8>,
    path: &'a [String],
}

impl std::io::Write for Limited<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.bytes.len() + buf.len() > MAX_FORM_BYTES {
            return Err(std::io::Error::other(Error::Unsupported(format!(
                "the form {:?} is larger than {MAX_FORM_BYTES} bytes once its image is moved",
                self.path
            ))));
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn number(object: &Object) -> Option<f32> {
    match object {
        Object::Integer(i) => Some(*i as f32),
        Object::Real(r) => Some(*r as f32),
        _ => None,
    }
}


/// The editor's listing over the shared walk: the placements, the forms on the
/// way to them, and a moved form read as the save writes it.
struct Listing<'a, 's> {
    source: &'a PdfDocument,
    staged: Staged<'s>,
    out: Walk,
}

impl Visitor for Listing<'_, '_> {
    fn image(
        &mut self,
        path: &[String],
        name: &str,
        _target: &Object,
        matrix: M,
        _resources: &Rc<HashMap<String, Object>>,
    ) -> Result<()> {
        self.out.placements.push(Placement { path: path.to_vec(), name: name.to_string(), matrix });
        Ok(())
    }

    fn inline(
        &mut self,
        _dict: &HashMap<String, Object>,
        _data: &[u8],
        _matrix: M,
        _resources: &Rc<HashMap<String, Object>>,
    ) -> Result<()> {
        Ok(())
    }

    fn entering(
        &mut self,
        path: &[String],
        key: FormKey,
        ctm: M,
        resources: &Rc<HashMap<String, Object>>,
    ) -> Result<Option<Vec<Draw>>> {
        // A copy is written once, against the transform of the first draw of
        // its path.
        let first = self
            .out
            .forms
            .entry(path.to_vec())
            .or_insert_with(|| FormEntry { form: key.0, ctm, resources: (**resources).clone() })
            .ctm;
        let Some(mods) = self.staged.forms.and_then(|forms| forms.get(path)) else {
            return Ok(None);
        };
        let moved = Moved::new(self.source.form_operators(key.0)?, Stage::new(mods, first));
        draws(self.source, moved, resources, key.1, false, false).map(Some)
    }
}

/// An image a page draws, with the forms it is drawn through.
#[derive(Debug, Clone)]
pub struct ImagePlacement {
    /// The resource names of the forms between the page and the image; empty
    /// for an image the page's own content draws.
    pub form_path: Vec<String>,
    /// The image's resource name in the content that draws it.
    pub name: String,
    /// The box of what is drawn, in page space: x, y, width, height.
    pub bounds: [f32; 4],
    /// The transform the image is drawn with, in page space.
    pub matrix: [f32; 6],
}

/// The edits of one page's nested images: a copy of each form on the paths
/// edited, and the moves of the images in the form at each path.
#[derive(Default, Clone)]
pub(super) struct NestedEdits {
    /// The object id of the copy of the form at each path.
    copies: HashMap<Vec<String>, u32>,
    /// The moves of the images drawn by the form at each path.
    mods: HashMap<Vec<String>, HashMap<String, ImageModification>>,
}

impl DocumentEditor {
    /// The images `page` draws, through its forms too, each with its path and
    /// its placement in page space. A `Do` that names a form or anything but an
    /// image is not listed.
    pub(crate) fn get_page_image_placements(&mut self, page: usize) -> Result<Vec<ImagePlacement>> {
        if page >= self.current_page_count() {
            return Err(Error::InvalidPdf(format!("Page index {} out of range", page)));
        }
        let (source_page, _) = self.source_page(page, "reading images")?;
        let staged = Staged {
            editor: Some(self),
            page: self.image_modifications.get(&source_page),
            forms: self.nested_image_edits.get(&source_page).map(|edits| &edits.mods),
        };
        let mut placements = walk_edited(&self.source, source_page, staged)?.placements;
        // What a redaction applied takes out is gone for the session too, though
        // the page is written without it only at the save. It is decided where
        // the image stood before it was moved, as the save decides it.
        if let Some((regions, padding)) = self.redacted_regions(source_page) {
            use crate::redaction::image_prune::{classify_image_placement, ImageRedaction};
            let before = walk(&self.source, source_page)?.placements;
            let mut at = before.iter();
            placements.retain(|_| {
                at.next().is_none_or(|placed| {
                    let [a, b, c, d, e, f] = placed.matrix;
                    let matrix = crate::content::graphics_state::Matrix { a, b, c, d, e, f };
                    !matches!(
                        classify_image_placement(&matrix, regions, padding),
                        ImageRedaction::DeleteFull
                    )
                })
            });
        }
        Ok(placements
            .into_iter()
            .map(|p| ImagePlacement {
                form_path: p.path,
                name: p.name,
                bounds: drawn_box(p.matrix),
                matrix: p.matrix,
            })
            .collect())
    }

    /// Moves and resizes the image `name` drawn by the form at `path` on
    /// `page`, in page space. The page then draws copies of the forms on the
    /// path; the originals stay for every other page.
    pub(crate) fn set_nested_image_bounds(
        &mut self,
        page: usize,
        path: &[String],
        name: &str,
        bounds: [f32; 4],
    ) -> Result<()> {
        if page >= self.current_page_count() {
            return Err(Error::InvalidPdf(format!("Page index {} out of range", page)));
        }
        let (source_page, _) = self.source_page(page, "editing an image")?;
        let walked = walk(&self.source, source_page)?;
        if let (Some(page), Some(first)) = (self.redacted_pages.get(&source_page), path.first()) {
            let form = walked.forms.get(std::slice::from_ref(first)).map(|entry| entry.form);
            if form.is_some_and(|form| page.scope.forms.iter().any(|copy| copy.source == form)) {
                return Err(rewritten(first));
            }
        }
        if !walked.placements.iter().any(|p| p.path == path && p.name == name) {
            return Err(Error::InvalidOperation(format!(
                "page {page} draws no image {name:?} through the forms {path:?}"
            )));
        }
        let mut edits = self.nested_image_edits.remove(&source_page).unwrap_or_default();
        for len in 1..=path.len() {
            let at = path[..len].to_vec();
            if !edits.copies.contains_key(&at) {
                let id = self.alloc_id();
                edits.copies.insert(at, id);
            }
        }
        edits.mods.entry(path.to_vec()).or_default().insert(
            name.to_string(),
            ImageModification {
                x: Some(bounds[0]),
                y: Some(bounds[1]),
                width: Some(bounds[2]),
                height: Some(bounds[3]),
            },
        );
        let staged = self.stage_nested_copies(&walked, &edits);
        self.nested_image_edits.insert(source_page, edits);
        staged?;
        self.edit.record_edit();
        Ok(())
    }

    /// Writes the copy of every form of `edits` into the staged objects: the
    /// original's dictionary with the copies of its children in its resources,
    /// and its content as it was, or with the images moved.
    fn stage_nested_copies(&mut self, walked: &Walk, edits: &NestedEdits) -> Result<()> {
        for (path, id) in &edits.copies {
            let entry = walked.forms.get(path).ok_or_else(|| {
                Error::InvalidPdf(format!("the form {path:?} is no longer drawn by the page"))
            })?;
            let original = self.source.load_object(entry.form)?;
            let Object::Stream { dict, body } = &original else {
                return Err(Error::InvalidPdf("a form XObject is not a stream".into()));
            };
            let mut dict = dict.clone();
            let children: Vec<(String, u32)> = edits
                .copies
                .iter()
                .filter(|(at, _)| at.len() == path.len() + 1 && at[..path.len()] == path[..])
                .map(|(at, child)| (at[path.len()].clone(), *child))
                .collect();
            if !children.is_empty() {
                let mut resources = entry.resources.clone();
                let mut xobjects = resources
                    .get("XObject")
                    .and_then(|x| xobject_dict(&self.source, x))
                    .unwrap_or_default();
                for (name, child) in children {
                    xobjects.insert(name, Object::Reference(ObjectRef::new(child, 0)));
                }
                resources.insert("XObject".to_string(), Object::Dictionary(xobjects));
                dict.insert("Resources".to_string(), Object::Dictionary(resources));
            }
            let staged = match edits.mods.get(path) {
                Some(mods) => {
                    let content = moved_form_content(&self.source, entry.form, entry.ctm, mods, path)?;
                    for key in ["Filter", "DecodeParms", "Length", "DL"] {
                        dict.remove(key);
                    }
                    Object::stream(dict, content)
                },
                None => Object::Stream { dict, body: body.clone() },
            };
            self.insert_modified(*id, staged);
        }
        Ok(())
    }

    /// The `/Resources` the page `source_page` is written with when it draws
    /// copies of forms: its own, with each first form of an edited path
    /// replaced by its copy. None when no nested image of the page is edited.
    pub(super) fn nested_page_resources(
        &self,
        source_page: usize,
        page: &HashMap<String, Object>,
    ) -> Result<Option<Object>> {
        let Some(edits) = self.nested_image_edits.get(&source_page) else {
            return Ok(None);
        };
        let page_ref = self.source.get_page_ref(source_page)?;
        let mut resources = self.page_resources_staged(page, page_ref)?;
        let mut xobjects = match resources.get("XObject") {
            Some(value) => self.staged_dict(value)?.unwrap_or_default(),
            None => HashMap::new(),
        };
        for (path, id) in &edits.copies {
            if let [first] = &path[..] {
                xobjects.insert(first.clone(), Object::Reference(ObjectRef::new(*id, 0)));
            }
        }
        resources.insert("XObject".to_string(), Object::Dictionary(xobjects));
        Ok(Some(Object::Dictionary(resources)))
    }

    /// `resources`, a redacted page's as the redaction rebuilt them, with the
    /// copies of the forms whose images were moved. A copy is made from the
    /// source's form, so a form the redaction rewrote cannot be drawn from one
    /// without bringing back what was removed: that is refused.
    pub(super) fn redacted_nested_resources(&self, source_page: usize, resources: Object) -> Result<Object> {
        let Some(edits) = self.nested_image_edits.get(&source_page) else {
            return Ok(resources);
        };
        let Object::Dictionary(mut resources) = resources else {
            return Err(Error::InvalidPdf("a redacted page's /Resources are not a dictionary".into()));
        };
        let page_ref = self.source.get_page_ref(source_page)?;
        let source = inherited_resources(&self.source, page_ref)?.unwrap_or_default();
        let source = source.get("XObject").and_then(|x| xobject_dict(&self.source, x)).unwrap_or_default();
        let mut xobjects = match resources.get("XObject") {
            Some(value) => self.staged_dict(value)?.unwrap_or_default(),
            None => HashMap::new(),
        };
        let reference = |of: &HashMap<String, Object>, name: &str| of.get(name).and_then(Object::as_reference);
        for (path, id) in &edits.copies {
            let [first] = &path[..] else { continue };
            if reference(&xobjects, first) != reference(&source, first) {
                return Err(Error::Unsupported(format!(
                    "the redaction of this page rewrote the form {first:?} whose image was moved; \
                     save the redaction first, then move the image"
                )));
            }
            xobjects.insert(first.clone(), Object::Reference(ObjectRef::new(*id, 0)));
        }
        resources.insert("XObject".to_string(), Object::Dictionary(xobjects));
        Ok(Object::Dictionary(resources))
    }

    /// Refuses a redaction of source page `source_page`, planned as `scope`,
    /// that rewrites a form whose image is moved: the save would have no copy
    /// to draw that does not bring back what was removed.
    pub(crate) fn refuse_redacting_moved_forms(
        &self,
        source_page: usize,
        scope: &crate::redaction::transform::Scope,
    ) -> Result<()> {
        let Some(edits) = self.nested_image_edits.get(&source_page) else {
            return Ok(());
        };
        let page_ref = self.source.get_page_ref(source_page)?;
        let resources = inherited_resources(&self.source, page_ref)?.unwrap_or_default();
        let forms = resources.get("XObject").and_then(|x| xobject_dict(&self.source, x)).unwrap_or_default();
        for path in edits.copies.keys() {
            let [first] = &path[..] else { continue };
            let form = forms.get(first).and_then(Object::as_reference);
            if form.is_some_and(|form| scope.forms.iter().any(|copy| copy.source == form)) {
                return Err(rewritten(first));
            }
        }
        Ok(())
    }

    /// The object `r` as the editor has it: staged, else the source's.
    fn staged_or_loaded(&self, r: ObjectRef) -> Result<Object> {
        match self.modified_objects.get(&r.id) {
            Some(staged) => Ok(staged.clone()),
            None => self.source.load_object(r),
        }
    }

    /// The dictionary `value` is or refers to, as the editor has it.
    fn staged_dict(&self, value: &Object) -> Result<Option<HashMap<String, Object>>> {
        let object = match value.as_reference() {
            Some(r) => self.staged_or_loaded(r)?,
            None => value.clone(),
        };
        Ok(object.as_dict().cloned())
    }

    /// The dictionary of source page `source_page` as the editor has it.
    pub(super) fn staged_page(&self, source_page: usize) -> Result<HashMap<String, Object>> {
        let page_ref = self.source.get_page_ref(source_page)?;
        let page = self.staged_or_loaded(page_ref)?;
        page.as_dict().cloned().ok_or_else(|| Error::InvalidPdf("page is not a dictionary".into()))
    }

    /// The `/Resources` of the page dictionary `page`, staged objects first,
    /// else the ones it inherits.
    pub(super) fn page_resources_staged(
        &self,
        page: &HashMap<String, Object>,
        page_ref: ObjectRef,
    ) -> Result<HashMap<String, Object>> {
        let own = match page.get("Resources") {
            Some(value) => self.staged_dict(value)?,
            None => inherited_resources(&self.source, page_ref)?,
        };
        Ok(own.unwrap_or_default())
    }

    /// The operators of the content source page `source_page` is written with,
    /// a stream another edit has staged read as staged.
    pub(crate) fn staged_page_operators(&self, source_page: usize) -> Result<PageOperators> {
        let page = self.staged_page(source_page)?;
        self.source
            .content_operators(source_page, page.get("Contents"), |r| self.staged_or_loaded(r))
    }
}

fn rewritten(form: &str) -> Error {
    Error::Unsupported(format!(
        "the redaction of this page rewrites the form {form:?}, whose image is moved: save one edit \
         before making the other"
    ))
}

/// The operators of a page's content.
pub(crate) type PageOperators = crate::host::content::Operators<crate::host::content::PartsReader>;
