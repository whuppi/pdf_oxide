//! Digest verification of the signatures a document already carries.
//!
//! Compares the `/Contents` CMS blob against the bytes its `/ByteRange`
//! covers, read from the open source in 64 KiB chunks. This is not the
//! upstream verifier — the host streams the hash instead of holding the
//! whole file in memory, and it does not check certificate trust or
//! revocation.
//!
//! A verdict is bound to a place in the file: the signature dictionary must
//! be the object written inside the bytes it signs, and every word shown
//! about a signature comes from those bytes.

#[cfg(feature = "signatures")]
use crate::error::Result;
#[cfg(feature = "signatures")]
use crate::document::PdfDocument;
#[cfg(feature = "signatures")]
use crate::host::signature_changes::{updates_after, Updates};
#[cfg(feature = "signatures")]
use crate::host::signature_fields::SignatureField;
#[cfg(feature = "signatures")]
use crate::object::Object;
#[cfg(feature = "signatures")]
use crate::signatures::SignatureInfo;

/// Outcome of the check of one signature.
#[cfg(feature = "signatures")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SigCheck {
    /// The digest matches and the signer's key verifies it.
    Valid,
    /// The digest does not match, the signature is not laid out as ISO
    /// 32000-1 12.8 asks, or its CMS blob does not parse.
    Invalid,
    /// The check could not run: a format, algorithm or encoding the engine
    /// does not check.
    Unsupported,
}

/// What the certificate of a signature states. Nothing here is a claim of
/// trust.
#[cfg(feature = "signatures")]
pub(crate) struct CertificateFacts {
    pub sha256: String,
    pub subject: String,
    pub issuer: String,
    pub serial: String,
    pub not_before: i64,
    pub not_after: i64,
    /// The subject's common name.
    pub common_name: Option<String>,
}

/// One signature's verdict and what its blob says.
#[cfg(feature = "signatures")]
pub(crate) struct SigStatus {
    pub check: SigCheck,
    /// Whether the signed ranges are every byte of the file but the
    /// `/Contents` string.
    pub covers_whole_document: bool,
    /// The digest algorithm the signer used; `None` when the blob cannot be
    /// read.
    pub digest: Option<&'static str>,
    pub certificate: Option<CertificateFacts>,
    /// What the signed bytes say of the signature; empty when none of them
    /// are known to say it.
    pub stated: SignatureInfo,
    /// How many of the file's first bytes are the revision the signature
    /// covers; `None` when its ranges are not tied to one.
    pub signed_size: Option<u64>,
    /// What follows that revision; `Other` when it is not known.
    pub updates: Updates,
    /// The most a `/DocMDP` signature permits after it (ISO 32000-1
    /// 12.8.2.2).
    pub permitted: Option<Updates>,
}

#[cfg(feature = "signatures")]
impl SigStatus {
    fn without(check: SigCheck) -> Self {
        Self {
            check,
            covers_whole_document: false,
            digest: None,
            certificate: None,
            stated: SignatureInfo::default(),
            signed_size: None,
            updates: Updates::Other,
            permitted: None,
        }
    }

    fn invalid() -> Self {
        Self::without(SigCheck::Invalid)
    }
}

/// Verify every signature in order, reading the covered bytes from the
/// open document's source. A file whose cross-reference table was rebuilt
/// is not checked: the objects are then the ones a scan chose.
#[cfg(feature = "signatures")]
pub(crate) fn verify_all(doc: &PdfDocument, fields: &[SignatureField]) -> Result<Vec<SigStatus>> {
    let len = doc.source_len()?;
    let mut statuses = Vec::with_capacity(fields.len());
    for field in fields {
        if doc.xref_repaired() {
            statuses.push(SigStatus::without(SigCheck::Unsupported));
            continue;
        }
        let mut status = match signed_dictionary(doc, field, len)? {
            Some(dictionary) => verify_one(doc, &dictionary, len)?,
            None => {
                let mut status = SigStatus::invalid();
                status.stated = stated_when_signed(doc, field, len)?;
                status
            },
        };
        if let Some(signed) = status.signed_size {
            status.updates = updates_after(doc, signed)?;
            status.covers_whole_document = status.updates == Updates::None;
        }
        statuses.push(status);
    }
    Ok(statuses)
}

/// The dictionary `/V` names, when it is the object in the bytes it signs:
/// uncompressed, begun before the gap, and ended after it and inside the
/// second range.
#[cfg(feature = "signatures")]
fn signed_dictionary(doc: &PdfDocument, field: &SignatureField, len: u64) -> Result<Option<Object>> {
    let (holder, direct) = match (field.value.as_reference(), field.holder) {
        (Some(value), _) => (value, false),
        (None, Some(holder)) => (holder, true),
        (None, None) => return Ok(None),
    };
    let Some((object, start, end)) = doc.object_in_place(holder)? else { return Ok(None) };
    let dictionary = if direct {
        object.as_dict().and_then(|d| d.get("V")).cloned().unwrap_or(Object::Null)
    } else {
        object
    };
    if dictionary.as_dict().is_none() {
        return Ok(None);
    }
    let info = crate::signatures::SignatureVerifier::new().extract_signature_info(&dictionary)?;
    let range = info.byte_range();
    if check_byte_range(range, len).is_none() {
        return Ok(None);
    }
    let inside = start < range[1] as u64 && end > range[2] as u64 && end <= (range[2] + range[3]) as u64;
    Ok(inside.then_some(dictionary))
}

/// What the signature said when it was made, for one whose object was written
/// again since: read from the revision its `/ByteRange` ends, and only when
/// the signature holds there.
#[cfg(feature = "signatures")]
fn stated_when_signed(doc: &PdfDocument, field: &SignatureField, len: u64) -> Result<SignatureInfo> {
    let none = SignatureInfo::default();
    let Some(value) = field.value.as_reference() else { return Ok(none) };
    let latest = doc.load_object(value)?;
    let Some(range) = latest.as_dict().and_then(|d| d.get("ByteRange")).and_then(Object::as_array) else {
        return Ok(none);
    };
    let range: Vec<i64> = range.iter().filter_map(Object::as_integer).collect();
    if check_byte_range(&range, len) != Some(false) {
        return Ok(none);
    }
    let signed = (range[2] + range[3]) as u64;
    let Ok(before) = doc.open_prefix(signed) else { return Ok(none) };
    if before.xref_repaired() {
        return Ok(none);
    }
    let field = SignatureField { value: Object::Reference(value), holder: None };
    let Some(dictionary) = signed_dictionary(&before, &field, signed)? else { return Ok(none) };
    let status = verify_one(&before, &dictionary, signed)?;
    Ok(if status.check == SigCheck::Valid { status.stated } else { none })
}

/// The most the `/DocMDP` reference of a signature dictionary permits after
/// it. A reference that cannot be read from the signed bytes permits nothing.
#[cfg(feature = "signatures")]
fn permitted_updates(doc: &PdfDocument, dictionary: &Object, signed: u64) -> Result<Option<Updates>> {
    let Some(references) = dictionary.as_dict().and_then(|d| d.get("Reference")) else { return Ok(None) };
    // A value written elsewhere counts only when it is inside the signed bytes.
    let read = |value: &Object| -> Result<Option<Object>> {
        let Some(r) = value.as_reference() else { return Ok(Some(value.clone())) };
        Ok(doc.object_in_place(r)?.filter(|(_, _, end)| *end <= signed).map(|(object, _, _)| object))
    };
    let unread = Ok(Some(Updates::ValidationData));
    let Some(Object::Array(references)) = read(references)? else { return unread };
    for reference in &references {
        let Some(reference) = read(reference)?.and_then(|r| r.as_dict().cloned()) else { return unread };
        if !matches!(reference.get("TransformMethod"), Some(Object::Name(n)) if n == "DocMDP") {
            continue;
        }
        let params = match reference.get("TransformParams") {
            Some(params) => {
                let Some(params) = read(params)? else { return unread };
                params
            },
            None => Object::Null,
        };
        let level = params.as_dict().and_then(|p| p.get("P")).and_then(Object::as_integer).unwrap_or(2);
        return Ok(Some(match level {
            1 => Updates::ValidationData,
            3 => Updates::Annotations,
            _ => Updates::FormFilling,
        }));
    }
    Ok(None)
}

/// The name the wire gives a digest algorithm.
#[cfg(feature = "signatures")]
fn digest_name(oid: der::oid::ObjectIdentifier) -> &'static str {
    use der::oid::db::rfc5912::{ID_SHA_1, ID_SHA_256, ID_SHA_384, ID_SHA_512};
    if oid == ID_SHA_1 {
        "sha1"
    } else if oid == ID_SHA_256 {
        "sha256"
    } else if oid == ID_SHA_384 {
        "sha384"
    } else if oid == ID_SHA_512 {
        "sha512"
    } else {
        "other"
    }
}

#[cfg(feature = "signatures")]
fn certificate_facts(der: &[u8]) -> Option<CertificateFacts> {
    use sha2::Digest as _;
    use x509_parser::prelude::*;
    let (_, cert) = X509Certificate::from_der(der).ok()?;
    let common_name = cert.subject().iter_common_name().next().and_then(|name| name.as_str().ok());
    Some(CertificateFacts {
        sha256: sha2::Sha256::digest(der).iter().map(|b| format!("{b:02x}")).collect(),
        subject: cert.subject().to_string(),
        issuer: cert.issuer().to_string(),
        serial: cert.raw_serial().iter().map(|b| format!("{b:02x}")).collect(),
        not_before: cert.validity().not_before.timestamp(),
        not_after: cert.validity().not_after.timestamp(),
        common_name: common_name.map(str::to_string),
    })
}

/// Whether the bytes `from..to`, which no digest covers, are `<`, the hex
/// digits of `contents`, `>` and nothing else (ISO 32000-1 12.8.3.3).
#[cfg(feature = "signatures")]
fn gap_is_the_contents(doc: &PdfDocument, from: u64, to: u64, contents: &[u8]) -> Result<bool> {
    let digits = contents.len() * 2;
    let length = to - from;
    if length != digits as u64 + 2 && length != digits.saturating_sub(1) as u64 + 2 {
        return Ok(false);
    }
    let mut gap = vec![0u8; length as usize];
    let mut filled = 0;
    while filled < gap.len() {
        let read = doc.read_source_at(from + filled as u64, &mut gap[filled..])?;
        if read == 0 {
            return Ok(false);
        }
        filled += read;
    }
    let [b'<', hex @ .., b'>'] = gap.as_slice() else { return Ok(false) };
    if !hex.iter().all(u8::is_ascii_hexdigit) {
        return Ok(false);
    }
    Ok(crate::parser::decode_hex(hex).is_ok_and(|bytes| bytes == contents))
}

#[cfg(feature = "signatures")]
fn verify_one(doc: &PdfDocument, dictionary: &Object, len: u64) -> Result<SigStatus> {
    use crate::signatures::SignatureSubFilter;

    let sig = crate::signatures::SignatureVerifier::new().extract_signature_info(dictionary)?;
    let invalid = |stated| Ok(SigStatus { stated, ..SigStatus::invalid() });
    let Some(covers_whole_document) = check_byte_range(sig.byte_range(), len) else {
        return invalid(sig);
    };
    let br = sig.byte_range();
    let Some(contents) = sig.contents() else {
        return invalid(sig);
    };
    if !gap_is_the_contents(doc, br[1] as u64, br[2] as u64, contents)? {
        return invalid(sig);
    }
    // A timestamp token, a raw RSA signature or a digest inside the blob is
    // another check than this one.
    let detached = matches!(
        sig.sub_filter,
        Some(SignatureSubFilter::Pkcs7Detached | SignatureSubFilter::CadesDetached)
    );
    // An indefinite length is BER, which the DER reader does not take.
    let indefinite = contents.get(1) == Some(&0x80);
    // `/Contents` holds the CMS blob zero-padded to the width the signer
    // reserved; the DER parser refuses trailing bytes, so cut at the blob's own
    // definite length.
    let der = trimmed_der(contents);
    let facts = der.and_then(crate::signatures::signer_facts);
    let digest = facts.as_ref().map(|facts| digest_name(facts.digest));
    let certificate = facts.and_then(|facts| facts.certificate).and_then(|der| certificate_facts(&der));
    let br = [br[0], br[1], br[2], br[3]];
    let signed_size = (br[2] + br[3]) as u64;
    let permitted = permitted_updates(doc, dictionary, signed_size)?;
    let answer = |check| {
        Ok(SigStatus {
            check,
            covers_whole_document,
            digest,
            certificate,
            stated: sig.clone(),
            signed_size: Some(signed_size),
            updates: Updates::Other,
            permitted,
        })
    };
    if !detached || indefinite {
        return answer(SigCheck::Unsupported);
    }
    let Some(der) = der else {
        return Ok(SigStatus::invalid());
    };

    let verdict = crate::signatures::verify_signer_detached_with(der, |oid| {
        let mut hasher = crate::signatures::digest_for(oid)?;
        let mut chunk = vec![0u8; 65536];
        for (start, end) in [(br[0], br[0] + br[1]), (br[2], br[2] + br[3])] {
            let mut at = start as u64;
            while at < end as u64 {
                let want = ((end as u64 - at) as usize).min(chunk.len());
                let filled = match doc.read_source_at(at, &mut chunk[..want]) {
                    Ok(n) => n,
                    // A read error means we cannot hash the covered
                    // bytes; report Unknown rather than a false Invalid.
                    Err(_) => return None,
                };
                if filled == 0 {
                    return None;
                }
                hasher.update(&chunk[..filled]);
                at += filled as u64;
            }
        }
        Some(hasher.finalize().to_vec())
    });

    match verdict {
        Ok(crate::signatures::SignerVerify::Valid) => answer(SigCheck::Valid),
        Ok(crate::signatures::SignerVerify::Invalid) => answer(SigCheck::Invalid),
        Ok(crate::signatures::SignerVerify::Unknown) => answer(SigCheck::Unsupported),
        // The CMS blob does not parse: that is a broken signature, not
        // an unsupported one.
        Err(_) => answer(SigCheck::Invalid),
    }
}

/// What the signatures together say about the file as it is now; `None` when
/// there is none.
#[cfg(feature = "signatures")]
pub(crate) fn document_status(statuses: &[SigStatus]) -> Option<&'static str> {
    if statuses.is_empty() {
        return None;
    }
    let any = |check| statuses.iter().any(|s| s.check == check);
    Some(if any(SigCheck::Invalid) {
        "invalid"
    } else if any(SigCheck::Unsupported) {
        "notChecked"
    } else if statuses.iter().any(|s| s.updates.rank() > s.permitted.unwrap_or(Updates::Signatures).rank()) {
        "changedAfterSigning"
    } else {
        "valid"
    })
}

/// Cut a zero-padded `/Contents` blob at its own DER length. Returns
/// `None` when the prefix is not a DER definite-length header or the
/// body overruns the array.
#[cfg(feature = "signatures")]
fn trimmed_der(contents: &[u8]) -> Option<&[u8]> {
    if contents.len() < 2 {
        return None;
    }
    let first = contents[1] as usize;
    let (len_octets, body) = if first < 0x80 {
        (0, first)
    } else {
        let n = first & 0x7f;
        // More than four length octets claims a blob past 4 GiB: no
        // signature is that large, and the shift below would overflow.
        if n == 0 || n > 4 || contents.len() < 2 + n {
            return None;
        }
        let mut body = 0usize;
        for b in &contents[2..2 + n] {
            body = (body << 8) + *b as usize;
        }
        (n, body)
    };
    let total = 2 + len_octets + body;
    if total > contents.len() {
        return None;
    }
    Some(&contents[..total])
}

/// Validate a `/ByteRange` array against the source length. Returns
/// `Some(true)` when the ranges reach the last byte, `Some(false)` when
/// they are valid but leave bytes outside, `None` when the array is not
/// usable (wrong shape, negative, or covering bytes past the source).
#[cfg(feature = "signatures")]
fn check_byte_range(br: &[i64], len: u64) -> Option<bool> {
    if br.len() != 4 || br.iter().any(|&v| v < 0) {
        return None;
    }
    let (first_end, second_start, second_end) = (br[1] as u64, br[2] as u64, br[2].checked_add(br[3])? as u64);
    if br[0] != 0 || first_end > second_start {
        return None;
    }
    if second_end > len {
        return None;
    }
    Some(second_end == len)
}

#[cfg(all(test, feature = "signatures"))]
mod tests {
    use super::*;

    #[test]
    fn byte_range_covering_the_whole_file() {
        assert_eq!(check_byte_range(&[0, 10, 20, 30], 50), Some(true));
    }

    #[test]
    fn byte_range_leaving_a_gap() {
        assert_eq!(check_byte_range(&[0, 10, 20, 25], 50), Some(false));
    }

    #[test]
    fn byte_range_past_the_end() {
        assert_eq!(check_byte_range(&[0, 10, 20, 31], 50), None);
    }

    #[test]
    fn byte_range_negative() {
        assert_eq!(check_byte_range(&[0, -10, 20, 30], 50), None);
    }

    #[test]
    fn byte_range_wrong_count() {
        assert_eq!(check_byte_range(&[0, 10, 20], 50), None);
        assert_eq!(check_byte_range(&[], 50), None);
    }

    #[test]
    fn byte_range_overflowing_i64() {
        assert_eq!(check_byte_range(&[0, 10, 20, i64::MAX], 50), None);
    }

    #[test]
    fn der_trimmed_at_its_own_length() {
        // SEQUENCE, long form with one length octet: 0x30 0x81 0x03, 3 body bytes, then padding.
        assert_eq!(trimmed_der(&[0x30, 0x81, 3, 1, 2, 3, 0, 0]), Some(&[0x30, 0x81, 3, 1, 2, 3][..]));
        assert_eq!(trimmed_der(&[0x30, 2, 9, 9, 0]), Some(&[0x30, 2, 9, 9][..]));
    }

    #[test]
    fn der_refused_when_its_length_cannot_be_read() {
        assert_eq!(trimmed_der(&[0x30, 0x85, 1, 1, 1, 1, 1]), None);
        assert_eq!(trimmed_der(&[0x30, 0x82, 0xff, 0xff, 0]), None);
        assert_eq!(trimmed_der(&[0x30]), None);
    }

    #[test]
    fn byte_range_overlapping_segments() {
        assert_eq!(check_byte_range(&[0, 25, 20, 30], 50), None);
    }
}

