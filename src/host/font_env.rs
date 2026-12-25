//! The fonts one executor draws and embeds with: the standard faces, the
//! families the caller named and the fallbacks it supplied.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! A [`FontEnv`] is immutable. The caller's `PdfConfig.fonts` reaches each lane
//! as one `configureFonts` job, and `EngineCaches` holds the env it made for
//! the lane's life; a new env replaces the old, a reset drops it. Nothing reads
//! the machine's fonts: a font the env does not hold is a font the document
//! gets no face for.
//!
//! The env answers three questions:
//! - which face stands in for an unembedded font of this name and style
//!   (`FontDb::resolve`): a family of the caller's, else the standard face of
//!   the name's class (sans, serif or mono), else none;
//! - which fallback covers a glyph the face lacks (`FontEnv::fallback_for`),
//!   by the fallback's own cmap, in the order the caller listed them;
//! - which fallback covers a whole text (`FontEnv::covering`), for a form
//!   value baked into one embedded font.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

/// The faces of one family, by style. A style the caller left out falls back
/// to the nearest one it gave.
#[derive(Clone, Default)]
pub struct FontSet {
    /// The upright face at normal weight.
    pub regular: Option<Arc<[u8]>>,
    /// The upright bold face.
    pub bold: Option<Arc<[u8]>>,
    /// The italic face at normal weight.
    pub italic: Option<Arc<[u8]>>,
    /// The italic bold face.
    pub bold_italic: Option<Arc<[u8]>>,
}

impl FontSet {
    fn faces(&self) -> impl Iterator<Item = (&Arc<[u8]>, bool, bool)> {
        [
            (&self.regular, false, false),
            (&self.bold, true, false),
            (&self.italic, false, true),
            (&self.bold_italic, true, true),
        ]
        .into_iter()
        .filter_map(|(face, bold, italic)| face.as_ref().map(|f| (f, bold, italic)))
    }
}

/// Where the faces of an unembedded standard font (Helvetica, Times, Courier
/// and every name of their class) come from.
#[derive(Clone)]
pub enum StandardFaces {
    /// The twelve Liberation faces compiled into the engine.
    Bundled,
    /// None: only the caller's families and fallbacks draw.
    None,
    /// The caller's own faces for each class.
    Custom {
        /// The sans-serif faces.
        sans: FontSet,
        /// The serif faces.
        serif: FontSet,
        /// The monospaced faces.
        mono: FontSet,
    },
}

/// One executor's fonts.
pub struct FontEnv {
    standard: StandardFaces,
    families: Vec<(String, FontSet)>,
    fallbacks: Vec<Arc<[u8]>>,
    #[cfg(feature = "system-fonts")]
    db: OnceLock<Arc<FontDb>>,
    #[cfg(not(feature = "system-fonts"))]
    _db: OnceLock<()>,
}

impl FontEnv {
    /// The env of an instance that configured no fonts: the bundled standard
    /// faces and nothing else.
    pub fn bundled() -> Self {
        Self::new(StandardFaces::Bundled, Vec::new(), Vec::new())
    }

    /// An env of the standard faces, the named families and the fallbacks.
    pub fn new(
        standard: StandardFaces,
        families: Vec<(String, FontSet)>,
        fallbacks: Vec<Arc<[u8]>>,
    ) -> Self {
        Self {
            standard,
            families,
            fallbacks,
            #[cfg(feature = "system-fonts")]
            db: OnceLock::new(),
            #[cfg(not(feature = "system-fonts"))]
            _db: OnceLock::new(),
        }
    }

    /// The fallbacks, in the order the caller listed them.
    pub fn fallbacks(&self) -> &[Arc<[u8]>] {
        &self.fallbacks
    }

    /// The first fallback whose cmap covers every glyph of `text` that is not
    /// a space or a control character; None when no single fallback does.
    pub fn covering(&self, text: &str) -> Option<Arc<[u8]>> {
        self.fallbacks.iter().find(|face| covers(face, text)).cloned()
    }

    /// The regular face of the standard sans: the bundled Liberation Sans, the
    /// caller's own, or none for an env without standard faces. It is the last
    /// face to draw a character no fallback covers, so Greek, Cyrillic and Latin
    /// Extended text needs no fallback of its own.
    pub(crate) fn standard_sans(&self) -> Option<SansFace> {
        match &self.standard {
            #[cfg(feature = "rendering")]
            StandardFaces::Bundled => {
                let index = crate::host::font_embed::index_of("Helvetica")?;
                crate::host::font_embed::shared(index).map(SansFace::Shared)
            },
            #[cfg(not(feature = "rendering"))]
            StandardFaces::Bundled => None,
            StandardFaces::Custom { sans, .. } => sans.regular.clone().map(SansFace::Own),
            StandardFaces::None => None,
        }
    }

    /// The first fallback whose cmap has a glyph for `c`.
    pub fn fallback_for(&self, c: char) -> Option<Arc<[u8]>> {
        let one = c.to_string();
        self.fallbacks.iter().find(|face| covers(face, &one)).cloned()
    }
}

/// The regular face of the standard sans, as the env holds it.
pub(crate) enum SansFace {
    /// A bundled face, decoded once for the process.
    Shared(Arc<Vec<u8>>),
    /// A face of the caller's.
    Own(Arc<[u8]>),
}

impl SansFace {
    /// The face's bytes.
    pub(crate) fn bytes(&self) -> &[u8] {
        match self {
            Self::Shared(face) => face,
            Self::Own(face) => face,
        }
    }
}

/// Why a file may not carry `face`: the licence flags of its OS/2 table
/// (`fsType`) forbid embedding it, or, when only a subset of it is to be
/// embedded (`subset`), forbid subsetting it. `None` when it may be embedded,
/// and for a face that has no such table, which states no restriction.
pub fn embedding_refusal(face: &[u8], subset: bool) -> Option<&'static str> {
    let parsed = ttf_parser::Face::parse(face, 0).ok()?;
    if matches!(parsed.permissions(), Some(ttf_parser::Permissions::Restricted)) {
        return Some("its licence forbids embedding it in a file");
    }
    if subset && parsed.tables().os2.is_some() && !parsed.is_subsetting_allowed() {
        return Some("its licence forbids embedding a subset of it");
    }
    None
}

/// The family name a face gives itself, or its first name record: what an
/// error says when it names a font the caller supplied.
pub fn family_name(face: &[u8]) -> String {
    let Ok(parsed) = ttf_parser::Face::parse(face, 0) else {
        return String::new();
    };
    parsed
        .names()
        .into_iter()
        .filter(|n| n.name_id == ttf_parser::name_id::FAMILY && n.is_unicode())
        .find_map(|n| n.to_string())
        .unwrap_or_default()
}

/// The PostScript name a face gives itself (name record 6), or, when it has
/// none, its family name without spaces: what a file that embeds the face
/// names it by, behind the tag of its subset.
pub fn postscript_name(face: &[u8]) -> Option<String> {
    let parsed = ttf_parser::Face::parse(face, 0).ok()?;
    let named = parsed
        .names()
        .into_iter()
        .filter(|n| n.name_id == ttf_parser::name_id::POST_SCRIPT_NAME)
        .find_map(|n| n.to_string())
        .filter(|n| !n.is_empty());
    named.or_else(|| {
        let family: String = family_name(face).split_whitespace().collect();
        (!family.is_empty()).then_some(family)
    })
}

/// Whether the face has a glyph for every character of `text` that draws.
pub fn covers(face: &[u8], text: &str) -> bool {
    let Ok(parsed) = ttf_parser::Face::parse(face, 0) else {
        return false;
    };
    text.chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .all(|c| parsed.glyph_index(c).is_some())
}

/// The env of the executor on the calling thread.
pub fn current() -> Arc<FontEnv> {
    crate::host::caches::with(|e| e.font_env())
}

/// Makes `env` the calling thread's executor's fonts.
pub fn install(env: FontEnv) {
    crate::host::caches::with(|e| e.set_font_env(Arc::new(env)));
}

// ── The face database an env draws from ──

#[cfg(feature = "system-fonts")]
pub(crate) use database::FontDb;
#[cfg(feature = "rendering")]
pub(crate) use database::is_of_a_bundled_family;

#[cfg(feature = "system-fonts")]
mod database {
    use super::*;
    use crate::host::font_embed::FaceClass;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// One face of the database.
    #[derive(Clone, Copy)]
    struct Entry {
        id: fontdb::ID,
        bold: bool,
        italic: bool,
    }

    /// An in-memory `fontdb` database of an env's faces, and the tables that
    /// say which face answers a name. Nothing in it came from the machine.
    pub(crate) struct FontDb {
        /// Names this database among all the envs of the process, so a cache
        /// keyed by a face id never mixes the faces of two envs.
        pub serial: u64,
        db: fontdb::Database,
        named: HashMap<String, Vec<Entry>>,
        sans: Vec<Entry>,
        serif: Vec<Entry>,
        mono: Vec<Entry>,
        /// The bundled ZapfDingbats face; none when the env has no standard
        /// faces.
        dingbats: Option<fontdb::ID>,
        fallbacks: Vec<fontdb::ID>,
        /// The catalogue index of each bundled face of the database: its bytes
        /// and parsed form are the process's, so a render takes them from there.
        bundled: HashMap<fontdb::ID, usize>,
    }

    impl std::ops::Deref for FontDb {
        type Target = fontdb::Database;

        fn deref(&self) -> &fontdb::Database {
            &self.db
        }
    }

    /// The name of a family as the caller and the PDF spell it, for comparing:
    /// lower case, with spaces, hyphens and underscores dropped.
    fn key(name: &str) -> String {
        name.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    }

    /// Adds the faces of `bytes` to the database, which shares the caller's copy.
    fn load(db: &mut fontdb::Database, bytes: &Arc<[u8]>) -> Vec<Entry> {
        db.load_font_source(fontdb::Source::Binary(Arc::new(bytes.clone())))
            .into_iter()
            .filter_map(|id| db.face(id))
            .map(|f| Entry {
                id: f.id,
                bold: f.weight.0 >= 600,
                italic: f.style != fontdb::Style::Normal,
            })
            .collect()
    }

    /// Adds the bundled face at `index` of the catalogue to the database, which
    /// reads it when something first draws with it.
    #[cfg(feature = "rendering")]
    fn push_bundled(
        db: &mut fontdb::Database,
        bundled: &mut HashMap<fontdb::ID, usize>,
        index: usize,
    ) -> Entry {
        let info = &crate::host::font_embed::CATALOGUE[index];
        let id = db.push_face_info(fontdb::FaceInfo {
            id: fontdb::ID::dummy(),
            source: fontdb::Source::Binary(Arc::new(LazyFace::new(index))),
            index: 0,
            families: vec![(info.family.to_string(), fontdb::Language::English_UnitedStates)],
            post_script_name: info.file.trim_end_matches(".face").to_string(),
            style: if info.italic { fontdb::Style::Italic } else { fontdb::Style::Normal },
            weight: fontdb::Weight(if info.bold { 700 } else { 400 }),
            stretch: fontdb::Stretch::Normal,
            monospaced: info.class == FaceClass::Mono,
        });
        bundled.insert(id, index);
        Entry { id, bold: info.bold, italic: info.italic }
    }

    fn load_set(db: &mut fontdb::Database, set: &FontSet) -> Vec<Entry> {
        let mut entries = Vec::new();
        for (face, bold, italic) in set.faces() {
            for mut entry in load(db, face) {
                // The slot the caller put the face in says its style, whatever
                // the face's own tables claim.
                entry.bold = bold;
                entry.italic = italic;
                entries.push(entry);
            }
        }
        entries
    }

    /// The face of `entries` that suits `bold` and `italic` best: the exact
    /// style, then the same weight, then the first.
    fn pick(entries: &[Entry], bold: bool, italic: bool) -> Option<fontdb::ID> {
        entries
            .iter()
            .find(|e| e.bold == bold && e.italic == italic)
            .or_else(|| entries.iter().find(|e| e.bold == bold))
            .or_else(|| entries.first())
            .map(|e| e.id)
    }

    impl FontDb {
        fn build(env: &FontEnv) -> Self {
            static SERIAL: AtomicU64 = AtomicU64::new(1);
            let mut db = fontdb::Database::new();
            let (mut sans, mut serif, mut mono) = (Vec::new(), Vec::new(), Vec::new());
            #[cfg_attr(not(feature = "rendering"), allow(unused_mut))]
            let mut bundled = HashMap::new();
            #[cfg_attr(not(feature = "rendering"), allow(unused_mut))]
            let mut dingbats = None;
            match &env.standard {
                StandardFaces::Bundled => {
                    // The faces ship with every build that renders
                    // (`rendering`). The database holds the catalogue's rows, not the faces:
                    // a face is read when something first draws with it.
                    #[cfg(feature = "rendering")]
                    for (index, info) in crate::host::font_embed::CATALOGUE.iter().enumerate() {
                        let entry = push_bundled(&mut db, &mut bundled, index);
                        match info.class {
                            FaceClass::Sans => sans.push(entry),
                            FaceClass::Serif => serif.push(entry),
                            FaceClass::Mono => mono.push(entry),
                            FaceClass::Dingbats => dingbats = Some(entry.id),
                        }
                    }
                },
                StandardFaces::None => {},
                StandardFaces::Custom { sans: s, serif: r, mono: m } => {
                    sans = load_set(&mut db, s);
                    serif = load_set(&mut db, r);
                    mono = load_set(&mut db, m);
                    // The caller's three classes hold no symbols.
                    #[cfg(feature = "rendering")]
                    if let Some(index) = crate::host::font_embed::index_of("ZapfDingbats") {
                        dingbats = Some(push_bundled(&mut db, &mut bundled, index).id);
                    }
                },
            }
            let mut named: HashMap<String, Vec<Entry>> = HashMap::new();
            for (name, set) in &env.families {
                named.entry(key(name)).or_default().extend(load_set(&mut db, set));
            }
            let fallbacks = env
                .fallbacks
                .iter()
                .flat_map(|face| load(&mut db, face))
                .map(|e| e.id)
                .collect();
            Self { serial: SERIAL.fetch_add(1, Ordering::Relaxed), db, named, sans, serif, mono, dingbats, fallbacks, bundled }
        }

        /// The face that draws an unembedded font called `pdf_font_name`:
        /// a family of the caller's by name, else the bundled Dingbats face for
        /// ZapfDingbats, else the standard face of the name's class; None when
        /// the env holds none of them.
        pub(crate) fn resolve(&self, pdf_font_name: &str) -> Option<fontdb::ID> {
            let name = match pdf_font_name.split_once('+') {
                Some((tag, rest)) if tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()) => rest,
                _ => pdf_font_name,
            };
            let (bold, italic) = crate::host::font_embed::style_of(name);
            // The family part: before the style, `Arial-BoldMT` is `arial`.
            let family = key(name.split(['-', ',']).next().unwrap_or(name));
            if let Some(entries) = self.named.get(&family).or_else(|| self.named.get(&key(name))) {
                return pick(entries, bold, italic);
            }
            if let Some(id) = self.dingbats.filter(|_| crate::fonts::font_dict::is_zapf_dingbats(name)) {
                return Some(id);
            }
            let entries = match crate::host::font_embed::class_of(name) {
                FaceClass::Sans | FaceClass::Dingbats => &self.sans,
                FaceClass::Serif => &self.serif,
                FaceClass::Mono => &self.mono,
            };
            pick(entries, bold, italic)
        }

        /// The face that may stand in for `pdf_font_name` in a file that must
        /// carry its fonts (PDF/A): a family of the caller's by name, or the
        /// standard face of a name that has the metrics of a standard font
        /// (Arial, Times New Roman, Courier New and their kin). A font of any
        /// other name has no stand-in: its widths would not hold.
        pub(crate) fn resolve_exact(&self, pdf_font_name: &str) -> Option<fontdb::ID> {
            let name = match pdf_font_name.split_once('+') {
                Some((tag, rest)) if tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()) => rest,
                _ => pdf_font_name,
            };
            let lower = name.to_lowercase();
            let (family, style) = name.split_once(['-', ',']).unwrap_or((name, ""));
            let family = key(family);
            // The family answers for the whole name only when what follows it
            // is a style: `Helvetica-Narrow` is another face with other widths.
            let plain = is_plain_style(style);
            let named = self.named.get(&key(name)).or_else(|| self.named.get(&family).filter(|_| plain));
            if named.is_none() && crate::fonts::font_dict::is_zapf_dingbats(name) {
                return self.dingbats;
            }
            let entries = match named {
                Some(entries) => entries,
                None if !plain => return None,
                None => match family.as_str() {
                    "arial" | "helvetica" | "arialmt" => &self.sans,
                    "timesnewroman" | "times" | "timesnewromanps" | "timesnewromanpsmt" => &self.serif,
                    "couriernew" | "courier" | "couriernewps" | "couriernewpsmt" => &self.mono,
                    _ => return None,
                },
            };
            let bold = lower.contains("bold");
            let italic = lower.contains("italic") || lower.contains("oblique");
            pick(entries, bold, italic)
        }

        /// The PostScript name of face `id`.
        pub(crate) fn face_name(&self, id: fontdb::ID) -> String {
            self.db.face(id).map_or_else(String::new, |face| face.post_script_name.clone())
        }

        /// The catalogue index of face `id` when it is a bundled face.
        pub(crate) fn bundled_index(&self, id: fontdb::ID) -> Option<usize> {
            self.bundled.get(&id).copied()
        }

        /// The first fallback face the database holds that has a glyph for `c`.
        pub(crate) fn fallback_with_glyph(&self, c: char) -> Option<fontdb::ID> {
            self.fallbacks.iter().copied().find(|id| {
                self.db
                    .with_face_data(*id, |data, index| {
                        ttf_parser::Face::parse(data, index)
                            .map(|face| face.glyph_index(c).is_some())
                            .unwrap_or(false)
                    })
                    .unwrap_or(false)
            })
        }
    }

    /// Whether what follows a family name is only a style the stand-ins have:
    /// bold, italic, oblique and the words that name the upright face.
    fn is_plain_style(style: &str) -> bool {
        only_words(style, &[&PLAIN_WORDS])
    }

    /// The words of a style the stand-ins have.
    const PLAIN_WORDS: [&str; 8] = ["bold", "italic", "oblique", "regular", "roman", "psmt", "mt", "ps"];

    /// The words of a weight or a width the stand-ins lack.
    const OTHER_WORDS: [&str; 15] = [
        "narrow", "black", "light", "condensed", "cond", "compressed", "extended", "expanded",
        "medium", "demi", "semi", "extra", "ultra", "thin", "heavy",
    ];

    /// Whether `text`, without its separators, is made of these words alone.
    fn only_words(text: &str, words: &[&[&str]]) -> bool {
        let mut rest: String =
            text.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
        while !rest.is_empty() {
            let Some(word) = words.iter().flat_map(|w| w.iter()).find(|w| rest.starts_with(**w)) else {
                return false;
            };
            rest.drain(..word.len());
        }
        true
    }

    /// Whether `pdf_font_name` is of a family a bundled face stands for
    /// (Arial, Helvetica, Times, Times New Roman, Courier, Courier New), in
    /// any style, weight or width of it. A name with any other word, such as
    /// `HelveticaNeue` or `ArialRoundedMTBold`, is another design.
    pub(crate) fn is_of_a_bundled_family(pdf_font_name: &str) -> bool {
        let name = match pdf_font_name.split_once('+') {
            Some((tag, rest)) if tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()) => rest,
            _ => pdf_font_name,
        };
        let name = key(name);
        // The longest first: `timesnewroman` also begins with `times`.
        ["timesnewroman", "times", "couriernew", "courier", "helvetica", "arial"]
            .into_iter()
            .find_map(|family| name.strip_prefix(family))
            .is_some_and(|rest| only_words(rest, &[&PLAIN_WORDS, &OTHER_WORDS]))
    }

    /// The data of a bundled face for the face database: the face is decoded
    /// the first time something reads it, once for the process, and the
    /// database holds this handle instead. An empty slice means the face could
    /// not be loaded (a web engine whose file is missing); nothing is
    /// remembered of that, so the next read tries again.
    #[cfg(feature = "rendering")]
    struct LazyFace {
        index: usize,
        data: OnceLock<Arc<Vec<u8>>>,
    }

    #[cfg(feature = "rendering")]
    impl LazyFace {
        fn new(index: usize) -> Self {
            Self { index, data: OnceLock::new() }
        }
    }

    #[cfg(feature = "rendering")]
    impl AsRef<[u8]> for LazyFace {
        fn as_ref(&self) -> &[u8] {
            if let Some(face) = self.data.get() {
                return face;
            }
            match crate::host::font_embed::shared(self.index) {
                Some(face) => self.data.get_or_init(|| face),
                None => &[],
            }
        }
    }

    /// The database of an env that holds the bundled faces and nothing else:
    /// the same for every executor of the process, so it is built once.
    fn shared_bundled_db() -> Arc<FontDb> {
        static DB: OnceLock<Arc<FontDb>> = OnceLock::new();
        DB.get_or_init(|| {
            crate::host::heap::process_owned(|| {
                Arc::new(FontDb::build(&FontEnv::new(StandardFaces::Bundled, Vec::new(), Vec::new())))
            })
        })
        .clone()
    }

    impl FontEnv {
        /// The face database of the env, built the first time it is asked for.
        pub(crate) fn db(&self) -> Arc<FontDb> {
            self.db
                .get_or_init(|| {
                    let bundled_only = matches!(self.standard, StandardFaces::Bundled)
                        && self.families.is_empty()
                        && self.fallbacks.is_empty();
                    if bundled_only {
                        shared_bundled_db()
                    } else {
                        Arc::new(FontDb::build(self))
                    }
                })
                .clone()
        }
    }
}
