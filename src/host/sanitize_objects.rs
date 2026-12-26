//! Sanitize for every object but the catalog: what `sanitize_catalog` does
//! to the catalog, `sanitize_object` does to each other object, so a page's
//! `/AA`, a field's action, a link's JavaScript, a file attachment annotation
//! and an image's metadata go too. A pure function over one object, with
//! the document injected as a resolver.

use std::collections::HashMap;

use crate::object::Object;
use crate::redaction::sanitize::collect_ref_ids;
use crate::redaction::{RedactionOptions, SanitizeCounts};

fn dict_of(obj: &Object) -> Option<&HashMap<String, Object>> {
    match obj {
        Object::Dictionary(d) => Some(d),
        Object::Stream { dict, .. } => Some(dict),
        _ => None,
    }
}

fn is_name(d: &HashMap<String, Object>, key: &str, value: &str) -> bool {
    matches!(d.get(key), Some(Object::Name(n)) if n == value)
}

/// The annotations whose payload is a file or media: each goes whole with the
/// attachments. Sound, movie, screen, 3D and rich media annotations hold their
/// media as a stream, a file or a model.
const MEDIA_ANNOTATIONS: [&str; 6] =
    ["FileAttachment", "Sound", "Movie", "Screen", "RichMedia", "3D"];

/// What one pass over a non-catalog object removes.
struct ObjectScrub<'a> {
    opts: &'a RedactionOptions,
    resolve: &'a dyn Fn(u32) -> Option<Object>,
    roots: &'a mut Vec<u32>,
    counts: &'a mut SanitizeCounts,
}

impl ObjectScrub<'_> {
    fn resolved(&self, obj: &Object) -> Option<Object> {
        match obj {
            Object::Reference(r) => (self.resolve)(r.id),
            other => Some(other.clone()),
        }
    }

    /// `obj`, or the object a reference names, satisfies `test`.
    fn is(&self, obj: &Object, test: impl Fn(&HashMap<String, Object>) -> bool) -> bool {
        match obj {
            Object::Reference(r) => (self.resolve)(r.id)
                .as_ref()
                .and_then(dict_of)
                .is_some_and(test),
            other => dict_of(other).is_some_and(test),
        }
    }

    fn is_javascript_action(&self, obj: &Object) -> bool {
        self.is(obj, |d| self.runs_javascript(d))
    }

    /// A script, an action that holds one beside what it does, or a link to a
    /// `javascript:` address, which a viewer runs as one.
    fn runs_javascript(&self, d: &HashMap<String, Object>) -> bool {
        is_name(d, "S", "JavaScript")
            || d.contains_key("JS")
            || (is_name(d, "S", "URI")
                && d.get("URI").and_then(|uri| self.resolved(uri)).is_some_and(|uri| match uri {
                    Object::String(uri) => {
                        let uri = crate::object::decode_pdf_text_string(&uri);
                        // An address is read past the blanks and breaks in it.
                        let scheme: String = uri
                            .chars()
                            .filter(|c| !c.is_whitespace() && !c.is_control())
                            .take("javascript:".len())
                            .collect();
                        scheme.eq_ignore_ascii_case("javascript:")
                    },
                    _ => false,
                }))
    }

    fn is_media(&self, obj: &Object) -> bool {
        self.is(obj, is_media_annotation)
    }

    fn dict(&mut self, d: &mut HashMap<String, Object>) -> bool {
        let mut changed = false;
        let keys: Vec<String> = d.keys().cloned().collect();
        let sound_action = is_name(d, "S", "Sound");
        for key in keys {
            let value = &d[&key];
            let removed = match key.as_str() {
                "AA" | "OnInstantiate" if self.opts.remove_javascript => {
                    Some(&mut self.counts.javascript)
                },
                "Scripts"
                    if self.opts.remove_javascript
                        && matches!(self.resolved(value), Some(Object::Array(_))) =>
                {
                    Some(&mut self.counts.javascript)
                },
                "A" | "PA" | "Next" | "OpenAction"
                    if self.opts.remove_javascript && self.is_javascript_action(value) =>
                {
                    Some(&mut self.counts.javascript)
                },
                "EF" | "AF" if self.opts.remove_embedded_files => {
                    Some(&mut self.counts.embedded_files)
                },
                "Sound" if self.opts.remove_embedded_files && sound_action => {
                    Some(&mut self.counts.embedded_files)
                },
                "Metadata" | "PieceInfo" if self.opts.scrub_metadata => {
                    Some(&mut self.counts.metadata_streams)
                },
                _ => None,
            };
            if let Some(count) = removed {
                *count += 1;
                if let Some(value) = d.remove(&key) {
                    collect_ref_ids(&value, self.roots);
                }
                changed = true;
            } else if let Some(value) = d.get_mut(&key) {
                changed |= match (key.as_str(), value) {
                    ("Annots" | "Next", Object::Array(a)) => self.array(a, true),
                    (_, value) => self.nested(value),
                };
            }
        }
        changed
    }

    /// Drops the elements that are JavaScript actions or media annotations. A
    /// referenced element is loaded only when `resolve_refs` says the array
    /// can hold one (`/Annots`, `/Next`, or an indirect array, whose key is
    /// not known here); an inline element is always read.
    fn array(&mut self, a: &mut Vec<Object>, resolve_refs: bool) -> bool {
        let mut changed = false;
        let mut kept = Vec::with_capacity(a.len());
        for mut element in std::mem::take(a) {
            let readable = resolve_refs || !matches!(element, Object::Reference(_));
            let count = if readable && self.opts.remove_javascript && self.is_javascript_action(&element) {
                Some(&mut self.counts.javascript)
            } else if readable && self.opts.remove_embedded_files && self.is_media(&element) {
                Some(&mut self.counts.embedded_files)
            } else {
                None
            };
            if let Some(count) = count {
                *count += 1;
                collect_ref_ids(&element, self.roots);
                changed = true;
            } else {
                changed |= self.nested(&mut element);
                kept.push(element);
            }
        }
        *a = kept;
        changed
    }

    fn nested(&mut self, obj: &mut Object) -> bool {
        match obj {
            Object::Dictionary(d) => self.dict(d),
            Object::Array(a) => self.array(a, false),
            _ => false,
        }
    }

    /// Whether the object `d` itself goes: what still names it, such as the
    /// structure tree, a popup or a reply, must not keep it in the file.
    fn goes_whole(&self, d: &HashMap<String, Object>) -> bool {
        (self.opts.remove_javascript && d.contains_key("S") && self.runs_javascript(d))
            || (self.opts.remove_embedded_files && is_media_annotation(d))
    }
}

/// Whether `d` is an annotation of one of [`MEDIA_ANNOTATIONS`]: a model stream
/// and a 3D view have a `/Subtype` too, but no `/Rect`.
fn is_media_annotation(d: &HashMap<String, Object>) -> bool {
    MEDIA_ANNOTATIONS.iter().any(|subtype| is_name(d, "Subtype", subtype))
        && !d.get("Type").and_then(Object::as_name).is_some_and(|kind| kind != "Annot")
}

/// One non-catalog object with what `opts` strips removed, or `None` when
/// nothing changed. The scrub reaches every inline dictionary and array
/// inside the object:
///
/// * `remove_javascript`     → every `/AA`; any `/A`, `/PA`, `/Next` or
///   `/OpenAction` value, and any element of a `/Next` array, that is a
///   JavaScript action (`/S /JavaScript`, a `/JS` key, or a link to a
///   `javascript:` address), inline or referenced; the script a 3D model runs
///   (`/OnInstantiate`) and those of rich media (`/Scripts`)
/// * `remove_embedded_files` → every `/EF` and `/AF`; elements of an `/Annots`
///   array that are [`MEDIA_ANNOTATIONS`] (an indirect `/Annots` array is an
///   object of its own and loses them when it is the object scrubbed); the
///   sound of a sound action
/// * `scrub_metadata`        → every `/Metadata` and `/PieceInfo`, and the
///   metadata inside a JPEG or JPEG 2000 file
///
/// An object that is itself such an action or annotation becomes null.
/// `resolve` loads an indirect object. The ids every removed value
/// references go to `roots`, for the engine to drop what nothing else reaches.
///
/// # Errors
/// When an image file cannot be read to the end.
pub fn sanitize_object(
    obj: &Object,
    opts: &RedactionOptions,
    resolve: impl Fn(u32) -> Option<Object>,
    roots: &mut Vec<u32>,
    counts: &mut SanitizeCounts,
) -> crate::error::Result<Option<Object>> {
    let mut scrub = ObjectScrub {
        opts,
        resolve: &resolve,
        roots,
        counts,
    };
    if let Object::Dictionary(d) = obj {
        if scrub.goes_whole(d) {
            collect_ref_ids(obj, scrub.roots);
            return Ok(Some(Object::Null));
        }
    }
    Ok(match obj {
        Object::Dictionary(d) => {
            let mut d = d.clone();
            scrub.dict(&mut d).then_some(Object::Dictionary(d))
        },
        Object::Stream { dict, body } => {
            let mut dict = dict.clone();
            let mut changed = scrub.dict(&mut dict);
            let mut body = std::borrow::Cow::Borrowed(body);
            if opts.scrub_metadata {
                let image = crate::host::image_metadata::without_metadata(&dict, &body, &resolve)?;
                if let Some((without, left)) = image {
                    (dict, body) = (without, std::borrow::Cow::Owned(left));
                    counts.metadata_streams += 1;
                    changed = true;
                }
            }
            changed.then(|| Object::Stream { dict, body: body.into_owned() })
        },
        Object::Array(a) => {
            let mut a = a.clone();
            scrub.array(&mut a, true).then_some(Object::Array(a))
        },
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::ObjectRef;

    fn r(id: u32) -> Object {
        Object::Reference(ObjectRef::new(id, 0))
    }

    fn name(n: &str) -> Object {
        Object::Name(n.to_string())
    }

    fn dict(entries: Vec<(&str, Object)>) -> HashMap<String, Object> {
        entries.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
    }

    fn js_action() -> Object {
        Object::Dictionary(dict(vec![("S", name("JavaScript")), ("JS", Object::String(b"x".to_vec()))]))
    }

    fn sanitize(
        obj: &Object,
        opts: &RedactionOptions,
        resolve: impl Fn(u32) -> Option<Object>,
    ) -> (Option<Object>, Vec<u32>, SanitizeCounts) {
        let mut roots = Vec::new();
        let mut counts = SanitizeCounts::default();
        let out = sanitize_object(obj, opts, resolve, &mut roots, &mut counts).unwrap();
        (out, roots, counts)
    }

    fn dict_in(obj: Option<Object>) -> HashMap<String, Object> {
        match obj {
            Some(Object::Dictionary(d)) => d,
            other => panic!("a changed dictionary expected, got {other:?}"),
        }
    }

    #[test]
    fn sanitize_object_drops_page_and_field_aa() {
        let page = Object::Dictionary(dict(vec![("Type", name("Page")), ("AA", r(30))]));
        let (out, roots, counts) = sanitize(&page, &RedactionOptions::default(), |_| None);
        let d = dict_in(out);
        assert!(!d.contains_key("AA"));
        assert!(d.contains_key("Type"));
        assert_eq!(roots, vec![30]);
        assert_eq!(counts.javascript, 1);

        let field = Object::Dictionary(dict(vec![(
            "Kids",
            Object::Array(vec![Object::Dictionary(dict(vec![(
                "AA",
                Object::Dictionary(dict(vec![("K", js_action())])),
            )]))]),
        )]));
        let (out, _, counts) = sanitize(&field, &RedactionOptions::default(), |_| None);
        let d = dict_in(out);
        match d.get("Kids") {
            Some(Object::Array(a)) => assert!(matches!(&a[0], Object::Dictionary(k) if k.is_empty())),
            other => panic!("Kids expected, got {other:?}"),
        }
        assert_eq!(counts.javascript, 1);
    }

    #[test]
    fn sanitize_object_drops_a_javascript_link_action() {
        let inline = Object::Dictionary(dict(vec![("Subtype", name("Link")), ("A", js_action())]));
        let (out, _, counts) = sanitize(&inline, &RedactionOptions::default(), |_| None);
        assert!(!dict_in(out).contains_key("A"));
        assert_eq!(counts.javascript, 1);

        let referenced = Object::Dictionary(dict(vec![("A", r(40))]));
        let (out, roots, _) = sanitize(&referenced, &RedactionOptions::default(), |id| {
            (id == 40).then(js_action)
        });
        assert!(!dict_in(out).contains_key("A"));
        assert_eq!(roots, vec![40]);

        let chained = Object::Dictionary(dict(vec![(
            "Next",
            Object::Array(vec![js_action(), r(41)]),
        )]));
        let (out, roots, counts) = sanitize(&chained, &RedactionOptions::default(), |id| {
            (id == 41).then(js_action)
        });
        match dict_in(out).get("Next") {
            Some(Object::Array(a)) => assert!(a.is_empty()),
            other => panic!("Next array expected, got {other:?}"),
        }
        assert_eq!(roots, vec![41]);
        assert_eq!(counts.javascript, 2);
    }

    #[test]
    fn sanitize_object_keeps_a_uri_link_action() {
        let uri = Object::Dictionary(dict(vec![("S", name("URI")), ("URI", Object::String(b"u".to_vec()))]));
        let link = Object::Dictionary(dict(vec![("Subtype", name("Link")), ("A", uri)]));
        let (out, roots, counts) = sanitize(&link, &RedactionOptions::default(), |_| None);
        assert!(out.is_none());
        assert!(roots.is_empty());
        assert_eq!(counts.total(), 0);

        let referenced = Object::Dictionary(dict(vec![("A", r(40))]));
        let (out, _, _) = sanitize(&referenced, &RedactionOptions::default(), |id| {
            (id == 40).then(|| Object::Dictionary(dict(vec![("S", name("GoTo"))])))
        });
        assert!(out.is_none());
    }

    #[test]
    fn sanitize_object_drops_file_attachment_annotations_and_ef() {
        let opts = RedactionOptions::default();
        let attachment = Object::Dictionary(dict(vec![("Subtype", name("FileAttachment")), ("FS", r(51))]));
        let link = Object::Dictionary(dict(vec![("Subtype", name("Link"))]));

        let annots = Object::Array(vec![r(50), link.clone(), attachment.clone()]);
        let (out, roots, counts) = sanitize(&annots, &opts, |id| (id == 50).then(|| attachment.clone()));
        match out {
            Some(Object::Array(a)) => assert_eq!(a, vec![link]),
            other => panic!("a changed array expected, got {other:?}"),
        }
        assert!(roots.contains(&50) && roots.contains(&51));
        assert_eq!(counts.embedded_files, 2);

        let filespec = Object::Dictionary(dict(vec![
            ("Type", name("Filespec")),
            ("EF", Object::Dictionary(dict(vec![("F", r(52))]))),
            ("AF", r(53)),
        ]));
        let (out, roots, counts) = sanitize(&filespec, &opts, |_| None);
        let d = dict_in(out);
        assert!(!d.contains_key("EF") && !d.contains_key("AF"));
        assert!(d.contains_key("Type"));
        assert!(roots.contains(&52) && roots.contains(&53));
        assert_eq!(counts.embedded_files, 2);
    }

    #[test]
    fn sanitize_object_drops_image_metadata() {
        let image = Object::Stream {
            dict: dict(vec![("Subtype", name("Image")), ("Metadata", r(60))]),
            body: crate::object::StreamBody::Inline(vec![1, 2, 3].into()),
        };
        let (out, roots, counts) = sanitize(&image, &RedactionOptions::default(), |_| None);
        match out {
            Some(Object::Stream { dict, body }) => {
                assert!(!dict.contains_key("Metadata"));
                assert!(dict.contains_key("Subtype"));
                assert_eq!(body.len(), 3);
            },
            other => panic!("a changed stream expected, got {other:?}"),
        }
        assert_eq!(roots, vec![60]);
        assert_eq!(counts.metadata_streams, 1);
    }

    #[test]
    fn sanitize_object_changes_nothing_with_every_toggle_off() {
        let opts = RedactionOptions {
            scrub_metadata: false,
            remove_javascript: false,
            remove_embedded_files: false,
            ..RedactionOptions::default()
        };
        let busy = Object::Dictionary(dict(vec![
            ("AA", r(30)),
            ("A", js_action()),
            ("EF", r(31)),
            ("Metadata", r(32)),
            ("Annots", Object::Array(vec![Object::Dictionary(dict(vec![("Subtype", name("FileAttachment"))]))])),
        ]));
        let (out, roots, counts) = sanitize(&busy, &opts, |_| None);
        assert!(out.is_none());
        assert!(roots.is_empty());
        assert_eq!(counts.total(), 0);
    }
}
