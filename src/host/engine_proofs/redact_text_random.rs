//! Text drawn the way producers draw it, redacted under random boxes: `q … Q`
//! around the state and the text, lines moved by `Td`, `TD` and `T*`, kerned
//! `TJ`, `'` and `"`, two fonts in a word, a Type 3 font whose matrix is not a
//! thousandth, a CID font, a font an ExtGState sets, rotated and scaled frames
//! and a form drawn under
//! whatever state is left. The reader is the text extractor, over the source
//! and over the saved file: every glyph it still finds stands where it stood,
//! none stands under a box, and none far from every box is gone. The seed is
//! printed with every failure.

use super::redact_path_save::RED;
use super::redact_save::{obj, render, stream, write_pdf, DPI, PAGE};
use super::support::{open_editor_from_bytes, stream_object};
use crate::editor::SaveOptions;
use crate::PdfDocument;

struct Rng(u64);

impl Rng {
    fn of(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn pick(&mut self, count: u64) -> u64 {
        self.next() % count
    }

    /// A multiple of a quarter in `lo..=hi`.
    fn grid(&mut self, lo: i64, hi: i64) -> f32 {
        let steps = (hi - lo) * 4 + 1;
        (lo * 4 + (self.next() % steps as u64) as i64) as f32 / 4.0
    }
}

/// The font a show is written for: it decides how its codes are spelled.
#[derive(Clone, Copy, PartialEq)]
enum Face {
    Simple,
    Type3,
    Cid,
}

/// Writes one page of content, tracking only the font each `q` saved.
struct Producer {
    rng: Rng,
    out: String,
    face: Face,
    /// The page is rendered, so it leaves out what the renderer reads by a rule
    /// of its own: the advance of a Type 3 font, a `TJ` offset under a
    /// horizontal scaling, and the font of an ExtGState.
    rendered: bool,
}

impl Producer {
    fn string(&mut self) -> String {
        let length = 1 + self.rng.pick(7);
        let mut text = String::new();
        for at in 0..length {
            let letter = self.rng.pick(26) as u8;
            match self.face {
                Face::Simple if at > 0 && self.rng.pick(5) == 0 => text.push(' '),
                Face::Simple => text.push((b'A' + letter) as char),
                Face::Type3 => text.push(if letter % 2 == 0 { 'a' } else { 'b' }),
                Face::Cid => text += &format!("{:04X}", 0x41 + u32::from(letter)),
            }
        }
        match self.face {
            Face::Cid => format!("<{text}>"),
            _ => format!("({text})"),
        }
    }

    fn font(&mut self) {
        let (name, face) = match self.rng.pick(if self.rendered { 3 } else { 6 }) {
            0 => ("F1", Face::Simple),
            1 => ("F2", Face::Simple),
            2 => ("F4", Face::Cid),
            3 => ("F3", Face::Type3),
            4 => ("GS1", Face::Simple),
            _ => ("GS2", Face::Cid),
        };
        self.face = face;
        if name.starts_with("GS") {
            self.out += &format!("/{name} gs\n");
            return;
        }
        let size = self.rng.grid(6, 12);
        self.out += &format!("/{name} {size} Tf\n");
    }

    /// Any of the text state but the rise, which the extractor's origins leave
    /// out.
    fn state(&mut self) {
        match self.rng.pick(5) {
            0 => self.out += &format!("{} Tc\n", self.rng.grid(0, 3)),
            1 => self.out += &format!("{} Tw\n", self.rng.grid(0, 8)),
            2 if !self.rendered => self.out += &format!("{} Tz\n", self.rng.grid(60, 150)),
            3 => self.out += &format!("{} TL\n", self.rng.grid(8, 20)),
            _ => self.font(),
        }
    }

    fn place(&mut self) {
        let (x, y) = (self.rng.grid(5, 180), self.rng.grid(30, 280));
        self.out += &match self.rng.pick(4) {
            0 => format!("0 1 -1 0 {} {} Tm\n", x + 40.0, y * 0.5),
            1 => format!("0.866025 0.5 -0.5 0.866025 {x} {} Tm\n", y * 0.7),
            2 => format!("{x} {y} Td\n"),
            _ => format!("1 0 0 1 {x} {y} Tm\n"),
        };
    }

    fn text_object(&mut self) {
        self.out += "BT\n";
        if self.rng.pick(2) == 0 {
            self.font();
        }
        self.place();
        for _ in 0..2 + self.rng.pick(7) {
            let string = self.string();
            match self.rng.pick(11) {
                0..=2 => self.out += &format!("{string} Tj\n"),
                3 | 4 => {
                    let (second, third) = (self.string(), self.string());
                    let (one, two) = (self.rng.grid(-600, 100), self.rng.grid(-600, 100));
                    self.out += &format!("[{string} {one} {second} {two} {third}] TJ\n");
                },
                5 => self.out += &format!("{string} '\n"),
                6 => {
                    let (word, letter) = (self.rng.grid(0, 6), self.rng.grid(0, 2));
                    self.out += &format!("{word} {letter} {string} \"\n");
                },
                7 => self.out += "T*\n",
                8 => {
                    let (x, y) = (self.rng.grid(-20, 20), self.rng.grid(-16, -8));
                    let op = if self.rng.pick(2) == 0 { "Td" } else { "TD" };
                    self.out += &format!("{x} {y} {op}\n");
                },
                _ => self.state(),
            }
        }
        self.out += "ET\n";
    }

    fn page(mut self) -> String {
        self.out += "/F1 10 Tf 12 TL\n";
        for _ in 0..5 {
            let outer = self.face;
            let saved = self.rng.pick(3) != 0;
            if saved {
                self.out += "q\n";
                match self.rng.pick(4) {
                    0 => self.out += "0.8 0 0 0.9 10 12 cm\n",
                    1 => self.out += "0 1 -1 0 290 5 cm\n",
                    _ => {},
                }
            }
            for _ in 0..self.rng.pick(3) {
                self.state();
            }
            if self.rng.pick(5) == 0 {
                let (x, y) = (self.rng.grid(0, 150), self.rng.grid(0, 200));
                self.out += &format!("q 1 0 0 1 {x} {y} cm /Fm0 Do Q\n");
            }
            self.text_object();
            if saved {
                self.out += "Q\n";
                self.face = outer;
            }
        }
        self.out
    }
}

/// The content of the page `seed` draws, `rendered` as [`Producer`] has it.
fn draw(seed: u64, rendered: bool) -> String {
    let producer =
        Producer { rng: Rng::of(seed), out: String::new(), face: Face::Simple, rendered };
    producer.page()
}

fn fixture(content: &str) -> Vec<u8> {
    let square = b"60 0 0 0 60 100 d1 0 0 50 80 re f\n";
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << \
             /Font << /F1 5 0 R /F2 6 0 R /F3 7 0 R /F4 10 0 R >> \
             /ExtGState << /GS1 << /Font [6 0 R 11] >> /GS2 << /Font [10 0 R 7] >> >> /XObject << /Fm0 12 0 R >> >> >>",
        ),
        stream(4, content.as_bytes()),
        obj(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        obj(6, "<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman >>"),
        obj(
            7,
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 60 100] /FontMatrix [0.01 0 0 0.01 0 0] \
             /FirstChar 97 /LastChar 98 /Widths [60 45] \
             /Encoding << /Type /Encoding /Differences [97 /a /b] >> \
             /CharProcs << /a 8 0 R /b 9 0 R >> /Resources << >> >>",
        ),
        stream(8, square),
        stream(9, square),
        obj(
            10,
            "<< /Type /Font /Subtype /Type0 /BaseFont /Custom /Encoding /Identity-H \
             /DescendantFonts [11 0 R] >>",
        ),
        obj(
            11,
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Custom \
             /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
             /DW 700 /W [65 [500 550 600]] >>",
        ),
        (
            12,
            stream_object(
                12,
                "/Type /XObject /Subtype /Form /BBox [-20 -20 300 300] \
                 /Resources << /Font << /F1 5 0 R >> >>",
                b"BT /F1 9 Tf 4 6 Td (FORM ONE) Tj T* [(FO)-200(RM TWO)] TJ ET\n",
            ),
        ),
    ])
}

/// A glyph as the extractor finds it: its character and its origin.
type Placed = (char, f32, f32);

/// The glyphs of the page but its spaces: the extractor makes some up, for the
/// gaps of a `TJ`.
fn glyphs(bytes: &[u8]) -> Vec<Placed> {
    let doc = PdfDocument::from_bytes(bytes.to_vec()).unwrap();
    let chars = doc.extract_chars(0).unwrap();
    chars
        .iter()
        .filter(|c| c.char != ' ')
        .map(|c| (c.char, c.origin_x, c.origin_y))
        .collect()
}

fn redact(source: &[u8], rect: [f32; 4], garbage_collect: bool) -> (Vec<u8>, usize) {
    let mut editor = open_editor_from_bytes(source, "redact_text_random");
    editor.add_redaction(0, rect, Some(RED)).unwrap();
    let report = editor.apply_redactions_destructive(Default::default()).unwrap();
    let options = SaveOptions { garbage_collect, ..SaveOptions::full_rewrite() };
    (editor.save_to_bytes_with_options(options).unwrap(), report.glyphs_removed)
}

/// How far from its origin a glyph of the pages above can reach: 12 pt at
/// most, stretched 1.5 times, and some room.
const REACH: f32 = 25.0;

fn near(x: f32, y: f32, rect: [f32; 4], grow: f32) -> bool {
    x >= rect[0] - grow && x <= rect[2] + grow && y >= rect[1] - grow && y <= rect[3] + grow
}

/// Every seed's page read back as the module says. Returns how many glyphs
/// the boxes took in all.
fn check(seeds: std::ops::Range<u64>) -> usize {
    let mut taken = 0;
    for seed in seeds {
        let content = draw(seed, false);
        let source = fixture(&content);
        let before = glyphs(&source);
        // A box over a glyph of the page, so that a seed seldom misses.
        let mut rng = Rng::of(seed ^ 0x5EED);
        let (_, x, y) = before[rng.pick(before.len() as u64) as usize];
        let (w, h) = (rng.grid(8, 70), rng.grid(6, 30));
        let rect = [x - 2.0, y - 1.0, x + w, y + h];
        let (out, removed) = redact(&source, rect, seed % 2 == 0);
        taken += removed;
        let after = glyphs(&out);
        let context = || format!("seed {seed}, box {rect:?}\n{content}");
        let mut left = before.clone();
        for (c, x, y) in &after {
            let found = left.iter().position(|(other, ox, oy)| {
                other == c && (ox - x).abs() < 0.05 && (oy - y).abs() < 0.05
            });
            let Some(found) = found else {
                panic!("{c:?} at ({x}, {y}) stands where the source has none: {}", context());
            };
            left.swap_remove(found);
            assert!(!near(*x, *y, rect, 0.0), "{c:?} at ({x}, {y}) is under the box: {}", context());
        }
        for (c, x, y) in &left {
            assert!(near(*x, *y, rect, REACH), "{c:?} at ({x}, {y}) is gone: {}", context());
        }
    }
    taken
}

/// Many pages with the suite, since no page is rendered.
#[test]
fn random_text_keeps_its_place_and_loses_what_a_box_covers() {
    assert!(check(0..150) > 300, "the boxes met too little text to prove anything");
}

/// Many more seeds, for the nightly run.
#[test]
#[ignore = "nightly: thousands of pages"]
fn nightly_random_text_keeps_its_place_and_loses_what_a_box_covers() {
    check(150..5000);
}

/// A box that touches no text leaves every pixel of the page outside it, and a
/// box that takes some leaves every pixel out of its glyphs' reach.
#[test]
fn random_text_renders_as_the_source_away_from_the_box() {
    let scale = DPI as f32 / 72.0;
    let (mut untouched, mut touched) = (0, 0);
    for seed in 0..14 {
        let content = draw(seed, true);
        let source = fixture(&content);
        let placed = glyphs(&source);
        let mut rng = Rng::of(seed ^ 0xB0C5);
        let clear = (0..400).find_map(|_| {
            let (x, y) = (rng.grid(2, 280), rng.grid(2, 280));
            let rect = [x, y, x + 12.0, y + 8.0];
            placed.iter().all(|(_, gx, gy)| !near(*gx, *gy, rect, REACH)).then_some(rect)
        });
        let (_, x, y) = placed[rng.pick(placed.len() as u64) as usize];
        let over = [x - 1.0, y - 1.0, x + 20.0, y + 9.0];
        let before = render(&source);
        for (rect, margin) in clear.map(|rect| (rect, 1.5)).into_iter().chain([(over, REACH)]) {
            let (out, removed) = redact(&source, rect, true);
            if margin == REACH {
                assert!(removed > 0, "seed {seed}");
                touched += 1;
            } else {
                assert_eq!(removed, 0, "seed {seed}");
                untouched += 1;
            }
            let after = render(&out);
            for (px, py, pixel) in after.enumerate_pixels() {
                let (x, y) = (px as f32 / scale, PAGE - py as f32 / scale);
                if near(x, y, rect, margin) {
                    continue;
                }
                // The survivors of a rewritten show stand at positions the pass
                // added up, not the renderer, so an edge pixel may differ.
                let source = before.get_pixel(px, py);
                let levels = if removed == 0 { 0 } else { 32 };
                assert!(
                    pixel.0.iter().zip(source.0).all(|(a, b)| a.abs_diff(b) <= levels),
                    "seed {seed}, box {rect:?}: ({x}, {y}) is {pixel:?}, not {source:?}\n{content}"
                );
            }
        }
    }
    assert!(untouched >= 5 && touched == 14, "{untouched} boxes clear of text, {touched} over it");
}
