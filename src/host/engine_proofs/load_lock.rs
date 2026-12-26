//! Proofs that no load can wait for itself, and that an object the table marks
//! free is looked for in the object streams only when the table is shown to be
//! wrong, once, however many ask. A load that waits never returns and no cancel
//! reaches it, so each load runs on a thread of its own and the proof waits for
//! it with a bound: 60 s, far past what these files take on a loaded machine.

use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use crate::cancel::CancelCheck;
use crate::document::PdfDocument;
use crate::editor::{DocumentEditor, SaveOptions};
use crate::object::{Object, ObjectRef};

/// What `run` answers, or a failure after 60 s in place of a hang.
fn answers<T: Send + 'static>(run: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, answer) = mpsc::channel();
    std::thread::spawn(move || done.send(run()));
    answer.recv_timeout(Duration::from_secs(60)).expect("the load ends")
}

/// A file of `objects`, each at its number, with the numbers of `free` marked
/// free in the table.
fn file(objects: &[(u32, Vec<u8>)], free: &[u32]) -> Vec<u8> {
    let highest = objects.iter().map(|(id, _)| *id).chain(free.iter().copied()).max().unwrap_or(0);
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = vec![None; highest as usize + 1];
    for (id, body) in objects {
        offsets[*id as usize] = Some(pdf.len());
        pdf.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let table = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", highest + 1).as_bytes());
    for (id, offset) in offsets.iter().enumerate().skip(1) {
        match offset {
            // A free object may keep its body: that is what an update leaves.
            Some(_) if free.contains(&(id as u32)) => pdf.extend_from_slice(b"0000000000 00001 f \n"),
            Some(at) => pdf.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes()),
            None => pdf.extend_from_slice(b"0000000000 00000 f \n"),
        }
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n", highest + 1).as_bytes(),
    );
    pdf
}

fn plain(id: u32, body: &str) -> (u32, Vec<u8>) {
    (id, body.as_bytes().to_vec())
}

/// Object 5: an object stream of `members`, its `/Length` the object `length`.
fn object_stream(members: &[(u32, &str)], length: u32) -> (Vec<(u32, Vec<u8>)>, Vec<u32>) {
    let mut header = String::new();
    let mut body = String::new();
    for (number, object) in members {
        header.push_str(&format!("{number} {} ", body.len()));
        body.push_str(object);
        body.push(' ');
    }
    let data = format!("{header}{body}");
    let stream = format!(
        "<< /Type /ObjStm /N {} /First {} /Length {length} 0 R >>\nstream\n{data}\nendstream",
        members.len(),
        header.len()
    );
    let numbers = members.iter().map(|(number, _)| *number).collect();
    (vec![(5, stream.into_bytes()), plain(6, &data.len().to_string())], numbers)
}

/// A healthy table: the catalog is a plain object, object 8 is in the object
/// stream and marked free, and object 9 is nowhere.
fn healthy(length: u32) -> Vec<u8> {
    let (mut objects, members) = object_stream(&[(8, "<< /Deleted true >>")], length);
    objects.push(plain(1, "<< /Type /Catalog /Pages 2 0 R /Gone 9 0 R >>"));
    objects.push(plain(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"));
    objects.push(plain(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"));
    let mut free = members;
    free.extend([4, 7, 9]);
    file(&objects, &free)
}

/// A damaged table: every compressed object is marked free, the catalog among
/// them, as some producers write it, so the table is rebuilt when the file is
/// opened. `length` numbers the object stream's `/Length`, and `more` objects
/// are compressed beside the catalog.
fn damaged(length: u32, catalog: &str, more: &[(u32, &str)], free: &[u32]) -> Vec<u8> {
    let mut members = vec![
        (1, catalog),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"),
    ];
    members.extend_from_slice(more);
    let (objects, mut marked) = object_stream(&members, length);
    marked.extend_from_slice(free);
    file(&objects, &marked)
}

fn load(doc: &PdfDocument, number: u32) -> Object {
    doc.load_object(ObjectRef::new(number, 0)).expect("loads")
}

fn flag(object: &Object, name: &str) -> Option<bool> {
    object.as_dict()?.get(name)?.as_bool()
}

/// No Dart battery can observe it: it counts the sweeps, which no result shows.
#[test]
fn a_free_object_of_a_healthy_table_is_null_and_no_stream_is_swept() {
    let answered = answers(|| {
        let doc = PdfDocument::from_bytes(healthy(6)).expect("opens");
        let both = (load(&doc, 9), load(&doc, 8));
        (both, doc.sweeps.load(Ordering::Relaxed))
    });
    assert_eq!(answered, ((Object::Null, Object::Null), 0));
}

/// No Dart battery can observe it: it reads one object by its number.
#[test]
fn a_free_object_of_a_healthy_table_is_null_though_its_body_is_in_the_file() {
    let answered = answers(|| {
        let pdf = file(
            &[
                plain(1, "<< /Type /Catalog /Pages 2 0 R /Gone 4 0 R >>"),
                plain(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
                plain(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"),
                plain(4, "<< /Deleted true >>"),
            ],
            &[4],
        );
        let doc = PdfDocument::from_bytes(pdf).expect("opens");
        let first = load(&doc, 4);
        doc.clear_object_cache();
        (first, load(&doc, 4), doc.sweeps.load(Ordering::Relaxed))
    });
    assert_eq!(answered, (Object::Null, Object::Null, 0));
}

/// No Dart battery can observe it: it tells a rebuilt table from one that read.
/// The free entry here keeps the offset of the catalog's own body, so only
/// the mark says the table holds no catalog.
#[test]
fn a_root_marked_free_opens_through_the_rebuild() {
    let answered = answers(|| {
        let mut pdf = file(
            &[
                plain(1, "<< /Type /Catalog /Pages 2 0 R >>"),
                plain(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
                plain(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"),
            ],
            &[],
        );
        let entry = b"0000000009 00000 n \n";
        let at = pdf.windows(entry.len()).position(|w| w == entry).expect("the catalog's entry");
        pdf[at + 17] = b'f';
        let doc = PdfDocument::from_bytes(pdf).expect("opens");
        (doc.xref_repaired(), doc.page_count().expect("counts"))
    });
    assert_eq!(answered, (true, 1));
}

/// `bodies` in a file with no usable `startxref`, so its table is rebuilt.
fn torn(bodies: &[String]) -> Vec<u8> {
    let head = [
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n",
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>\nendobj\n",
    ]
    .concat();
    let tail = "trailer\n<< /Size 20 /Root 1 0 R >>\nstartxref\n999999\n%%EOF\n";
    format!("%PDF-1.7\n{head}{}{tail}", bodies.concat()).into_bytes()
}

/// Object `id`: an object stream that holds `member` as object `number`.
fn holding(id: u32, number: u32, member: &str) -> String {
    let first = format!("{number} 0 ");
    let data = format!("{first}{member}");
    format!(
        "{id} 0 obj\n<< /Type /ObjStm /N 1 /First {} /Length {} >>\nstream\n{data}\nendstream\nendobj\n",
        first.len(),
        data.len()
    )
}

fn value(object: &Object) -> Option<String> {
    Some(object.as_dict()?.get("V")?.as_name()?.to_string())
}

/// No Dart battery can observe it: it empties the cache between two loads.
#[test]
fn two_streams_that_hold_a_number_answer_with_the_last_before_and_after_an_eviction() {
    let answered = answers(|| {
        let pdf = torn(&[holding(4, 8, "<< /V /Old >>"), holding(5, 8, "<< /V /New >>")]);
        let doc = PdfDocument::from_bytes(pdf).expect("opens");
        let first = value(&load(&doc, 8));
        doc.clear_object_cache();
        (doc.xref_repaired(), first, value(&load(&doc, 8)))
    });
    assert_eq!(answered, (true, Some("New".into()), Some("New".into())));
}

/// No Dart battery can observe it: it orders the loads.
#[test]
fn a_stream_never_replaces_the_object_the_table_names_as_live() {
    let answered = answers(|| {
        let pdf = torn(&[
            holding(4, 7, "<< /V /InStream >>"),
            "7 0 obj\n<< /V /Live >>\nendobj\n".to_string(),
        ]);
        let doc = PdfDocument::from_bytes(pdf).expect("opens");
        let missing = load(&doc, 15);
        let first = value(&load(&doc, 7));
        doc.clear_object_cache();
        (missing, first, value(&load(&doc, 7)))
    });
    assert_eq!(answered, (Object::Null, Some("Live".into()), Some("Live".into())));
}

/// No Dart battery can observe it: it orders the loads. The header of a
/// stream numbered 7 stands inside another object's stream data, before the
/// object 7 the table names.
#[test]
fn a_header_inside_a_stream_never_takes_the_place_of_a_live_object() {
    let answered = answers(|| {
        let inside = holding(7, 8, "<< /V /Inside >>").replace("endstream\nendobj", "end");
        let pdf = torn(&[
            format!("9 0 obj\n<< /Length {} >>\nstream\n\n{inside}\nendstream\nendobj\n", inside.len() + 1),
            "7 0 obj\n<< /V /Live >>\nendobj\n".to_string(),
        ]);
        let doc = PdfDocument::from_bytes(pdf).expect("opens");
        load(&doc, 15);
        value(&load(&doc, 7))
    });
    assert_eq!(answered, Some("Live".into()));
}

/// No Dart battery can observe it: it empties the cache between two loads.
/// The page tree is broken, so the pages are looked for object by object.
#[test]
fn a_broken_page_tree_sweeps_nothing_in_a_table_that_read() {
    let answered = answers(|| {
        let (mut objects, members) = object_stream(&[(8, "<< /Deleted true >>")], 6);
        objects.push(plain(1, "<< /Type /Catalog /Pages 2 0 R >>"));
        objects.push(plain(2, "<< /Type /Pages /Kids [6 0 R] /Count 1 >>"));
        objects.push(plain(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"));
        let doc = PdfDocument::from_bytes(file(&objects, &members)).expect("opens");
        let page = doc.get_page(0).is_ok();
        let first = load(&doc, 8);
        doc.clear_object_cache();
        (page, first, load(&doc, 8), doc.sweeps.load(Ordering::Relaxed))
    });
    assert_eq!(answered, (true, Object::Null, Object::Null, 0));
}

/// No Dart battery can observe it: it counts the sweeps, which no result shows.
#[test]
fn a_rebuilt_table_is_recovered_from_its_object_streams() {
    let answered = answers(|| {
        let catalog = "<< /Type /Catalog /Pages 2 0 R /Gone 9 0 R >>";
        let doc = PdfDocument::from_bytes(damaged(6, catalog, &[(8, "<< /Kept true >>")], &[9])).expect("opens");
        let pages = doc.page_count().expect("counts");
        (pages, flag(&load(&doc, 8), "Kept"), load(&doc, 9), doc.sweeps.load(Ordering::Relaxed))
    });
    assert_eq!(answered, (1, Some(true), Object::Null, 1));
}

/// The stream's `/Length` is itself marked free: the sweep meets a load that
/// would sweep.
#[test]
fn a_sweep_that_meets_a_free_length_does_not_sweep_again() {
    let answered = answers(|| {
        let catalog = "<< /Type /Catalog /Pages 2 0 R >>";
        let doc = PdfDocument::from_bytes(damaged(9, catalog, &[(8, "<< /Kept true >>")], &[9])).expect("opens");
        (flag(&load(&doc, 8), "Kept"), doc.sweeps.load(Ordering::Relaxed))
    });
    assert_eq!(answered, (Some(true), 1));
}

/// 10,000 references to freed objects, then the recovered one after the cache
/// has let everything go.
#[test]
fn many_free_objects_are_one_sweep_and_what_it_found_is_found_again() {
    let answered = answers(|| {
        let free: Vec<u32> = (100..10_100).collect();
        let catalog = "<< /Type /Catalog /Pages 2 0 R >>";
        let doc = PdfDocument::from_bytes(damaged(6, catalog, &[(8, "<< /Kept true >>")], &free)).expect("opens");
        let nulls = free.iter().filter(|&&id| load(&doc, id) == Object::Null).count();
        doc.clear_object_cache();
        (nulls, flag(&load(&doc, 8), "Kept"), doc.sweeps.load(Ordering::Relaxed))
    });
    assert_eq!(answered, (10_000, Some(true), 1));
}

/// No Dart battery can observe it: it cancels at the first poll of the sweep.
#[test]
fn a_cancel_ends_the_sweep_and_a_later_load_runs_it() {
    let answered = answers(|| {
        let catalog = "<< /Type /Catalog /Pages 2 0 R >>";
        let doc = PdfDocument::from_bytes(damaged(6, catalog, &[(8, "<< /Kept true >>")], &[])).expect("opens");
        doc.clear_object_cache();
        let check = CancelCheck::tripping_at(1);
        let cancelled = {
            let _job = crate::cancel::enter(&check);
            doc.load_object(ObjectRef::new(8, 0)).is_err()
        };
        (cancelled, flag(&load(&doc, 8), "Kept"))
    });
    assert_eq!(answered, (true, Some(true)));
}

/// What a lock on the loads was for: threads that share a document read what
/// one thread reads. Each object is read from the source, in several reads, so
/// a read that moved another's place between its seek and its read would show.
#[test]
fn threads_that_share_a_document_load_what_one_thread_loads() {
    let answered = answers(|| {
        let mut objects = vec![
            plain(1, "<< /Type /Catalog /Pages 2 0 R >>"),
            plain(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            plain(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"),
        ];
        for n in 4..200 {
            objects.push(plain(n, &format!("<< /Fill ({}) /Number {n} >>", "x".repeat(6000 + n as usize))));
        }
        let doc = Arc::new(PdfDocument::from_bytes(file(&objects, &[])).expect("opens"));
        let readers: Vec<_> = (0..8)
            .map(|reader| {
                let doc = Arc::clone(&doc);
                std::thread::spawn(move || {
                    (0..20).all(|_| {
                        doc.clear_object_cache();
                        // Each reader starts elsewhere, so that no two walk in step.
                        (0..196).map(|i| 4 + (i + reader * 23) % 196).all(|n| {
                            let number = doc
                                .load_object(ObjectRef::new(n, 0))
                                .ok()
                                .and_then(|object| object.as_dict()?.get("Number")?.as_integer());
                            number == Some(i64::from(n))
                        })
                    })
                })
            })
            .collect();
        readers.into_iter().all(|reader| reader.join().expect("reads"))
    });
    assert!(answered);
}

/// A page that says "Hidden" at (100, 700) and "Kept" at (100, 300), with
/// `catalog` and `page` entries and `more` objects numbered from 6.
fn page_with(catalog: &str, page: &str, more: &[String]) -> Vec<u8> {
    let content = "/Span << /MCID 0 >> BDC BT /F1 12 Tf 100 700 Td (Hidden) Tj ET EMC \
                   /Span << /MCID 1 >> BDC BT /F1 12 Tf 100 300 Td (Kept) Tj ET EMC";
    let mut objects = vec![
        plain(1, &format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        plain(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        plain(
            3,
            &format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> {page} >>"),
        ),
        plain(4, &format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len())),
        plain(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ];
    for (index, body) in more.iter().enumerate() {
        objects.push(plain(6 + index as u32, body));
    }
    file(&objects, &[])
}

/// `source` with the upper line redacted, saved as the package saves by default.
fn redacted_and_saved(source: Vec<u8>) -> Vec<u8> {
    let mut editor = DocumentEditor::from_bytes(source).expect("opens");
    editor.add_redaction(0, [90.0, 690.0, 200.0, 720.0], None).expect("region");
    editor.apply_redactions_destructive(Default::default()).expect("redaction");
    let options = SaveOptions {
        compress: true,
        garbage_collect: true,
        object_streams: true,
        deflate_level: 9,
        ..Default::default()
    };
    editor.save_to_bytes_with_options(options).expect("saves")
}

/// The save frees the replaced content's number and packs objects into a
/// stream beside a content stream of an indirect `/Length`.
#[test]
fn every_object_of_a_redacted_save_loads() {
    let plain_page = page_with("", "", &[]);
    let tagged = page_with(
        "/StructTreeRoot 6 0 R /MarkInfo << /Marked true >>",
        "/StructParents 0",
        &[
            "<< /Type /StructTreeRoot /K [7 0 R] >>".to_string(),
            "<< /Type /StructElem /S /P /P 6 0 R /Pg 3 0 R /K 0 >>".to_string(),
        ],
    );
    for source in [plain_page, tagged] {
        let saved = redacted_and_saved(source);
        let answered = answers(move || {
            let doc = PdfDocument::from_bytes(saved).expect("reopens");
            (1..100).all(|id| doc.load_object(ObjectRef::new(id, 0)).is_ok())
        });
        assert!(answered);
    }
}

/// A two-page file whose table marks `freed` free and keeps its body, the
/// second page under a node of its own when `nested`. Entries end in `eol`.
fn two_pages(freed: u32, nested: bool, eol: &str) -> Vec<u8> {
    let second = if nested { "7 0 R" } else { "4 0 R" };
    let parent = if nested { 7 } else { 2 };
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        format!("<< /Type /Pages /Kids [3 0 R {second}] /Count 2 >>"),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>".to_string(),
        format!("<< /Type /Page /Parent {parent} 0 R /MediaBox [0 0 20 20] >>"),
        "<< >>".to_string(),
        "<< >>".to_string(),
    ];
    if nested {
        objects.push("<< /Type /Pages /Parent 2 0 R /Kids [4 0 R] /Count 1 >>".to_string());
    }
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let table = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f{eol}", objects.len() + 1).as_bytes());
    for (i, at) in offsets.iter().enumerate() {
        let flag = if i as u32 + 1 == freed { 'f' } else { 'n' };
        pdf.extend_from_slice(format!("{at:010} 00000 {flag}{eol}").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n", objects.len() + 1).as_bytes(),
    );
    pdf
}

fn widths(doc: &PdfDocument) -> Vec<i64> {
    (0..doc.page_count().expect("counts"))
        .map(|i| {
            let page = doc.get_page(i).expect("page");
            let media = page.as_dict().and_then(|d| d.get("MediaBox")).and_then(|b| b.as_array()).expect("box");
            media[2].as_integer().expect("width")
        })
        .collect()
}

/// No Dart battery reads a page under an inner node apart from the rest.
#[test]
fn a_freed_page_of_a_table_that_reads_is_not_a_page() {
    for (freed, nested, kept) in [(4, false, 10), (3, false, 20), (4, true, 10), (7, true, 10)] {
        for eol in [" \n", "\r\n"] {
            let doc = PdfDocument::from_bytes(two_pages(freed, nested, eol)).expect("opens");
            assert_eq!(widths(&doc), [kept], "freed {freed}, nested {nested}");
            assert!(doc.get_page(1).is_err(), "freed {freed}, nested {nested}");
        }
    }
}

/// No Dart battery reads one object by its number. PDFium, qpdf and Poppler
/// reject a table of 21-byte entries and show both pages. The free entry holds
/// the place and the generation of the page's own header, in a file of one
/// revision, so only its mark is wrong.
#[test]
fn a_table_of_long_entries_is_not_believed_about_a_free_page() {
    let doc = PdfDocument::from_bytes(two_pages(4, false, " \r\n")).expect("opens");
    assert_eq!(widths(&doc), [10, 20]);
    assert!(!doc.is_free_entry(4) && !doc.xref_repaired());
}

/// How the other readers end a table's entry, and the 21-byte way they reject.
const SHORT: &str = " \n";
const LONG: &str = " \r\n";

/// A one-page file whose catalog and page name object 4, a dictionary with a
/// note. Its table ends each entry in `eol` and writes `row` for object 4, given
/// where its header starts. `update` is what a second revision's table says, if
/// there is one.
fn with_note(eol: &str, row: impl Fn(usize) -> String, update: Option<&str>) -> Vec<u8> {
    let bodies = [
        "<< /Type /Catalog /Pages 2 0 R /Named 4 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Named 4 0 R >>",
        "<< /Note (Secret) >>",
    ];
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut rows = format!("0000000000 65535 f{eol}");
    for (i, body) in bodies.iter().enumerate() {
        let at = pdf.len();
        rows += &if i == 3 { row(at) } else { format!("{at:010} 00000 n") };
        rows += eol;
        pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let first = pdf.len();
    pdf.extend_from_slice(
        format!("xref\n0 5\n{rows}trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{first}\n%%EOF\n").as_bytes(),
    );
    if let Some(section) = update {
        let second = pdf.len();
        pdf.extend_from_slice(
            format!("xref\n{section}trailer\n<< /Size 5 /Root 1 0 R /Prev {first} >>\nstartxref\n{second}\n%%EOF\n")
                .as_bytes(),
        );
    }
    pdf
}

/// The objects of a file that hold the note, each read decoded.
fn holding_the_note(pdf: Vec<u8>) -> Vec<u32> {
    let doc = PdfDocument::from_bytes(pdf).expect("reopens");
    (1..60)
        .filter(|&id| {
            let object = load(&doc, id);
            let note = object.as_dict().and_then(|d| d.get("Note")?.as_string().map(<[u8]>::to_vec));
            note.as_deref() == Some(b"Secret")
        })
        .collect()
}

/// What object 4 of `pdf` loads as, and every file made of `pdf` that holds
/// the note: a save that keeps what is reached, one that keeps everything, the
/// pages taken out, and the pages merged into a file of its own.
fn where_the_note_is(pdf: &[u8]) -> (bool, Vec<&'static str>) {
    let editor = |bytes: &[u8]| DocumentEditor::from_bytes(bytes.to_vec()).expect("opens");
    let loaded = load(&PdfDocument::from_bytes(pdf.to_vec()).expect("opens"), 4) != Object::Null;
    let collected = SaveOptions { garbage_collect: true, ..Default::default() };
    let everything = SaveOptions { garbage_collect: false, ..Default::default() };
    let mut merged = editor(&with_note(SHORT, |_| "0000000000 00001 f".to_string(), None));
    merged.merge_from_bytes(pdf).expect("merges");
    let made = [
        ("save", editor(pdf).save_to_bytes().expect("saves")),
        ("collected save", editor(pdf).save_to_bytes_with_options(collected).expect("saves")),
        ("whole save", editor(pdf).save_to_bytes_with_options(everything).expect("saves")),
        ("extraction", editor(pdf).extract_pages_to_bytes(&[0]).expect("extracts")),
        ("merge", merged.save_to_bytes().expect("saves")),
    ];
    let holds = made.into_iter().filter(|(_, pdf)| !holding_the_note(pdf.clone()).is_empty());
    (loaded, holds.map(|(name, _)| name).collect())
}

/// No Dart battery reads one object by its number, or tells a 20-byte entry
/// from a 21-byte one in what it gets back.
#[test]
fn an_object_an_update_deleted_reaches_nothing_made_of_the_file() {
    for eol in [SHORT, LONG] {
        let section = format!("0 1\n0000000004 65535 f{eol}4 1\n0000000000 00001 f{eol}");
        let before = with_note(eol, |at| format!("{at:010} 00000 n"), None);
        assert_eq!(holding_the_note(before.clone()), [4], "the first revision has it");
        let everywhere = vec!["save", "collected save", "whole save", "extraction", "merge"];
        assert_eq!(where_the_note_is(&before), (true, everywhere), "and so has all that is made of it");
        let pdf = with_note(eol, |at| format!("{at:010} 00000 n"), Some(&section));
        assert_eq!(where_the_note_is(&pdf), (false, vec![]), "entries end in {eol:?}");
    }
}

/// No Dart battery reads one object by its number.
#[test]
fn a_free_entry_with_no_place_is_null_whatever_its_length() {
    for eol in [SHORT, LONG] {
        let pdf = with_note(eol, |_| "0000000000 00001 f".to_string(), None);
        assert_eq!(where_the_note_is(&pdf), (false, vec![]), "entries end in {eol:?}");
    }
}

/// No Dart battery reads one object by its number. A genuine free entry holds
/// the number of the next free object, here one that is also where object 1
/// starts; and one that holds its own object's place under another generation
/// is not that object's.
#[test]
fn a_long_free_entry_that_is_not_its_own_objects_is_null() {
    for (what, row) in [("object 1's place", "0000000009 00001 f"), ("and its generation", "0000000009 00000 f")] {
        let pdf = with_note(LONG, |_| row.to_string(), None);
        assert_eq!(where_the_note_is(&pdf), (false, vec![]), "{what}");
    }
    let pdf = with_note(LONG, |at| format!("{at:010} 00001 f"), None);
    assert_eq!(where_the_note_is(&pdf), (false, vec![]), "another generation");
}

/// No Dart battery reads one object by its number. The update here changes
/// nothing of object 4, but in a file that was updated a free object may be a
/// deleted one.
#[test]
fn a_long_free_entry_at_its_own_header_is_null_in_an_updated_file() {
    let own = |at: usize| format!("{at:010} 00000 f");
    let section = format!("0 1\n0000000000 65535 f{LONG}");
    let pdf = with_note(LONG, own, Some(&section));
    assert_eq!(where_the_note_is(&pdf), (false, vec![]));
    // The same entry in the file's only table is the object's.
    let (loaded, made) = where_the_note_is(&with_note(LONG, own, None));
    assert!(loaded && made.contains(&"save"), "{made:?}");
}
