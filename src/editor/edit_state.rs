//! Whether the editor holds an unsaved edit, and what a flatten read off the
//! annotations it will draw. The fields are private, so an edit can only be
//! recorded through here and no edit can leave an old reading behind.
//!
//! A flatten reads every annotation once, when it is asked for, to refuse what
//! cannot be drawn. The save that draws them takes that reading instead of
//! loading them again.

use std::collections::{HashMap, HashSet};

use crate::object::ObjectRef;

/// What a save needs of one annotation that is not a widget, so that it does
/// not load it to learn it again.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Seen {
    /// Its appearance is this form, drawn into `rect`.
    Form { appearance: ObjectRef, rect: [f32; 4] },
    /// It stays on the page.
    Kept,
    /// It leaves when the annotation it belongs to is drawn.
    Popup { parent: Option<u32> },
}

/// What the flattens asked for have read. An annotation that is not listed is
/// loaded by the save, as one without a reading is.
#[derive(Debug, Default)]
pub(crate) struct FlattenReading {
    /// By object id.
    pub(crate) annotations: HashMap<u32, Seen>,
    /// The widgets the flattens draw, on the pages listed below.
    pub(crate) widgets: HashSet<u32>,
    /// The pages a form flatten read: all of their widgets are listed.
    pub(crate) form_pages: HashSet<usize>,
    /// The pages an annotation flatten read: the widgets among the
    /// annotations it covers are listed.
    pub(crate) annotation_pages: HashSet<usize>,
}

/// The editor's unsaved state that an edit changes as one.
#[derive(Debug, Default)]
pub(crate) struct EditState {
    modified: bool,
    reading: FlattenReading,
}

impl EditState {
    /// An edit was made: there is something to save, and what a flatten read
    /// may no longer be true.
    pub(crate) fn record_edit(&mut self) {
        self.modified = true;
        self.forget_reading();
    }

    /// Nothing is left to save.
    pub(crate) fn saved(&mut self) {
        self.modified = false;
        self.forget_reading();
    }

    /// An undo, or a save of a page subset, puts back whether there was
    /// something to save.
    pub(crate) fn restore(&mut self, modified: bool) {
        self.modified = modified;
        self.forget_reading();
    }

    /// The document the reading was made of was replaced.
    pub(crate) fn forget_reading(&mut self) {
        self.reading = FlattenReading::default();
    }

    pub(crate) fn is_modified(&self) -> bool {
        self.modified
    }

    /// Keeps what a flatten read. Only the flatten that was just recorded may
    /// call it: a later edit drops it.
    pub(crate) fn keep_reading(&mut self, reading: FlattenReading) {
        self.reading = reading;
    }

    /// The reading, for the save that draws from it: what the save itself
    /// stages records edits, which must not drop what it is reading.
    pub(crate) fn take_reading(&mut self) -> FlattenReading {
        std::mem::take(&mut self.reading)
    }

    #[cfg(test)]
    pub(crate) fn has_reading(&self) -> bool {
        !self.reading.form_pages.is_empty() || !self.reading.annotation_pages.is_empty()
    }
}
