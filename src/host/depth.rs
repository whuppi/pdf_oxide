//! One limit for every recursive read of file data.
//!
//! A file decides how deep its arrays, its page tree or its forms nest, and a
//! stack that runs out ends the process: no `catch_unwind` sees it. So every
//! walk that follows file data stops at [`MAX_FILE_DEPTH`].
//!
//! The parsers count their own nesting. A walk over references, which calls
//! itself once per object, holds a [`Level`] for as long as that call lasts;
//! the count is one for the thread, so walks that call each other share it.

use std::cell::Cell;

use crate::error::{Error, Result};

/// The deepest nesting read from a file. Lawful files nest a few tens of
/// levels at most; 256 levels of the deepest walk fit many times over in the
/// 2 MiB stack a job runs on, and in the stack of the browser build.
pub const MAX_FILE_DEPTH: usize = 256;

thread_local! {
    static DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// One level of a walk; dropping it leaves the level.
#[must_use = "the level is left when it is dropped"]
pub(crate) struct Level(());

/// Enters one more level, or refuses past [`MAX_FILE_DEPTH`].
pub(crate) fn enter() -> Result<Level> {
    DEPTH.with(|depth| {
        let now = depth.get();
        if now >= MAX_FILE_DEPTH {
            return Err(Error::RecursionLimitExceeded(MAX_FILE_DEPTH as u32));
        }
        depth.set(now + 1);
        Ok(Level(()))
    })
}

impl Drop for Level {
    fn drop(&mut self) {
        DEPTH.with(|depth| depth.set(depth.get() - 1));
    }
}
