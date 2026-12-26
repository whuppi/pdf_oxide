//! A document read as the edits staged on it left it.
//!
//! An editor keeps the objects it changed beside its source document. Code that
//! takes the document alone reads past them: a redaction would decide a page
//! from the file and miss what an edit drew on it. While a [`Laid`] is held,
//! `PdfDocument::load_object` answers with the staged object where there is one,
//! so everything that reads through the document sees the page the save writes.
//!
//! It is held round one piece of work and never round a change of the staged
//! objects, which would copy them all.

use crate::cache::MutexExt;
use crate::object::Object;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

type Objects = Arc<HashMap<u32, Object>>;

/// The staged objects laid over a document, none most of the time.
#[derive(Default)]
pub(crate) struct Overlay {
    /// Whether `objects` holds any: read on every load, without the lock.
    on: AtomicBool,
    objects: Mutex<Option<Objects>>,
}

impl Overlay {
    pub(crate) fn is_on(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    /// The staged object `id`.
    pub(crate) fn get(&self, id: u32) -> Option<Object> {
        if !self.is_on() {
            return None;
        }
        self.objects.lock_or_recover().as_ref()?.get(&id).cloned()
    }

    /// Lays `objects` over the document until the returned value is dropped.
    pub(crate) fn lay(self: &Arc<Self>, objects: Objects) -> Laid {
        let before = self.set(Some(objects));
        Laid { overlay: Arc::clone(self), before }
    }

    /// Lays `objects` over the document for as long as it is open.
    pub(crate) fn lay_for_good(&self, objects: Objects) {
        self.set(Some(objects));
    }

    fn set(&self, objects: Option<Objects>) -> Option<Objects> {
        self.on.store(objects.is_some(), Ordering::Relaxed);
        std::mem::replace(&mut *self.objects.lock_or_recover(), objects)
    }
}

/// Keeps the staged objects laid; dropping it puts back what was there.
pub(crate) struct Laid {
    overlay: Arc<Overlay>,
    before: Option<Objects>,
}

impl Drop for Laid {
    fn drop(&mut self) {
        let before = self.before.take();
        self.overlay.set(before);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_laid_is_read_until_it_is_dropped() {
        let overlay = Arc::new(Overlay::default());
        let objects = |id: u32| Arc::new(HashMap::from([(id, Object::Integer(i64::from(id)))]));
        assert!(overlay.get(1).is_none());
        let outer = overlay.lay(objects(1));
        {
            let _inner = overlay.lay(objects(2));
            assert!(overlay.get(1).is_none() && overlay.get(2).is_some());
        }
        assert!(overlay.get(1).is_some() && overlay.get(2).is_none());
        drop(outer);
        assert!(!overlay.is_on() && overlay.get(1).is_none());
    }
}
