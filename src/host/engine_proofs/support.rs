//! Builders the engine proofs share.

use crate::editor::DocumentEditor;

pub(super) use crate::host::cpu_clock::{resolution_secs, thread_cpu_secs};

/// Objects are numbered from 1 in the order given; offsets are computed.
pub(super) fn pdf_from_objects(objs: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for o in objs {
        offsets.push(out.len());
        out.extend_from_slice(o);
    }
    let xref_at = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n", objs.len() + 1)
            .as_bytes(),
    );
    out
}

pub(super) fn obj(id: u32, body: &str) -> (u32, Vec<u8>) {
    (id, format!("{id} 0 obj\n{body}\nendobj\n").into_bytes())
}

/// A stream object with an empty dictionary, as `write_pdf` takes it.
pub(super) fn stream(id: u32, data: &[u8]) -> (u32, Vec<u8>) {
    (id, stream_object(id, "", data))
}

/// The `TJ` offset that goes back over an acute accent of `font` at `size` and
/// 0.11 em more, so that the letter after it is set under the accent, as TeX
/// sets it. It is read from the accent's advance, not written down.
pub(super) fn back_under_acute(font: &str, size: f32) -> f32 {
    let page = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Contents 4 0 R \
             /Resources << /Font << /F1 5 0 R >> >> >>",
        ),
        stream(4, format!("BT /F1 {size} Tf 100 700 Td (\\302) Tj ET").as_bytes()),
        obj(5, &format!("<< /Type /Font /Subtype /Type1 /BaseFont /{font} >>")),
    ]);
    let doc = crate::PdfDocument::from_bytes(page).expect("the fixture parses");
    let acute = doc.extract_chars(0).expect("the accent reads")[0].advance_width;
    ((acute / size + 0.11) * 1000.0).round()
}

/// Writes objects by their ids in order. The ids need not be consecutive.
pub(super) fn write_pdf(objs: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut sorted: Vec<&(u32, Vec<u8>)> = objs.iter().collect();
    sorted.sort_by_key(|(id, _)| *id);
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = std::collections::BTreeMap::new();
    for (id, bytes) in sorted {
        offsets.insert(*id, out.len());
        out.extend_from_slice(bytes);
    }
    let size = objs.iter().map(|(id, _)| *id).max().unwrap_or(0) + 1;
    let xref_at = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for id in 1..size {
        match offsets.get(&id) {
            Some(off) => out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes()),
            None => out.extend_from_slice(b"0000000000 65535 f \n"),
        }
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n").as_bytes(),
    );
    out
}

pub(super) fn stream_object(id: u32, dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("{id} 0 obj\n<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes(),
        data.to_vec(),
        b"\nendstream\nendobj\n".to_vec(),
    ]
    .concat()
}

/// A page 100 points square holding `content` with the `resources` named, plus
/// the objects `extra`, numbered from 5.
pub(super) fn page_with(content: &str, resources: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    let mut objects = vec![
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
        b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
        format!("3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << {resources} >> /Contents 4 0 R >>\nendobj\n").into_bytes(),
        stream_object(4, "", content.as_bytes()),
    ];
    objects.extend_from_slice(extra);
    pdf_from_objects(&objects)
}

/// The page drawn at one pixel a point, on white.
#[cfg(feature = "rendering")]
pub(super) fn render_of(pdf: &[u8]) -> image::RgbaImage {
    let doc = crate::PdfDocument::from_bytes(pdf.to_vec()).unwrap();
    let options = crate::rendering::RenderOptions::with_dpi(72);
    let rendered = crate::rendering::render_page(&doc, 0, &options).unwrap();
    image::load_from_memory(&rendered.data).unwrap().to_rgba8()
}

/// The colour of the pixel holding the page point `(x, y)`, y up.
#[cfg(feature = "rendering")]
pub(super) fn colour_at(img: &image::RgbaImage, x: u32, y: u32) -> [u8; 3] {
    let px = img.get_pixel(x, 99 - y).0;
    [px[0], px[1], px[2]]
}

pub(super) fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// An editor opened from a file written for it, the way a caller opens one
/// from disk.
pub(super) fn open_editor_from_bytes(bytes: &[u8], tag: &str) -> DocumentEditor {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!("pdf_oxide_{tag}_{}_{id}.pdf", std::process::id()));
    std::fs::write(&tmp, bytes).unwrap();
    let editor = DocumentEditor::open(&tmp).unwrap();
    let _ = std::fs::remove_file(&tmp);
    editor
}

fn pdfs_under(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            pdfs_under(&path, out);
        } else if path.extension().is_some_and(|e| e == "pdf") {
            out.push(path);
        }
    }
}

/// Every PDF of the crate's fixtures and of the bench corpus when it is present.
pub(super) fn corpus_pdfs() -> Vec<std::path::PathBuf> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut out = Vec::new();
    for dir in [root.join("tests/fixtures"), root.join("../../tool/bench/.corpus")] {
        if dir.is_dir() {
            pdfs_under(&dir, &mut out);
        } else {
            println!("skipped, absent: {}", dir.display());
        }
    }
    out
}
