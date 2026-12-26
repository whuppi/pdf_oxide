//! One object number answers with one object, whatever was loaded before it and
//! whatever the cache still holds: what the table names as live is what loads,
//! a free entry of a table that read is null, and an object stream is searched
//! only when the table is shown to be wrong.
//!
//! This file is fork-only code (NOT upstream).

use std::sync::{mpsc, Arc};
use std::time::Duration;

use pdf_oxide::object::{Object, ObjectRef};
use pdf_oxide::PdfDocument;

/// What `run` answers, or a failure after 180 s in place of a hang.
fn answers<T: Send + 'static>(run: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, answer) = mpsc::channel();
    std::thread::spawn(move || done.send(run()));
    answer.recv_timeout(Duration::from_secs(180)).expect("the load ends")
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

/// The object cache holds 64 MB and lets the oldest go first: these three
/// objects push everything else out of it.
const BALLAST: std::ops::Range<u32> = 17..20;

/// `pdf` with the ballast added: by an update (§7.5.6), or where the file has
/// no table to update, among its bodies.
fn with_ballast(mut pdf: Vec<u8>) -> Vec<u8> {
    let bodies: Vec<Vec<u8>> = BALLAST
        .map(|id| {
            let mut body = format!("{id} 0 obj\n(").into_bytes();
            body.resize(body.len() + 23 * 1024 * 1024, b'x');
            body.extend_from_slice(b")\nendobj\n");
            body
        })
        .collect();
    let find = |pdf: &[u8], what: &[u8]| pdf.windows(what.len()).rposition(|w| w == what);
    if find(&pdf, b"startxref\n999999\n").is_some() {
        let at = find(&pdf, b"trailer\n").expect("a trailer");
        let tail = pdf.split_off(at);
        pdf.extend(bodies.concat());
        pdf.extend(tail);
        return pdf;
    }
    let previous = find(&pdf, b"\nxref\n").expect("a table") + 1;
    let mut rows = String::new();
    for body in bodies {
        rows += &format!("{:010} 00000 n \n", pdf.len());
        pdf.extend(body);
    }
    let table = pdf.len();
    let section = format!(
        "xref\n17 3\n{rows}trailer\n<< /Size 20000 /Root 1 0 R /Prev {previous} >>\nstartxref\n{table}\n%%EOF\n"
    );
    pdf.extend_from_slice(section.as_bytes());
    pdf
}

fn evict(doc: &PdfDocument) {
    for id in BALLAST {
        assert_eq!(load(doc, id).as_string().map(<[u8]>::len), Some(23 * 1024 * 1024));
    }
}

fn flag(object: &Object, name: &str) -> Option<bool> {
    object.as_dict()?.get(name)?.as_bool()
}

#[test]
fn a_free_object_of_a_healthy_table_is_null_and_no_stream_is_swept() {
    let answered = answers(|| {
        let doc = PdfDocument::from_bytes(healthy(6)).expect("opens");
        (load(&doc, 9), load(&doc, 8))
    });
    assert_eq!(answered, (Object::Null, Object::Null));
}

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
        let doc = PdfDocument::from_bytes(with_ballast(pdf)).expect("opens");
        let first = load(&doc, 4);
        evict(&doc);
        (first, load(&doc, 4))
    });
    assert_eq!(answered, (Object::Null, Object::Null));
}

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
        doc.page_count().expect("counts")
    });
    assert_eq!(answered, 1);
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

#[test]
fn two_streams_that_hold_a_number_answer_with_the_last_before_and_after_an_eviction() {
    let answered = answers(|| {
        let pdf = torn(&[holding(4, 8, "<< /V /Old >>"), holding(5, 8, "<< /V /New >>")]);
        let doc = PdfDocument::from_bytes(with_ballast(pdf)).expect("opens");
        let first = value(&load(&doc, 8));
        evict(&doc);
        (first, value(&load(&doc, 8)))
    });
    assert_eq!(answered, (Some("New".into()), Some("New".into())));
}

#[test]
fn a_stream_never_replaces_the_object_the_table_names_as_live() {
    let answered = answers(|| {
        let pdf = torn(&[
            holding(4, 7, "<< /V /InStream >>"),
            "7 0 obj\n<< /V /Live >>\nendobj\n".to_string(),
        ]);
        let doc = PdfDocument::from_bytes(with_ballast(pdf)).expect("opens");
        let missing = load(&doc, 15);
        let first = value(&load(&doc, 7));
        evict(&doc);
        (missing, first, value(&load(&doc, 7)))
    });
    assert_eq!(answered, (Object::Null, Some("Live".into()), Some("Live".into())));
}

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

/// The page tree is broken, so the pages are looked for object by object.
#[test]
fn a_broken_page_tree_sweeps_nothing_in_a_table_that_read() {
    let answered = answers(|| {
        let (mut objects, members) = object_stream(&[(8, "<< /Deleted true >>")], 6);
        objects.push(plain(1, "<< /Type /Catalog /Pages 2 0 R >>"));
        objects.push(plain(2, "<< /Type /Pages /Kids [6 0 R] /Count 1 >>"));
        objects.push(plain(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"));
        let doc = PdfDocument::from_bytes(with_ballast(file(&objects, &members))).expect("opens");
        // Looks for the page object by object, whether it finds it or not.
        let _ = doc.get_page(0);
        let first = load(&doc, 8);
        evict(&doc);
        (first, load(&doc, 8))
    });
    assert_eq!(answered, (Object::Null, Object::Null));
}

#[test]
fn a_rebuilt_table_is_recovered_from_its_object_streams() {
    let answered = answers(|| {
        let catalog = "<< /Type /Catalog /Pages 2 0 R /Gone 9 0 R >>";
        let doc = PdfDocument::from_bytes(damaged(6, catalog, &[(8, "<< /Kept true >>")], &[9])).expect("opens");
        let pages = doc.page_count().expect("counts");
        (pages, flag(&load(&doc, 8), "Kept"), load(&doc, 9))
    });
    assert_eq!(answered, (1, Some(true), Object::Null));
}

/// The stream's `/Length` is itself marked free: the sweep meets a load that
/// would sweep.
#[test]
fn a_sweep_that_meets_a_free_length_does_not_sweep_again() {
    let answered = answers(|| {
        let catalog = "<< /Type /Catalog /Pages 2 0 R >>";
        let doc = PdfDocument::from_bytes(damaged(9, catalog, &[(8, "<< /Kept true >>")], &[9])).expect("opens");
        flag(&load(&doc, 8), "Kept")
    });
    assert_eq!(answered, Some(true));
}

/// 10,000 references to freed objects, then the recovered one after the cache
/// has let everything go.
#[test]
fn many_free_objects_are_one_sweep_and_what_it_found_is_found_again() {
    let answered = answers(|| {
        let free: Vec<u32> = (100..10_100).collect();
        let catalog = "<< /Type /Catalog /Pages 2 0 R >>";
        let doc = PdfDocument::from_bytes(with_ballast(damaged(6, catalog, &[(8, "<< /Kept true >>")], &free))).expect("opens");
        let nulls = free.iter().filter(|&&id| load(&doc, id) == Object::Null).count();
        evict(&doc);
        (nulls, flag(&load(&doc, 8), "Kept"))
    });
    assert_eq!(answered, (10_000, Some(true)));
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
        let doc = Arc::new(PdfDocument::from_bytes(with_ballast(file(&objects, &[]))).expect("opens"));
        let readers: Vec<_> = (0..8)
            .map(|reader| {
                let doc = Arc::clone(&doc);
                std::thread::spawn(move || {
                    (0..2).all(|_| {
                        evict(&doc);
                        // Each reader starts elsewhere, so that no two walk in step.
                        (0..196).map(|i| 4 + (i + reader * 23) % 196).filter(|n| !BALLAST.contains(n)).all(|n| {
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

/// The shape of a deletion by an update (§7.5.6): the first revision's body
/// stays in the file, and the update's section marks the number free.
#[test]
fn an_object_an_update_deleted_is_null() {
    for generation in [1, 0] {
        let answered = answers(move || {
            let mut pdf = file(
                &[
                    plain(1, "<< /Type /Catalog /Pages 2 0 R /Gone 4 0 R >>"),
                    plain(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
                    plain(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"),
                    plain(4, "<< /Deleted true >>"),
                ],
                &[],
            );
            let text = String::from_utf8_lossy(&pdf).into_owned();
            let previous = text.rfind("\nxref\n").expect("a table") + 1;
            let table = pdf.len();
            pdf.extend_from_slice(
                format!(
                    "xref\n0 1\n0000000004 65535 f \n4 1\n0000000000 {generation:05} f \n\
                     trailer\n<< /Size 5 /Root 1 0 R /Prev {previous} >>\nstartxref\n{table}\n%%EOF\n"
                )
                .as_bytes(),
            );
            let doc = PdfDocument::from_bytes(with_ballast(pdf)).expect("opens");
            let first = load(&doc, 4);
            evict(&doc);
            (first, load(&doc, 4))
        });
        assert_eq!(answered, (Object::Null, Object::Null), "next generation {generation}");
    }
}

/// A number the file holds no object of: left out of the table, or listed in
/// use at offset 0 as a broken writer does, is null (§7.3.10).
#[test]
fn a_reference_to_an_object_the_file_holds_none_of_is_null() {
    for listed in [false, true] {
        let answered = answers(move || {
            let mut objects = vec![
                plain(1, "<< /Type /Catalog /Pages 2 0 R /Gone 5 0 R >>"),
                plain(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
                plain(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"),
            ];
            let free: &[u32] = if listed { &[4, 5] } else { &[] };
            objects.sort_by_key(|(id, _)| *id);
            let pdf = file(&objects, free);
            let pdf = String::from_utf8(pdf).expect("ascii");
            let row = "0000000000 00000 f \n";
            let pdf = match pdf.rfind(row).filter(|_| listed) {
                Some(at) => format!("{}0000000000 00000 n \n{}", &pdf[..at], &pdf[at + row.len()..]),
                None => pdf,
            };
            let doc = PdfDocument::from_bytes(pdf.into_bytes()).expect("opens");
            doc.load_object(ObjectRef::new(5, 0)).map_err(|e| e.to_string())
        });
        assert_eq!(answered, Ok(Object::Null), "listed {listed}");
    }
}

/// An object stream that an update replaced holds what the file no longer
/// says: only the one that stands where the table says is read.
#[test]
fn an_earlier_revision_of_a_live_object_stream_is_not_read() {
    let answered = answers(|| {
        let earlier = holding(4, 8, "<< /V /Old >>");
        let now = holding(4, 9, "<< /V /New >>");
        let doc = PdfDocument::from_bytes(torn(&[earlier, now])).expect("opens");
        (value(&load(&doc, 9)), load(&doc, 8))
    });
    assert_eq!(answered, (Some("New".into()), Object::Null));
}

/// A file of a catalog and a page that name object 4, and object 4, whose row
/// in the table is `row`; `update` appends a second revision that changes
/// nothing of it.
fn with_row(row: impl Fn(usize) -> String, update: bool) -> Vec<u8> {
    let bodies = [
        "<< /Type /Catalog /Pages 2 0 R /Named 4 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Named 4 0 R >>",
        "<< /Note (Secret) >>",
    ];
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut rows = String::from("0000000000 65535 f \n");
    for (i, body) in bodies.iter().enumerate() {
        rows += &match i {
            3 => row(pdf.len()),
            _ => format!("{:010} 00000 n \n", pdf.len()),
        };
        pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let first = pdf.len();
    let end = format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{first}\n%%EOF\n");
    pdf.extend_from_slice(format!("xref\n0 5\n{rows}{end}").as_bytes());
    if update {
        let page = pdf.len();
        pdf.extend_from_slice(
            b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Named 4 0 R >>\nendobj\n",
        );
        let second = pdf.len();
        pdf.extend_from_slice(
            format!(
                "xref\n3 1\n{page:010} 00000 n \r\ntrailer\n<< /Size 5 /Root 1 0 R /Prev {first} >>\n\
                 startxref\n{second}\n%%EOF\n"
            )
            .as_bytes(),
        );
    }
    pdf
}

/// Whether any object of a file holds the text of object 4.
fn holds_the_note(pdf: Vec<u8>) -> bool {
    let doc = PdfDocument::from_bytes(pdf).expect("reopens");
    (1..40).any(|id| {
        let object = load(&doc, id);
        let note = object.as_dict().and_then(|d| d.get("Note")?.as_string().map(<[u8]>::to_vec));
        note.as_deref() == Some(b"Secret")
    })
}

/// Everything that leaves a document: a full save, its pages taken out, and
/// its pages merged into another.
fn every_output(pdf: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    use pdf_oxide::editor::{DocumentEditor, SaveOptions};
    let editor = |bytes: &[u8]| DocumentEditor::from_bytes(bytes.to_vec()).expect("opens");
    let kept = SaveOptions {
        garbage_collect: false,
        ..SaveOptions::full_rewrite()
    };
    let mut merged = editor(&with_row(|_| "0000000000 00001 f \n".to_string(), false));
    merged.merge_from_bytes(pdf).expect("merges");
    vec![
        ("a merge", merged.save_to_bytes().expect("saves")),
        ("a full save", editor(pdf).save_to_bytes().expect("saves")),
        ("a full save that collects nothing", editor(pdf).save_to_bytes_with_options(kept).expect("saves")),
        ("its pages", editor(pdf).extract_pages_to_bytes(&[0]).expect("extracts")),
    ]
}

/// In a table of 21-byte entries, a free entry that holds its own object's
/// place and generation, in a file of one revision, was written for an object in
/// use. Everything made of the file keeps the object.
#[test]
fn a_long_entry_marked_free_at_its_own_header_is_in_use() {
    let pdf = with_row(|at| format!("{at:010} 00000 f \r\n"), false);
    let doc = PdfDocument::from_bytes(pdf.clone()).expect("opens");
    assert!(load(&doc, 4).as_dict().is_some_and(|d| d.contains_key("Note")));
    for (output, bytes) in every_output(&pdf) {
        assert!(holds_the_note(bytes), "{output} lost it");
    }
}

/// Any other free entry is null: one of a table of 20-byte entries, whatever it
/// holds, one with a position in a file that was updated, one with another generation than the header's, and a genuine one,
/// whose next free number happens to be where some other object starts.
#[test]
fn a_free_entry_that_is_not_its_own_objects_is_null() {
    let cases: [(&str, Vec<u8>); 7] = [
        ("its place, 20 bytes", with_row(|at| format!("{at:010} 00000 f \n"), false)),
        ("its place, 20 bytes with CR and LF", with_row(|at| format!("{at:010} 00000 f\r\n"), false)),
        ("its place, in an updated file", with_row(|at| format!("{at:010} 00000 f \r\n"), true)),
        ("its place, the next generation", with_row(|at| format!("{at:010} 00001 f \r\n"), false)),
        ("the place of object 1", with_row(|_| "0000000009 00001 f \r\n".to_string(), false)),
        ("the place of object 1, its generation", with_row(|_| "0000000009 00000 f \r\n".to_string(), false)),
        ("no place", with_row(|_| "0000000000 00001 f \r\n".to_string(), false)),
    ];
    for (what, pdf) in cases {
        let doc = PdfDocument::from_bytes(pdf.clone()).expect("opens");
        assert_eq!(load(&doc, 4), Object::Null, "{what}");
        for (output, bytes) in every_output(&pdf) {
            assert!(!holds_the_note(bytes), "{what}: {output} brought it back");
        }
    }
}

/// What an update deletes stays deleted in everything that is made of the
/// file, whatever generation and flag the update wrote.
#[test]
fn an_object_an_update_deleted_reaches_no_output() {
    for (eol, row) in [(" \n", "0000000000 00001 f"), (" \r\n", "0000000000 00001 f"), ("\r\n", "0000000000 65535 f"), (" \n", "0000000000 00000 f")] {
        let mut pdf = with_row(|at| format!("{at:010} 00000 n \n"), false);
        assert!(holds_the_note(pdf.clone()), "the first revision has it");
        for (output, bytes) in every_output(&pdf) {
            assert!(holds_the_note(bytes), "{output} of the first revision has it");
        }
        let text = String::from_utf8(pdf.clone()).expect("ascii");
        let first = text.rfind("\nxref\n").expect("a table") + 1;
        let second = pdf.len();
        pdf.extend_from_slice(
            format!(
                "xref\n0 1\n0000000004 65535 f{eol}4 1\n{row}{eol}trailer\n<< /Size 5 /Root 1 0 R /Prev {first} >>\n\
                 startxref\n{second}\n%%EOF\n"
            )
            .as_bytes(),
        );
        let doc = PdfDocument::from_bytes(pdf.clone()).expect("opens");
        assert_eq!(load(&doc, 4), Object::Null, "{row} {eol:?}");
        for (output, bytes) in every_output(&pdf) {
            assert!(!holds_the_note(bytes), "{row} {eol:?}: {output} brought it back");
        }
    }
}

/// The table is sound and one live object's body is damaged: its copy in an
/// object stream is looked for and read, and an object that the search passes
/// on the way, which the table marks free, stays null.
#[test]
fn a_search_for_a_damaged_objects_copy_brings_no_freed_object_back() {
    let answered = answers(|| {
        let members = [(4, "<< /V /Copy >>"), (8, "<< /V /Deleted >>")];
        let (mut objects, _) = object_stream(&members, 6);
        objects.push(plain(1, "<< /Type /Catalog /Pages 2 0 R /A 4 0 R /B 8 0 R >>"));
        objects.push(plain(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"));
        objects.push(plain(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"));
        objects.push(plain(4, ")"));
        let doc = PdfDocument::from_bytes(file(&objects, &[7, 8])).expect("opens");
        (value(&load(&doc, 4)), load(&doc, 8))
    });
    assert_eq!(answered, (Some("Copy".into()), Object::Null));
}
