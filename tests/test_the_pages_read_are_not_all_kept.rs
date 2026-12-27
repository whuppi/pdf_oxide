//! Reading page after page of a long document keeps a window of them: the 65th
//! page does not bring every page of the file into memory.
//!
//! This file is fork-only code (NOT upstream).

use pdf_oxide::PdfDocument;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

static LIVE: AtomicUsize = AtomicUsize::new(0);

struct Live;

unsafe impl GlobalAlloc for Live {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(p, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Live = Live;

#[test]
fn the_65th_page_of_40000_does_not_load_them_all() {
    const PAGES: usize = 40_000;
    let kids: String = (0..PAGES).map(|i| format!("{} 0 R ", 3 + i)).collect();
    let note = "a".repeat(1000);
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    let mut add = |body: String| {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", offsets.len()).as_bytes());
    };
    add("<< /Type /Catalog /Pages 2 0 R >>".into());
    add(format!("<< /Type /Pages /Kids [{kids}] /Count {PAGES} /MediaBox [0 0 100 100] >>"));
    for _ in 0..PAGES {
        add(format!("<< /Type /Page /Parent 2 0 R /Note ({note}) >>"));
    }
    let table = pdf.len();
    let size = PAGES + 3;
    pdf.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for at in offsets {
        pdf.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n").as_bytes(),
    );

    let doc = PdfDocument::from_bytes(pdf).expect("opens");
    doc.get_page(0).expect("reads");
    let before = LIVE.load(Ordering::Relaxed);
    for i in 1..200 {
        doc.get_page(i).expect("reads");
    }
    let held = LIVE.load(Ordering::Relaxed).saturating_sub(before);
    assert!(held < 2 * 1024 * 1024, "{held} bytes held after 200 pages");
}
