//! What a destructive redaction scrubs beyond the page's content.
//!
//! A removed glyph leaves two traces outside the content stream: what the font
//! says of its code (the width in `/Widths`, the text in the `/ToUnicode` CMap,
//! the name in `/Differences` and `/CharSet`, the glyph procedure of a Type 3
//! font; the outline in an embedded font program stays), and the
//! `/ActualText`, `/Alt` and `/E` strings of the structure elements that own
//! the marked content that lost a mark. This module decides both for a save
//! and hands the writer the objects to write.
//!
//! It is a child module of the editor (see `document_editor.rs`), so it reads
//! the editor's private state: the redacted pages and the forms the pass opens.

use crate::erased_sort::SortErased as _;
use super::{
    AnnotationAppearance, DocForms, DocumentEditor, DroppedAnnotation, FlatPage, FlatSet, ScopeIds,
};
use crate::content::operators::Operator;
use crate::document::PdfDocument;
use crate::error::{Error, Result};
use crate::fonts::cmap::parse_tounicode_cmap;
use crate::host::content::{InlineImages, Operators};
use crate::host::page_prune::PagePrune;
use crate::host::state_fonts::{is_state_font_key, state_font_key, state_fonts};
use crate::object::{Object, ObjectRef};
use crate::redaction::font_scrub::{scrub_font, CodeSet, FontCodes, FontScrubInput};
use crate::redaction::text_engine::{FontMetrics, TextPass};
use crate::redaction::transform::Scope;
use crate::redaction::RegionSet;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Read;

/// How deep the walk that counts the codes other content shows follows forms.
const MAX_FORM_DEPTH: usize = 24;

/// The key of a content stream the pass decided: the redacted page, and the
/// forms between it and the stream (empty for the page's own content).
type ScopeKey = (usize, Vec<u32>);

/// A font as a resource dictionary names it.
#[derive(Clone)]
enum FontEntry {
    Reference(ObjectRef),
    Direct(HashMap<String, Object>),
}

/// What is known of the codes of one font object.
#[derive(Default)]
struct FontState {
    /// Codes the redaction removed, on every redacted page.
    removed: CodeSet,
    /// Codes the redacted pages still show.
    scoped: CodeSet,
    /// Codes the rest of the document shows.
    counted: CodeSet,
    /// Some user of the font shows codes that cannot be counted.
    uncountable: bool,
}

/// A font rewritten but for the ids of the objects it names.
struct Rewritten {
    dict: HashMap<String, Object>,
    /// The new `/ToUnicode` CMap, when the font had one.
    to_unicode: Option<Vec<u8>>,
    /// The font's descriptor when it changes: an object of the font's own,
    /// since other fonts may share the source's.
    descriptor: Option<HashMap<String, Object>>,
    /// Source objects the font no longer names.
    orphans: Vec<u32>,
    /// The CID font a Type 0 font names, rewritten, when its object is
    /// indirect: the objects the writer places it with.
    descendant: Option<Descendant>,
}

/// A descendant CID font with the widths of the removed codes gone.
struct Descendant {
    /// The source object, which an in-place scrub overrides.
    reference: ObjectRef,
    dict: HashMap<String, Object>,
    /// Its descriptor when it changes, as [`Rewritten::descriptor`].
    descriptor: Option<HashMap<String, Object>>,
}

/// What a save's scrub decided, before any object has an id.
struct Computed {
    /// The font objects to rewrite, whether in place or as a copy.
    rewrites: Vec<(u32, bool, Rewritten)>,
    /// The direct font dictionaries to rewrite.
    direct_rewrites: Vec<(ScopeKey, String, Rewritten)>,
    /// Every font object the redacted scopes name, by scope and resource name.
    names: Vec<(ScopeKey, String, FontEntry)>,
    /// The structure elements that lose their strings.
    structure: HashMap<u32, Object>,
}

/// A new stream: a CMap.
pub(super) struct NewStream {
    pub id: u32,
    pub length_id: u32,
    pub dict: HashMap<String, Object>,
    pub bytes: Vec<u8>,
}

/// The objects a save writes for the scrub, and the entries the redacted
/// pages' resources take.
#[derive(Default)]
pub(super) struct Scrub {
    /// Objects written whole under a new id: the font copies.
    pub objects: Vec<(u32, Object)>,
    /// Streams written under a new id.
    pub streams: Vec<NewStream>,
    /// The Font entries of a scope's resources, by scope and name.
    fonts: HashMap<ScopeKey, HashMap<String, Object>>,
    /// How many font objects were scrubbed.
    pub fonts_scrubbed: usize,
}

impl Scrub {
    /// Gives the ids of `scope` (page `src`'s content, or a form copy below
    /// it) the Font entries its resources take.
    pub fn attach(&self, src: usize, scope: &Scope, ids: &mut ScopeIds) {
        self.attach_below(src, &mut Vec::new(), scope, ids);
    }

    fn attach_below(&self, src: usize, path: &mut Vec<u32>, scope: &Scope, ids: &mut ScopeIds) {
        if let Some(fonts) = self.fonts.get(&(src, path.clone())) {
            ids.fonts = fonts.clone();
        }
        for (form, form_ids) in scope.forms.iter().zip(ids.forms.iter_mut()) {
            path.push(form.source.id);
            self.attach_below(src, path, &form.scope, &mut form_ids.inner);
            path.pop();
        }
    }
}

/// Reads the objects of the source and those a flattened appearance carries
/// beside it (its fallback font's graph), which the source does not hold.
struct Reader<'a> {
    source: &'a PdfDocument,
    flats: Vec<&'a FlatPage>,
}

impl Reader<'_> {
    fn load_object(&self, reference: ObjectRef) -> Result<Object> {
        match self.flats.iter().find_map(|flat| flat.extra(reference.id)) {
            Some(extra) => Ok(extra.clone()),
            None => self.source.load_object(reference),
        }
    }

    fn resolve_object(&self, object: &Object) -> Result<Object> {
        match object {
            Object::Reference(reference) => self.load_object(*reference),
            other => self.source.resolve_object(other),
        }
    }
}

/// The fonts of `resources` by resource name, and those its ExtGStates set by
/// [`state_font_key`].
///
/// [`state_font_key`]: crate::host::state_fonts::state_font_key
fn font_entries(source: &PdfDocument, resources: &Object) -> Result<HashMap<String, FontEntry>> {
    let mut out: HashMap<String, FontEntry> = state_fonts(source, resources)
        .into_values()
        .map(|(font, _)| (state_font_key(font), FontEntry::Reference(font)))
        .collect();
    let Some(fonts) = resources.as_dict().and_then(|d| d.get("Font")) else {
        return Ok(out);
    };
    let fonts = source.resolve_object(fonts)?;
    let Some(fonts) = fonts.as_dict() else {
        return Ok(out);
    };
    for (name, value) in fonts {
        match value {
            Object::Reference(r) => {
                out.insert(name.clone(), FontEntry::Reference(*r));
            },
            Object::Dictionary(d) => {
                out.insert(name.clone(), FontEntry::Direct(d.clone()));
            },
            _ => {},
        }
    }
    Ok(out)
}

/// The XObjects of `resources` by resource name.
fn xobject_refs(source: &PdfDocument, resources: &Object) -> Result<HashMap<String, ObjectRef>> {
    let mut out = HashMap::new();
    let Some(xobjects) = resources.as_dict().and_then(|d| d.get("XObject")) else {
        return Ok(out);
    };
    let xobjects = source.resolve_object(xobjects)?;
    if let Some(xobjects) = xobjects.as_dict() {
        for (name, value) in xobjects {
            if let Some(r) = value.as_reference() {
                out.insert(name.clone(), r);
            }
        }
    }
    Ok(out)
}

/// Counts the codes the document shows in the fonts the scrub considers.
struct Counter<'a> {
    source: &'a PdfDocument,
    states: &'a mut BTreeMap<u32, FontState>,
    visited: HashSet<u32>,
}

impl Counter<'_> {
    /// Marks the planned fonts `resources` names as showing codes that
    /// cannot be counted.
    fn give_up(&mut self, resources: &Object) -> Result<()> {
        for entry in font_entries(self.source, resources)?.values() {
            if let FontEntry::Reference(r) = entry {
                if let Some(state) = self.states.get_mut(&r.id) {
                    state.uncountable = true;
                }
            }
        }
        Ok(())
    }

    /// Counts the codes `ops` shows under `resources`, and those of the forms
    /// it draws.
    fn count_stream<R: Read>(
        &mut self,
        ops: Operators<R>,
        resources: &Object,
        depth: usize,
    ) -> Result<()> {
        let entries = font_entries(self.source, resources)?;
        let planned = entries.values().any(|entry| {
            matches!(entry, FontEntry::Reference(r) if self.states.contains_key(&r.id))
        });
        let xobjects = xobject_refs(self.source, resources)?;
        let metrics = DocumentEditor::font_metrics_of(self.source, resources, None, false)?;
        let set_by_state = state_fonts(self.source, resources);
        let none = RegionSet::new(0);
        let mut pass = TextPass::new(&none, 0.0, &metrics);
        let mut scratch = Vec::new();
        let mut ops = ops.with_inline_images(InlineImages::Skip);
        let mut intact = true;
        let mut stride = crate::cancel::Stride::job();
        for item in ops.by_ref() {
            stride.tick()?;
            let Ok(op) = item else {
                intact = false;
                break;
            };
            if let Operator::Do { name } = &op {
                if let Some(form) = xobjects.get(name.as_str()) {
                    self.count_form(*form, resources, depth + 1)?;
                }
            }
            if planned {
                if let Operator::SetExtGState { dict_name } = &op {
                    if let Some((font, size)) = set_by_state.get(dict_name.as_str()) {
                        pass.select_font(&state_font_key(*font), *size);
                    }
                }
                scratch.clear();
                pass.apply(&op, &mut scratch);
            }
        }
        if !intact || !ops.damage().is_clean() {
            return self.give_up(resources);
        }
        // A form that shows text before it selects a font shows it in the
        // font of whatever draws it, which this walk does not follow.
        if pass.result().fonts.contains_key("") {
            for state in self.states.values_mut() {
                state.uncountable = true;
            }
        }
        for (name, codes) in &pass.result().fonts {
            crate::cancel::poll()?;
            let Some(FontEntry::Reference(font)) = entries.get(name) else {
                continue;
            };
            let Some(state) = self.states.get_mut(&font.id) else {
                continue;
            };
            if metrics.can_prune(name) {
                state.counted.union_with(&codes.surviving);
            } else {
                state.uncountable = true;
            }
        }
        Ok(())
    }

    /// Counts the form `form` once. A form with no `/Resources` of its own
    /// reads `fallback`.
    fn count_form(&mut self, form: ObjectRef, fallback: &Object, depth: usize) -> Result<()> {
        if !self.visited.insert(form.id) {
            return Ok(());
        }
        let Ok(object) = self.source.load_object(form) else {
            return self.give_up(fallback);
        };
        let Object::Stream { dict, .. } = &object else {
            return Ok(());
        };
        if dict.get("Subtype").and_then(Object::as_name) != Some("Form") {
            return Ok(());
        }
        let resources = match dict.get("Resources") {
            Some(resources) => self.source.resolve_object(resources)?,
            None => fallback.clone(),
        };
        if depth > MAX_FORM_DEPTH {
            return self.give_up(&resources);
        }
        match self.source.form_operators(form) {
            Ok(ops) => self.count_stream(ops, &resources, depth),
            Err(_) => self.give_up(&resources),
        }
    }

    /// Counts the appearance streams of the annotations of the page whose
    /// dictionary is `page` that the save keeps.
    fn count_annotations(&mut self, page: &Object, dropped: &HashSet<u32>) -> Result<()> {
        let Some(annots) = page.as_dict().and_then(|d| d.get("Annots")) else {
            return Ok(());
        };
        let annots = self.source.resolve_object(annots)?;
        for annot in annots.as_array().into_iter().flatten() {
            crate::cancel::poll()?;
            let Some(r) = annot.as_reference() else { continue };
            if dropped.contains(&r.id) {
                continue;
            }
            let Ok(annot) = self.source.load_object(r) else { continue };
            let Some(appearance) = annot.as_dict().and_then(|d| d.get("AP")) else { continue };
            let appearance = self.source.resolve_object(appearance)?;
            for key in ["N", "D", "R"] {
                let Some(entry) = appearance.as_dict().and_then(|d| d.get(key)) else { continue };
                self.count_appearance(entry)?;
            }
        }
        Ok(())
    }

    /// An appearance entry: a stream, or a dictionary of states.
    fn count_appearance(&mut self, entry: &Object) -> Result<()> {
        let Some(r) = entry.as_reference() else {
            if let Some(states) = entry.as_dict() {
                for state in states.values() {
                    if let Some(r) = state.as_reference() {
                        self.count_form(r, &Object::Null, 0)?;
                    }
                }
            }
            return Ok(());
        };
        match self.source.load_object(r) {
            Ok(Object::Stream { .. }) => self.count_form(r, &Object::Null, 0),
            Ok(Object::Dictionary(states)) => {
                for state in states.values() {
                    if let Some(r) = state.as_reference() {
                        self.count_form(r, &Object::Null, 0)?;
                    }
                }
                Ok(())
            },
            _ => Ok(()),
        }
    }

    /// Counts the forms the pass left in place: those a surviving `Do` of the
    /// scope names, and those of its form copies.
    fn count_kept(&mut self, scope: &Scope, resources: &Object, forms: &DocForms) -> Result<()> {
        let xobjects = xobject_refs(self.source, resources)?;
        for name in scope.used.xobjects() {
            crate::cancel::poll()?;
            if let Some(form) = xobjects.get(name.as_str()) {
                self.count_form(*form, resources, 0)?;
            }
        }
        for form in &scope.forms {
            let dict = forms.load(form.source)?.as_dict().cloned().unwrap_or_default();
            let inner = forms.resources_of(&dict, form.enclosing.as_ref())?;
            self.count_kept(&form.scope, &inner, forms)?;
        }
        Ok(())
    }
}

/// Reads what `font` says of its codes, the widths, the CMap, the glyph names
/// and procedures, and takes out the codes in `removed` and not in
/// `surviving`. `None`
/// when no code of the font needs it. A `/ToUnicode` that cannot be decoded
/// is dropped: the font keeps no mapping rather than a mapping that cannot be
/// scrubbed.
fn rewrite_font(
    source: &Reader,
    font: &HashMap<String, Object>,
    removed: &CodeSet,
    surviving: &CodeSet,
) -> Result<Option<Rewritten>> {
    let number = |o: &Object| o.as_real().or_else(|| o.as_integer().map(|i| i as f64));
    let mut dict = font.clone();
    let mut orphans = Vec::new();

    let first_char = match dict.get("FirstChar") {
        Some(value) => source
            .resolve_object(value)?
            .as_integer()
            .map_or(0, |n| n.clamp(0, i64::from(u16::MAX)) as u32),
        None => 0,
    };
    let mut widths: Vec<f32> = Vec::new();
    let mut widths_ref = None;
    if let Some(value) = dict.get("Widths") {
        widths_ref = value.as_reference();
        let value = source.resolve_object(value)?;
        for item in value.as_array().into_iter().flatten() {
            let item = source.resolve_object(item)?;
            // The pass refuses a font with such a list, so none comes here.
            let width = number(&item).ok_or_else(|| {
                Error::Unsupported("a width of a redacted font is no number".to_string())
            })?;
            widths.push(width as f32);
        }
    }
    let missing_width = match dict.get("FontDescriptor") {
        Some(descriptor) => {
            let descriptor = source.resolve_object(descriptor)?;
            match descriptor.as_dict().and_then(|d| d.get("MissingWidth")) {
                // One that is no number is none, which is zero.
                Some(value) => number(&source.resolve_object(value)?).unwrap_or(0.0) as f32,
                None => 0.0,
            }
        },
        None => 0.0,
    };

    let mut to_unicode = BTreeMap::new();
    let mut cmap_shape = None;
    let mut cmap_ref = None;
    if let Some(r) = dict.get("ToUnicode").and_then(Object::as_reference) {
        cmap_ref = Some(r);
        let parsed = source
            .load_object(r)
            .and_then(|stream| {
                // A CMap is a table, read whole by nature.
                let mut data = Vec::new();
                crate::host::content::parts::decoded_reader(&stream)?.read_to_end(&mut data)?;
                Ok(data)
            })
            .and_then(|data| parse_tounicode_cmap(&data));
        match parsed {
            Ok(cmap) => {
                for (code, text) in cmap.mappings() {
                    to_unicode.insert(code, text);
                }
                cmap_shape = Some((cmap.code_width, cmap.wmode));
            },
            Err(_) => {
                dict.remove("ToUnicode");
                orphans.push(r.id);
                cmap_ref = None;
            },
        }
    }
    let to_unicode_len = to_unicode.len();

    let doomed: BTreeSet<u32> = removed.iter().filter(|code| !surviving.contains(*code)).collect();
    let subtype = dict.get("Subtype").and_then(Object::as_name).map(str::to_string);
    let mut names_scrubbed = false;
    let mut descriptor = None;
    if subtype.as_deref() != Some("Type0") {
        let names = GlyphNames::of(source, &dict)?;
        if subtype.as_deref() == Some("Type3") {
            // A code that reaches no name has a procedure that cannot be found,
            // so it cannot be shown to be gone.
            if let Some(code) = doomed.iter().find(|code| names.get(**code).is_none()) {
                return Err(Error::Unsupported(format!(
                    "the Type 3 font shows code {code}, which its /Encoding does not name; \
                     refusing to redact a glyph whose procedure cannot be found"
                )));
            }
        }
        let kept: HashSet<&str> = surviving.iter().filter_map(|code| names.get(code)).collect();
        let gone: HashSet<&str> = doomed
            .iter()
            .filter_map(|code| names.get(*code))
            .filter(|name| !kept.contains(name))
            .collect();
        if subtype.as_deref() == Some("Type3") && !gone.is_empty() {
            if let Some(value) = dict.get("CharProcs").cloned() {
                let mut table =
                    source.resolve_object(&value)?.as_dict().cloned().unwrap_or_default();
                let before = table.len();
                for name in &gone {
                    if let Some(Object::Reference(r)) = table.remove(*name) {
                        orphans.push(r.id);
                    }
                }
                if table.len() != before {
                    orphans.extend(value.as_reference().map(|r| r.id));
                    dict.insert("CharProcs".to_string(), Object::Dictionary(table));
                    names_scrubbed = true;
                }
            }
        }
        if let Some(encoding) = encoding_without(source, &dict, &doomed)? {
            dict.insert("Encoding".to_string(), encoding);
            names_scrubbed = true;
        }
        descriptor = descriptor_without(source, &dict, |set| char_set_without(set, &gone))?;
        names_scrubbed |= descriptor.is_some();
    }

    let mut descendant = None;
    let mut cid_widths_scrubbed = false;
    if let Some(value) = dict.get("DescendantFonts").cloned() {
        if let Some(found) = rewrite_descendant(source, &value, removed, surviving)? {
            cid_widths_scrubbed = true;
            orphans.extend(found.orphans.iter().copied());
            match found.reference {
                Some(reference) => {
                    descendant =
                        Some(Descendant { reference, dict: found.dict, descriptor: found.descriptor });
                },
                None => {
                    let mut found = found;
                    if let Some(descriptor) = found.descriptor.take() {
                        found.dict.insert("FontDescriptor".to_string(), Object::Dictionary(descriptor));
                    }
                    if let Some(list) = value.as_reference() {
                        orphans.push(list.id);
                    }
                    dict.insert(
                        "DescendantFonts".to_string(),
                        Object::Array(vec![Object::Dictionary(found.dict)]),
                    );
                },
            }
        }
    }

    let result = scrub_font(&FontScrubInput {
        first_char,
        widths: widths.clone(),
        missing_width,
        to_unicode,
        removed_codes: removed.to_set(),
        surviving_codes: surviving.to_set(),
    });
    if result.codes_scrubbed == 0 && !names_scrubbed && !cid_widths_scrubbed {
        return Ok(None);
    }
    if result.widths != widths {
        if let Some(r) = widths_ref {
            orphans.push(r.id);
        }
        dict.insert(
            "Widths".to_string(),
            Object::Array(result.widths.iter().map(|w| Object::Real(f64::from(*w))).collect()),
        );
    }
    let mut cmap = None;
    if let (Some(r), Some((code_width, wmode))) = (cmap_ref, cmap_shape) {
        if result.to_unicode.len() != to_unicode_len {
            orphans.push(r.id);
            cmap = Some(cmap_bytes(&result.to_unicode, code_width, wmode));
        }
    }
    Ok(Some(Rewritten { dict, to_unicode: cmap, descriptor, orphans, descendant }))
}

/// The glyph names a simple font's `/Encoding` gives its codes.
struct GlyphNames {
    /// Those `/Differences` lists.
    listed: HashMap<u32, String>,
    /// The base encoding, which names the other codes.
    base: Option<String>,
}

impl GlyphNames {
    fn of(source: &Reader, font: &HashMap<String, Object>) -> Result<Self> {
        let mut names = Self { listed: HashMap::new(), base: None };
        let Some(encoding) = font.get("Encoding") else { return Ok(names) };
        let encoding = source.resolve_object(encoding)?;
        names.base = encoding.as_name().map(str::to_string);
        let Some(encoding) = encoding.as_dict() else { return Ok(names) };
        if let Some(name) = encoding.get("BaseEncoding") {
            names.base = source.resolve_object(name)?.as_name().map(str::to_string);
        }
        for (code, name) in differences_of(source, encoding)?.unwrap_or_default() {
            names.listed.insert(code, name);
        }
        Ok(names)
    }

    fn get(&self, code: u32) -> Option<&str> {
        match self.listed.get(&code) {
            Some(name) => Some(name),
            None => base_name(self.base.as_deref(), code),
        }
    }
}

/// The `/Differences` of an encoding dictionary as its codes and their names,
/// in the array's order.
fn differences_of(
    source: &Reader,
    encoding: &HashMap<String, Object>,
) -> Result<Option<Vec<(u32, String)>>> {
    let Some(list) = encoding.get("Differences") else { return Ok(None) };
    let list = source.resolve_object(list)?;
    let mut out = Vec::new();
    let mut code = 0u32;
    for item in list.as_array().into_iter().flatten() {
        match source.resolve_object(item)? {
            Object::Integer(n) => code = n.clamp(0, i64::from(u16::MAX)) as u32,
            Object::Name(name) => {
                out.push((code, name));
                code += 1;
            },
            _ => {},
        }
    }
    Ok(Some(out))
}

/// The font's `/Encoding` as a dictionary of its own whose `/Differences` name
/// no code of `doomed`: a subset numbers its codes in the order its letters
/// were used, so the names spell the removed text. `None` when it names none.
fn encoding_without(
    source: &Reader,
    font: &HashMap<String, Object>,
    doomed: &BTreeSet<u32>,
) -> Result<Option<Object>> {
    let Some(encoding) = font.get("Encoding") else { return Ok(None) };
    let encoding = source.resolve_object(encoding)?;
    let Some(encoding) = encoding.as_dict() else { return Ok(None) };
    let names = differences_of(source, encoding)?.unwrap_or_default();
    if !names.iter().any(|(code, _)| doomed.contains(code)) {
        return Ok(None);
    }
    let mut list = Vec::new();
    let mut next = None;
    for (code, name) in names.into_iter().filter(|(code, _)| !doomed.contains(code)) {
        if next != Some(code) {
            list.push(Object::Integer(i64::from(code)));
        }
        list.push(Object::Name(name));
        next = Some(code + 1);
    }
    let mut encoding = encoding.clone();
    encoding.insert("Differences".to_string(), Object::Array(list));
    Ok(Some(Object::Dictionary(encoding)))
}

/// The font's descriptor without what names the removed glyphs: its `/CharSet`
/// as `char_set` rewrites it, and no `/CIDSet`. `None` when it stays as it is.
fn descriptor_without(
    source: &Reader,
    font: &HashMap<String, Object>,
    char_set: impl FnOnce(&[u8]) -> Option<Vec<u8>>,
) -> Result<Option<HashMap<String, Object>>> {
    let Some(descriptor) = font.get("FontDescriptor") else { return Ok(None) };
    let descriptor = source.resolve_object(descriptor)?;
    let Some(descriptor) = descriptor.as_dict() else { return Ok(None) };
    let mut out = descriptor.clone();
    let mut changed = out.remove("CIDSet").is_some();
    if let Some(value) = descriptor.get("CharSet") {
        if let Object::String(set) = source.resolve_object(value)? {
            if let Some(set) = char_set(&set) {
                out.insert("CharSet".to_string(), Object::String(set));
                changed = true;
            }
        }
    }
    Ok(changed.then_some(out))
}

/// The `/CharSet` string `set` without the names in `gone`, or `None` when it
/// holds none of them.
fn char_set_without(set: &[u8], gone: &HashSet<&str>) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(set.len());
    let mut changed = false;
    for name in set.split(|byte| *byte == b'/').skip(1) {
        if std::str::from_utf8(name.trim_ascii()).is_ok_and(|name| gone.contains(name)) {
            changed = true;
            continue;
        }
        out.push(b'/');
        out.extend_from_slice(name);
    }
    changed.then_some(out)
}

/// The glyph name the base encoding `base` (a simple font's `/Encoding` name
/// or `/BaseEncoding`; `StandardEncoding` when it names none) gives `code`.
fn base_name(base: Option<&str>, code: u32) -> Option<&'static str> {
    use crate::fonts::cff_encoding::{mac_roman_byte_to_name, standard_encoding_byte_to_name};
    let byte = u8::try_from(code).ok()?;
    match base {
        Some("WinAnsiEncoding") => crate::fonts::FontInfo::gid_to_standard_glyph_name(u16::from(byte)),
        Some("MacRomanEncoding") => mac_roman_byte_to_name(byte),
        _ => standard_encoding_byte_to_name(byte),
    }
}

/// A descendant CID font whose `/W` lost the widths of the removed codes.
struct RewrittenDescendant {
    /// The font's object when `DescendantFonts` names it indirectly.
    reference: Option<ObjectRef>,
    dict: HashMap<String, Object>,
    /// Its descriptor when it changes, as [`Rewritten::descriptor`].
    descriptor: Option<HashMap<String, Object>>,
    /// Source objects the rewritten font no longer names.
    orphans: Vec<u32>,
}

/// The descendant font `fonts` (a Type 0 font's `/DescendantFonts`) names,
/// with the `/W` entries of the codes in `removed` and not in `surviving`
/// left out, which reads them as `/DW`, and without the `/CIDSet` of its
/// descriptor. `None` when neither lists such a code.
///
/// # Errors
/// [`Error::Unsupported`] when the `/W` array cannot be read: a width that
/// cannot be found cannot be shown to be gone.
fn rewrite_descendant(
    source: &Reader,
    fonts: &Object,
    removed: &CodeSet,
    surviving: &CodeSet,
) -> Result<Option<RewrittenDescendant>> {
    let list = source.resolve_object(fonts)?;
    let Some(first) = list.as_array().and_then(|items| items.first()) else {
        return Ok(None);
    };
    let reference = first.as_reference();
    let font = source.resolve_object(first)?;
    let Some(font) = font.as_dict() else {
        return Ok(None);
    };
    let doomed: BTreeSet<u32> = removed.iter().filter(|code| !surviving.contains(*code)).collect();
    if doomed.is_empty() {
        return Ok(None);
    }
    let descriptor = descriptor_without(source, font, |_| None)?;
    let Some(widths) = font.get("W") else {
        return Ok(descriptor.map(|descriptor| RewrittenDescendant {
            reference,
            dict: font.clone(),
            descriptor: Some(descriptor),
            orphans: Vec::new(),
        }));
    };
    let unreadable = || {
        Error::Unsupported(
            "a CID font's /W array cannot be read; refusing to redact a page whose font keeps \
             widths that cannot be found"
                .to_string(),
        )
    };
    let widths_ref = widths.as_reference();
    let widths = source.resolve_object(widths)?;
    let items = widths.as_array().ok_or_else(unreadable)?;
    let cid = |item: &Object| -> Result<u32> {
        let value = source.resolve_object(item)?.as_integer().ok_or_else(unreadable)?;
        Ok(value.clamp(0, i64::from(u16::MAX)) as u32)
    };
    let mut out: Vec<Object> = Vec::new();
    let mut changed = false;
    let mut at = 0;
    while at < items.len() {
        let first = cid(&items[at])?;
        let entry = items.get(at + 1).ok_or_else(unreadable)?;
        let entry = source.resolve_object(entry)?;
        if let Some(run) = entry.as_array() {
            at += 2;
            let last = first + run.len() as u32;
            if doomed.range(first..last).next().is_none() {
                out.push(items[at - 2].clone());
                out.push(entry.clone());
                continue;
            }
            changed = true;
            let mut kept: Vec<Object> = Vec::new();
            let mut start = first;
            for (offset, width) in run.iter().enumerate() {
                if doomed.contains(&(first + offset as u32)) {
                    if !kept.is_empty() {
                        out.push(Object::Integer(i64::from(start)));
                        out.push(Object::Array(std::mem::take(&mut kept)));
                    }
                    start = first + offset as u32 + 1;
                } else {
                    kept.push(width.clone());
                }
            }
            if !kept.is_empty() {
                out.push(Object::Integer(i64::from(start)));
                out.push(Object::Array(kept));
            }
        } else {
            let last = cid(&entry)?;
            let width = items.get(at + 2).ok_or_else(unreadable)?;
            at += 3;
            if last < first || doomed.range(first..=last).next().is_none() {
                out.extend([Object::Integer(i64::from(first)), Object::Integer(i64::from(last)), width.clone()]);
                continue;
            }
            changed = true;
            let mut start = first;
            for hit in doomed.range(first..=last) {
                if *hit > start {
                    out.extend([
                        Object::Integer(i64::from(start)),
                        Object::Integer(i64::from(*hit - 1)),
                        width.clone(),
                    ]);
                }
                start = *hit + 1;
            }
            if start <= last {
                out.extend([Object::Integer(i64::from(start)), Object::Integer(i64::from(last)), width.clone()]);
            }
        }
    }
    if !changed && descriptor.is_none() {
        return Ok(None);
    }
    let mut dict = font.clone();
    let mut orphans = Vec::new();
    if changed {
        dict.insert("W".to_string(), Object::Array(out));
        orphans.extend(widths_ref.map(|r| r.id));
    }
    Ok(Some(RewrittenDescendant {
        reference,
        dict,
        descriptor,
        orphans,
    }))
}

/// A `/ToUnicode` CMap holding `entries`.
fn cmap_bytes(entries: &BTreeMap<u32, String>, code_width: u8, wmode: u8) -> Vec<u8> {
    let digits = if code_width >= 2 { 4 } else { 2 };
    let utf16 = |text: &str| -> String { text.encode_utf16().map(|u| format!("{u:04X}")).collect() };
    let mut out = String::new();
    out.push_str("/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n");
    out.push_str("/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n");
    out.push_str("/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n");
    if wmode == 1 {
        out.push_str("/WMode 1 def\n");
    }
    let (low, high) = if digits == 4 { ("0000", "FFFF") } else { ("00", "FF") };
    out.push_str(&format!("1 begincodespacerange\n<{low}> <{high}>\nendcodespacerange\n"));
    let all: Vec<(&u32, &String)> = entries.iter().collect();
    for chunk in all.chunks(100) {
        out.push_str(&format!("{} beginbfchar\n", chunk.len()));
        for (code, text) in chunk {
            out.push_str(&format!("<{code:0digits$X}> <{}>\n", utf16(text)));
        }
        out.push_str("endbfchar\n");
    }
    out.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    out.into_bytes()
}

/// The value the number tree `node` holds for `key`, as it is written there:
/// a reference is not followed. The tree is looked up
/// through its `/Limits`, never walked.
fn number_tree_get(
    source: &PdfDocument,
    node: &Object,
    key: i64,
    depth: usize,
) -> Result<Option<Object>> {
    if depth > 32 {
        return Ok(None);
    }
    let node = source.resolve_object(node)?;
    let Some(dict) = node.as_dict() else {
        return Ok(None);
    };
    if let Some(nums) = dict.get("Nums") {
        let nums = source.resolve_object(nums)?;
        for pair in nums.as_array().into_iter().flatten().collect::<Vec<_>>().chunks(2) {
            if let [at, value] = pair {
                if source.resolve_object(at)?.as_integer() == Some(key) {
                    return Ok(Some((*value).clone()));
                }
            }
        }
        return Ok(None);
    }
    if let Some(kids) = dict.get("Kids") {
        let kids = source.resolve_object(kids)?;
        for kid in kids.as_array().into_iter().flatten() {
            let resolved = source.resolve_object(kid)?;
            let limits = resolved.as_dict().and_then(|d| d.get("Limits"));
            if let Some(limits) = limits {
                let limits = source.resolve_object(limits)?;
                if let Some([low, high]) = limits.as_array().map(Vec::as_slice) {
                    let low = source.resolve_object(low)?.as_integer();
                    let high = source.resolve_object(high)?.as_integer();
                    if low.is_some_and(|low| key < low) || high.is_some_and(|high| key > high) {
                        continue;
                    }
                }
            }
            if let Some(found) = number_tree_get(source, &resolved, key, depth + 1)? {
                return Ok(Some(found));
            }
        }
    }
    Ok(None)
}

/// The entries of a structure element that hold text of what it owns.
const ELEMENT_STRINGS: [&str; 6] = ["ActualText", "Alt", "E", "T", "ID", "AF"];

/// The entries of an attribute object that hold text of the element.
const ATTRIBUTE_STRINGS: [&str; 2] = ["Summary", "Desc"];

/// How deep elements written inside each other are read.
const MAX_INLINE_ELEMENTS: usize = 64;

/// The marked content of a page: its `/MCID`s belong to the page's own content
/// or to the form with that object id.
type ContentKey = (u32, Option<u32>);

/// The elements that own something, read from the structure tree itself.
#[derive(Default)]
struct Owners {
    content: HashMap<ContentKey, HashMap<u32, ObjectRef>>,
    objects: HashMap<u32, ObjectRef>,
    /// By `/MCID`, the elements that own it and that nothing puts on a page.
    unplaced: HashMap<u32, Vec<ObjectRef>>,
}

/// Takes the strings out of the structure elements above removed marks.
struct StructureStrip<'a> {
    source: &'a PdfDocument,
    root: &'a HashMap<String, Object>,
    /// The root's own reference, when the catalog names it by one.
    root_ref: Option<ObjectRef>,
    /// The page objects whose owners [`Self::owners`] lists.
    page_ids: HashSet<u32>,
    /// Read once, and only when the parent tree does not name an owner.
    owners: Option<Owners>,
    /// The elements stripped so far; those above each are too.
    visited: HashSet<u32>,
    /// By element, what under it lost something: an element written inside it
    /// stands between the two, and holds text of it too.
    below: BTreeMap<u32, HashSet<Lost>>,
    /// Whether an element lost its `/ID`, which the root's `/IDTree` repeats.
    identified: bool,
    out: HashMap<u32, Object>,
}

/// What an element owns that was removed or stripped.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Lost {
    /// Marked content of a page, or of the form with the second id.
    Content(ContentKey, u32),
    /// An annotation, by object id.
    Annotation(u32),
    /// An element that is an object of its own.
    Element(u32),
}

impl StructureStrip<'_> {
    /// The parent tree's value for the `key` entry of `dict`.
    fn parent_entry(&self, dict: &HashMap<String, Object>, key: &str) -> Result<Option<Object>> {
        let (Some(tree), Some(value)) = (self.root.get("ParentTree"), dict.get(key)) else {
            return Ok(None);
        };
        match self.source.resolve_object(value)?.as_integer() {
            Some(key) => number_tree_get(self.source, tree, key, 0),
            None => Ok(None),
        }
    }

    /// Strips the owners of `mcids`, in the content that `dict` (a page or a
    /// form) describes and `key` names.
    fn content(
        &mut self,
        dict: &HashMap<String, Object>,
        key: ContentKey,
        mcids: &BTreeSet<u32>,
    ) -> Result<()> {
        if mcids.is_empty() {
            return Ok(());
        }
        let listed = match self.parent_entry(dict, "StructParents")? {
            Some(value) => self.source.resolve_object(&value)?.as_array().cloned(),
            None => None,
        }
        .unwrap_or_default();
        for mcid in mcids {
            let owners = match listed.get(*mcid as usize).and_then(Object::as_reference) {
                Some(owner) => vec![owner],
                None => {
                    let owners = self.owners()?;
                    match owners.content.get(&key).and_then(|c| c.get(mcid)) {
                        Some(owner) => vec![*owner],
                        // The element may be the mark's: none of these says which
                        // page it is on. With none either, the whole tree was
                        // read and nothing in it holds text of this mark.
                        None => owners.unplaced.get(mcid).cloned().unwrap_or_default(),
                    }
                },
            };
            for owner in owners {
                self.upward(owner, Some(Lost::Content(key, *mcid)))?;
            }
        }
        Ok(())
    }

    /// Strips the element that owns the annotation.
    fn annotation(&mut self, annotation: &DroppedAnnotation) -> Result<()> {
        let listed = self
            .parent_entry(&annotation.dict, "StructParent")?
            .as_ref()
            .and_then(Object::as_reference);
        let owner = match (listed, annotation.id) {
            (Some(owner), _) => Some(owner),
            (None, Some(id)) => self.owners()?.objects.get(&id).copied(),
            (None, None) => None,
        };
        match owner {
            Some(owner) => self.upward(owner, annotation.id.map(Lost::Annotation)),
            None => Ok(()),
        }
    }

    /// Strips `element`, which owns `lost`, and every element above it.
    fn upward(&mut self, element: ObjectRef, mut lost: Option<Lost>) -> Result<()> {
        let mut at = Some(element);
        while let Some(reference) = at {
            self.below.entry(reference.id).or_default().extend(lost);
            lost = Some(Lost::Element(reference.id));
            if !self.visited.insert(reference.id) {
                return Ok(());
            }
            let object = self.source.load_object(reference)?;
            // What is no dictionary holds no text and names no parent.
            let Some(fields) = object.as_dict() else { return Ok(()) };
            if fields.get("Type").and_then(Object::as_name) == Some("StructTreeRoot") {
                return Ok(());
            }
            at = fields.get("P").and_then(Object::as_reference);
            let mut fields = fields.clone();
            self.identified |= fields.contains_key("ID");
            if element_without(self.source, &mut fields)? {
                self.out.insert(reference.id, Object::Dictionary(fields));
            }
        }
        Ok(())
    }

    /// Strips the elements written inside the ones [`Self::upward`] met, on the
    /// way down to what each of those lost, and returns every stripped object.
    fn finish(mut self) -> Result<HashMap<u32, Object>> {
        for (id, lost) in std::mem::take(&mut self.below) {
            crate::cancel::poll()?;
            let Object::Dictionary(mut element) = self.read(id)? else { continue };
            let Some(kids) = element.get("K").cloned() else { continue };
            let page = element.get("Pg").and_then(Object::as_reference).map(|page| page.id);
            if let (Some(kids), _) = self.kids_without(&kids, page, &lost, 0)? {
                element.insert("K".to_string(), kids);
                self.out.insert(id, Object::Dictionary(element));
            }
        }
        if self.identified && self.root.contains_key("IDTree") {
            let Some(root) = self.root_ref else {
                return Err(Error::Unsupported(
                    "the structure tree is written inside the catalog and lists the identifiers \
                     of its elements; refusing to leave one that names what is redacted"
                        .to_string(),
                ));
            };
            if let Object::Dictionary(mut fields) = self.read(root.id)? {
                fields.remove("IDTree");
                self.out.insert(root.id, Object::Dictionary(fields));
            }
        }
        Ok(self.out)
    }

    /// The object `id`, as stripped so far.
    fn read(&self, id: u32) -> Result<Object> {
        match self.out.get(&id) {
            Some(object) => Ok(object.clone()),
            None => self.source.load_object(ObjectRef::new(id, 0)),
        }
    }

    /// `kids`, the `/K` of an element or a part of it, with the elements
    /// written inside it that stand above one of `lost` stripped, `None` when
    /// nothing changes there; and whether one of `lost` is under it. A list
    /// that is an object is rewritten as that object.
    fn kids_without(
        &mut self,
        kids: &Object,
        page: Option<u32>,
        lost: &HashSet<Lost>,
        depth: usize,
    ) -> Result<(Option<Object>, bool)> {
        if depth > MAX_INLINE_ELEMENTS {
            return Err(Error::Unsupported(
                "the structure tree nests elements deeper than can be read; refusing to leave \
                 the text they hold of what is redacted"
                    .to_string(),
            ));
        }
        let owned = |page: Option<u32>, form: Option<u32>, mcid: i64| {
            u32::try_from(mcid).is_ok_and(|mcid| match page {
                Some(page) => lost.contains(&Lost::Content((page, form), mcid)),
                None => lost.iter().any(|lost| {
                    matches!(lost, Lost::Content((_, within), at) if *at == mcid && *within == form)
                }),
            })
        };
        match kids {
            Object::Integer(mcid) => Ok((None, owned(page, None, *mcid))),
            Object::Reference(r) => {
                if lost.contains(&Lost::Element(r.id)) {
                    return Ok((None, true));
                }
                match self.read(r.id)? {
                    list @ Object::Array(_) => {
                        let (without, under) = self.kids_without(&list, page, lost, depth + 1)?;
                        if let Some(without) = without {
                            self.out.insert(r.id, without);
                        }
                        Ok((None, under))
                    },
                    // An element that is an object is stripped as one.
                    Object::Dictionary(dict)
                        if !matches!(
                            dict.get("Type").and_then(Object::as_name),
                            Some("MCR" | "OBJR")
                        ) =>
                    {
                        Ok((None, false))
                    },
                    Object::Dictionary(mark) => {
                        self.kids_without(&Object::Dictionary(mark), page, lost, depth + 1)
                    },
                    _ => Ok((None, false)),
                }
            },
            Object::Array(items) => {
                let mut items = items.clone();
                let (mut changed, mut any) = (false, false);
                for item in &mut items {
                    crate::cancel::poll()?;
                    let (without, under) = self.kids_without(item, page, lost, depth + 1)?;
                    any |= under;
                    if let Some(without) = without {
                        *item = without;
                        changed = true;
                    }
                }
                Ok((changed.then_some(Object::Array(items)), any))
            },
            Object::Dictionary(dict) => {
                let id = |key: &str| dict.get(key).and_then(Object::as_reference).map(|r| r.id);
                let page = id("Pg").or(page);
                match dict.get("Type").and_then(Object::as_name) {
                    Some("MCR") => {
                        let mcid = dict.get("MCID").and_then(Object::as_integer);
                        Ok((None, mcid.is_some_and(|mcid| owned(page, id("Stm"), mcid))))
                    },
                    Some("OBJR") => Ok((
                        None,
                        id("Obj").is_some_and(|id| lost.contains(&Lost::Annotation(id))),
                    )),
                    _ => {
                        let Some(kids) = dict.get("K") else { return Ok((None, false)) };
                        let (without, under) = self.kids_without(kids, page, lost, depth + 1)?;
                        if !under {
                            return Ok((None, false));
                        }
                        let mut element = dict.clone();
                        self.identified |= element.contains_key("ID");
                        let mut changed = element_without(self.source, &mut element)?;
                        if let Some(without) = without {
                            element.insert("K".to_string(), without);
                            changed = true;
                        }
                        Ok((changed.then_some(Object::Dictionary(element)), true))
                    },
                }
            },
            _ => Ok((None, false)),
        }
    }

    /// Who owns the marks and annotations of the redacted pages, from a walk of
    /// the whole tree.
    fn owners(&mut self) -> Result<&Owners> {
        if self.owners.is_none() {
            self.owners = Some(self.read_owners()?);
        }
        Ok(self.owners.get_or_insert_with(Owners::default))
    }

    fn read_owners(&self) -> Result<Owners> {
        let mut out = Owners::default();
        let mut seen = HashSet::new();
        // Each kid, the element it hangs under and the page that element is on.
        let mut stack: Vec<(Object, Option<ObjectRef>, Option<u32>)> =
            self.root.get("K").map(|kids| (kids.clone(), self.root_ref, None)).into_iter().collect();
        while let Some((kid, owner, page)) = stack.pop() {
            crate::cancel::poll()?;
            let reference = kid.as_reference();
            if reference.is_some_and(|r| !seen.insert(r.id)) {
                continue;
            }
            match self.source.resolve_object(&kid)? {
                Object::Array(kids) => {
                    stack.extend(kids.into_iter().map(|kid| (kid, owner, page)));
                },
                Object::Integer(mcid) => {
                    if let (Some(owner), Ok(mcid)) = (owner, u32::try_from(mcid)) {
                        match page {
                            Some(page) if self.page_ids.contains(&page) => {
                                out.content.entry((page, None)).or_default().insert(mcid, owner);
                            },
                            Some(_) => {},
                            None => out.unplaced.entry(mcid).or_default().push(owner),
                        }
                    }
                },
                Object::Dictionary(dict) => {
                    let page =
                        dict.get("Pg").and_then(Object::as_reference).map(|page| page.id).or(page);
                    match (dict.get("Type").and_then(Object::as_name), owner) {
                        (Some("MCR"), Some(owner)) => {
                            let stream = dict.get("Stm").and_then(Object::as_reference).map(|r| r.id);
                            let mcid = dict.get("MCID").and_then(Object::as_integer);
                            if let Some(Ok(mcid)) = mcid.map(u32::try_from) {
                                match page {
                                    Some(page) if self.page_ids.contains(&page) => {
                                        out.content.entry((page, stream)).or_default().insert(mcid, owner);
                                    },
                                    Some(_) => {},
                                    None => out.unplaced.entry(mcid).or_default().push(owner),
                                }
                            }
                        },
                        (Some("OBJR"), Some(owner)) => {
                            if let Some(object) = dict.get("Obj").and_then(Object::as_reference) {
                                out.objects.insert(object.id, owner);
                            }
                        },
                        _ => {
                            if let Some(kids) = dict.get("K") {
                                stack.push((kids.clone(), reference.or(owner), page));
                            }
                        },
                    }
                },
                _ => {},
            }
        }
        Ok(out)
    }
}

/// Takes the text out of the structure element `fields`; whether it held any.
fn element_without(source: &PdfDocument, fields: &mut HashMap<String, Object>) -> Result<bool> {
    let before = fields.len();
    for key in ELEMENT_STRINGS {
        fields.remove(key);
    }
    let mut changed = fields.len() != before;
    if let Some(attributes) = fields.get("A").cloned() {
        if let Some(attributes) = attributes_without(source, &attributes, 0)? {
            fields.insert("A".to_string(), attributes);
            changed = true;
        }
    }
    Ok(changed)
}

/// The attributes `value` without [`ATTRIBUTE_STRINGS`], or `None` when they
/// hold none: a dictionary, a stream, or an array of them and their revisions.
fn attributes_without(source: &PdfDocument, value: &Object, depth: usize) -> Result<Option<Object>> {
    match source.resolve_object(value)? {
        Object::Dictionary(mut dict) => {
            let before = dict.len();
            for key in ATTRIBUTE_STRINGS {
                dict.remove(key);
            }
            // The properties an author gave the element are names and values.
            if dict.get("O").and_then(Object::as_name) == Some("UserProperties") {
                dict.remove("P");
            }
            Ok((dict.len() != before).then_some(Object::Dictionary(dict)))
        },
        Object::Array(mut items) if depth == 0 => {
            let mut changed = false;
            for item in &mut items {
                if let Some(without) = attributes_without(source, item, depth + 1)? {
                    *item = without;
                    changed = true;
                }
            }
            Ok(changed.then_some(Object::Array(items)))
        },
        _ => Ok(None),
    }
}

impl DocumentEditor {
    /// The structure elements that lose their strings, by object id: the owners
    /// of the marked content and of the annotations the redacted pages lost, in
    /// the pages and the form copies below them, and every element above one.
    fn structure_overrides(&self, forms: &HashMap<usize, DocForms>) -> Result<HashMap<u32, Object>> {
        let catalog = self.source.catalog()?;
        let Some(root) = catalog.as_dict().and_then(|c| c.get("StructTreeRoot")) else {
            return Ok(HashMap::new());
        };
        let root_ref = root.as_reference();
        let root = self.source.resolve_object(root)?;
        let Some(root) = root.as_dict() else { return Ok(HashMap::new()) };
        let mut pages: Vec<usize> = self.redacted_pages.keys().copied().collect();
        pages.sort_erased();
        let mut page_ids = HashSet::new();
        for src in &pages {
            crate::cancel::poll()?;
            page_ids.insert(self.source.get_page_ref(*src)?.id);
        }
        let mut strip = StructureStrip {
            source: &self.source,
            root,
            root_ref,
            page_ids,
            owners: None,
            visited: HashSet::new(),
            below: BTreeMap::new(),
            identified: false,
            out: HashMap::new(),
        };
        for src in pages {
            crate::cancel::poll()?;
            let page = &self.redacted_pages[&src];
            let id = self.source.get_page_ref(src)?.id;
            let dict = self.source.load_object(ObjectRef::new(id, 0))?.as_dict().cloned().unwrap_or_default();
            strip.content(&dict, (id, None), &page.scope.mcids)?;
            Self::strip_forms(&mut strip, id, &forms[&src], &page.scope)?;
            for annotation in self.dropped_annotations_of(&dict, page)? {
                strip.annotation(&annotation)?;
            }
        }
        strip.finish()
    }

    fn strip_forms(
        strip: &mut StructureStrip,
        page: u32,
        forms: &DocForms,
        scope: &Scope,
    ) -> Result<()> {
        for form in &scope.forms {
            let dict = forms.load(form.source)?.as_dict().cloned().unwrap_or_default();
            strip.content(&dict, (page, Some(form.source.id)), &form.scope.mcids)?;
            Self::strip_forms(strip, page, forms, &form.scope)?;
        }
        // A form that went whole took every mark in it along.
        let mut whole: Vec<ObjectRef> = scope.dropped_forms.clone();
        let mut met = HashSet::new();
        while let Some(form) = whole.pop() {
            crate::cancel::poll()?;
            if !met.insert(form.id) {
                continue;
            }
            let dict = forms.load(form)?.as_dict().cloned().unwrap_or_default();
            let resources = crate::redaction::transform::FormLoader::resources(forms, form, None)?;
            let mut mcids = BTreeSet::new();
            for op in crate::redaction::transform::FormLoader::content(forms, form)? {
                match op? {
                    Operator::BeginMarkedContentDict { properties, .. } => match &*properties {
                        Object::Dictionary(dict) => mcids.extend(
                            dict.get("MCID")
                                .and_then(Object::as_integer)
                                .and_then(|mcid| u32::try_from(mcid).ok()),
                        ),
                        Object::Name(name) => mcids.extend(resources.mcids.get(name.as_str())),
                        _ => {},
                    },
                    Operator::Do { name } => whole.extend(resources.forms.get(name.as_str())),
                    _ => {},
                }
            }
            strip.content(&dict, (page, Some(form.id)), &mcids)?;
        }
        // The forms and images themselves, which an element may own as objects.
        let objects = (scope.forms.iter().map(|form| form.source))
            .chain(scope.placements.iter().map(|image| image.source))
            .chain(scope.dropped_forms.iter().copied())
            .chain(scope.dropped_images.iter().copied());
        let objects: BTreeSet<u32> = objects.map(|object| object.id).collect();
        for id in objects {
            crate::cancel::poll()?;
            let object = forms.load(ObjectRef::new(id, 0))?;
            let dict = object.as_dict().cloned().unwrap_or_default();
            strip.annotation(&DroppedAnnotation { id: Some(id), dict })?;
        }
        Ok(())
    }

    /// Adds to `states` the codes of every redacted scope and the resource
    /// each font entry is named by, and the direct font dictionaries.
    #[allow(clippy::too_many_arguments)]
    fn collect_font_use(
        &self,
        forms: &DocForms,
        key: &mut ScopeKey,
        scope: &Scope,
        resources: &Object,
        states: &mut BTreeMap<u32, FontState>,
        directs: &mut Vec<(ScopeKey, String, HashMap<String, Object>, FontCodes)>,
        names: &mut Vec<(ScopeKey, String, FontEntry)>,
    ) -> Result<()> {
        let entries = font_entries(&self.source, resources)?;
        for (name, codes) in &scope.fonts {
            crate::cancel::poll()?;
            match entries.get(name) {
                Some(FontEntry::Reference(r)) => {
                    let state = states.entry(r.id).or_default();
                    state.removed.union_with(&codes.removed);
                    state.scoped.union_with(&codes.surviving);
                    names.push((key.clone(), name.clone(), FontEntry::Reference(*r)));
                },
                // Two copies of one form have one key, and one font between them.
                Some(FontEntry::Direct(dict)) => {
                    match directs.iter_mut().find(|(k, n, _, _)| k == key && n == name) {
                        Some((_, _, _, known)) => {
                            known.removed.union_with(&codes.removed);
                            known.surviving.union_with(&codes.surviving);
                        },
                        None => directs.push((key.clone(), name.clone(), dict.clone(), codes.clone())),
                    }
                },
                None => {},
            }
        }
        for form in &scope.forms {
            let dict = forms.load(form.source)?.as_dict().cloned().unwrap_or_default();
            let inner = forms.resources_of(&dict, form.enclosing.as_ref())?;
            key.1.push(form.source.id);
            self.collect_font_use(forms, key, &form.scope, &inner, states, directs, names)?;
            key.1.pop();
        }
        Ok(())
    }

    /// Decides again each redacted page that an edit changed: one that is also
    /// flattened, with its flattened appearances drawn first, so the redaction
    /// removes what a flattened value shows under a box, and any page when
    /// objects are staged, since a mark or a font may have been staged on it.
    /// The pages are decided again on every save: the edit may have come after
    /// the redaction was applied, and what it drew under a box goes too.
    pub(super) fn prepare_flat_redactions(&mut self) -> Result<()> {
        #[cfg(not(feature = "rendering"))]
        #[allow(unreachable_code, unused_variables)]
        {
            return Ok(());
        }
        let mut pages: Vec<usize> = self.redacted_pages.keys().copied().collect();
        pages.sort_erased();
        let acro_form = self.source().acro_form();
        let staged = !self.staged_objects().is_empty();
        for src in pages {
            crate::cancel::poll()?;
            let annots = self.edit.annotation_marks().contains_key(&src);
            let widgets = self.edit.form_marks().contains(&src);
            let had = self.redacted_pages[&src].flat.is_some();
            if !annots && !widgets && !had && !staged {
                continue;
            }
            let mut flat = FlatPage {
                sets: Vec::new(),
                overlay: Vec::new(),
                removed: Default::default(),
                added: Default::default(),
            };
            // ── pdf_manipulator patch: backport of upstream 0.3.81: a flattened appearance takes a name the page does not use ──
            let taken = crate::host::page_resources::category(
                &Self::inherited_resources(&self.source, src)?.as_dict().cloned().unwrap_or_default(),
                "XObject",
                |r| self.source.load_object(r),
            )?;
            // ── end pdf_manipulator patch ──
            if annots {
                let drawn = self.get_annotation_appearances(src, &acro_form, &Default::default())?;
                flat.removed.extend(drawn.removed);
                flat.added.extend(drawn.added);
                self.push_flat_set(&mut flat, drawn.appearances, "FlatAnnot", &taken);
            }
            if widgets {
                let drawn = self.get_widget_appearances(src, &acro_form)?;
                flat.removed.extend(drawn.removed);
                self.push_flat_set(&mut flat, drawn.appearances, "FlatForm", &taken);
            }
            let flat = (!flat.sets.is_empty()).then_some(flat);
            let decided = (|| {
                let _staged = self.staged_view();
                let page = &self.redacted_pages[&src];
                let resources = Self::inherited_resources(&self.source, src)?;
                let fonts = Self::font_metrics_of(&self.source, &resources, None, true)?;
                let resources = Self::with_flat_xobjects(&self.source, resources, flat.as_ref())?;
                let images = Self::image_resources_of(&self.source, &resources, flat.as_ref())?;
                let forms = DocForms {
                    source: &self.source,
                    page_resources: resources,
                    flat: flat.as_ref(),
                };
                let outcome = Self::run_redaction_pass(
                    &page.regions,
                    &page.opts,
                    &fonts,
                    &images,
                    &forms,
                    self.source.page_operators(src)?,
                    flat.as_ref().map_or(&[][..], |flat| flat.overlay.as_slice()),
                    None,
                    &mut std::io::sink(),
                )?;
                #[cfg(feature = "rendering")]
                self.validate_scope(&outcome.scope, &forms, &forms.page_resources)?;
                Ok((outcome, fonts))
            })();
            let (outcome, fonts) = decided.map_err(|e| self.refused_on(src, e))?;
            if let Some(page) = self.redacted_pages.get_mut(&src) {
                page.fonts = fonts;
                page.scope = outcome.scope;
                page.report = outcome.report;
                page.flat = flat;
            }
        }
        Ok(())
    }

    /// Numbers the appearances of one kind of flattening and appends their
    /// overlay to `flat`.
    fn push_flat_set(
        &mut self,
        flat: &mut FlatPage,
        #[allow(unused_mut)] mut appearances: Vec<AnnotationAppearance>,
        stem: &str,
        taken: &HashMap<String, Object>,
    ) {
        if appearances.is_empty() {
            return;
        }
        #[cfg(test)]
        if let Some(first) = appearances.first_mut() {
            let extras = crate::host::flat_extras_seam::TEST_FLAT_EXTRAS.with(|extras| extras.take());
            first.extra_objects.extend(extras);
        }
        let xobjects: Vec<(u32, String)> = crate::host::page_resources::unused_names(taken, stem, appearances.len())
            .into_iter()
            .map(|name| (self.allocate_object_id(), name))
            .collect();
        let names: Vec<String> = xobjects.iter().map(|(_, name)| name.clone()).collect();
        flat.overlay.extend(self.generate_flatten_overlay(&appearances, &names));
        flat.sets.push(FlatSet { appearances, xobjects });
    }

    /// The forms of redacted page `src`, as its pass opens them.
    pub(super) fn forms_of(&self, src: usize) -> Result<DocForms<'_>> {
        Ok(DocForms {
            source: &self.source,
            page_resources: Self::inherited_resources(&self.source, src)?,
            flat: self.redacted_pages[&src].flat.as_ref(),
        })
    }

    /// Decides the scrub of the redacted pages for one save, without writing
    /// or numbering anything.
    fn compute_scrub(&self) -> Result<Computed> {
        #[cfg(not(feature = "rendering"))]
        #[allow(unreachable_code, unused_variables)]
        {
            return Err(crate::error::Error::Unsupported(crate::host::left_out::left_out("redaction", "render")));
        }
        let mut sources: Vec<usize> = self.redacted_pages.keys().copied().collect();
        sources.sort_erased();
        let mut forms: HashMap<usize, DocForms> = HashMap::new();
        for src in &sources {
            forms.insert(*src, self.forms_of(*src)?);
        }

        let mut states: BTreeMap<u32, FontState> = BTreeMap::new();
        let mut directs = Vec::new();
        let mut names = Vec::new();
        for src in &sources {
            let page = &self.redacted_pages[src];
            let resources = Self::inherited_resources(&self.source, *src)?;
            let mut key = (*src, Vec::new());
            self.collect_font_use(
                &forms[src],
                &mut key,
                &page.scope,
                &resources,
                &mut states,
                &mut directs,
                &mut names,
            )?;
        }
        states.retain(|_, state| {
            state
                .removed
                .iter()
                .any(|code| !state.scoped.contains(code))
        });
        directs.retain(|(_, _, _, codes)| codes.has_redaction_only_code());

        let reader = Reader {
            source: &self.source,
            flats: sources.iter().filter_map(|src| self.redacted_pages[src].flat.as_ref()).collect(),
        };
        let mut rewrites: Vec<(u32, bool, Rewritten)> = Vec::new();
        if !states.is_empty() {
            self.count_users(&sources, &forms, &mut states)?;
            for (id, state) in &states {
                let mut surviving = state.scoped.clone();
                if !state.uncountable {
                    surviving.union_with(&state.counted);
                }
                let font = reader.load_object(ObjectRef::new(*id, 0))?;
                let Some(dict) = font.as_dict() else { continue };
                if let Some(rewritten) = rewrite_font(&reader, dict, &state.removed, &surviving)? {
                    rewrites.push((*id, !state.uncountable, rewritten));
                }
            }
        }
        let mut direct_rewrites: Vec<(ScopeKey, String, Rewritten)> = Vec::new();
        for (key, name, dict, codes) in &directs {
            if let Some(rewritten) = rewrite_font(&reader, dict, &codes.removed, &codes.surviving)? {
                direct_rewrites.push((key.clone(), name.clone(), rewritten));
            }
        }
        let structure = self.structure_overrides(&forms)?;
        Ok(Computed { rewrites, direct_rewrites, names, structure })
    }

    /// Plans the scrub of the redacted pages for one save: the fonts whose
    /// removed codes no surviving text shows, and the structure strings. The
    /// fonts counted in every user are rewritten where they are; the others
    /// are copied for the redacted pages.
    pub(super) fn plan_scrub(&mut self, prune: &mut PagePrune) -> Result<Scrub> {
        #[cfg(not(feature = "rendering"))]
        #[allow(unreachable_code, unused_variables)]
        {
            return Ok(Scrub::default());
        }
        let mut scrub = Scrub::default();
        if self.redacted_pages.is_empty() {
            return Ok(scrub);
        }
        let Computed { rewrites, direct_rewrites, names, structure } = {
            let _staged = self.staged_view();
            self.compute_scrub()?
        };

        let mut copies: HashMap<u32, u32> = HashMap::new();
        for (id, in_place, mut rewritten) in rewrites {
            if self.is_flat_extra(id) {
                self.rewrite_flat_font(id, rewritten);
                scrub.fonts_scrubbed += 1;
                continue;
            }
            self.place_descendant(&mut rewritten, in_place, prune, &mut scrub);
            self.finish_font(&mut rewritten, &mut scrub);
            let font = Object::Dictionary(rewritten.dict);
            if in_place {
                prune.overrides.insert(id, font);
            } else {
                let copy = self.allocate_object_id();
                scrub.objects.push((copy, font));
                copies.insert(id, copy);
            }
            scrub.fonts_scrubbed += 1;
        }
        for (key, name, mut rewritten) in direct_rewrites {
            self.place_descendant(&mut rewritten, false, prune, &mut scrub);
            self.finish_font(&mut rewritten, &mut scrub);
            scrub.fonts.entry(key).or_default().insert(name, Object::Dictionary(rewritten.dict));
            scrub.fonts_scrubbed += 1;
        }
        for (key, name, entry) in names {
            // The copy of a font an ExtGState sets has no `/Font` entry to take:
            // the state goes on naming the original, which other content shows.
            if is_state_font_key(&name) {
                continue;
            }
            if let FontEntry::Reference(r) = entry {
                if let Some(copy) = copies.get(&r.id) {
                    scrub
                        .fonts
                        .entry(key)
                        .or_default()
                        .insert(name, Object::Reference(ObjectRef::new(*copy, 0)));
                }
            }
        }
        for (id, element) in structure {
            prune.overrides.insert(id, element);
        }
        Ok(scrub)
    }

    /// Whether `id` is an object a flattened appearance of a redacted page
    /// carries beside it, which only the appearance holds.
    fn is_flat_extra(&self, id: u32) -> bool {
        self.redacted_pages
            .values()
            .any(|page| page.flat.as_ref().is_some_and(|flat| flat.extra(id).is_some()))
    }

    /// Writes the scrubbed font `rewritten` over the objects of the fallback
    /// font `id` that a flattened appearance carries: the appearance is the
    /// only user of its font, so the font is rewritten where it is.
    fn rewrite_flat_font(&mut self, id: u32, mut rewritten: Rewritten) {
        let old_cmap = rewritten.dict.get("ToUnicode").and_then(Object::as_reference);
        let mut replacements: Vec<(u32, Object)> = Vec::new();
        let mut descriptors = Vec::new();
        if let Some(descendant) = rewritten.descendant.take() {
            let named = descendant.dict.get("FontDescriptor").and_then(Object::as_reference);
            descriptors.extend(named.zip(descendant.descriptor));
            replacements.push((descendant.reference.id, Object::Dictionary(descendant.dict)));
        }
        let named = rewritten.dict.get("FontDescriptor").and_then(Object::as_reference);
        descriptors.extend(named.zip(rewritten.descriptor.take()));
        for (reference, descriptor) in descriptors {
            replacements.push((reference.id, Object::Dictionary(descriptor)));
        }
        if let (Some(bytes), Some(old)) = (rewritten.to_unicode.take(), old_cmap) {
            let mut dict = HashMap::new();
            dict.insert("Length".to_string(), Object::Integer(bytes.len() as i64));
            replacements.push((old.id, Object::stream(dict, bytes::Bytes::from(bytes))));
        }
        // The objects the rewritten font no longer names are not written: the
        // procedures of the glyphs only the removed text showed.
        for orphan in std::mem::take(&mut rewritten.orphans) {
            if Some(orphan) == old_cmap.map(|r| r.id) {
                continue;
            }
            for page in self.redacted_pages.values_mut() {
                if let Some(flat) = page.flat.as_mut() {
                    flat.remove_extra(orphan);
                }
            }
        }
        replacements.push((id, Object::Dictionary(rewritten.dict)));
        for (target, object) in replacements {
            for page in self.redacted_pages.values_mut() {
                if let Some(flat) = page.flat.as_mut() {
                    if flat.extra(target).is_some() {
                        flat.replace_extra(target, object);
                        break;
                    }
                }
            }
        }
    }

    /// Places the descendant CID font `rewritten` carries: over its object
    /// when the font is rewritten where it is, else as a new object the
    /// font copy names.
    fn place_descendant(
        &mut self,
        rewritten: &mut Rewritten,
        in_place: bool,
        prune: &mut PagePrune,
        scrub: &mut Scrub,
    ) {
        let Some(mut descendant) = rewritten.descendant.take() else { return };
        if let Some(descriptor) = descendant.descriptor.take() {
            self.place_descriptor(&mut descendant.dict, descriptor, scrub);
        }
        let font = Object::Dictionary(descendant.dict);
        if in_place {
            prune.overrides.insert(descendant.reference.id, font);
            return;
        }
        let copy = self.allocate_object_id();
        scrub.objects.push((copy, font));
        rewritten.dict.insert(
            "DescendantFonts".to_string(),
            Object::Array(vec![Object::Reference(ObjectRef::new(copy, 0))]),
        );
    }

    /// Allocates the streams `rewritten` names and sets the entries that
    /// point at them.
    fn finish_font(&mut self, rewritten: &mut Rewritten, scrub: &mut Scrub) {
        if let Some(bytes) = rewritten.to_unicode.take() {
            let (id, length_id) = (self.allocate_object_id(), self.allocate_object_id());
            rewritten
                .dict
                .insert("ToUnicode".to_string(), Object::Reference(ObjectRef::new(id, 0)));
            scrub.streams.push(NewStream { id, length_id, dict: HashMap::new(), bytes });
        }
        if let Some(descriptor) = rewritten.descriptor.take() {
            self.place_descriptor(&mut rewritten.dict, descriptor, scrub);
        }
    }

    /// Writes `descriptor` as a new object and points `font` at it.
    fn place_descriptor(
        &mut self,
        font: &mut HashMap<String, Object>,
        descriptor: HashMap<String, Object>,
        scrub: &mut Scrub,
    ) {
        let id = self.allocate_object_id();
        scrub.objects.push((id, Object::Dictionary(descriptor)));
        font.insert("FontDescriptor".to_string(), Object::Reference(ObjectRef::new(id, 0)));
    }

    /// Counts, for every font of `states`, the codes the rest of the document
    /// shows: the pages the redaction did not touch, the forms and
    /// appearances they draw, and what the redacted pages keep. A font the
    /// AcroForm offers its fields is shown by values that do not exist yet:
    /// it cannot be counted.
    fn count_users(
        &self,
        sources: &[usize],
        forms: &HashMap<usize, DocForms>,
        states: &mut BTreeMap<u32, FontState>,
    ) -> Result<()> {
        let catalog = self.source.catalog()?;
        if let Some(acroform) = catalog.as_dict().and_then(|c| c.get("AcroForm")) {
            let acroform = self.source.resolve_object(acroform)?;
            if let Some(defaults) = acroform.as_dict().and_then(|a| a.get("DR")) {
                let defaults = self.source.resolve_object(defaults)?;
                for entry in font_entries(&self.source, &defaults)?.values() {
                    if let FontEntry::Reference(r) = entry {
                        if let Some(state) = states.get_mut(&r.id) {
                            state.uncountable = true;
                        }
                    }
                }
            }
        }
        let dropped = self.redacted_annotation_ids()?;
        let mut counter = Counter { source: &self.source, states, visited: HashSet::new() };
        for index in 0..self.source.page_count()? {
            crate::cancel::poll()?;
            let page_ref = self.source.get_page_ref(index)?;
            let page = self.source.load_object(page_ref)?;
            let resources = Self::inherited_resources(&self.source, index)?;
            if sources.contains(&index) {
                counter.count_kept(&self.redacted_pages[&index].scope, &resources, &forms[&index])?;
            } else {
                match self.source.page_operators(index) {
                    Ok(ops) => counter.count_stream(ops, &resources, 0)?,
                    Err(_) => counter.give_up(&resources)?,
                }
            }
            counter.count_annotations(&page, &dropped)?;
        }
        Ok(())
    }
}
