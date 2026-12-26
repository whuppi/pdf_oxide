//! The metadata inside an embedded JPEG or JPEG 2000 file, dropped without
//! decoding the picture.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! A JPEG is a list of marker segments round its scans. What changes how it
//! decodes or its colour stays: the JFIF header (APP0), the ICC profile (APP2)
//! and Adobe's colour transform (APP14). Every other application segment
//! (EXIF, XMP, Photoshop, content credentials), the thumbnail of a JFXX
//! segment, the comments and whatever follows the end of the image go. A
//! JPEG 2000 file is a list of boxes: its XML, UUID and rights boxes go. No
//! byte that stays is changed.

use crate::error::Result;
use crate::object::{Object, StreamBody};
use std::collections::HashMap;
use std::io::{BufReader, Read};

/// A byte range of the file, `[start, end)`.
pub(crate) type Range = (u64, u64);

/// How far the ranges to drop reach when they reach the end of the data.
const TO_THE_END: u64 = u64::MAX;

/// The stream `dict` and `body` without the metadata its image file holds, or
/// `None` when it is no such file or holds none.
pub(crate) fn without_metadata(
    dict: &HashMap<String, Object>,
    body: &StreamBody,
    resolve: &dyn Fn(u32) -> Option<Object>,
) -> Result<Option<(HashMap<String, Object>, StreamBody)>> {
    let resolved = |value: Option<&Object>| match value {
        Some(Object::Reference(r)) => resolve(r.id),
        other => other.cloned(),
    };
    let filters: Vec<String> = match resolved(dict.get("Filter").or_else(|| dict.get("F"))) {
        Some(Object::Name(name)) => vec![name],
        Some(Object::Array(names)) => {
            names.iter().filter_map(|n| resolved(Some(n))?.as_name().map(str::to_string)).collect()
        },
        _ => return Ok(None),
    };
    let scan: fn(&mut dyn Read) -> std::io::Result<Vec<Range>> =
        match filters.last().map(String::as_str) {
            Some("DCTDecode" | "DCT") => jpeg_metadata,
            Some("JPXDecode") => jpeg_2000_metadata,
            _ => return Ok(None),
        };
    if filters.len() == 1 {
        let ranges = scan(&mut BufReader::new(body.raw_reader()?))
            .map_err(crate::encryption::stream::from_io)?;
        if ranges.is_empty() {
            return Ok(None);
        }
        let mut dict = dict.clone();
        dict.remove("Length");
        return Ok(Some((dict, body.without(ranges)?)));
    }
    // The file is itself packed: what is left of it is stored unpacked.
    let mut packed = dict.clone();
    let last = filters.len() - 1;
    packed.insert(
        "Filter".to_string(),
        Object::Array(filters[..last].iter().cloned().map(Object::Name).collect()),
    );
    let parameters = resolved(dict.get("DecodeParms").or_else(|| dict.get("DP")));
    let own = match &parameters {
        Some(Object::Array(all)) => {
            packed.insert("DecodeParms".to_string(), Object::Array(all[..last.min(all.len())].to_vec()));
            all.get(last).cloned().filter(|own| !matches!(own, Object::Null))
        },
        _ => None,
    };
    let file = Object::Stream { dict: packed, body: body.clone() }.decode_stream_data()?;
    let ranges = scan(&mut &file[..]).map_err(crate::encryption::stream::from_io)?;
    if ranges.is_empty() {
        return Ok(None);
    }
    let mut dict = dict.clone();
    for key in ["Length", "F", "DP", "DecodeParms"] {
        dict.remove(key);
    }
    dict.insert("Filter".to_string(), Object::Name(filters[last].clone()));
    if let Some(own) = own {
        dict.insert("DecodeParms".to_string(), own);
    }
    Ok(Some((dict, StreamBody::from(file).without(ranges)?)))
}

/// A reader that knows where it is.
struct At<'a> {
    from: &'a mut dyn Read,
    at: u64,
}

impl At<'_> {
    fn byte(&mut self) -> std::io::Result<Option<u8>> {
        let mut byte = [0];
        Ok((self.take(&mut byte)? == 1).then_some(byte[0]))
    }

    /// Fills `into` as far as the data goes.
    fn take(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        let mut read = 0;
        while read < into.len() {
            match self.from.read(&mut into[read..]) {
                Ok(0) => break,
                Ok(n) => read += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {},
                Err(e) => return Err(e),
            }
        }
        self.at += read as u64;
        Ok(read)
    }

    /// Skips `count` bytes; whether they were all there.
    fn skip(&mut self, count: u64) -> std::io::Result<bool> {
        let skipped = std::io::copy(&mut (&mut *self.from).take(count), &mut std::io::sink())?;
        self.at += skipped;
        Ok(skipped == count)
    }
}

/// Adds `range` to `ranges`, joined to the last one when they touch.
fn push(ranges: &mut Vec<Range>, range: Range) {
    match ranges.last_mut() {
        Some(last) if last.1 == range.0 => last.1 = range.1,
        _ => ranges.push(range),
    }
}

/// The ranges of a JPEG file that hold no part of its picture. A file that
/// breaks off or cannot be read further gives those met so far.
fn jpeg_metadata(from: &mut dyn Read) -> std::io::Result<Vec<Range>> {
    let mut ranges = Vec::new();
    let mut data = At { from, at: 0 };
    if data.byte()? != Some(0xFF) || data.byte()? != Some(0xD8) {
        return Ok(ranges);
    }
    // The bytes between two segments and the data of a scan are the same to
    // this walk: it looks for the next marker, `FF` and a byte that is not a
    // stuffed zero, a restart or another `FF`.
    let mut polled = 0u32;
    while let Some(byte) = data.byte()? {
        polled = polled.wrapping_add(1);
        if polled % 65_536 == 0 {
            crate::cancel::poll().map_err(std::io::Error::other)?;
        }
        if byte != 0xFF {
            continue;
        }
        let mut marker = data.byte()?;
        while marker == Some(0xFF) {
            marker = data.byte()?;
        }
        let Some(marker) = marker else { break };
        let start = data.at - 2;
        match marker {
            0x00 | 0x01 | 0xD0..=0xD8 => continue,
            0xD9 => {
                if data.byte()?.is_some() {
                    push(&mut ranges, (start + 2, TO_THE_END));
                }
                break;
            },
            _ => {},
        }
        let mut length = [0; 2];
        if data.take(&mut length)? < 2 {
            break;
        }
        let length = u64::from(u16::from_be_bytes(length));
        let Some(held) = length.checked_sub(2) else { continue };
        let mut head = [0; 12];
        let wanted = held.min(12) as usize;
        let read = data.take(&mut head[..wanted])?;
        let whole = read == wanted && data.skip(held - wanted as u64)?;
        let head = &head[..read];
        let drops = match marker {
            0xE0 => head.starts_with(b"JFXX\0"),
            0xE2 => !head.starts_with(b"ICC_PROFILE\0"),
            0xEE => false,
            0xE1..=0xEF | 0xFE => true,
            _ => false,
        };
        if drops {
            push(&mut ranges, (start, if whole { data.at } else { TO_THE_END }));
        }
        if !whole {
            break;
        }
    }
    Ok(ranges)
}

/// The ranges of a JPEG 2000 file whose boxes hold metadata: XML, UUID and
/// UUID information, and intellectual property rights. A bare codestream has
/// no boxes.
fn jpeg_2000_metadata(from: &mut dyn Read) -> std::io::Result<Vec<Range>> {
    let mut ranges = Vec::new();
    let mut data = At { from, at: 0 };
    loop {
        let start = data.at;
        let mut head = [0; 8];
        if data.take(&mut head)? < 8 || (start == 0 && &head[4..] != b"jP  ") {
            return Ok(ranges);
        }
        let kind = [head[4], head[5], head[6], head[7]];
        let mut length = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
        if length == 1 {
            let mut long = [0; 8];
            if data.take(&mut long)? < 8 {
                return Ok(ranges);
            }
            length = u64::from_be_bytes(long);
        }
        let drops = matches!(&kind, b"xml " | b"uuid" | b"uinf" | b"jp2i");
        // A length of zero runs to the end of the file.
        let whole = match length.checked_sub(data.at - start) {
            Some(rest) => data.skip(rest)?,
            None => false,
        };
        if drops {
            push(&mut ranges, (start, if whole { data.at } else { TO_THE_END }));
        }
        if !whole {
            return Ok(ranges);
        }
    }
}

/// A reader of `inner` that leaves out `ranges`, sorted and apart.
pub(crate) struct Without<R> {
    inner: R,
    at: u64,
    ranges: std::sync::Arc<[Range]>,
    next: usize,
}

impl<R: Read> Without<R> {
    pub(crate) fn new(inner: R, ranges: std::sync::Arc<[Range]>) -> Self {
        Self { inner, at: 0, ranges, next: 0 }
    }
}

impl<R: Read> Read for Without<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let Some(&(start, end)) = self.ranges.get(self.next) else {
                return self.inner.read(out);
            };
            if self.at < start {
                let most = usize::try_from(start - self.at).unwrap_or(usize::MAX).min(out.len());
                let read = self.inner.read(&mut out[..most])?;
                self.at += read as u64;
                return Ok(read);
            }
            if end == TO_THE_END {
                return Ok(0);
            }
            let skipped =
                std::io::copy(&mut (&mut self.inner).take(end - self.at), &mut std::io::sink())?;
            self.at += skipped;
            if self.at < end {
                return Ok(0);
            }
            self.next += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(marker: u8, data: &[u8]) -> Vec<u8> {
        let mut out = vec![0xFF, marker];
        out.extend(((data.len() + 2) as u16).to_be_bytes());
        out.extend(data);
        out
    }

    fn boxed(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = ((data.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend(kind);
        out.extend(data);
        out
    }

    fn cleaned(filter: &str, file: &[u8]) -> Option<Vec<u8>> {
        let dict = HashMap::from([("Filter".to_string(), Object::Name(filter.to_string()))]);
        let body = StreamBody::from(file.to_vec());
        let (_, body) = without_metadata(&dict, &body, &|_| None).unwrap()?;
        Some(body.read_whole_raw().unwrap())
    }

    /// Every segment that is not the picture or its colour goes, wherever it
    /// stands; a stuffed byte or a restart in a scan is no segment.
    #[test]
    fn a_jpeg_keeps_only_its_picture_and_its_colour() {
        let keep = |marker, data: &[u8]| (true, segment(marker, data));
        let drop = |marker, data: &[u8]| (false, segment(marker, data));
        let parts = [
            (true, vec![0xFF, 0xD8]),
            keep(0xE0, b"JFIF\0\x01\x02\0\0\x01\0\x01\0\0"),
            drop(0xE0, b"JFXX\0\x10thumbnail"),
            drop(0xE1, b"Exif\0\0secret"),
            drop(0xE1, b"http://ns.adobe.com/xap/1.0/\0secret"),
            keep(0xE2, b"ICC_PROFILE\0\x01\x01profile"),
            drop(0xE2, b"MPF\0secret"),
            drop(0xEB, b"JP content credentials"),
            drop(0xED, b"Photoshop 3.0\0secret"),
            keep(0xEE, b"Adobe\0d\0\0\0\0\x01"),
            drop(0xFE, b"a comment"),
            drop(0xE1, b""),
            keep(0xDB, &[0; 65]),
            keep(0xDA, &[1, 1, 0, 0, 63, 0]),
            (true, vec![1, 2, 0xFF, 0x00, 0xE1, 3, 0xFF, 0xD0, 4, 0xFF, 0x00]),
            drop(0xFE, b"between two scans"),
            keep(0xDA, &[1, 1, 0, 0, 63, 0]),
            (true, vec![5, 6, 0xFF, 0xD9]),
            (false, b"after the end".to_vec()),
        ];
        let file: Vec<u8> = parts.iter().flat_map(|(_, part)| part.clone()).collect();
        let kept: Vec<u8> =
            parts.iter().filter(|(keep, _)| *keep).flat_map(|(_, part)| part.clone()).collect();
        assert_eq!(cleaned("DCTDecode", &file), Some(kept.clone()));
        assert_eq!(cleaned("DCTDecode", &kept), None);
        assert_eq!(cleaned("FlateDecode", &file), None);
    }

    /// A segment that breaks off at the end goes as far as it is there, and
    /// data that is no JPEG is left as it is.
    #[test]
    fn a_broken_jpeg_loses_what_is_there_of_a_segment() {
        let mut file = vec![0xFF, 0xD8];
        file.extend([0xFF, 0xE1, 0xFF, 0x00]);
        file.extend(b"Exif\0\0secret");
        assert_eq!(cleaned("DCTDecode", &file), Some(vec![0xFF, 0xD8]));
        assert_eq!(cleaned("DCTDecode", b"no jpeg"), None);
        assert_eq!(cleaned("DCTDecode", b""), None);
    }

    /// The metadata boxes go, the colour box and the codestream stay, with a
    /// box that runs to the end of the file and one with a long length.
    #[test]
    fn a_jpeg_2000_file_keeps_its_picture_and_its_colour() {
        let signature = boxed(b"jP  ", &[0x0D, 0x0A, 0x87, 0x0A]);
        let header = boxed(b"jp2h", &boxed(b"colr", b"\x01\0\0\0\0\0\x10"));
        let mut long = 1u32.to_be_bytes().to_vec();
        long.extend(b"uuid");
        long.extend(22u64.to_be_bytes());
        long.extend(b"secret");
        let mut stream = 0u32.to_be_bytes().to_vec();
        stream.extend(b"jp2c\xFF\x4F picture");
        let file = [
            signature.clone(),
            boxed(b"xml ", b"<secret/>"),
            header.clone(),
            long,
            boxed(b"uinf", b"secret"),
            stream.clone(),
        ]
        .concat();
        assert_eq!(cleaned("JPXDecode", &file), Some([signature, header, stream].concat()));
        assert_eq!(cleaned("JPXDecode", b"\xFF\x4F\xFF\x51 a bare codestream"), None);
    }

    /// A reader asked for one byte at a time leaves out the same bytes.
    #[test]
    fn a_range_is_left_out_whatever_the_reads() {
        let ranges: std::sync::Arc<[Range]> = vec![(0, 2), (4, 5), (8, TO_THE_END)].into();
        let mut reader = Without::new(&b"0123456789"[..], ranges);
        let mut out = Vec::new();
        let mut byte = [0];
        while reader.read(&mut byte).unwrap() == 1 {
            out.push(byte[0]);
        }
        assert_eq!(out, b"23567");
    }
}
