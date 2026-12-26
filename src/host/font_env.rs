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
    pub(crate) fn standard_sans(&self) -> Option<FaceBytes> {
        match &self.standard {
            #[cfg(feature = "rendering")]
            StandardFaces::Bundled => {
                let index = crate::host::font_embed::index_of("Helvetica")?;
                crate::host::font_embed::shared(index).map(FaceBytes::Shared)
            },
            #[cfg(not(feature = "rendering"))]
            StandardFaces::Bundled => None,
            StandardFaces::Custom { sans, .. } => sans.regular.clone().map(FaceBytes::Own),
            StandardFaces::None => None,
        }
    }

    /// The first fallback whose cmap has a glyph for `c`.
    pub fn fallback_for(&self, c: char) -> Option<Arc<[u8]>> {
        let one = c.to_string();
        self.fallbacks.iter().find(|face| covers(face, &one)).cloned()
    }
}

/// A face's bytes, held where they already are: never a copy.
#[derive(Clone)]
pub(crate) enum FaceBytes {
    /// A bundled face, decoded once for the process, or a font's embedded
    /// program.
    Shared(Arc<Vec<u8>>),
    /// A face of the caller's, the env's own copy.
    Own(Arc<[u8]>),
}

impl std::ops::Deref for FaceBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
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

/// The family name a face gives itself: what an error says when it names a
/// font the caller supplied.
pub fn family_name(face: &[u8]) -> String {
    let parsed = ttf_parser::Face::parse(face, 0).ok();
    parsed
        .and_then(|face| name_record(&face, ttf_parser::name_id::FAMILY))
        .unwrap_or_default()
}

/// The name record `id` of a face, from a Unicode record (the Windows ones are)
/// before a Macintosh Roman one; None when neither decodes.
fn name_record(face: &ttf_parser::Face<'_>, id: u16) -> Option<String> {
    let records = || face.names().into_iter().filter(move |n| n.name_id == id);
    let unicode = records().filter(|n| n.is_unicode()).find_map(|n| n.to_string()).filter(|n| !n.is_empty());
    unicode.or_else(|| {
        let mac = records().find(|n| n.platform_id == ttf_parser::PlatformId::Macintosh && n.encoding_id == 0)?;
        let decoded: String = mac
            .name
            .iter()
            .filter_map(|&byte| match byte {
                0..=127 => Some(char::from(byte).to_string()),
                _ => crate::fonts::font_dict::standard_encoding_lookup("MacRomanEncoding", byte),
            })
            .collect();
        (!decoded.is_empty()).then_some(decoded)
    })
}

/// The name of the face at `index`, as a PDF name takes it: its PostScript name
/// (record 6), else its full name (4), else its family and subfamily (1 and 2).
/// The face database, the embedder and the subset tag all name a face by this.
/// None for a face that gives none of them.
pub fn postscript_name(face: &[u8], index: u32) -> Option<String> {
    use ttf_parser::name_id::{FAMILY, FULL_NAME, POST_SCRIPT_NAME, SUBFAMILY};
    let parsed = ttf_parser::Face::parse(face, index).ok()?;
    // ISO 32000-1, 9.6.4 and 7.3.5: a font's name holds no space and no
    // delimiter.
    let of = |id| {
        let name: String = name_record(&parsed, id)?
            .chars()
            .filter(|c| !c.is_whitespace() && !c.is_control() && !"[](){}<>/%#".contains(*c))
            .collect();
        (!name.is_empty()).then_some(name)
    };
    of(POST_SCRIPT_NAME).or_else(|| of(FULL_NAME)).or_else(|| {
        let family = of(FAMILY)?;
        Some(match of(SUBFAMILY) {
            Some(style) => format!("{family}-{style}"),
            None => family,
        })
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
    #[cfg(feature = "rendering")]
    use crate::rendering::CachedFace;

    /// One face of the database.
    #[derive(Clone, Copy)]
    struct Entry {
        id: fontdb::ID,
        bold: bool,
        italic: bool,
    }

    /// A face of the caller's: the env's own bytes, and the face parsed from
    /// them, once, when something first draws with it. It lives and dies with
    /// the env, so nothing of a caller's font is left in the process.
    pub(crate) struct OwnFace {
        /// The env's copy of the face, shared, not copied.
        pub(crate) bytes: Arc<[u8]>,
        /// The face's index in a collection.
        pub(crate) index: u32,
        #[cfg(feature = "rendering")]
        parsed: OnceLock<Option<Arc<CachedFace>>>,
    }

    #[cfg(feature = "rendering")]
    impl OwnFace {
        /// The parsed face; None when the bytes do not parse.
        pub(crate) fn parsed(&self) -> Option<Arc<CachedFace>> {
            self.parsed
                .get_or_init(|| CachedFace::new(FaceBytes::Own(self.bytes.clone()), self.index).map(Arc::new))
                .clone()
        }
    }

    /// An in-memory `fontdb` database of an env's faces, and the tables that
    /// say which face answers a name. Nothing in it came from the machine.
    pub(crate) struct FontDb {
        db: fontdb::Database,
        /// The caller's faces, by the id the database gave them.
        own: HashMap<fontdb::ID, OwnFace>,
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
    /// The row of a face is made here, not by the database's own loader, which
    /// drops a face that has no PostScript name.
    fn load(db: &mut fontdb::Database, own: &mut HashMap<fontdb::ID, OwnFace>, bytes: &Arc<[u8]>) -> Vec<Entry> {
        let source = fontdb::Source::Binary(Arc::new(bytes.clone()));
        (0..ttf_parser::fonts_in_collection(bytes).unwrap_or(1))
            .filter_map(|index| {
                let parsed = ttf_parser::Face::parse(bytes, index).ok()?;
                let name = super::postscript_name(bytes, index)?;
                let family = super::name_record(&parsed, ttf_parser::name_id::FAMILY).unwrap_or_else(|| name.clone());
                let (bold, italic) = (parsed.weight().to_number() >= 600, parsed.is_italic() || parsed.is_oblique());
                let id = db.push_face_info(fontdb::FaceInfo {
                    id: fontdb::ID::dummy(),
                    source: source.clone(),
                    index,
                    families: vec![(family, fontdb::Language::English_UnitedStates)],
                    post_script_name: name,
                    style: if italic { fontdb::Style::Italic } else { fontdb::Style::Normal },
                    weight: fontdb::Weight(parsed.weight().to_number()),
                    stretch: fontdb::Stretch::Normal,
                    monospaced: parsed.is_monospaced(),
                });
                let face = OwnFace {
                    bytes: bytes.clone(),
                    index,
                    #[cfg(feature = "rendering")]
                    parsed: OnceLock::new(),
                };
                own.insert(id, face);
                Some(Entry { id, bold, italic })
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

    fn load_set(db: &mut fontdb::Database, own: &mut HashMap<fontdb::ID, OwnFace>, set: &FontSet) -> Vec<Entry> {
        let mut entries = Vec::new();
        for (face, bold, italic) in set.faces() {
            for mut entry in load(db, own, face) {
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
            let mut db = fontdb::Database::new();
            let mut own = HashMap::new();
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
                    sans = load_set(&mut db, &mut own, s);
                    serif = load_set(&mut db, &mut own, r);
                    mono = load_set(&mut db, &mut own, m);
                    // The caller's three classes hold no symbols.
                    #[cfg(feature = "rendering")]
                    if let Some(index) = crate::host::font_embed::index_of("ZapfDingbats") {
                        dingbats = Some(push_bundled(&mut db, &mut bundled, index).id);
                    }
                },
            }
            let mut named: HashMap<String, Vec<Entry>> = HashMap::new();
            for (name, set) in &env.families {
                named.entry(key(name)).or_default().extend(load_set(&mut db, &mut own, set));
            }
            let fallbacks = env
                .fallbacks
                .iter()
                .flat_map(|face| load(&mut db, &mut own, face))
                .map(|e| e.id)
                .collect();
            Self { db, own, named, sans, serif, mono, dingbats, fallbacks, bundled }
        }

        /// The caller's face `id`; None for a bundled one.
        pub(crate) fn own(&self, id: fontdb::ID) -> Option<&OwnFace> {
            self.own.get(&id)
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
        #[cfg(feature = "rendering")]
        pub(crate) fn fallback_with_glyph(&self, c: char) -> Option<fontdb::ID> {
            self.fallbacks
                .iter()
                .copied()
                .find(|id| self.own(*id).and_then(OwnFace::parsed).is_some_and(|face| face.has_glyph(c)))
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
