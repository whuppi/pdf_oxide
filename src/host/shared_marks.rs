//! What watermark calls share: a call per page writes one form, one dictionary
//! and one set of fallback fonts, not one each call.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! The lists are short and hold only the latest, so what they keep does not
//! grow with the calls. An entry counts only while the objects it recorded are
//! still staged as recorded, so an undone operation or a replaced source leaves
//! nothing that can be used.

use std::collections::HashMap;

use crate::editor::DocumentEditor;
use crate::fonts::GlyphRemapper;
use crate::object::{Object, ObjectRef};

/// The objects kept, and the font sets kept.
const OBJECTS: usize = 8;
const FONTS: usize = 4;

/// The fallback fonts one text was embedded with.
#[derive(Clone)]
pub(crate) struct MarkFonts {
    /// The text the fonts were subset to.
    pub text: String,
    /// The font resources the content names, and the remappers it was written
    /// with.
    pub resources: HashMap<String, Object>,
    pub remappers: HashMap<String, GlyphRemapper>,
    /// Every object the fonts staged.
    pub staged: Vec<(u32, Object)>,
}

/// The latest objects and fonts the watermark calls of an editor staged.
#[derive(Default)]
pub(crate) struct SharedMarks {
    objects: Vec<(Object, u32)>,
    fonts: Vec<MarkFonts>,
    /// The latest dictionaries a page carried itself.
    carried: Vec<Object>,
}

/// `object` as a page carries it: itself the first time, a reference to one
/// staged copy when an equal one was carried before, so pages that differ cost
/// no object of their own.
pub(crate) fn shared_from_second(editor: &mut DocumentEditor, object: Object) -> Object {
    if editor.shared_marks.carried.contains(&object) {
        return Object::Reference(ObjectRef::new(shared_object(editor, object), 0));
    }
    let carried = &mut editor.shared_marks.carried;
    carried.truncate(OBJECTS - 1);
    carried.insert(0, object.clone());
    object
}

fn staged(editor: &mut DocumentEditor, id: u32, object: &Object) -> bool {
    editor.modified_objects_mut().get(&id) == Some(object)
}

/// The id of a staged object equal to `object`, staging it when there is none.
pub(crate) fn shared_object(editor: &mut DocumentEditor, object: Object) -> u32 {
    let found = editor
        .shared_marks
        .objects
        .iter()
        .find(|(kept, _)| *kept == object)
        .map(|&(_, id)| id);
    if let Some(id) = found {
        if staged(editor, id, &object) {
            return id;
        }
    }
    let id = editor.alloc_id();
    editor.insert_modified(id, object.clone());
    let kept = &mut editor.shared_marks.objects;
    kept.retain(|(held, _)| *held != object);
    kept.truncate(OBJECTS - 1);
    kept.insert(0, (object, id));
    id
}

/// The fonts an earlier call embedded for `text`, when they are still staged.
pub(crate) fn shared_fonts(editor: &mut DocumentEditor, text: &str) -> Option<MarkFonts> {
    let fonts = editor.shared_marks.fonts.iter().find(|f| f.text == text)?.clone();
    fonts
        .staged
        .iter()
        .all(|(id, object)| staged(editor, *id, object))
        .then_some(fonts)
}

/// Keeps `fonts` for the next call that writes the same text.
pub(crate) fn keep_fonts(editor: &mut DocumentEditor, fonts: MarkFonts) {
    let kept = &mut editor.shared_marks.fonts;
    kept.retain(|f| f.text != fonts.text);
    kept.truncate(FONTS - 1);
    kept.insert(0, fonts);
}
