//! Proofs that a closing tag that closes nothing, before an XFA packet or an
//! XMP packet, hides neither.

use super::support::{stream_object, write_pdf};
use crate::document::PdfDocument;
use crate::extractors::xmp::XmpExtractor;
use crate::xfa::XfaExtractor;

fn object(id: u32, body: &str) -> (u32, Vec<u8>) {
    super::support::obj(id, body)
}

fn file(xfa: &str, xmp: &str) -> Vec<u8> {
    write_pdf(&[
        object(1, "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [] /XFA 4 0 R >> /Metadata 5 0 R >>"),
        object(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        object(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>"),
        (4, stream_object(4, "", xfa.as_bytes())),
        (5, stream_object(5, "/Type /Metadata /Subtype /XML", xmp.as_bytes())),
    ])
}

const TEMPLATE: &str = "<template xmlns=\"http://www.xfa.org/schema/xfa-template/3.3/\"><subform name=\"form1\">\
    <field name=\"given\"><ui><textEdit/></ui></field></subform></template>";

const PACKET: &str = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
    <rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title><rdf:Alt>\
    <rdf:li xml:lang=\"x-default\">The title</rdf:li></rdf:Alt></dc:title></rdf:Description></rdf:RDF></x:xmpmeta>";

/// No Dart battery reads the form the engine took from the template.
#[test]
fn a_template_after_a_stray_closing_tag_is_read() {
    let mut doc = PdfDocument::from_bytes(file(&format!("</xfa:config>{TEMPLATE}"), PACKET)).expect("opens");
    let form = XfaExtractor::parse_form(&mut doc).expect("parses");
    assert_eq!(form.fields.len(), 1);
}

/// No Dart battery reads the properties the engine took from the packet.
#[test]
fn a_packet_after_a_stray_closing_tag_is_read() {
    let doc = PdfDocument::from_bytes(file(TEMPLATE, &format!("</x:xmpmeta>\n{PACKET}"))).expect("opens");
    let metadata = XmpExtractor::extract(&doc).expect("reads").expect("has a packet");
    assert_eq!(metadata.dc_title.as_deref(), Some("The title"));
}

/// The packet of a string runs from its opening tag: a closing tag before it,
/// with its own closing tag missing, is read to the inner close, never a panic.
#[test]
fn a_string_whose_only_closing_tag_stands_before_the_packet_is_read() {
    let cut = &PACKET[..PACKET.len() - "</x:xmpmeta>".len()];
    let parsed = XmpExtractor::parse_xmp(&format!("</x:xmpmeta>\n{cut}")).expect("reads");
    assert_eq!(parsed.and_then(|m| m.dc_title).as_deref(), Some("The title"));
}
