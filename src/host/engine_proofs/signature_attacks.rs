//! The published attacks on PDF signatures, each as a file signed here with the
//! test key, and what the engine answers for it. No Dart battery can build
//! them: each needs a signature over byte ranges the test chooses.
//!
//! - Mladenov, Mainka, Meyer zu Selhausen, Grothe, Schwenk, "1 Trillion Dollar
//!   Refund: How To Spoof PDF Signatures", ACM CCS 2019: universal signature
//!   forgery, incremental saving, signature wrapping.
//! - Mainka, Mladenov, Rohlmann, "Shadow Attacks: Hiding and Replacing Content
//!   in Signed PDFs", NDSS 2021: hide, replace, hide and replace.

use crate::document::PdfDocument;
use crate::editor::{DocumentEditor, EncryptionAlgorithm, EncryptionConfig, SaveOptions};
use crate::signatures::{DigestAlgorithm, PdfSigner, SignOptions, SigningCredentials};

const CERT: &str = include_str!("../../../tests/fixtures/test_signing_cert.pem");
const KEY: &str = include_str!("../../../tests/fixtures/test_signing_key.pem");
/// Hex digits reserved for the signature.
const HEX: usize = 8192;

/// How the signed file is laid out; the default is what an honest signer writes.
#[derive(Clone, Copy)]
struct Layout {
    /// Bytes inside the gap after the `/Contents` string, which no digest covers.
    in_gap: &'static str,
    sub_filter: &'static str,
    digest: DigestAlgorithm,
    /// The `/Contents` value written in place of the signature.
    contents: Option<&'static str>,
    /// The `/ByteRange` written, when not the honest one, from the honest
    /// three numbers.
    byte_range: Option<fn(usize, usize, usize) -> String>,
    /// Sign the first range alone, for a `/ByteRange` whose second is empty.
    first_range_alone: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            in_gap: "",
            sub_filter: "adbe.pkcs7.detached",
            digest: DigestAlgorithm::Sha256,
            contents: None,
            byte_range: None,
            first_range_alone: false,
        }
    }
}

/// Appends `objects` to `file` as one update, with its table and trailer.
fn append(file: &[u8], objects: &[(u32, String)], with_table: bool) -> Vec<u8> {
    let mut out = file.to_vec();
    let mut offsets = Vec::new();
    for (id, body) in objects {
        offsets.push((*id, out.len()));
        out.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    if !with_table {
        return out;
    }
    let text = String::from_utf8_lossy(file).into_owned();
    let previous: usize = text
        .rsplit("startxref\n")
        .next()
        .and_then(|tail| tail.lines().next())
        .and_then(|line| line.parse().ok())
        .expect("the file before has a table");
    let at = out.len();
    out.extend_from_slice(b"xref\n");
    for (id, offset) in offsets {
        out.extend_from_slice(format!("{id} 1\n{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size 40 /Root 1 0 R /Prev {previous} >>\nstartxref\n{at}\n%%EOF\n").as_bytes(),
    );
    out
}

fn stream(data: &str) -> String {
    format!("<< /Length {} >>\nstream\n{data}\nendstream", data.len())
}

/// A one-page file whose page draws `page`, with one signature field whose
/// signature the test key makes over what `layout` says.
fn signed_page(page: &str, layout: Layout) -> Vec<u8> {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] /SigFlags 3 >> >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 6 0 R /Annots [4 0 R] \
         /Resources << /Font << /F1 7 0 R >> >> >>"
            .to_string(),
        "<< /FT /Sig /T (s) /Type /Annot /Subtype /Widget /Rect [0 0 0 0] /P 3 0 R /V 5 0 R >>".to_string(),
        String::new(),
        stream(page),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    let mut gap = (0, 0);
    for (index, body) in objects.iter().enumerate() {
        let id = index + 1;
        offsets.push(pdf.len());
        if id != 5 {
            pdf.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
            continue;
        }
        pdf.extend_from_slice(
            format!(
                "5 0 obj\n<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /{} /Name (Somebody Else) \
                 /Reason (approved) /M (D:20260101000000Z) /ByteRange ",
                layout.sub_filter
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(&[b' '; 48]);
        pdf.extend_from_slice(b" /Contents ");
        let start = pdf.len();
        pdf.push(b'<');
        pdf.extend_from_slice(&vec![b'0'; HEX]);
        pdf.push(b'>');
        pdf.extend_from_slice(layout.in_gap.as_bytes());
        gap = (start, pdf.len());
        pdf.extend_from_slice(b" >>\nendobj\n");
    }
    let xref_at = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes());
    for offset in &offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n", offsets.len() + 1).as_bytes(),
    );

    let numbers = (gap.0, gap.1, pdf.len() - gap.1);
    let written = layout.byte_range.map_or_else(
        || format!("[0 {} {} {}]", numbers.0, numbers.1, numbers.2),
        |write| write(numbers.0, numbers.1, numbers.2),
    );
    let range_at = find(&pdf, b"/ByteRange ") + b"/ByteRange ".len();
    pdf[range_at..range_at + written.len()].copy_from_slice(written.as_bytes());

    let end = if layout.first_range_alone { gap.1 } else { pdf.len() };
    sign_gap(&mut pdf, gap, end, layout.digest);
    if let Some(contents) = layout.contents {
        // The same length, so that nothing else in the file moves.
        let mut value = contents.as_bytes().to_vec();
        value.resize(HEX + 2, b' ');
        pdf[gap.0..gap.0 + HEX + 2].copy_from_slice(&value);
    }
    pdf
}

/// `file` with one more signature field, signed over all of it.
fn countersigned(file: &[u8]) -> Vec<u8> {
    let catalog = "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R 20 0 R] /SigFlags 3 >> >>";
    let field = "<< /FT /Sig /T (t) /V 21 0 R >>";
    let placeholder = format!(
        "<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached /ByteRange {} /Contents <{}> >>",
        " ".repeat(48),
        "0".repeat(HEX)
    );
    let mut pdf = append(
        file,
        &[(1, catalog.to_string()), (20, field.to_string()), (21, placeholder)],
        true,
    );
    let range_at = file.len() + find(&pdf[file.len()..], b"/ByteRange ") + b"/ByteRange ".len();
    let start = file.len() + find(&pdf[file.len()..], b"/Contents <") + b"/Contents ".len();
    let gap = (start, start + HEX + 2);
    let range = format!("[0 {} {} {}]", gap.0, gap.1, pdf.len() - gap.1);
    pdf[range_at..range_at + range.len()].copy_from_slice(range.as_bytes());
    let end = pdf.len();
    sign_gap(&mut pdf, gap, end, DigestAlgorithm::Sha256);
    pdf
}

/// Signs everything up to `end` but `gap`, and writes the blob into it.
fn sign_gap(pdf: &mut [u8], gap: (usize, usize), end: usize, digest: DigestAlgorithm) {
    let covered = [&pdf[..gap.0], &pdf[gap.1..end]].concat();
    let options = SignOptions { digest_algorithm: digest, ..Default::default() };
    let credentials = SigningCredentials::from_pem(CERT, KEY).expect("the test key");
    let cms = PdfSigner::new(credentials, options).sign(&covered).expect("signs");
    let hex: String = cms.iter().map(|b| format!("{b:02X}")).collect();
    pdf[gap.0 + 1..gap.0 + 1 + hex.len()].copy_from_slice(hex.as_bytes());
}

fn find(haystack: &[u8], needle: &[u8]) -> usize {
    haystack.windows(needle.len()).position(|w| w == needle).expect("in the file")
}

const PAGE: &str = "BT /F1 24 Tf 20 100 Td (PAY 100) Tj ET";

fn signed(layout: Layout) -> Vec<u8> {
    signed_page(PAGE, layout)
}

/// The document's status, and each signature's (status, covers the whole file).
fn verdict(bytes: Vec<u8>) -> (Option<&'static str>, Vec<(&'static str, bool)>) {
    let mut doc = PdfDocument::from_bytes(bytes).expect("opens");
    let all = crate::host::dispatch::verify_signatures(&mut doc).expect("verifies");
    (all, listed(&mut doc).iter().map(|s| (s.status, s.covers_whole_document)).collect())
}

fn listed(doc: &mut PdfDocument) -> Vec<crate::host::dispatch::SignatureInfo> {
    crate::host::dispatch::get_signatures(doc).expect("lists").signatures
}

fn first(bytes: Vec<u8>) -> crate::host::dispatch::SignatureInfo {
    listed(&mut PdfDocument::from_bytes(bytes).expect("opens")).remove(0)
}

fn must_be(bytes: Vec<u8>, status: &str, what: &str) {
    let (all, each) = verdict(bytes);
    assert_eq!(all, Some(status), "{what}: {each:?}");
}

/// No Dart battery can observe it: it signs files whose bytes are laid out by hand.
#[test]
fn an_honest_signature_is_valid_and_covers_the_file() {
    assert_eq!(verdict(signed(Layout::default())), (Some("valid"), vec![("valid", true)]));
}

/// The name is the certificate's, the file's own claim is beside it, and the
/// certificate is the one the key was checked with.
#[test]
fn a_valid_signature_names_its_signer_from_the_certificate() {
    use sha2::Digest as _;
    let signature = first(signed(Layout::default()));
    assert_eq!(signature.stated_name.as_deref(), Some("Somebody Else"));
    assert_eq!(signature.reason.as_deref(), Some("approved"));
    assert_eq!(signature.location, None);
    assert_eq!(signature.digest, Some("sha256"));
    let cert = signature.certificate.expect("the certificate");
    assert_eq!(signature.signer_name, cert.common_name);
    assert_ne!(signature.signer_name, signature.stated_name);
    let der: Vec<u8> = {
        use base64::Engine as _;
        let body: String = CERT.lines().filter(|l| !l.starts_with("-----")).collect();
        base64::engine::general_purpose::STANDARD.decode(body).expect("base64")
    };
    let fingerprint: String = sha2::Sha256::digest(&der).iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(cert.sha256, fingerprint);
}

/// An invalid signature keeps its certificate and loses its verified name.
#[test]
fn a_signature_that_does_not_verify_names_no_signer() {
    let mut file = signed(Layout::default());
    let at = find(&file, b"PAY 100");
    file[at] = b'G';
    let signature = first(file);
    assert_eq!((signature.status, signature.signer_name), ("invalid", None));
    assert!(signature.certificate.is_some());
}

/// A weak hash is told, never hidden in the status.
#[test]
fn a_sha_1_signature_says_so() {
    let signature = first(signed(Layout { digest: DigestAlgorithm::Sha1, ..Default::default() }));
    assert_eq!((signature.status, signature.digest), ("valid", Some("sha1")));
}

/// A check that was not made is neither: a timestamp token, a raw RSA
/// signature, a digest inside the blob and a BER blob.
#[test]
fn a_format_the_engine_does_not_check_is_not_called_tampered() {
    for sub_filter in ["ETSI.RFC3161", "adbe.x509.rsa_sha1", "adbe.pkcs7.sha1"] {
        let file = signed(Layout { sub_filter, ..Default::default() });
        assert_eq!(verdict(file), (Some("notChecked"), vec![("notChecked", true)]), "{sub_filter}");
    }
    let ber = signed(Layout { contents: Some("<3080000000000000>"), ..Default::default() });
    // The gap is wider than the short blob it names, so this one stands as laid out wrong.
    must_be(ber, "invalid", "a gap that is not the blob");
}

/// A second signature over the signed file: the first no longer covers it,
/// and the document is valid.
#[test]
fn a_second_signature_covers_what_the_first_no_longer_does() {
    let file = countersigned(&signed(Layout::default()));
    assert_eq!(verdict(file), (Some("valid"), vec![("valid", false), ("valid", true)]));
}

/// Universal signature forgery: the signature's own entries are removed or
/// made empty.
#[test]
fn a_forged_signature_entry_is_never_valid() {
    for (what, contents) in [("null", "null"), ("zero bytes", "<0000>"), ("empty", "<>")] {
        must_be(signed(Layout { contents: Some(contents), ..Default::default() }), "invalid", what);
    }
    let ranges: [(&str, fn(usize, usize, usize) -> String); 3] = [
        ("zeros", |_, _, _| "[0 0 0 0]".into()),
        ("negative", |_, _, _| "[0 -1 -1 -1]".into()),
        ("empty", |_, _, _| "[]".into()),
    ];
    for (what, range) in ranges {
        must_be(signed(Layout { byte_range: Some(range), ..Default::default() }), "invalid", what);
    }
}

/// ISO 32000-1 Table 252: an array of pairs of integers. The signature is
/// made over the honest ranges, so only the array's shape can tell.
///
/// No Dart battery can observe it: it signs files whose bytes are laid out by hand.
#[test]
fn a_byte_range_that_is_not_four_whole_numbers_is_invalid() {
    let ranges: [(&str, fn(usize, usize, usize) -> String); 12] = [
        ("an extra real", |a, b, c| format!("[0 {a} {b} {c} 1.5]")),
        ("an extra name", |a, b, c| format!("[0 {a} /X {b} {c}]")),
        ("an extra reference", |a, b, c| format!("[0 {a} {b} {c} 9 0 R]")),
        ("an extra string", |a, b, c| format!("[(x) 0 {a} {b} {c}]")),
        ("an extra null", |a, b, c| format!("[0 {a} {b} {c} null]")),
        ("an extra array", |a, b, c| format!("[0 {a} {b} {c} []]")),
        ("five integers", |a, b, c| format!("[0 {a} {b} {c} 0]")),
        ("three integers", |a, b, _| format!("[0 {a} {b}]")),
        ("a real for a number", |a, b, c| format!("[0 {a} {b} {c}.0]")),
        ("a reference for a number", |a, b, _| format!("[0 {a} {b} 9 0 R]")),
        ("a negative length", |a, b, c| format!("[0 {a} {b} -{c}]")),
        ("a length past the end", |a, b, c| format!("[0 {a} {b} {}]", c + 1)),
    ];
    for (what, range) in ranges {
        let file = signed(Layout { byte_range: Some(range), ..Default::default() });
        assert_eq!(verdict(file), (Some("invalid"), vec![("invalid", false)]), "{what}");
    }
}

/// An empty second range is a range: the signature is over the first alone,
/// and the bytes after its `/Contents` are reported as not covered.
///
/// No Dart battery can observe it: it signs files whose bytes are laid out by hand.
#[test]
fn an_empty_second_range_covers_no_more_than_the_first() {
    let file = signed(Layout {
        byte_range: Some(|a, b, _| format!("[0 {a} {b} 0]")),
        first_range_alone: true,
        ..Default::default()
    });
    assert_eq!(verdict(file), (Some("changedAfterSigning"), vec![("valid", false)]));
}

/// `base`, encrypted by the editor, with a signature appended by hand. The
/// update holds no string but `/Contents`, which stays as written.
fn signed_encrypted(algorithm: EncryptionAlgorithm) -> Vec<u8> {
    let plain = signed_page(PAGE, Layout::default());
    let mut editor = DocumentEditor::from_bytes(plain).expect("opens");
    let config = EncryptionConfig::new("", "owner").with_algorithm(algorithm);
    let options = SaveOptions {
        compress: false,
        object_streams: false,
        ..SaveOptions::with_encryption(config)
    };
    let base = editor.save_to_bytes_with_options(options).expect("encrypts");

    let doc = PdfDocument::from_bytes(base.clone()).expect("opens");
    let trailer = doc.trailer().as_dict().expect("a trailer").clone();
    let number = |key: &str| trailer[key].as_reference().expect("a reference").id;
    let size = trailer["Size"].as_integer().expect("a size") as u32;
    let pages = doc.catalog().expect("a catalog").as_dict().expect("a dictionary")["Pages"]
        .as_reference()
        .expect("a reference")
        .id;
    let (field, signature) = (size, size + 1);

    let mut pdf = base.clone();
    let mut entries = String::new();
    let mut object = |pdf: &mut Vec<u8>, id: u32, body: String| {
        entries.push_str(&format!("{id} 1\n{:010} 00000 n \n", pdf.len()));
        pdf.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
    };
    let root = number("Root");
    object(
        &mut pdf,
        root,
        format!(
            "<< /Type /Catalog /Pages {pages} 0 R /AcroForm << /Fields [{field} 0 R] /SigFlags 3 >> >>"
        ),
    );
    object(&mut pdf, field, format!("<< /FT /Sig /V {signature} 0 R >>"));
    let update = pdf.len();
    object(
        &mut pdf,
        signature,
        format!(
            "<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached /ByteRange {} /Contents <{}> >>",
            " ".repeat(48),
            "0".repeat(HEX)
        ),
    );
    let range_at = update + find(&pdf[update..], b"/ByteRange ") + b"/ByteRange ".len();
    let start = update + find(&pdf[update..], b"/Contents <") + b"/Contents ".len();
    let gap = (start, start + HEX + 2);

    let at = pdf.len();
    pdf.extend_from_slice(b"xref\n");
    pdf.extend_from_slice(entries.as_bytes());
    let previous = String::from_utf8_lossy(&base)
        .rsplit("startxref")
        .next()
        .and_then(|tail| tail.split_whitespace().next()?.parse::<usize>().ok())
        .expect("the base has a table");
    let id = trailer["ID"].as_array().expect("an ID")[0]
        .as_string()
        .expect("a string")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root {root} 0 R /Encrypt {} 0 R /ID [<{id}> <{id}>] /Prev {previous} >>\nstartxref\n{at}\n%%EOF\n",
            signature + 1,
            number("Encrypt"),
        )
        .as_bytes(),
    );

    let range = format!("[0 {} {} {}]", gap.0, gap.1, pdf.len() - gap.1);
    pdf[range_at..range_at + range.len()].copy_from_slice(range.as_bytes());
    let end = pdf.len();
    sign_gap(&mut pdf, gap, end, DigestAlgorithm::Sha256);
    pdf
}

/// ISO 32000-2 7.6.2: a signature dictionary's `/Contents` is not encrypted.
///
/// No Dart battery can observe it: the package signs no encrypted file.
#[test]
fn a_signature_of_an_encrypted_file_is_read_as_written() {
    for algorithm in [
        EncryptionAlgorithm::Rc4_128,
        EncryptionAlgorithm::Aes128,
        EncryptionAlgorithm::Aes256,
    ] {
        assert_eq!(
            verdict(signed_encrypted(algorithm)),
            (Some("valid"), vec![("valid", true)]),
            "{algorithm:?}"
        );
    }
}

/// The `/Contents` of the file's one signature, as a reader gets it.
fn blob(bytes: Vec<u8>) -> Vec<u8> {
    let mut doc = PdfDocument::from_bytes(bytes).expect("opens");
    let all = crate::signatures::enumerate_signatures(&mut doc).expect("lists");
    all[0].contents().expect("contents").to_vec()
}

/// The mirror: a rewrite that encrypts the file leaves `/Contents` as it was.
/// The rewrite itself breaks the signature.
///
/// No Dart battery can observe it: it reads the saved bytes.
#[test]
fn an_encrypted_rewrite_writes_a_signature_contents_as_it_is() {
    let file = signed(Layout::default());
    let start = find(&file, b"/Contents <") + b"/Contents <".len();
    let written = file[start..start + 64].to_ascii_lowercase();
    for algorithm in [
        EncryptionAlgorithm::Rc4_128,
        EncryptionAlgorithm::Aes128,
        EncryptionAlgorithm::Aes256,
    ] {
        let config = EncryptionConfig::new("", "owner").with_algorithm(algorithm);
        let options = SaveOptions {
            compress: false,
            object_streams: false,
            ..SaveOptions::with_encryption(config)
        };
        let mut editor = DocumentEditor::from_bytes(file.clone()).expect("opens");
        let saved = editor.save_to_bytes_with_options(options).expect("encrypts");
        find(&saved.to_ascii_lowercase(), &written);
        assert_eq!(blob(saved), blob(file.clone()), "{algorithm:?}");
    }
}

/// Signature wrapping: the second range starts later than the signature ends,
/// and the gap holds bytes no digest covers. The signature over the two ranges
/// is honest, so only the gap can tell.
#[test]
fn bytes_in_the_gap_beside_the_signature_are_never_valid() {
    for (what, in_gap) in [("an object in a comment", "\n% 9 0 obj (unsigned) endobj\n"), ("the keyword in a string", " /X (endobj)"), ("one byte", " ")] {
        must_be(signed(Layout { in_gap, ..Default::default() }), "invalid", what);
    }
}

/// A second honest signature does not vouch for an earlier one whose gap
/// holds more than its `/Contents`, though it covers those bytes.
///
/// No Dart battery can observe it: the earlier signature is made over a gap
/// the test lays out, which no signer of the package writes.
#[test]
fn a_later_signature_does_not_clear_an_earlier_wide_gap() {
    let first = signed(Layout { in_gap: "\n% 9 0 obj (unsigned) endobj\n", ..Default::default() });
    assert_eq!(verdict(countersigned(&first)), (Some("invalid"), vec![("invalid", false), ("valid", true)]));
}

/// Incremental saving: the page is replaced in an update after signing.
#[test]
fn a_page_replaced_after_signing_is_not_the_signed_file() {
    for with_table in [true, false] {
        let update = [(6, stream("BT /F1 24 Tf 20 100 Td (PAY 9999) Tj ET"))];
        let file = append(&signed(Layout::default()), &update, with_table);
        must_be(file, "changedAfterSigning", "a replaced page");
    }
}

/// An honest later update is an update too: a long-term validation store
/// appended after signing.
#[test]
fn a_validation_store_appended_after_signing_is_reported() {
    let catalog = "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] /SigFlags 3 >> /DSS << >> >>";
    must_be(append(&signed(Layout::default()), &[(1, catalog.to_string())], true), "changedAfterSigning", "a DSS update");
}

/// Shadow attacks: the document is signed honestly while an overlay hides what
/// an update later shows, swaps a resource, or swaps the page tree.
#[test]
fn what_an_update_reveals_or_swaps_after_signing_is_reported() {
    // Hide: the overlay drawn over the amount is taken away.
    let hidden = format!("{PAGE} 1 g 10 90 150 40 re f");
    let hide = append(&signed_page(&hidden, Layout::default()), &[(6, stream(PAGE))], true);
    must_be(hide, "changedAfterSigning", "hide");
    // Replace: the font the page names is swapped for another.
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Symbol >>".to_string();
    must_be(append(&signed(Layout::default()), &[(7, font)], true), "changedAfterSigning", "replace");
    // Hide and replace: the catalog points at another page tree.
    let other = [
        (1, "<< /Type /Catalog /Pages 8 0 R /AcroForm << /Fields [4 0 R] /SigFlags 3 >> >>".to_string()),
        (8, "<< /Type /Pages /Kids [9 0 R] /Count 1 >>".to_string()),
        (9, "<< /Type /Page /Parent 8 0 R /MediaBox [0 0 200 200] /Contents 10 0 R >>".to_string()),
        (10, stream("0 0 200 200 re f")),
    ];
    must_be(append(&signed(Layout::default()), &other, true), "changedAfterSigning", "hide and replace");
}
