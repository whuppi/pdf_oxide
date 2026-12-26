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

/// The actions that reach outside the document or run something, and are no
/// script: they start a program, send or load data, open another document or
/// an address, or play media. The others act inside the open document (`GoTo`,
/// `Named`, `Hide`, `ResetForm`, a layer or a 3D view), and so does a `Thread`
/// that names no file.
pub const REACHING_ACTIONS: [&str; 10] = [
    "Launch",
    "SubmitForm",
    "ImportData",
    "GoToR",
    "GoToE",
    "URI",
    "Sound",
    "Movie",
    "Rendition",
    "RichMediaExecute",
];

/// The actions that play a media file, a sound or a clip they hold: they go with
/// the attachments.
const MEDIA_ACTIONS: [&str; 4] = ["Sound", "Movie", "Rendition", "RichMediaExecute"];

/// The entries that hold one action, or a list of them.
const ACTION_KEYS: [&str; 4] = ["A", "PA", "Next", "OpenAction"];

/// How many actions of one chain are read. What a longer one, or one that
/// comes back to itself, still holds goes with it.
const MAX_CHAIN: usize = 256;

/// What one pass over a non-catalog object removes.
struct ObjectScrub<'a> {
    opts: &'a RedactionOptions,
    resolve: &'a dyn Fn(u32) -> Option<Object>,
    roots: &'a mut Vec<u32>,
    counts: &'a mut SanitizeCounts,
}

/// Which switch an action goes with.
#[derive(Clone, Copy)]
enum Stripped {
    Script,
    Media,
    Action,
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

    /// Whether the switches name the action `d`, and as a script.
    fn strips_action(&self, d: &HashMap<String, Object>) -> Option<Stripped> {
        if self.opts.remove_javascript && self.runs_javascript(d) {
            return Some(Stripped::Script);
        }
        if self.opts.remove_embedded_files && MEDIA_ACTIONS.iter().any(|kind| is_name(d, "S", kind)) {
            return Some(Stripped::Media);
        }
        let reaches = REACHING_ACTIONS.iter().any(|kind| is_name(d, "S", kind))
            || (is_name(d, "S", "Thread") && d.contains_key("F"));
        (self.opts.remove_actions && reaches).then_some(Stripped::Action)
    }

    /// What is left of the action or the list of actions `value`, in the order
    /// it ran: an action the switches name is replaced by those that followed
    /// it. `read` counts the actions read.
    fn left_of(&self, value: &Object, read: &mut usize, found: &mut Vec<Stripped>) -> Vec<Object> {
        if let Object::Array(actions) = value {
            return actions.iter().flat_map(|action| self.left_of(action, read, found)).collect();
        }
        let resolved = self.resolved(value);
        if let Some(list @ Object::Array(_)) = &resolved {
            return self.left_of(list, read, found);
        }
        let Some(action) = resolved.as_ref().and_then(dict_of) else {
            return vec![value.clone()];
        };
        let Some(stripped) = self.strips_action(action) else { return vec![value.clone()] };
        found.push(stripped);
        *read += 1;
        match action.get("Next") {
            Some(next) if *read < MAX_CHAIN => self.left_of(next, read, found),
            _ => Vec::new(),
        }
    }

    /// The one action that runs `actions` in their order: the first, with the
    /// others behind what it runs next.
    fn chained(&self, mut actions: Vec<Object>, found: &mut Vec<Stripped>) -> Option<Object> {
        if actions.len() < 2 {
            return actions.pop();
        }
        let rest = actions.split_off(1);
        let first = actions.pop()?;
        let Some(Object::Dictionary(mut head)) = self.resolved(&first) else { return Some(first) };
        let mut next = match head.remove("Next") {
            Some(next) => self.left_of(&next, &mut 0, found),
            None => Vec::new(),
        };
        next.extend(rest);
        head.insert("Next".to_string(), Object::Array(next));
        Some(Object::Dictionary(head))
    }

    /// Takes the actions the switches name out of `d[key]`; whether any went.
    fn actions(&mut self, d: &mut HashMap<String, Object>, key: &str) -> bool {
        let Some(value) = d.get(key) else { return false };
        let mut found = Vec::new();
        let mut left = self.left_of(value, &mut 0, &mut found);
        if found.is_empty() {
            return false;
        }
        collect_ref_ids(value, self.roots);
        let left = match key {
            "Next" if left.len() > 1 => Some(Object::Array(std::mem::take(&mut left))),
            _ => self.chained(left, &mut found),
        };
        for stripped in found {
            match stripped {
                Stripped::Script => self.counts.javascript += 1,
                Stripped::Media => self.counts.embedded_files += 1,
                Stripped::Action => self.counts.actions += 1,
            }
        }
        match left {
            Some(left) => d.insert(key.to_string(), left),
            None => d.remove(key),
        };
        true
    }

    /// Whether `d` is a link that did something and does nothing once the
    /// switches have run. It goes: a viewer still shows it as a link.
    fn is_dead_link(&self, d: &HashMap<String, Object>) -> bool {
        if !is_name(d, "Subtype", "Link") || d.contains_key("Dest") {
            return false;
        }
        let mut stripped = false;
        for key in ["A", "PA"] {
            let Some(action) = d.get(key) else { continue };
            let mut found = Vec::new();
            if !self.left_of(action, &mut 0, &mut found).is_empty() {
                return false;
            }
            stripped |= !found.is_empty();
        }
        match d.get("AA").and_then(|events| self.resolved(events)) {
            Some(Object::Dictionary(_)) if self.opts.remove_javascript => true,
            Some(Object::Dictionary(events)) => {
                let mut found = Vec::new();
                let left = events.values().any(|e| !self.left_of(e, &mut 0, &mut found).is_empty());
                !left && (stripped || !found.is_empty())
            },
            _ => stripped,
        }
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

    fn dict(&mut self, d: &mut HashMap<String, Object>) -> bool {
        let mut changed = false;
        let keys: Vec<String> = d.keys().cloned().collect();
        for key in keys {
            if ACTION_KEYS.contains(&key.as_str()) {
                changed |= self.actions(d, &key);
            }
            let Some(value) = d.get(&key) else { continue };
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
                "EF" | "AF" if self.opts.remove_embedded_files => {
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
            } else if key == "AA" {
                changed |= self.events(d);
            } else if let Some(value) = d.get_mut(&key) {
                changed |= match (key.as_str(), value) {
                    ("Annots", Object::Array(a)) => self.array(a, true),
                    (_, value) => self.nested(value),
                };
            }
        }
        changed
    }

    /// Cleans each action of `d`'s `/AA`, which goes when none is left. One
    /// that is an object is written into `d`.
    fn events(&mut self, d: &mut HashMap<String, Object>) -> bool {
        let Some(Object::Dictionary(mut events)) = d.get("AA").and_then(|aa| self.resolved(aa))
        else {
            return false;
        };
        let mut changed = false;
        for event in events.keys().cloned().collect::<Vec<_>>() {
            changed |= self.actions(&mut events, &event);
            if let Some(action) = events.get_mut(&event) {
                changed |= self.nested(action);
            }
        }
        if changed {
            if let Some(Object::Reference(r)) = d.get("AA") {
                self.roots.push(r.id);
            }
            if events.is_empty() {
                d.remove("AA");
            } else {
                d.insert("AA".to_string(), Object::Dictionary(events));
            }
        }
        changed
    }

    /// Drops the elements that go whole (see [`Self::goes_whole`]). A
    /// referenced element is loaded only when `resolve_refs` says the array
    /// can hold one (`/Annots`, or an indirect array, whose key is not known
    /// here); an inline element is always read.
    fn array(&mut self, a: &mut Vec<Object>, resolve_refs: bool) -> bool {
        let mut changed = false;
        let mut kept = Vec::with_capacity(a.len());
        for mut element in std::mem::take(a) {
            let readable = resolve_refs || !matches!(element, Object::Reference(_));
            let whole = match readable.then(|| self.resolved(&element)).flatten() {
                Some(Object::Dictionary(d)) => self.goes_whole(&d),
                _ => None,
            };
            if let Some(kind) = whole {
                match kind {
                    Whole::Media | Whole::Action(Stripped::Media) => {
                        self.counts.embedded_files += 1;
                    },
                    Whole::Action(Stripped::Script) => self.counts.javascript += 1,
                    Whole::Action(Stripped::Action) => self.counts.actions += 1,
                    // Its actions are counted where they stand.
                    Whole::Link => {},
                }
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

    /// Why the object `d` itself goes, if it does: what still names it, such as
    /// the structure tree, a popup or a reply, must not keep it in the file. A
    /// structure element, whose `/S` is any name, is no action.
    fn goes_whole(&self, d: &HashMap<String, Object>) -> Option<Whole> {
        if self.opts.remove_embedded_files && is_media_annotation(d) {
            return Some(Whole::Media);
        }
        if self.is_dead_link(d) {
            return Some(Whole::Link);
        }
        let element = d.contains_key("P")
            || d.contains_key("K")
            || d.get("Type").and_then(Object::as_name).is_some_and(|kind| kind != "Action");
        if element || !d.contains_key("S") {
            return None;
        }
        self.strips_action(d).map(Whole::Action)
    }
}

/// What an object that goes whole is.
enum Whole {
    Media,
    Link,
    Action(Stripped),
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
///   actions that play media
/// * `remove_actions`        → every action of [`REACHING_ACTIONS`] at the
///   same places, and in `/AA`
/// * `scrub_metadata`        → every `/Metadata` and `/PieceInfo`, and the
///   metadata inside a JPEG or JPEG 2000 file
///
/// An action that goes is replaced by those its `/Next` ran after it, so the
/// chain keeps the others in their order. A link that is left with nothing to
/// do goes. An object that is itself such an action or annotation becomes null.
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
        if scrub.goes_whole(d).is_some() {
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
        let inline = Object::Dictionary(dict(vec![("Subtype", name("Widget")), ("A", js_action())]));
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
        assert!(!dict_in(out).contains_key("Next"));
        assert_eq!(roots, vec![41]);
        assert_eq!(counts.javascript, 2);
    }

    fn action(kind: &str, next: Option<Object>) -> Object {
        let mut d = dict(vec![("S", name(kind))]);
        d.extend(next.map(|next| ("Next".to_string(), next)));
        Object::Dictionary(d)
    }

    /// The kinds of the actions `value` runs, in order.
    fn order(value: &Object, load: &dyn Fn(u32) -> Option<Object>) -> Vec<String> {
        match value {
            Object::Reference(r) => load(r.id).map_or(Vec::new(), |o| order(&o, load)),
            Object::Array(a) => a.iter().flat_map(|a| order(a, load)).collect(),
            Object::Dictionary(d) => {
                let mut kinds = vec![d["S"].as_name().unwrap().to_string()];
                kinds.extend(d.get("Next").into_iter().flat_map(|next| order(next, load)));
                kinds
            },
            _ => Vec::new(),
        }
    }

    /// A chain loses the actions that go and keeps the others in their order,
    /// wherever in the tree of actions they stand. One that comes back to
    /// itself ends.
    #[test]
    fn a_chain_keeps_its_other_actions_in_their_order() {
        let opts = RedactionOptions { remove_actions: true, ..RedactionOptions::default() };
        let list = |actions: Vec<Object>| Some(Object::Array(actions));
        let next = action(
            "URI",
            list(vec![
                action("GoTo", list(vec![action("Launch", None), action("Named", None)])),
                action("JavaScript", Some(action("Hide", Some(action("GoToR", None))))),
                r(41),
            ]),
        );
        let load = |id: u32| match id {
            41 => Some(action("Movie", Some(r(42)))),
            42 => Some(action("ResetForm", None)),
            50 => Some(action("URI", Some(r(51)))),
            51 => Some(action("Launch", Some(r(50)))),
            _ => None,
        };
        let holder = |a: Object| Object::Dictionary(dict(vec![("Title", name("t")), ("A", a)]));
        let (out, _, counts) = sanitize(&holder(next), &opts, load);
        assert_eq!(order(&dict_in(out)["A"], &load), ["GoTo", "Named", "Hide", "ResetForm"]);
        // The movie goes with the media, which these options strip too.
        assert_eq!((counts.javascript, counts.actions, counts.embedded_files), (1, 3, 1));
        let (out, _, _) = sanitize(&holder(r(50)), &opts, load);
        assert!(!dict_in(out).contains_key("A"));
    }

    /// A link with nothing left to do goes; one with a place to go to, or an
    /// action that stays, stays. A structure element named like an action is
    /// none.
    #[test]
    fn a_link_left_with_nothing_goes() {
        let opts = RedactionOptions { remove_actions: true, ..RedactionOptions::default() };
        let link = |entries: Vec<(&str, Object)>| {
            let mut d = dict(vec![("Subtype", name("Link"))]);
            d.extend(dict(entries));
            Object::Dictionary(d)
        };
        let uri = || action("URI", None);
        let (out, _, _) = sanitize(&link(vec![("A", uri())]), &opts, |_| None);
        assert_eq!(out, Some(Object::Null));
        for stays in [
            vec![("A", uri()), ("Dest", name("d"))],
            vec![("A", action("URI", Some(action("GoTo", None))))],
            vec![("A", action("GoTo", None)), ("PA", uri())],
        ] {
            let (out, _, _) = sanitize(&link(stays), &opts, |_| None);
            assert!(dict_in(out).contains_key("Subtype"));
        }
        let element = Object::Dictionary(dict(vec![("S", name("Movie")), ("P", r(1))]));
        assert!(sanitize(&element, &opts, |_| None).0.is_none());
        let empty = link(vec![]);
        assert!(sanitize(&empty, &opts, |_| None).0.is_none());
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
