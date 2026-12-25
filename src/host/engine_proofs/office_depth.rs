//! Proofs that no Office part decides how deep the converter recurses. No Dart
//! battery can observe these: a stack overflow ends the process under it.

use std::sync::mpsc;
use std::time::Duration;

/// The nesting of the hostile parts.
const DEEP: usize = 100_000;
/// The stack of an executor thread.
const STACK: usize = 2 * 1024 * 1024;

const TYPES: &str = "application/vnd.openxmlformats-officedocument";

/// A ZIP of stored entries.
fn zip(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut directory = Vec::new();
    for (name, data) in entries {
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let offset = out.len() as u32;
        // The fields a local header and a directory entry share.
        let mut shared = Vec::new();
        shared.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0]);
        shared.extend_from_slice(&crc.sum().to_le_bytes());
        shared.extend_from_slice(&(data.len() as u32).to_le_bytes());
        shared.extend_from_slice(&(data.len() as u32).to_le_bytes());
        shared.extend_from_slice(&(name.len() as u16).to_le_bytes());
        shared.extend_from_slice(&[0, 0]);
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&shared);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        directory.extend_from_slice(b"PK\x01\x02\x14\x00");
        directory.extend_from_slice(&shared);
        directory.extend_from_slice(&[0; 10]);
        directory.extend_from_slice(&offset.to_le_bytes());
        directory.extend_from_slice(name.as_bytes());
    }
    let start = out.len() as u32;
    let count = (entries.len() as u16).to_le_bytes();
    out.extend_from_slice(&directory);
    out.extend_from_slice(b"PK\x05\x06\x00\x00\x00\x00");
    out.extend_from_slice(&count);
    out.extend_from_slice(&count);
    out.extend_from_slice(&(directory.len() as u32).to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out
}

/// A package whose main part is `main` of type `content`, plus `more`.
fn package(main: &str, content: &str, xml: String, mut more: Vec<(&'static str, Vec<u8>)>) -> Vec<u8> {
    let types = format!(
        "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/{main}\" ContentType=\"{TYPES}.{content}+xml\"/></Types>"
    );
    let rels = relations(&[("officeDocument", main)]);
    let mut entries = vec![("[Content_Types].xml", types.into_bytes()), ("_rels/.rels", rels)];
    let main: &'static str = Box::leak(main.to_string().into_boxed_str());
    entries.push((main, xml.into_bytes()));
    entries.append(&mut more);
    zip(&entries)
}

fn relations(targets: &[(&str, &str)]) -> Vec<u8> {
    let each: String = targets
        .iter()
        .enumerate()
        .map(|(i, (kind, target))| {
            format!(
                "<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}\" Target=\"{target}\"/>",
                i + 1
            )
        })
        .collect();
    format!("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{each}</Relationships>")
        .into_bytes()
}

fn nested(open: &str, close: &str, inside: &str) -> String {
    format!("{}{inside}{}", open.repeat(DEEP), close.repeat(DEEP))
}

fn docx(body: String) -> Vec<u8> {
    let xml = format!(
        "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{body}</w:body></w:document>"
    );
    package("word/document.xml", "wordprocessingml.document.main", xml, Vec::new())
}

fn pptx(tree: String) -> Vec<u8> {
    let p = "xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" \
             xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
             xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";
    let presentation = format!(
        "<p:presentation {p}><p:sldIdLst><p:sldId id=\"256\" r:id=\"rId1\"/></p:sldIdLst>\
         <p:sldSz cx=\"9144000\" cy=\"6858000\"/></p:presentation>"
    );
    let slide = format!("<p:sld {p}><p:cSld><p:spTree>{tree}</p:spTree></p:cSld></p:sld>");
    package(
        "ppt/presentation.xml",
        "presentationml.presentation.main",
        presentation,
        vec![
            ("ppt/_rels/presentation.xml.rels", relations(&[("slide", "slides/slide1.xml")])),
            ("ppt/slides/slide1.xml", slide.into_bytes()),
        ],
    )
}

fn xlsx(row: String) -> Vec<u8> {
    let s = "xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" \
             xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";
    let workbook = format!("<workbook {s}><sheets><sheet name=\"a\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>");
    let sheet = format!("<worksheet {s}><sheetData><row r=\"1\">{row}</row></sheetData></worksheet>");
    package(
        "xl/workbook.xml",
        "spreadsheetml.sheet.main",
        workbook,
        vec![
            ("xl/_rels/workbook.xml.rels", relations(&[("worksheet", "worksheets/sheet1.xml")])),
            ("xl/worksheets/sheet1.xml", sheet.into_bytes()),
        ],
    )
}

/// Converts `bytes` on a thread with an executor's stack. A stack overflow ends
/// the test process; the conversion itself may refuse the file or read it.
fn converts(bytes: Vec<u8>, format: &'static str) {
    let (done, result) = mpsc::channel();
    let thread = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || done.send(crate::host::dispatch::convert_from_format_to_bytes(&bytes, format).map(|_| ())))
        .expect("thread");
    let outcome = result.recv_timeout(Duration::from_secs(600)).expect("the conversion ends");
    thread.join().expect("joined").expect("sent");
    if let Err(error) = outcome {
        eprintln!("{format}: {error}");
    }
}

/// Battery: a stack overflow ends the process under any observer.
#[test]
fn tables_nested_in_a_docx_end_in_a_result() {
    converts(docx(nested("<w:tbl><w:tr><w:tc>", "</w:tc></w:tr></w:tbl>", "<w:p/>")), "docx");
}

/// Battery: a stack overflow ends the process under any observer.
#[test]
fn content_controls_nested_in_a_docx_end_in_a_result() {
    converts(docx(nested("<w:sdt><w:sdtContent>", "</w:sdtContent></w:sdt>", "<w:p/>")), "docx");
}

/// Battery: a stack overflow ends the process under any observer.
#[test]
fn groups_nested_in_a_pptx_slide_end_in_a_result() {
    converts(pptx(nested("<p:grpSp>", "</p:grpSp>", "")), "pptx");
}

/// Battery: a stack overflow ends the process under any observer.
#[test]
fn elements_nested_in_an_xlsx_sheet_end_in_a_result() {
    converts(xlsx(nested("<c><is><r>", "</r></is></c>", "<t>a</t>")), "xlsx");
}
