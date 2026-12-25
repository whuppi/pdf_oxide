//! The one walk of what a content draws, through its forms: the listing of a
//! page's images, the reducer's inventory and the extractor all ask it.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! Each form's content is read once, however often it is drawn, and a form
//! that leads to no image is not entered. What is held, one entry a placement,
//! is bounded by [`MAX_PLACEMENTS`].

use std::collections::HashMap;
use std::rc::Rc;

use crate::content::operators::Operator;
use crate::document::PdfDocument;
use crate::error::{Error, Result};
use crate::host::images::inventory::xobject_dict;
use crate::object::{Object, ObjectRef};

/// A transform, row-vector convention: `a b c d e f`.
pub(crate) type M = [f32; 6];

pub(crate) const IDENTITY: M = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `m` applied first, then `n`.
pub(crate) fn mul(m: M, n: M) -> M {
    [
        m[0] * n[0] + m[1] * n[2],
        m[0] * n[1] + m[1] * n[3],
        m[2] * n[0] + m[3] * n[2],
        m[2] * n[1] + m[3] * n[3],
        m[4] * n[0] + m[5] * n[2] + n[4],
        m[4] * n[1] + m[5] * n[3] + n[5],
    ]
}

/// The most image placements a walk of one page holds. A file of a few
/// kilobytes can multiply forms into millions of them, so the list is bounded:
/// a placement takes about 130 to 400 bytes (the path of forms, the name, the
/// matrix), so this is 13 to 40 MB, several times that once it is on the wire
/// and in Dart. Inline images written on the page itself are not counted: the
/// size of its content bounds them.
pub(crate) const MAX_PLACEMENTS: usize = 100_000;

/// A form and whose `/Resources` its content is read with: its own, or an
/// ancestor's (`None` for the page's).
pub(crate) type FormKey = (ObjectRef, Option<ObjectRef>);

/// One draw of a content, with the transform in force at it in the content's
/// own space.
pub(crate) enum Draw {
    Image {
        name: String,
        target: Object,
        matrix: M,
    },
    Inline {
        dict: Box<HashMap<String, Object>>,
        data: Vec<u8>,
        matrix: M,
    },
    Form {
        name: String,
        key: FormKey,
        /// The form's `/Matrix` composed with the transform at its `Do`.
        matrix: M,
        resources: Rc<HashMap<String, Object>>,
    },
}

/// What a walk tells its caller.
pub(crate) trait Visitor {
    /// The image XObject `target`, drawn at `matrix` in page space through the
    /// forms at `path`.
    fn image(
        &mut self,
        path: &[String],
        name: &str,
        target: &Object,
        matrix: M,
        resources: &Rc<HashMap<String, Object>>,
    ) -> Result<()>;

    /// An inline image; only called when the walk lists them.
    fn inline(
        &mut self,
        dict: &HashMap<String, Object>,
        data: &[u8],
        matrix: M,
        resources: &Rc<HashMap<String, Object>>,
    ) -> Result<()>;

    /// The form at `path` is entered, placed at `ctm`; `Some` is the content to
    /// read in place of its own.
    fn entering(
        &mut self,
        path: &[String],
        key: FormKey,
        ctm: M,
        resources: &Rc<HashMap<String, Object>>,
    ) -> Result<Option<Vec<Draw>>>;
}

/// The draws of a content, read with `resources`. Inline images are kept only
/// when `inline` asks. A lenient read skips an operator that cannot be read.
pub(crate) fn draws(
    source: &PdfDocument,
    operators: impl Iterator<Item = Result<Operator>>,
    resources: &Rc<HashMap<String, Object>>,
    owner: Option<ObjectRef>,
    inline: bool,
    lenient: bool,
) -> Result<Vec<Draw>> {
    let xobjects = resources.get("XObject").and_then(|x| xobject_dict(source, x)).unwrap_or_default();
    let mut stride = crate::cancel::Stride::job();
    let mut ctm = IDENTITY;
    let mut saved: Vec<M> = Vec::new();
    let mut out = Vec::new();
    for op in operators {
        stride.tick()?;
        let op = match op {
            Ok(op) => op,
            Err(e @ Error::Io(_)) => return Err(e),
            Err(e) if !lenient => return Err(e),
            Err(_) => continue,
        };
        match op {
            Operator::SaveState => saved.push(ctm),
            Operator::RestoreState => {
                if let Some(state) = saved.pop() {
                    ctm = state;
                }
            },
            Operator::Cm { a, b, c, d, e, f } => ctm = mul([a, b, c, d, e, f], ctm),
            Operator::InlineImage { dict, data } if inline => {
                out.push(Draw::Inline { dict: Box::new((*dict).clone()), data, matrix: ctm });
            },
            Operator::Do { name } => {
                let Some(target) = xobjects.get(&name) else {
                    continue;
                };
                let Ok(object) = source.resolve_object(target) else {
                    continue;
                };
                let Some(dict) = object.as_dict() else {
                    continue;
                };
                match dict.get("Subtype").and_then(Object::as_name) {
                    Some("Image") => out.push(Draw::Image { name, target: target.clone(), matrix: ctm }),
                    Some("Form") => {
                        let Some(form) = target.as_reference() else {
                            continue;
                        };
                        let own = dict
                            .get("Resources")
                            .and_then(|r| source.resolve_object(r).ok())
                            .and_then(|r| r.as_dict().cloned());
                        let (owner, resources) = match own {
                            Some(own) => (Some(form), Rc::new(own)),
                            None => (owner, Rc::clone(resources)),
                        };
                        let matrix = mul(form_matrix(source, dict), ctm);
                        out.push(Draw::Form { name, key: (form, owner), matrix, resources });
                    },
                    _ => {},
                }
            },
            _ => {},
        }
    }
    Ok(out)
}

/// A form's `/Matrix`, the identity when it has none or a malformed one.
fn form_matrix(source: &PdfDocument, dict: &HashMap<String, Object>) -> M {
    let Some(Ok(array)) = dict.get("Matrix").map(|m| source.resolve_object(m)) else {
        return IDENTITY;
    };
    let Some(items) = array.as_array() else {
        return IDENTITY;
    };
    let numbers: Vec<f32> = items
        .iter()
        .filter_map(|o| match o {
            Object::Integer(i) => Some(*i as f32),
            Object::Real(r) => Some(*r as f32),
            _ => None,
        })
        .collect();
    match numbers[..] {
        [a, b, c, d, e, f] if items.len() == 6 => [a, b, c, d, e, f],
        _ => IDENTITY,
    }
}

#[cfg(test)]
thread_local! {
    /// The forms walks have read on this thread.
    pub(crate) static FORM_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The walk of one page.
pub(crate) struct Walker<'a> {
    source: &'a PdfDocument,
    /// The deepest chain of forms entered.
    depth: usize,
    inline: bool,
    lenient: bool,
    held: usize,
    looked: usize,
    read: HashMap<FormKey, Rc<Vec<Draw>>>,
    /// Whether a form, entered at a depth, leads to an image.
    leads: HashMap<(FormKey, usize), bool>,
    /// The draws of a form, entered at a depth, that are an image or lead to
    /// one, so a form drawn many times over is walked past its other draws once.
    relevant: HashMap<(FormKey, usize), Rc<Vec<usize>>>,
}

impl<'a> Walker<'a> {
    /// A walk that lists inline images when `inline`, entering at most `depth`
    /// forms deep. A lenient one skips what cannot be read instead of failing.
    pub(crate) fn new(source: &'a PdfDocument, depth: usize, inline: bool, lenient: bool) -> Self {
        Self {
            source,
            depth,
            inline,
            lenient,
            held: 0,
            looked: 0,
            read: HashMap::new(),
            leads: HashMap::new(),
            relevant: HashMap::new(),
        }
    }

    fn read(&mut self, key: FormKey, resources: &Rc<HashMap<String, Object>>) -> Result<Rc<Vec<Draw>>> {
        if let Some(found) = self.read.get(&key) {
            return Ok(Rc::clone(found));
        }
        #[cfg(test)]
        FORM_READS.with(|reads| reads.set(reads.get() + 1));
        let found = match self.source.form_operators(key.0) {
            Ok(operators) => draws(
                self.source,
                operators.with_mode(crate::host::content::Mode::Images),
                resources,
                key.1,
                self.inline,
                self.lenient,
            )?,
            Err(e @ Error::Io(_)) => return Err(e),
            Err(e) if !self.lenient => return Err(e),
            Err(e) => {
                log::warn!("Failed to decode Form XObject stream: {e}, skipping");
                Vec::new()
            },
        };
        let found = Rc::new(found);
        self.read.insert(key, Rc::clone(&found));
        Ok(found)
    }

    /// Whether the form `key`, entered below the forms in `open`, leads to an
    /// image; the second value says that a cycle cut the look short.
    fn leads_to_image(
        &mut self,
        key: FormKey,
        resources: &Rc<HashMap<String, Object>>,
        open: &mut Vec<ObjectRef>,
    ) -> Result<(bool, bool)> {
        if let Some(&known) = self.leads.get(&(key, open.len())) {
            return Ok((known, false));
        }
        self.looked += 1;
        if self.looked > MAX_PLACEMENTS {
            return Err(too_many());
        }
        let (mut found, mut cut) = (false, false);
        let list = self.read(key, resources)?;
        open.push(key.0);
        for draw in list.iter() {
            match draw {
                Draw::Image { .. } | Draw::Inline { .. } => found = true,
                Draw::Form { key, resources, .. } => {
                    if open.contains(&key.0) {
                        cut = true;
                    } else if open.len() < self.depth {
                        let (below, short) = self.leads_to_image(*key, resources, open)?;
                        found |= below;
                        cut |= short;
                    }
                },
            }
            if found {
                break;
            }
        }
        open.pop();
        if found || !cut {
            self.leads.insert((key, open.len()), found);
        }
        Ok((found, cut))
    }

    fn count(&mut self) -> Result<()> {
        self.held += 1;
        if self.held > MAX_PLACEMENTS {
            return Err(too_many());
        }
        Ok(())
    }

    /// The draws of the form `key`, whose content is `list`, that are an image
    /// or lead to one.
    fn relevant(&mut self, key: FormKey, list: &[Draw], open: &mut Vec<ObjectRef>) -> Result<Rc<Vec<usize>>> {
        if let Some(found) = self.relevant.get(&(key, open.len())) {
            return Ok(Rc::clone(found));
        }
        let (mut found, mut cut) = (Vec::new(), false);
        for (i, draw) in list.iter().enumerate() {
            let Draw::Form { key, resources, .. } = draw else {
                found.push(i);
                continue;
            };
            if open.contains(&key.0) || open.len() >= self.depth {
                continue;
            }
            let (leads, short) = self.leads_to_image(*key, resources, open)?;
            cut |= short;
            if leads {
                found.push(i);
            }
        }
        let found = Rc::new(found);
        if !cut {
            self.relevant.insert((key, open.len()), Rc::clone(&found));
        }
        Ok(found)
    }

    /// Walks `list`, the draws of a page's content, read with `resources`.
    pub(crate) fn walk(
        &mut self,
        list: &[Draw],
        resources: &Rc<HashMap<String, Object>>,
        visitor: &mut impl Visitor,
    ) -> Result<()> {
        let mut stride = crate::cancel::Stride::job();
        for draw in list {
            stride.tick()?;
            self.take(draw, IDENTITY, resources, &mut Vec::new(), &mut Vec::new(), visitor)?;
        }
        Ok(())
    }

    /// One draw of a content placed at `ctm`.
    fn take(
        &mut self,
        draw: &Draw,
        ctm: M,
        resources: &Rc<HashMap<String, Object>>,
        path: &mut Vec<String>,
        open: &mut Vec<ObjectRef>,
        visitor: &mut impl Visitor,
    ) -> Result<()> {
        match draw {
            Draw::Image { name, target, matrix } => {
                self.count()?;
                visitor.image(path, name, target, mul(*matrix, ctm), resources)
            },
            Draw::Inline { dict, data, matrix } => {
                if !path.is_empty() {
                    self.count()?;
                }
                visitor.inline(dict, data, mul(*matrix, ctm), resources)
            },
            Draw::Form { name, key, matrix, resources: own } => {
                if path.len() >= self.depth || open.contains(&key.0) || !self.leads_to_image(*key, own, open)?.0 {
                    return Ok(());
                }
                path.push(name.clone());
                let entered = self.enter(*key, own, mul(*matrix, ctm), path, open, visitor);
                path.pop();
                entered
            },
        }
    }

    fn enter(
        &mut self,
        key: FormKey,
        resources: &Rc<HashMap<String, Object>>,
        ctm: M,
        path: &mut Vec<String>,
        open: &mut Vec<ObjectRef>,
        visitor: &mut impl Visitor,
    ) -> Result<()> {
        let moved = visitor.entering(path, key, ctm, resources)?;
        open.push(key.0);
        let entered = (|| {
            let mut stride = crate::cancel::Stride::job();
            match &moved {
                Some(list) => {
                    for draw in list {
                        stride.tick()?;
                        self.take(draw, ctm, resources, path, open, visitor)?;
                    }
                },
                None => {
                    let list = self.read(key, resources)?;
                    for &i in self.relevant(key, &list, open)?.iter() {
                        stride.tick()?;
                        self.take(&list[i], ctm, resources, path, open, visitor)?;
                    }
                },
            }
            Ok(())
        })();
        open.pop();
        entered
    }
}

fn too_many() -> Error {
    crate::host::images::limit(format!("a page draws more than {MAX_PLACEMENTS} images"))
}
