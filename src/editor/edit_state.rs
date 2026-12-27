//! Whether the editor holds an unsaved edit, the flattens asked for, and what
//! they read off the annotations they will draw. The fields are private, so an
//! edit can only be recorded through here and a change of marks cannot leave an
//! old reading behind: every edit drops the reading, taking a mark back drops
//! it, and adding a mark is the one change that keeps it.
//!
//! A flatten reads every annotation once, when it is asked for, to refuse what
//! cannot be drawn. The save that draws them takes that reading instead of
//! loading them again.

use std::collections::{HashMap, HashSet};

use crate::host::journal::{Journal, JournalMap, JournalSet, Step};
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

/// What flattening annotations covers on one source page: the annotations
/// the page had at the call. What is added later stays an annotation.
#[derive(Debug, Clone, Default)]
pub(crate) struct FlattenedAnnotations {
    /// The object ids of the page's `/Annots` entries
    pub(crate) ids: HashSet<u32>,
    /// How many annotations the session had added that are not objects yet,
    /// the first ones of the page's new annotations
    pub(crate) pending: usize,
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
#[derive(Debug)]
pub(crate) struct EditState {
    modified: bool,
    reading: FlattenReading,
    /// The source pages a form flatten is asked for.
    flatten_forms: JournalSet<usize>,
    /// What an annotation flatten is asked for, by source page.
    flatten_annotations: JournalMap<usize, FlattenedAnnotations>,
    /// Pages are being taken out by number: the output holds the pages named,
    /// and is not the whole document.
    extracting: bool,
}

impl Default for EditState {
    fn default() -> Self {
        Self {
            modified: false,
            reading: FlattenReading::default(),
            flatten_forms: JournalSet::new(),
            flatten_annotations: JournalMap::new(),
            extracting: false,
        }
    }
}

impl EditState {
    /// An edit was made: there is something to save, and what a flatten read
    /// may no longer be true.
    pub(crate) fn record_edit(&mut self) {
        self.modified = true;
        self.forget_reading();
    }

    /// Marks whether pages are being taken out by number, and says what it was.
    pub(crate) fn set_extracting(&mut self, extracting: bool) -> bool {
        std::mem::replace(&mut self.extracting, extracting)
    }

    pub(crate) fn is_extracting(&self) -> bool {
        self.extracting
    }

    /// Adds source pages to the form flatten. Nothing already read changes, so
    /// the reading stays.
    pub(crate) fn mark_forms(&mut self, pages: impl IntoIterator<Item = usize>) -> crate::error::Result<()> {
        self.modified = true;
        for page in pages {
            crate::cancel::poll()?;
            self.flatten_forms.insert(page);
        }
        Ok(())
    }

    /// Adds the annotation flatten of source page `page`. Nothing already read
    /// changes, so the reading stays.
    pub(crate) fn mark_annotations(&mut self, page: usize, scope: FlattenedAnnotations) {
        self.modified = true;
        self.flatten_annotations.insert(page, scope);
    }

    /// Takes back the annotation flatten of source page `page`.
    pub(crate) fn unmark_annotations(&mut self, page: usize) {
        self.flatten_annotations.remove(&page);
        self.record_edit();
    }

    pub(crate) fn form_marks(&self) -> &HashSet<usize> {
        &self.flatten_forms
    }

    pub(crate) fn annotation_marks(&self) -> &HashMap<usize, FlattenedAnnotations> {
        &self.flatten_annotations
    }

    /// One step of an undoable operation, for the marks. A rollback also goes
    /// through [`Self::restore`], which drops the reading.
    pub(crate) fn step_marks(&mut self, step: Step) {
        self.flatten_forms.step(step);
        self.flatten_annotations.step(step);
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

    /// Adds what a flatten read to what earlier flattens read. Only the
    /// flatten that was just marked may call it: an edit drops it all.
    pub(crate) fn keep_reading(&mut self, reading: FlattenReading) {
        let FlattenReading { annotations, widgets, form_pages, annotation_pages } = reading;
        self.reading.annotations.extend(annotations);
        self.reading.widgets.extend(widgets);
        self.reading.form_pages.extend(form_pages);
        self.reading.annotation_pages.extend(annotation_pages);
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
