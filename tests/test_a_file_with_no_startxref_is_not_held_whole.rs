//! A file with no `startxref` is rebuilt a window at a time: neither the search
//! for the keyword nor the scan for objects holds it whole.
//!
//! This file is fork-only code (NOT upstream).

use pdf_oxide::PdfDocument;
use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Write;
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

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        LARGEST.fetch_max(size, Ordering::Relaxed);
        unsafe { System.realloc(p, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Largest = Largest;

#[test]
fn a_large_file_with_no_startxref_opens_in_windows() {
    let mut file = tempfile::NamedTempFile::new().expect("a file");
    file.write_all(
        b"%PDF-1.5\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n\
          2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n\
          3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>\nendobj\n",
    )
    .expect("writes");
    let block = vec![b' '; 1024 * 1024];
    for _ in 0..64 {
        file.write_all(&block).expect("writes");
    }
    file.write_all(b"trailer\n<< /Size 4 /Root 1 0 R >>\n").expect("writes");
    LARGEST.store(0, Ordering::Relaxed);
    let doc = PdfDocument::open(file.path()).expect("opens");
    let largest = LARGEST.load(Ordering::Relaxed);
    assert_eq!(doc.page_count().expect("counts"), 1);
    assert!(largest < 20 * 1024 * 1024, "one allocation of {largest} bytes for a 64 MiB file");
}
