//! What a sanitize reads and takes out of a form's `/XFA` layer: whether it
//! runs a script, and its metadata packet.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! The layer is one XML document, in one stream or cut into packets that name
//! and content take turns in; a cut may fall inside a tag.

use crate::error::Result;
use crate::host::content::parts::decoded_reader;
use crate::host::stream_cut::{Cut, Range};
use crate::object::Object;
use std::io::{BufReader, Read};

type Load<'a> = &'a dyn Fn(&Object) -> Option<Object>;

// backport of upstream 0.3.81: whether an XFA layer has a script element
/// Whether `xfa`, the value of `/AcroForm /XFA`, holds a `script` element, or
/// a part of it cannot be read.
pub(crate) fn runs_script(xfa: &Object, load: Load<'_>) -> bool {
    has_element(xfa, load, &[&b"script"[..]])
}

/// Whether the layer sends its data somewhere or calls a service (a `submit`
/// or an `execute` element), or a part of it cannot be read.
pub(crate) fn reaches_out(xfa: &Object, load: Load<'_>) -> bool {
    has_element(xfa, load, &[&b"submit"[..], b"execute"])
}

fn has_element(xfa: &Object, load: Load<'_>, names: &[&[u8]]) -> bool {
    let packets = match load(xfa) {
        Some(Object::Array(parts)) => match parts.iter().map(load).collect::<Option<Vec<_>>>() {
            Some(packets) => packets,
            None => return true,
        },
        Some(one) => vec![one],
        None => return true,
    };
    // The last bytes read, a packet before this one's included.
    let mut end: Vec<u8> = Vec::new();
    let longest = names.iter().map(|name| name.len()).max().unwrap_or(0) + 1;
    for packet in packets {
        if let Object::Stream { .. } = packet {
            let Ok(reader) = decoded_reader(&packet) else { return true };
            for (at, byte) in BufReader::new(reader).bytes().enumerate() {
                if at % PIECE == 0 && crate::cancel::poll().is_err() {
                    return true;
                }
                match byte {
                    // UTF-16 text reads as its letters without its zeros.
                    Ok(0) => {},
                    Ok(byte) => {
                        if end.len() == longest {
                            end.remove(0);
                        }
                        end.push(byte);
                        let found = names.iter().any(|name| {
                            end.strip_suffix(*name)
                                .is_some_and(|before| matches!(before.last(), Some(b'<' | b':')))
                        });
                        if found {
                            return true;
                        }
                    },
                    Err(_) => return true,
                }
            }
        }
    }
    false
}
// end backport

/// How many bytes are read between two polls of the cancel check.
const PIECE: usize = 64 * 1024;

/// Where the metadata stands in the XFA document `text`.
fn metadata_of(text: &mut dyn Read) -> std::io::Result<Option<Range>> {
    let mut end: Vec<u8> = Vec::new();
    let mut start = None;
    for (at, byte) in text.bytes().enumerate() {
        if at % PIECE == 0 {
            crate::cancel::poll().map_err(std::io::Error::other)?;
        }
        if end.len() == CLOSES.len() {
            end.remove(0);
        }
        end.push(byte?);
        let after = at as u64 + 1;
        match start {
            None if end.ends_with(OPENS) => start = Some(after - OPENS.len() as u64),
            Some(start) if end.ends_with(CLOSES) => return Ok(Some((start, after, b""))),
            _ => {},
        }
    }
    Ok(None)
}

/// The tags round the metadata in an XFA document.
const OPENS: &[u8] = b"<x:xmpmeta";
const CLOSES: &[u8] = b"</x:xmpmeta>";

/// The layer `xfa` without its metadata: its value, and the objects of the
/// packets that changed. `None` when it has none.
pub(crate) fn without_metadata(
    xfa: &Object,
    load: Load<'_>,
) -> Result<Option<(Object, Vec<(u32, Object)>)>> {
    let mut changed = Vec::new();
    let mut without = |packet: &Object| -> Result<bool> {
        let (Object::Reference(r), Some(Object::Stream { mut dict, body })) = (packet, load(packet))
        else {
            return Ok(false);
        };
        let packed = dict.clone();
        let whole = Object::Stream { dict: packed.clone(), body: body.clone() };
        let found = metadata_of(&mut BufReader::new(decoded_reader(&whole)?))
            .map_err(crate::encryption::stream::from_io)?;
        let Some(range) = found else { return Ok(false) };
        for key in ["Length", "Filter", "DecodeParms", "DL"] {
            dict.remove(key);
        }
        let body = Cut::body(body, Some(packed), vec![range]);
        changed.push((r.id, Object::Stream { dict, body }));
        Ok(true)
    };
    let Some(Object::Array(parts)) = load(xfa) else {
        return Ok(without(xfa)?.then(|| (xfa.clone(), changed)));
    };
    let mut kept: Vec<Object> = Vec::with_capacity(parts.len());
    let mut any = false;
    for part in parts.chunks(2) {
        if let [Object::String(name), packet] = part {
            if name == b"xmpmeta" {
                any = true;
                continue;
            }
            any |= without(packet)?;
        }
        kept.extend_from_slice(part);
    }
    Ok(any.then_some((Object::Array(kept), changed)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::ObjectRef;
    use std::collections::HashMap;

    fn packet(text: &str) -> Object {
        Object::stream(HashMap::new(), text.as_bytes().to_vec())
    }

    fn reference(id: u32) -> Object {
        Object::Reference(ObjectRef::new(id, 0))
    }

    fn layer(parts: &[(&str, u32)]) -> Object {
        Object::Array(
            parts
                .iter()
                .flat_map(|(name, id)| [Object::String(name.as_bytes().to_vec()), reference(*id)])
                .collect(),
        )
    }

    /// A script is found in one stream, across the cut of two packets and
    /// under a prefix; a packet that is not there counts as one.
    #[test]
    fn a_script_is_found_however_the_layer_is_cut() {
        let objects = HashMap::from([
            (1, packet("<template><scr")),
            (2, packet("ipt>x</script></template>")),
            (3, packet("<xfa:script/>")),
            (4, packet("<template>a description</template>")),
            (5, packet("<event><submit target='https://x.example'/></event>")),
        ]);
        let load = |object: &Object| match object {
            Object::Reference(r) => objects.get(&r.id).cloned(),
            other => Some(other.clone()),
        };
        assert!(runs_script(&layer(&[("a", 1), ("b", 2)]), &load));
        assert!(runs_script(&reference(3), &load));
        assert!(runs_script(&layer(&[("a", 9)]), &load));
        assert!(!runs_script(&reference(4), &load));
        assert!(!reaches_out(&reference(4), &load) && !reaches_out(&reference(3), &load));
        assert!(reaches_out(&reference(5), &load) && !runs_script(&reference(5), &load));
    }

    /// The metadata packet goes from a list; one inside a single document is
    /// cut out of it.
    #[test]
    fn the_metadata_goes_and_the_rest_stays() {
        let objects = HashMap::from([
            (1, packet("<form/>")),
            (2, packet("<x:xmpmeta>secret</x:xmpmeta>")),
            (3, packet("<xdp><x:xmpmeta a='b'>secret</x:xmpmeta><form/></xdp>")),
        ]);
        let load = |object: &Object| match object {
            Object::Reference(r) => objects.get(&r.id).cloned(),
            other => Some(other.clone()),
        };
        let (left, changed) =
            without_metadata(&layer(&[("form", 1), ("xmpmeta", 2)]), &load).unwrap().unwrap();
        assert_eq!(left, layer(&[("form", 1)]));
        assert!(changed.is_empty());
        let (left, changed) = without_metadata(&reference(3), &load).unwrap().unwrap();
        assert_eq!(left, reference(3));
        assert_eq!(changed[0].1.decode_stream_data().unwrap(), b"<xdp><form/></xdp>");
        assert!(without_metadata(&reference(1), &load).unwrap().is_none());
    }
}
