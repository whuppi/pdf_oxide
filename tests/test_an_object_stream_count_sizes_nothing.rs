//! The number of objects an object stream declares is checked against the
//! table that names them before it sizes anything.
//!
//! This file is fork-only code (NOT upstream).
//!
//! `/N` (ISO 32000-1:2008 Table 16) is the file's word. A stream of a few
//! bytes that declares a million objects asked for sixteen megabytes before
//! the first of them was found missing.

use pdf_oxide::object::Object;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

static LARGEST: AtomicUsize = AtomicUsize::new(0);

struct Largest;

unsafe impl GlobalAlloc for Largest {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Largest = Largest;

#[test]
fn a_declared_count_larger_than_its_table_allocates_nothing() {
    let entries = [
        ("Type", Object::Name("ObjStm".to_string())),
        ("N", Object::Integer(1_000_000)),
        ("First", Object::Integer(8)),
    ];
    let dict = entries.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    let stream = Object::stream(dict, b"1 0 2 5 << >> << >>".to_vec());
    LARGEST.store(0, Ordering::Relaxed);
    let parsed = pdf_oxide::objstm::parse_object_stream(&stream);
    let largest = LARGEST.load(Ordering::Relaxed);
    assert!(parsed.is_err(), "the table names two objects, not a million");
    assert!(largest < 256 * 1024, "one allocation of {largest} bytes");
}
