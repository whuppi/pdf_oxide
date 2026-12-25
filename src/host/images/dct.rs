//! The DCT-domain copy of a JPEG for redaction: the quantised coefficients
//! are read one MCU row at a time and written back as a baseline JPEG, so no
//! pixel is decoded and every block the redaction does not cover keeps its
//! coefficients exactly.
//!
//! Accepted: 8-bit Huffman frames, baseline (SOF0, SOF1) or progressive (SOF2),
//! with one, three or four components. Any other frame is refused by
//! [`Jpeg::read`]. A progressive frame's scans are decoded in lockstep: each
//! scan has its own decoder over the stream, all advanced one MCU row at a
//! time, so a refinement scan sees what the earlier scans left in the same row
//! and memory is one MCU row of coefficients plus the decoders' state.
//!
//! Coefficients are held in zigzag order, the order the entropy coder codes
//! them, so the block buffers need no reordering.

use std::io::{self, BufReader, Read, Write};

use crate::cancel::CancelCheck;
use crate::encryption::stream::from_io;
use crate::error::{Error, Result};
use crate::host::images::{JpegColor, JpegColorFacts};
use std::num::Wrapping;
use crate::object::StreamBody;

/// Annex K.3 Huffman tables, the baseline writer's: index 0 luminance, 1 chrominance.
const DC_BITS: [[u8; 16]; 2] = [
    [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0],
    [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0],
];
const DC_VALUES: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const AC_BITS: [[u8; 16]; 2] = [
    [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7D],
    [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77],
];
const AC_VALUES: [[u8; 162]; 2] = [
    [
        0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
        0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52, 0xD1, 0xF0,
        0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0A, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x25, 0x26, 0x27, 0x28,
        0x29, 0x2A, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
        0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
        0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
        0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7,
        0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5,
        0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE1, 0xE2,
        0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8,
        0xF9, 0xFA,
    ],
    [
        0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
        0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xA1, 0xB1, 0xC1, 0x09, 0x23, 0x33, 0x52, 0xF0,
        0x15, 0x62, 0x72, 0xD1, 0x0A, 0x16, 0x24, 0x34, 0xE1, 0x25, 0xF1, 0x17, 0x18, 0x19, 0x1A, 0x26,
        0x27, 0x28, 0x29, 0x2A, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
        0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
        0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
        0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5,
        0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3,
        0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA,
        0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8,
        0xF9, 0xFA,
    ],
];

const EOI: u8 = 0xD9;

/// The most scans a progressive frame may hold. A decoder is opened for each
/// and reads the stream up to it, so a file of many scans costs their number
/// times its size; an encoder writes about ten.
const MAX_PROGRESSIVE_SCANS: usize = 256;

fn refuse(why: &str) -> Error {
    Error::Unsupported(format!(
        "the JPEG under this redaction cannot be copied in the DCT domain: {why}; refusing to \
         redact rather than decode it whole"
    ))
}

fn corrupt(why: &str) -> Error {
    Error::Decode(format!("the JPEG under this redaction is damaged: {why}"))
}

/// One Huffman table as its code lengths and symbols, with the decode bounds of
/// ITU-T T.81 Annex C.
#[derive(Clone)]
struct Huffman {
    bits: [u8; 16],
    values: Vec<u8>,
    maxcode: [i32; 17],
    valptr: [i32; 17],
    mincode: [i32; 17],
}

impl Huffman {
    fn new(bits: [u8; 16], values: Vec<u8>) -> Result<Self> {
        let mut table = Self {
            bits,
            values,
            maxcode: [-1; 17],
            valptr: [0; 17],
            mincode: [0; 17],
        };
        let (mut code, mut index) = (0i32, 0i32);
        for len in 1..=16 {
            let count = i32::from(bits[len - 1]);
            table.valptr[len] = index;
            table.mincode[len] = code;
            code += count;
            index += count;
            if count > 0 {
                table.maxcode[len] = code - 1;
            }
            if code > 1 << len {
                return Err(corrupt("a Huffman table has more codes than its length allows"));
            }
            code <<= 1;
        }
        if index as usize > table.values.len() {
            return Err(corrupt("a Huffman table names more symbols than it lists"));
        }
        Ok(table)
    }

    /// The `(code, length)` of every symbol the table lists, by symbol; a symbol
    /// it does not list has length 0.
    fn encoder(&self) -> [(u32, u32); 256] {
        let mut out = [(0u32, 0u32); 256];
        let (mut code, mut index) = (0u32, 0usize);
        for len in 1..=16u32 {
            for _ in 0..self.bits[len as usize - 1] {
                out[usize::from(self.values[index])] = (code, len);
                code += 1;
                index += 1;
            }
            code <<= 1;
        }
        out
    }
}

/// One component of the frame. `h` and `v` are its sampling factors; a
/// one-component frame has 1 and 1, since its scans are block-interleaved.
#[derive(Clone, Copy)]
struct Component {
    id: u8,
    h: u32,
    v: u32,
    tq: usize,
}

/// The frame header (SOF) with the derived MCU geometry.
struct Frame {
    width: u32,
    height: u32,
    components: Vec<Component>,
    hmax: u32,
    vmax: u32,
    mcus_x: u32,
    mcus_y: u32,
    /// SOF2: a component is coded by several scans.
    progressive: bool,
}

impl Frame {
    /// The component's blocks across and down its own sample grid, the grid its
    /// samples cover: a non-interleaved scan codes exactly these.
    fn blocks(&self, c: Component) -> (u32, u32) {
        let samples_x = (self.width * c.h).div_ceil(self.hmax);
        let samples_y = (self.height * c.v).div_ceil(self.vmax);
        (samples_x.div_ceil(8), samples_y.div_ceil(8))
    }

    /// The blocks one MCU row holds across a component's plane, MCU padding
    /// included.
    fn stride(&self, c: Component) -> u32 {
        self.mcus_x * c.h
    }

    fn planes(&self) -> Vec<Vec<i16>> {
        self.components
            .iter()
            .map(|c| vec![0i16; (self.stride(*c) * c.v) as usize * 64])
            .collect()
    }
}

/// One component of a scan, with the tables it codes with.
struct ScanComponent {
    index: usize,
    dc: Option<Huffman>,
    ac: Option<Huffman>,
}

/// One scan's header and the place its entropy-coded data starts.
struct Scan {
    comps: Vec<ScanComponent>,
    ss: u32,
    se: u32,
    ah: u32,
    al: u32,
    restart: u32,
    offset: u64,
}

/// The JPEG's metadata, read by a walk over its markers. Scan data is never
/// held: the walk passes over it and records where each scan starts.
pub(crate) struct Jpeg {
    frame: Frame,
    /// The DQT segments before the first scan, copied as they are.
    quant: Vec<Vec<u8>>,
    /// The DC quantiser of each table id, the one a flat block's DC divides by.
    dc_quant: [u32; 4],
    /// The APP14 (Adobe) payload when the frame has one.
    app14: Option<Vec<u8>>,
    /// Whether the stream has an APP0 JFIF marker.
    jfif: bool,
    /// The image dictionary's `/ColorTransform`, when the caller gave it.
    color_transform: Option<i64>,
    scans: Vec<Scan>,
}

/// The sequential walk over the stream's markers.
struct Walk<'a> {
    input: BufReader<Box<dyn Read + 'a>>,
    pos: u64,
    pending: Option<u8>,
}

impl Walk<'_> {
    fn byte(&mut self) -> Result<Option<u8>> {
        let mut one = [0u8; 1];
        loop {
            match self.input.read(&mut one) {
                Ok(0) => return Ok(None),
                Ok(_) => {
                    self.pos += 1;
                    return Ok(Some(one[0]));
                },
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {},
                Err(e) => return Err(from_io(e)),
            }
        }
    }

    fn need(&mut self) -> Result<u8> {
        self.byte()?
            .ok_or_else(|| corrupt("the stream ends inside its headers"))
    }

    fn take(&mut self, n: usize) -> Result<Vec<u8>> {
        let mut out = vec![0u8; n];
        self.input.read_exact(&mut out).map_err(from_io)?;
        self.pos += n as u64;
        Ok(out)
    }

    /// The next marker byte, skipping fill bytes; `None` at the end of the stream.
    fn marker(&mut self) -> Result<Option<u8>> {
        if let Some(m) = self.pending.take() {
            return Ok(Some(m));
        }
        loop {
            match self.byte()? {
                None => return Ok(None),
                Some(0xFF) => break,
                Some(_) => {},
            }
        }
        let mut m = self.byte()?;
        while m == Some(0xFF) {
            m = self.byte()?;
        }
        Ok(m)
    }

    /// A segment's payload: its length field less the two length bytes.
    fn segment(&mut self) -> Result<Vec<u8>> {
        let len = usize::from(u16::from_be_bytes([self.need()?, self.need()?]));
        if len < 2 {
            return Err(corrupt("a segment's length is below its own field"));
        }
        self.take(len - 2)
    }

    /// Passes the entropy-coded data after a scan header, up to the next marker
    /// that is not a stuffed byte or a restart. That marker is kept pending.
    fn skip_entropy(&mut self) -> Result<()> {
        while let Some(b) = self.byte()? {
            if b != 0xFF {
                continue;
            }
            let mut c = self.byte()?;
            while c == Some(0xFF) {
                c = self.byte()?;
            }
            match c {
                None => return Ok(()),
                Some(0) => {},
                Some(m) if (0xD0..=0xD7).contains(&m) => {},
                Some(m) => {
                    self.pending = Some(m);
                    return Ok(());
                },
            }
        }
        Ok(())
    }
}

/// `extend` of ITU-T T.81 F.2.2.1: the signed value of `s` bits read as `v`.
fn extend(v: u32, s: u32) -> i32 {
    if v < 1 << (s - 1) {
        v as i32 - (1 << s) + 1
    } else {
        v as i32
    }
}

impl Jpeg {
    /// Reads the marker segments of the stream, refusing every frame and table
    /// the copy does not carry. Scan data is passed over, never kept.
    pub(crate) fn read(body: &StreamBody) -> Result<Self> {
        Self::read_with(&|| body.raw_reader())
    }

    /// [`Jpeg::read`] over any reader of the stream's JPEG bytes, which `open`
    /// makes afresh each time it is called.
    pub(crate) fn read_with<'a>(open: &dyn Fn() -> Result<Box<dyn Read + 'a>>) -> Result<Self> {
        let mut walk = Walk {
            input: BufReader::new(open()?),
            pos: 0,
            pending: None,
        };
        if [walk.need()?, walk.need()?] != [0xFF, 0xD8] {
            return Err(corrupt("the stream does not start with SOI"));
        }
        let mut frame: Option<Frame> = None;
        let mut dc_tables: [Option<Huffman>; 4] = Default::default();
        let mut ac_tables: [Option<Huffman>; 4] = Default::default();
        let mut quant = Vec::new();
        let mut dc_quant = [0u32; 4];
        let mut app14 = None;
        let mut jfif = false;
        let mut restart = 0u32;
        let mut scans = Vec::new();
        while let Some(m) = walk.marker()? {
            match m {
                EOI => break,
                0x01 | 0xD0..=0xD8 => {},
                0xC0..=0xC2 => {
                    if frame.is_some() {
                        return Err(refuse("the stream has two frame headers"));
                    }
                    frame = Some(parse_frame(&walk.segment()?, m == 0xC2)?);
                },
                0xC3 | 0xC5..=0xC7 | 0xC8 | 0xC9..=0xCB | 0xCC | 0xCD..=0xCF => {
                    return Err(refuse("the frame is lossless, hierarchical or arithmetic-coded"));
                },
                0xC4 => {
                    let payload = walk.segment()?;
                    let mut at = 0usize;
                    while at < payload.len() {
                        let class = payload[at] >> 4;
                        let slot = usize::from(payload[at] & 3);
                        if payload[at] & 0x0C != 0 || class > 1 {
                            return Err(corrupt("a Huffman table names a class or slot out of range"));
                        }
                        let counts: [u8; 16] = payload
                            .get(at + 1..at + 17)
                            .ok_or_else(|| corrupt("a Huffman table is cut short"))?
                            .try_into()
                            .expect("sixteen counts");
                        let n: usize = counts.iter().map(|&c| usize::from(c)).sum();
                        let values = payload
                            .get(at + 17..at + 17 + n)
                            .ok_or_else(|| corrupt("a Huffman table's symbols are cut short"))?
                            .to_vec();
                        let table = Some(Huffman::new(counts, values)?);
                        if class == 0 {
                            dc_tables[slot] = table;
                        } else {
                            ac_tables[slot] = table;
                        }
                        at += 17 + n;
                    }
                },
                0xDB => {
                    if !scans.is_empty() {
                        return Err(refuse("a quantisation table follows the first scan"));
                    }
                    let payload = walk.segment()?;
                    let mut at = 0usize;
                    while at < payload.len() {
                        let (precision, id) = (payload[at] >> 4, usize::from(payload[at] & 15));
                        if precision > 1 || id > 3 {
                            return Err(corrupt("a quantisation table names a precision or slot out of range"));
                        }
                        let value = if precision == 0 {
                            u32::from(*payload.get(at + 1).ok_or_else(|| corrupt("a quantisation table is cut short"))?)
                        } else {
                            let hi = payload.get(at + 1..at + 3).ok_or_else(|| corrupt("a quantisation table is cut short"))?;
                            u32::from(u16::from_be_bytes([hi[0], hi[1]]))
                        };
                        dc_quant[id] = value;
                        at += 1 + 64 * (1 + usize::from(precision));
                    }
                    quant.push(payload);
                },
                0xDD => {
                    let payload = walk.segment()?;
                    restart = u32::from(u16::from_be_bytes([
                        *payload.first().ok_or_else(|| corrupt("a restart interval is cut short"))?,
                        *payload.get(1).ok_or_else(|| corrupt("a restart interval is cut short"))?,
                    ]));
                },
                0xDA => {
                    let frame = frame.as_ref().ok_or_else(|| corrupt("a scan precedes the frame header"))?;
                    let payload = walk.segment()?;
                    let most = if frame.progressive {
                        MAX_PROGRESSIVE_SCANS
                    } else {
                        frame.components.len()
                    };
                    if scans.len() == most {
                        return Err(crate::host::images::limit(format!(
                            "a JPEG holds more than {most} scans"
                        )));
                    }
                    scans.push(parse_scan(&payload, frame, &dc_tables, &ac_tables, restart, walk.pos)?);
                    walk.skip_entropy()?;
                },
                0xE0 => jfif |= walk.segment()?.starts_with(b"JFIF\0"),
                0xEE => {
                    let payload = walk.segment()?;
                    if payload.starts_with(b"Adobe") {
                        app14 = Some(payload);
                    }
                },
                _ => {
                    walk.segment()?;
                },
            }
        }
        let frame = frame.ok_or_else(|| corrupt("the stream has no frame header"))?;
        if scans.is_empty() {
            return Err(corrupt("the stream has no scan"));
        }
        for c in &frame.components {
            if dc_quant[c.tq] == 0 {
                return Err(refuse("a component names no quantisation table before the first scan"));
            }
        }
        Ok(Self {
            frame,
            quant,
            dc_quant,
            app14,
            jfif,
            color_transform: None,
            scans,
        })
    }

    /// Takes the image dictionary's `/ColorTransform`, which speaks where no
    /// marker of the stream says what its components are.
    pub(crate) fn with_color_transform(mut self, color_transform: Option<i64>) -> Self {
        self.color_transform = color_transform;
        self
    }

    fn color(&self) -> JpegColor {
        JpegColorFacts {
            ids: self.frame.components.iter().map(|c| c.id).collect(),
            jfif: self.jfif,
            adobe: self.app14.as_ref().and_then(|p| p.get(11).copied()),
            color_transform: self.color_transform,
        }
        .color()
    }

    /// The frame's `(width, height)`.
    pub(crate) fn size(&self) -> (u32, u32) {
        (self.frame.width, self.frame.height)
    }

    /// The stored sample values of a fill given as straight colour samples: the
    /// YCbCr of an RGB fill, the YCC of a YCCK fill's inverted CMY with K as it
    /// is, and the samples as they are otherwise. The extractor undoes the
    /// decoder's `255 - x` on every CMYK sample, so a CMYK fill is stored as it
    /// is, and so is a YCCK fill's K.
    fn stored(&self, samples: &[u32]) -> Result<Vec<u8>> {
        let nc = self.frame.components.len();
        if samples.len() != nc {
            return Err(Error::Image(format!(
                "a fill has {} samples for a {nc}-component JPEG",
                samples.len()
            )));
        }
        let byte = |v: f64| v.round().clamp(0.0, 255.0) as u8;
        let ycc = |s: &[u32]| {
            let [r, g, b] = [s[0], s[1], s[2]].map(f64::from);
            [
                byte(0.299 * r + 0.587 * g + 0.114 * b),
                byte(128.0 - 0.168_736 * r - 0.331_264 * g + 0.5 * b),
                byte(128.0 + 0.5 * r - 0.418_688 * g - 0.081_312 * b),
            ]
        };
        Ok(match self.color() {
            // The decoder's YCbCr to RGB, read back: the fill's RGB, converted.
            JpegColor::YCbCr => ycc(samples).to_vec(),
            // jpeg-decoder hands back the stored YCC's RGB and 255 - K, and the
            // extractor inverts all four: the RGB it reads is the inverse of the
            // fill's CMY, so the YCC is that inverse's YCC.
            JpegColor::Ycck => {
                let inverse: Vec<u32> = samples[..3].iter().map(|&s| 255 - s.min(255)).collect();
                let [y, cb, cr] = ycc(&inverse);
                vec![y, cb, cr, samples[3].min(255) as u8]
            },
            _ => samples.iter().map(|&s| s.min(255) as u8).collect(),
        })
    }
}

fn parse_frame(payload: &[u8], progressive: bool) -> Result<Frame> {
    if payload.len() < 6 || payload[0] != 8 {
        return Err(refuse("the frame is not 8-bit"));
    }
    let height = u32::from(u16::from_be_bytes([payload[1], payload[2]]));
    let width = u32::from(u16::from_be_bytes([payload[3], payload[4]]));
    let nc = usize::from(payload[5]);
    if width == 0 || height == 0 {
        return Err(corrupt("the frame has no size"));
    }
    if payload.len() != 6 + 3 * nc {
        return Err(corrupt("the frame header's length does not match its components"));
    }
    // Every later step holds the components in arrays of four.
    if !matches!(nc, 1 | 3 | 4) {
        return Err(refuse("the frame has a component count other than one, three or four"));
    }
    let mut components = Vec::with_capacity(nc);
    for i in 0..nc {
        let at = 6 + 3 * i;
        let (h, v) = (u32::from(payload[at + 1] >> 4), u32::from(payload[at + 1] & 15));
        let tq = usize::from(payload[at + 2]);
        if !(1..=4).contains(&h) || !(1..=4).contains(&v) || tq > 3 {
            return Err(corrupt("a component's sampling or quantisation table is out of range"));
        }
        if components.iter().any(|c: &Component| c.id == payload[at]) {
            return Err(corrupt("two components of the frame have one id"));
        }
        components.push(Component { id: payload[at], h, v, tq });
    }
    if nc == 1 {
        components[0].h = 1;
        components[0].v = 1;
    }
    let hmax = components.iter().map(|c| c.h).max().unwrap_or(1);
    let vmax = components.iter().map(|c| c.v).max().unwrap_or(1);
    Ok(Frame {
        width,
        height,
        components,
        hmax,
        vmax,
        mcus_x: width.div_ceil(8 * hmax),
        mcus_y: height.div_ceil(8 * vmax),
        progressive,
    })
}

fn parse_scan(
    payload: &[u8],
    frame: &Frame,
    dc_tables: &[Option<Huffman>; 4],
    ac_tables: &[Option<Huffman>; 4],
    restart: u32,
    offset: u64,
) -> Result<Scan> {
    let ns = usize::from(*payload.first().ok_or_else(|| corrupt("a scan header is empty"))?);
    // ITU-T T.81 B.2.3: one to four components.
    if !(1..=4).contains(&ns) || payload.len() != 4 + 2 * ns {
        return Err(corrupt("a scan header's length does not match its components"));
    }
    let (ss, se) = (u32::from(payload[1 + 2 * ns]), u32::from(payload[2 + 2 * ns]));
    let (ah, al) = (u32::from(payload[3 + 2 * ns] >> 4), u32::from(payload[3 + 2 * ns] & 15));
    if se > 63 || ss > se.max(ss) || (ss == 0 && se > 0 && (se != 63 || ah != 0)) || (ss > 0 && ss > se) {
        return Err(corrupt("a scan's spectral selection is out of range"));
    }
    let mut comps = Vec::with_capacity(ns);
    for i in 0..ns {
        let id = payload[1 + 2 * i];
        let index = frame
            .components
            .iter()
            .position(|c| c.id == id)
            .ok_or_else(|| corrupt("a scan names a component the frame does not have"))?;
        let (td, ta) = (usize::from(payload[2 + 2 * i] >> 4), usize::from(payload[2 + 2 * i] & 15));
        if comps.iter().any(|c: &ScanComponent| c.index == index) {
            return Err(corrupt("a scan names a component twice"));
        }
        if td > 3 || ta > 3 {
            return Err(corrupt("a scan names a Huffman table out of range"));
        }
        let need_dc = ss == 0 && ah == 0;
        let need_ac = se > 0;
        let dc = if need_dc {
            Some(dc_tables[td].clone().ok_or_else(|| corrupt("a scan names a DC table never defined"))?)
        } else {
            None
        };
        let ac = if need_ac {
            Some(ac_tables[ta].clone().ok_or_else(|| corrupt("a scan names an AC table never defined"))?)
        } else {
            None
        };
        comps.push(ScanComponent { index, dc, ac });
    }
    if ns > 1 {
        if ss > 0 {
            return Err(corrupt("an interleaved scan carries AC coefficients"));
        }
        let blocks: u32 = comps.iter().map(|c| frame.components[c.index].h * frame.components[c.index].v).sum();
        if blocks > 10 {
            return Err(corrupt("a scan's minimum coded unit holds more than ten blocks"));
        }
    }
    Ok(Scan {
        comps,
        ss,
        se,
        ah,
        al,
        restart,
        offset,
    })
}

/// The entropy decoder of one scan, advanced by MCU row.
struct ScanDecoder<'a> {
    scan: &'a Scan,
    frame: &'a Frame,
    input: BufReader<Box<dyn Read + 'a>>,
    acc: u32,
    n: u32,
    /// The marker the data ended at, read as zero bits until a restart takes it.
    marker: Option<u8>,
    eobrun: u32,
    preds: [i32; 4],
    decoded: u32,
}

impl ScanDecoder<'_> {
    fn data_byte(&mut self) -> Result<u8> {
        let Some(b) = self.byte()? else {
            self.marker = Some(EOI);
            return Ok(0);
        };
        if b != 0xFF {
            return Ok(b);
        }
        let mut c = self.byte()?;
        while c == Some(0xFF) {
            c = self.byte()?;
        }
        match c {
            Some(0) => Ok(0xFF),
            Some(m) => {
                self.marker = Some(m);
                Ok(0)
            },
            None => {
                self.marker = Some(EOI);
                Ok(0)
            },
        }
    }

    fn byte(&mut self) -> Result<Option<u8>> {
        let mut one = [0u8; 1];
        loop {
            match self.input.read(&mut one) {
                Ok(0) => return Ok(None),
                Ok(_) => return Ok(Some(one[0])),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {},
                Err(e) => return Err(from_io(e)),
            }
        }
    }

    fn bits(&mut self, count: u32) -> Result<u32> {
        if count == 0 {
            return Ok(0);
        }
        while self.n < count {
            let b = if self.marker.is_some() { 0 } else { self.data_byte()? };
            self.acc = (self.acc << 8) | u32::from(b);
            self.n += 8;
        }
        self.n -= count;
        Ok((self.acc >> self.n) & ((1 << count) - 1))
    }

    fn bit(&mut self) -> Result<u32> {
        self.bits(1)
    }

    fn decode(&mut self, table: &Huffman) -> Result<u8> {
        let mut code = 0i32;
        for len in 1..=16usize {
            code = (code << 1) | self.bit()? as i32;
            if code <= table.maxcode[len] {
                let index = table.valptr[len] + code - table.mincode[len];
                return table
                    .values
                    .get(index as usize)
                    .copied()
                    .ok_or_else(|| corrupt("a Huffman code names no symbol"));
            }
        }
        Err(corrupt("a Huffman code is longer than 16 bits"))
    }

    /// The restart marker that ends an interval: the rest of the byte is
    /// dropped, the marker taken, the predictors and the EOB run reset.
    fn restart(&mut self) -> Result<()> {
        self.acc = 0;
        self.n = 0;
        let marker = match self.marker.take() {
            Some(m) => Some(m),
            None => match self.byte()? {
                None => None,
                Some(mut b) => {
                    if b != 0xFF {
                        return Err(corrupt("a restart marker is missing"));
                    }
                    while b == 0xFF {
                        b = match self.byte()? {
                            Some(next) => next,
                            None => EOI,
                        };
                    }
                    Some(b)
                },
            },
        };
        match marker {
            Some(0xD0..=0xD7) => {},
            // The data ended: the marker stays, and the MCUs left are zeroed.
            None | Some(EOI) => self.marker = Some(EOI),
            Some(_) => return Err(corrupt("a restart interval ends at a marker other than RST")),
        }
        self.preds = [0; 4];
        self.eobrun = 0;
        Ok(())
    }

    fn restart_check(&mut self) -> Result<()> {
        if self.scan.restart > 0 && self.decoded > 0 && self.decoded % self.scan.restart == 0 {
            self.restart()?;
        }
        self.decoded += 1;
        Ok(())
    }

    /// Decodes this scan's part of MCU row `row` into `planes`. An MCU past
    /// the marker the data ended at is left zeroed, as libjpeg leaves it
    /// (`jdhuff.c`, `decode_mcu`: "If we've run out of data, just leave the
    /// MCU set to zeroes"), until a restart marker starts the data again.
    fn decode_row(&mut self, row: u32, planes: &mut [Vec<i16>]) -> Result<()> {
        let scan = self.scan;
        let frame = self.frame;
        if let [only] = scan.comps.as_slice() {
            let comp = frame.components[only.index];
            let (bw, bh) = frame.blocks(comp);
            let stride = frame.stride(comp) as usize;
            let first = row * comp.v;
            let last = (first + comp.v).min(bh);
            for by in first..last {
                for bx in 0..bw {
                    self.restart_check()?;
                    if self.marker.is_some() {
                        continue;
                    }
                    let at = ((by - first) as usize * stride + bx as usize) * 64;
                    self.block(only, &mut planes[only.index][at..at + 64])?;
                }
            }
        } else {
            for mx in 0..frame.mcus_x {
                self.restart_check()?;
                if self.marker.is_some() {
                    continue;
                }
                for sc in &scan.comps {
                    let comp = frame.components[sc.index];
                    let stride = frame.stride(comp) as usize;
                    for vv in 0..comp.v as usize {
                        for hh in 0..comp.h as usize {
                            let at = (vv * stride + mx as usize * comp.h as usize + hh) * 64;
                            self.block(sc, &mut planes[sc.index][at..at + 64])?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn block(&mut self, sc: &ScanComponent, blk: &mut [i16]) -> Result<()> {
        let scan = self.scan;
        if scan.ss == 0 {
            if scan.ah == 0 {
                let table = sc.dc.as_ref().ok_or_else(|| corrupt("a DC scan has no table"))?;
                let size = u32::from(self.decode(table)?);
                if size > 15 {
                    return Err(corrupt("a DC difference is longer than 15 bits"));
                }
                // ITU-T T.81 F.2.2.1: a category of 0 is a difference of 0, with no bits.
                let diff = if size == 0 { 0 } else { extend(self.bits(size)?, size) };
                // Only a crafted stream passes `i32`; it wraps, never panics.
                let pred = &mut self.preds[sc.index];
                *pred = pred.wrapping_add(diff);
                blk[0] = (*pred << scan.al) as i16;
            } else if self.bit()? == 1 {
                blk[0] |= (1i32 << scan.al) as i16;
            }
        }
        if scan.se > 0 {
            let table = sc.ac.as_ref().ok_or_else(|| corrupt("an AC scan has no table"))?;
            let (ss, se, al) = (scan.ss.max(1) as usize, scan.se as usize, scan.al);
            if scan.ah == 0 {
                self.ac_first(table, blk, ss, se, al)?;
            } else {
                self.ac_refine(table, blk, ss, se, al)?;
            }
        }
        Ok(())
    }

    fn ac_first(&mut self, table: &Huffman, blk: &mut [i16], ss: usize, se: usize, al: u32) -> Result<()> {
        if self.eobrun > 0 {
            self.eobrun -= 1;
            return Ok(());
        }
        let mut k = ss;
        while k <= se {
            let rs = u32::from(self.decode(table)?);
            let (r, s) = (rs >> 4, rs & 15);
            if s == 0 {
                if r < 15 {
                    self.eobrun = (1 << r) - 1 + self.bits(r)?;
                    break;
                }
                k += 16;
                continue;
            }
            k += r as usize;
            if k > se {
                return Err(corrupt("a run of zeros ends past the scan's last coefficient"));
            }
            blk[k] = (extend(self.bits(s)?, s) << al) as i16;
            k += 1;
        }
        Ok(())
    }

    fn ac_refine(&mut self, table: &Huffman, blk: &mut [i16], ss: usize, se: usize, al: u32) -> Result<()> {
        let p1 = (1i32 << al) as i16;
        let m1 = (-1i32 << al) as i16;
        let mut k = ss;
        if self.eobrun == 0 {
            while k <= se {
                let rs = u32::from(self.decode(table)?);
                let mut r = rs >> 4;
                let s = rs & 15;
                let mut value = 0i16;
                if s != 0 {
                    if s != 1 {
                        return Err(corrupt("a refinement symbol's size is not one"));
                    }
                    value = if self.bit()? == 1 { p1 } else { m1 };
                } else if r != 15 {
                    self.eobrun = (1 << r) + self.bits(r)?;
                    break;
                }
                while k <= se {
                    if blk[k] != 0 {
                        self.refine(&mut blk[k], p1, m1)?;
                    } else {
                        if r == 0 {
                            break;
                        }
                        r -= 1;
                    }
                    k += 1;
                }
                if value != 0 {
                    if k > se {
                        return Err(corrupt("a refinement lands past the scan's last coefficient"));
                    }
                    blk[k] = value;
                }
                k += 1;
            }
        }
        if self.eobrun > 0 {
            while k <= se {
                if blk[k] != 0 {
                    self.refine(&mut blk[k], p1, m1)?;
                }
                k += 1;
            }
            self.eobrun -= 1;
        }
        Ok(())
    }

    fn refine(&mut self, coef: &mut i16, p1: i16, m1: i16) -> Result<()> {
        if self.bit()? == 1 && (*coef & p1) == 0 {
            *coef = coef.wrapping_add(if *coef >= 0 { p1 } else { m1 });
        }
        Ok(())
    }
}

/// The entropy writer of a baseline scan with the Annex K tables.
struct Encoder {
    dc: [[(u32, u32); 256]; 2],
    ac: [[(u32, u32); 256]; 2],
    pred: [i32; 4],
    out: Vec<u8>,
    acc: u32,
    n: u32,
}

impl Encoder {
    fn new() -> Result<Self> {
        let table = |bits: [u8; 16], values: Vec<u8>| Huffman::new(bits, values).map(|h| h.encoder());
        Ok(Self {
            dc: [
                table(DC_BITS[0], DC_VALUES.to_vec())?,
                table(DC_BITS[1], DC_VALUES.to_vec())?,
            ],
            ac: [
                table(AC_BITS[0], AC_VALUES[0].to_vec())?,
                table(AC_BITS[1], AC_VALUES[1].to_vec())?,
            ],
            pred: [0; 4],
            out: Vec::new(),
            acc: 0,
            n: 0,
        })
    }

    fn put(&mut self, value: u32, len: u32) {
        self.acc = (self.acc << len) | (value & ((1 << len) - 1));
        self.n += len;
        while self.n >= 8 {
            self.n -= 8;
            let b = (self.acc >> self.n) as u8;
            self.out.push(b);
            if b == 0xFF {
                self.out.push(0);
            }
        }
        self.acc &= (1 << self.n) - 1;
    }

    /// Codes one block; `slot` is the component's position in the scan and
    /// selects its table: luminance for the first, chrominance for the rest.
    fn block(&mut self, slot: usize, blk: &[i16]) -> Result<()> {
        let table = usize::from(slot > 0);
        let diff = i32::from(blk[0]) - self.pred[slot];
        self.pred[slot] = i32::from(blk[0]);
        let size = 32 - diff.unsigned_abs().leading_zeros();
        if size > 11 {
            return Err(Error::Unsupported(
                "a DC difference needs more than the baseline table's eleven bits".to_string(),
            ));
        }
        let (code, len) = symbol_code(&self.dc[table], size as u8)?;
        self.put(code, len);
        if size > 0 {
            self.put(magnitude(diff, size), size);
        }
        let mut run = 0u32;
        for &v in &blk[1..] {
            if v == 0 {
                run += 1;
                continue;
            }
            while run > 15 {
                let (code, len) = symbol_code(&self.ac[table], 0xF0)?;
                self.put(code, len);
                run -= 16;
            }
            let v = i32::from(v);
            let size = 32 - v.unsigned_abs().leading_zeros();
            if size > 10 {
                return Err(Error::Unsupported(
                    "a coefficient needs more than the baseline AC table's ten bits".to_string(),
                ));
            }
            let (code, len) = symbol_code(&self.ac[table], ((run << 4) | size) as u8)?;
            self.put(code, len);
            self.put(magnitude(v, size), size);
            run = 0;
        }
        if run > 0 {
            let (code, len) = symbol_code(&self.ac[table], 0x00)?;
            self.put(code, len);
        }
        Ok(())
    }

    /// Writes the MCU row `planes` holds, in the scan's order.
    fn row(&mut self, frame: &Frame, planes: &[Vec<i16>]) -> Result<()> {
        if let [only] = frame.components.as_slice() {
            let (bw, _) = frame.blocks(*only);
            for bx in 0..bw as usize {
                self.block(0, &planes[0][bx * 64..bx * 64 + 64])?;
            }
            return Ok(());
        }
        for mx in 0..frame.mcus_x as usize {
            for (slot, comp) in frame.components.iter().enumerate() {
                let stride = frame.stride(*comp) as usize;
                for vv in 0..comp.v as usize {
                    for hh in 0..comp.h as usize {
                        let at = (vv * stride + mx * comp.h as usize + hh) * 64;
                        self.block(slot, &planes[slot][at..at + 64])?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Pads the last byte with one bits and returns what is left to write.
    fn finish(&mut self) -> Vec<u8> {
        if self.n > 0 {
            let pad = 8 - self.n;
            self.put((1 << pad) - 1, pad);
        }
        std::mem::take(&mut self.out)
    }
}

/// The `(code, length)` of a symbol the table lists.
fn symbol_code(table: &[(u32, u32); 256], symbol: u8) -> Result<(u32, u32)> {
    let (code, len) = table[usize::from(symbol)];
    if len == 0 {
        return Err(Error::Unsupported(
            "a coefficient needs a Huffman symbol the baseline tables do not carry".to_string(),
        ));
    }
    Ok((code, len))
}

/// The bits of a coefficient of `size` bits: the value, or for a negative one
/// the value less one (ITU-T T.81 F.1.2.1.1).
fn magnitude(v: i32, size: u32) -> u32 {
    if v >= 0 {
        v as u32
    } else {
        (v + (1 << size) - 1) as u32
    }
}

/// The region to replace, in image pixels, and the fill of each pixel in it.
pub(crate) struct Cover<'a> {
    pub x0: usize,
    pub x1: usize,
    pub y0: usize,
    pub y1: usize,
    /// The decoded colour samples (0..=255) of the fill a block takes. The block's
    /// covered pixels are `x0..x1` by `y0..y1`; the caller picks among the fills
    /// that meet that rect.
    pub fill_at: &'a dyn Fn(usize, usize, usize, usize) -> Option<Vec<u32>>,
}

/// The inclusive block range a component's covered pixels meet.
fn covered_blocks(
    jpeg: &Jpeg,
    comp: Component,
    cover: &Cover,
) -> Option<(u32, u32, u32, u32)> {
    let f = &jpeg.frame;
    let span = |lo: usize, hi: usize, s: u32, smax: u32| -> Option<(u32, u32)> {
        let a = (lo * s as usize) / smax as usize;
        let b = (hi * s as usize).div_ceil(smax as usize);
        (b > a).then(|| (a as u32 / 8, (b as u32 - 1) / 8))
    };
    let (bx0, bx1) = span(cover.x0, cover.x1, comp.h, f.hmax)?;
    let (by0, by1) = span(cover.y0, cover.y1, comp.v, f.vmax)?;
    Some((bx0, bx1, by0, by1))
}

impl Jpeg {
    /// The stream's header as the copy writes it: SOI, the APP14 when there is
    /// one, the source's DQT, a baseline SOF0 with the source's sampling, the
    /// Annex K tables, one scan over every component.
    fn write_header(&self, out: &mut dyn Write) -> Result<()> {
        out.write_all(&[0xFF, 0xD8])?;
        // The markers that decide what the components are go into the copy.
        if self.jfif {
            segment(out, 0xE0, b"JFIF\0\x01\x02\0\0\x01\0\x01\0\0")?;
        }
        if let Some(app) = &self.app14 {
            segment(out, 0xEE, app)?;
        } else if !self.jfif && self.color_transform.is_some() {
            // The copy's dictionary keeps no `/DecodeParms`: what they said
            // goes into an Adobe marker.
            let transform = match self.color() {
                JpegColor::YCbCr => 1,
                JpegColor::Ycck => 2,
                JpegColor::Gray | JpegColor::Rgb | JpegColor::Cmyk => 0,
            };
            segment(out, 0xEE, &[b'A', b'd', b'o', b'b', b'e', 0, 100, 0, 0, 0, 0, transform])?;
        }
        for q in &self.quant {
            segment(out, 0xDB, q)?;
        }
        let f = &self.frame;
        let mut sof = vec![8u8];
        sof.extend_from_slice(&(f.height as u16).to_be_bytes());
        sof.extend_from_slice(&(f.width as u16).to_be_bytes());
        sof.push(f.components.len() as u8);
        for c in &f.components {
            sof.extend_from_slice(&[c.id, ((c.h << 4) | c.v) as u8, c.tq as u8]);
        }
        segment(out, 0xC0, &sof)?;
        let tables = if f.components.len() == 1 { 1 } else { 2 };
        for t in 0..tables {
            let mut dc = vec![t as u8];
            dc.extend_from_slice(&DC_BITS[t]);
            dc.extend_from_slice(&DC_VALUES);
            segment(out, 0xC4, &dc)?;
            let mut ac = vec![0x10 | t as u8];
            ac.extend_from_slice(&AC_BITS[t]);
            ac.extend_from_slice(&AC_VALUES[t]);
            segment(out, 0xC4, &ac)?;
        }
        let mut sos = vec![f.components.len() as u8];
        for (slot, c) in f.components.iter().enumerate() {
            let t = u8::from(slot > 0);
            sos.extend_from_slice(&[c.id, (t << 4) | t]);
        }
        sos.extend_from_slice(&[0, 63, 0]);
        segment(out, 0xDA, &sos)
    }

    /// Replaces the covered blocks of MCU row `row` with flat blocks and returns
    /// nothing else: every other block keeps the coefficients it was read with.
    fn flatten(&self, row: u32, planes: &mut [Vec<i16>], cover: &Cover, covered: &[Option<(u32, u32, u32, u32)>]) -> Result<()> {
        let f = &self.frame;
        for (c, comp) in f.components.iter().enumerate() {
            let Some((bx0, bx1, by0, by1)) = covered[c] else { continue };
            let stride = f.stride(*comp) as usize;
            for vv in 0..comp.v {
                let by = row * comp.v + vv;
                if by < by0 || by > by1 {
                    continue;
                }
                for bx in bx0..=bx1 {
                    // The block's pixels in image space, clipped to the covered rect.
                    let span = |start: u32, size: u32, hmax: u32, rect: (usize, usize)| {
                        let a = (start as usize * 8 * hmax as usize) / size as usize;
                        let b = ((start as usize + 1) * 8 * hmax as usize) / size as usize;
                        (a.max(rect.0), b.min(rect.1))
                    };
                    let (x0, x1) = span(bx, comp.h, f.hmax, (cover.x0, cover.x1));
                    let (y0, y1) = span(by, comp.v, f.vmax, (cover.y0, cover.y1));
                    let samples = (cover.fill_at)(x0, x1, y0, y1).ok_or_else(|| {
                        Error::Image("a covered block meets no fill".to_string())
                    })?;
                    let stored = self.stored(&samples)?;
                    let q0 = self.dc_quant[comp.tq];
                    let value = (8.0 * (f64::from(stored[c]) - 128.0) / f64::from(q0)).round();
                    let at = (vv as usize * stride + bx as usize) * 64;
                    let blk = &mut planes[c][at..at + 64];
                    blk.fill(0);
                    blk[0] = value.clamp(-2048.0, 2047.0) as i16;
                }
            }
        }
        Ok(())
    }

    /// Writes the whole copy: the header, each MCU row read, flattened where it
    /// is covered and coded, then EOI. A `Cover` with no region writes the
    /// stream unchanged, which the dry run uses to prove every row codes.
    pub(crate) fn write(&self, body: &StreamBody, cover: &Cover, cancel: &CancelCheck, out: &mut dyn Write) -> Result<()> {
        self.write_header(out)?;
        let covered: Vec<Option<(u32, u32, u32, u32)>> = self
            .frame
            .components
            .iter()
            .map(|c| covered_blocks(self, *c, cover))
            .collect();
        let mut rows = Rows::open(body, self)?;
        let mut planes = self.frame.planes();
        let mut enc = Encoder::new()?;
        for row in 0..self.frame.mcus_y {
            cancel.check()?;
            rows.next_row(row, &mut planes)?;
            self.flatten(row, &mut planes, cover, &covered)?;
            enc.row(&self.frame, &planes)?;
            out.write_all(&std::mem::take(&mut enc.out))?;
        }
        out.write_all(&enc.finish())?;
        out.write_all(&[0xFF, EOI])?;
        Ok(())
    }

    /// Whether every block of the stream codes in the baseline tables. The dry
    /// run calls it, so a copy that would fail halfway is refused before anything
    /// is recorded.
    pub(crate) fn check_codes(&self, body: &StreamBody, cancel: &CancelCheck) -> Result<()> {
        let none = |_: usize, _: usize, _: usize, _: usize| -> Option<Vec<u32>> { None };
        let cover = Cover {
            x0: 0,
            x1: 0,
            y0: 0,
            y1: 0,
            fill_at: &none,
        };
        self.write(body, &cover, cancel, &mut io::sink())
    }
}

fn segment(out: &mut dyn Write, marker: u8, payload: &[u8]) -> Result<()> {
    let len = u16::try_from(payload.len() + 2)
        .map_err(|_| Error::Image("a JPEG segment is longer than 64 KiB".to_string()))?;
    out.write_all(&[0xFF, marker])?;
    out.write_all(&len.to_be_bytes())?;
    out.write_all(payload)?;
    Ok(())
}

/// The lockstep reader of a whole frame: one decoder per scan, all advanced one
/// MCU row per call.
struct Rows<'a> {
    jpeg: &'a Jpeg,
    decoders: Vec<ScanDecoder<'a>>,
}

impl<'a> Rows<'a> {
    fn open(body: &'a StreamBody, jpeg: &'a Jpeg) -> Result<Self> {
        Self::open_with(&|| body.raw_reader(), jpeg)
    }

    fn open_with(open: &dyn Fn() -> Result<Box<dyn Read + 'a>>, jpeg: &'a Jpeg) -> Result<Self> {
        let mut decoders = Vec::with_capacity(jpeg.scans.len());
        for scan in &jpeg.scans {
            crate::cancel::poll()?;
            let mut raw = open()?;
            io::copy(&mut raw.by_ref().take(scan.offset), &mut io::sink()).map_err(from_io)?;
            decoders.push(ScanDecoder {
                scan,
                frame: &jpeg.frame,
                input: BufReader::new(raw),
                acc: 0,
                n: 0,
                marker: None,
                eobrun: 0,
                preds: [0; 4],
                decoded: 0,
            });
        }
        Ok(Self { jpeg, decoders })
    }

    /// Fills `planes` with MCU row `row` of every component. Rows are asked in
    /// order, once each.
    fn next_row(&mut self, row: u32, planes: &mut [Vec<i16>]) -> Result<()> {
        debug_assert!(row < self.jpeg.frame.mcus_y);
        for plane in planes.iter_mut() {
            plane.fill(0);
        }
        for d in &mut self.decoders {
            d.decode_row(row, planes)?;
        }
        Ok(())
    }
}

// ── the samples of the frame, read from its coefficient rows ──

/// The zigzag order of a block's 64 coefficients: `ZIGZAG[k]` is the natural
/// (row * 8 + column) place of the `k`-th coded coefficient.
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// The samples of a decoded frame: `channels` bytes a pixel, rows `width`
/// pixels wide, no padding.
pub(crate) struct Samples {
    pub(crate) bytes: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// The caller knows the count; the proofs check the decoder against it.
    #[cfg(test)]
    pub(crate) channels: usize,
}

/// The size of the inverse DCT, 1, 2, 4 or 8 samples a block side, for a
/// target of `want` samples each way: the first that reaches one of the target's
/// sides, as `jpeg-decoder` chooses, so a reduced image has the same size
/// either decoder gives it.
fn idct_size(width: u32, height: u32, want: Option<(u32, u32)>) -> usize {
    let Some((want_w, want_h)) = want else { return 8 };
    let scaled = |len: u32, size: u32| (len * size - 1) / 8 + 1;
    [1u32, 2, 4]
        .into_iter()
        .find(|&size| scaled(width, size) >= want_w || scaled(height, size) >= want_h)
        .unwrap_or(8) as usize
}

/// The N-point inverse DCT as a matrix: `m[x * n + u]` is the weight of
/// frequency `u` in sample `x`.
fn idct_matrix(n: usize) -> Vec<f32> {
    let mut m = vec![0f32; n * n];
    for x in 0..n {
        for u in 0..n {
            let alpha = if u == 0 { (1.0 / n as f32).sqrt() } else { (2.0 / n as f32).sqrt() };
            m[x * n + u] = alpha
                * ((2 * x + 1) as f32 * u as f32 * std::f32::consts::PI / (2 * n) as f32).cos();
        }
    }
    m
}

impl Jpeg {
    /// The quantisation tables, in the order the coefficients are coded.
    fn quantisers(&self) -> Result<[[f32; 64]; 4]> {
        let mut tables = [[1f32; 64]; 4];
        for segment in &self.quant {
            let mut at = 0;
            while at < segment.len() {
                let (precision, id) = (segment[at] >> 4, usize::from(segment[at] & 15));
                at += 1;
                let width = if precision == 0 { 1 } else { 2 };
                if id > 3 || at + 64 * width > segment.len() {
                    return Err(corrupt("a quantisation table is cut short"));
                }
                for k in 0..64 {
                    let value = if width == 1 {
                        u32::from(segment[at + k])
                    } else {
                        u32::from(u16::from_be_bytes([segment[at + 2 * k], segment[at + 2 * k + 1]]))
                    };
                    tables[id][k] = value as f32;
                }
                at += 64 * width;
            }
        }
        Ok(tables)
    }

    /// Whether [`Jpeg::samples`] decodes this frame: one or three components.
    /// A CMYK frame is not decoded here.
    pub(crate) fn has_pixels(&self) -> bool {
        matches!(self.frame.components.len(), 1 | 3)
    }

    /// The frame as gray or RGB samples, at the size of the first inverse DCT
    /// that reaches a side of `want` (the full size without a target). One MCU
    /// row of coefficients is held at a time, whatever the number of scans, and
    /// the samples are the only raster. A chroma plane is widened to the pixels
    /// it covers the way `jpeg-decoder` does, and converted to RGB by its
    /// fixed-point formula. What the components are is decided by
    /// [`JpegColorFacts::color`].
    pub(crate) fn samples<'a>(
        &'a self,
        open: &dyn Fn() -> Result<Box<dyn Read + 'a>>,
        want: Option<(u32, u32)>,
    ) -> Result<Samples> {
        let f = &self.frame;
        let quant = self.quantisers()?;
        let n = idct_size(f.width, f.height, want);
        let scale = n as f32 / 8.0;
        let out_w = ((f.width as usize * n - 1) / 8 + 1) as u32;
        let out_h = ((f.height as usize * n - 1) / 8 + 1) as u32;
        let channels = f.components.len();
        let total = (out_w as usize)
            .checked_mul(out_h as usize)
            .and_then(|pixels| pixels.checked_mul(channels))
            .ok_or_else(|| crate::host::images::limit("a JPEG raster size overflows"))?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(total)
            .map_err(|_| crate::host::images::limit(format!("Unable to allocate {total} JPEG bytes")))?;
        bytes.resize(total, 0);

        let matrix = idct_matrix(n);
        let mut natural = [0usize; 64];
        for (k, &place) in ZIGZAG.iter().enumerate() {
            natural[place] = k;
        }
        let mut rows = Rows::open_with(open, self)?;
        let mut planes = f.planes();
        let widths: Vec<usize> = f.components.iter().map(|c| f.stride(*c) as usize * n).collect();
        let lines: Vec<usize> = f.components.iter().map(|c| c.v as usize * n).collect();
        // Three MCU rows of each component's samples, the row being decoded
        // and the two a widened line of the row before it reaches into: a
        // chroma line is blended with the one above or below it, across an MCU
        // row's edge. Row `k` is in slot `k % 3`.
        let mut slots: Vec<[Vec<u8>; 3]> = (0..channels)
            .map(|c| {
                let size = widths[c] * lines[c];
                [vec![0u8; size], vec![0u8; size], vec![0u8; size]]
            })
            .collect();
        let sizes: Vec<(usize, usize)> = f
            .components
            .iter()
            .map(|c| {
                (
                    (out_w as usize * c.h as usize).div_ceil(f.hmax as usize),
                    (out_h as usize * c.v as usize).div_ceil(f.vmax as usize),
                )
            })
            .collect();
        let widen = f
            .components
            .iter()
            .map(|c| Widen::of(c.h as usize, c.v as usize, f.hmax as usize, f.vmax as usize, out_w, out_h))
            .collect::<Result<Vec<_>>>()?;
        // The quantisers in the natural order of a block, whole numbers: the
        // reduced inverse DCTs take them so.
        let integer_quant: Vec<[u16; 64]> = quant
            .iter()
            .map(|table| {
                let mut natural_table = [0u16; 64];
                for (k, &place) in ZIGZAG.iter().enumerate() {
                    natural_table[place] = table[k] as u16;
                }
                natural_table
            })
            .collect();
        let rgb = self.color() == JpegColor::Rgb;
        let mut line = vec![vec![0u8; sizes.iter().map(|s| s.0).max().unwrap_or(0) * f.hmax as usize]; channels];
        let mut tmp = vec![0f32; n * n];
        let mut coef = vec![0f32; n * n];
        let mut emit = |k: usize, slots: &[[Vec<u8>; 3]]| {
            let first = k * f.vmax as usize * n;
            let last = (first + f.vmax as usize * n).min(out_h as usize);
            for y in first..last {
                for c in 0..channels {
                    let plane = |l: usize| &slots[c][l / lines[c] % 3][l % lines[c] * widths[c]..][..widths[c]];
                    widen[c].line(&plane, sizes[c], y, &mut line[c]);
                }
                let out = &mut bytes[y * out_w as usize * channels..][..out_w as usize * channels];
                for x in 0..out_w as usize {
                    if channels == 1 {
                        out[x] = line[0][x];
                    } else if rgb {
                        out[x * 3..x * 3 + 3].copy_from_slice(&[line[0][x], line[1][x], line[2][x]]);
                    } else {
                        let (r, g, b) = ycbcr_to_rgb(line[0][x], line[1][x], line[2][x]);
                        out[x * 3..x * 3 + 3].copy_from_slice(&[r, g, b]);
                    }
                }
            }
        };
        for row in 0..f.mcus_y {
            crate::cancel::poll()?;
            rows.next_row(row, &mut planes)?;
            for (c, comp) in f.components.iter().enumerate() {
                let stride = f.stride(*comp) as usize;
                let width = widths[c];
                let q = &quant[comp.tq];
                for vv in 0..comp.v as usize {
                    for bx in 0..stride {
                        let block = &planes[c][(vv * stride + bx) * 64..][..64];
                        if n < 8 {
                            let mut natural_block = [0i16; 64];
                            for (k, &place) in ZIGZAG.iter().enumerate() {
                                natural_block[place] = block[k];
                            }
                            let out = &mut slots[c][row as usize % 3][vv * n * width + bx * n..];
                            match n {
                                4 => idct_4x4(&natural_block, &integer_quant[comp.tq], width, out),
                                2 => idct_2x2(&natural_block, &integer_quant[comp.tq], width, out),
                                _ => idct_1x1(&natural_block, &integer_quant[comp.tq], out),
                            }
                            continue;
                        }
                        for v in 0..n {
                            for u in 0..n {
                                let k = natural[v * 8 + u];
                                coef[v * n + u] = f32::from(block[k]) * q[k] * scale;
                            }
                        }
                        // Columns, then rows: the separable inverse DCT.
                        for v in 0..n {
                            for x in 0..n {
                                tmp[v * n + x] = (0..n).map(|u| coef[v * n + u] * matrix[x * n + u]).sum();
                            }
                        }
                        for y in 0..n {
                            let line = &mut slots[c][row as usize % 3][(vv * n + y) * width + bx * n..][..n];
                            for (x, sample) in line.iter_mut().enumerate() {
                                let value: f32 = (0..n).map(|v| tmp[v * n + x] * matrix[y * n + v]).sum();
                                *sample = (value + 128.0).round().clamp(0.0, 255.0) as u8;
                            }
                        }
                    }
                }
            }
            // The row before this one has its neighbour below now.
            if row >= 1 {
                emit(row as usize - 1, &slots);
            }
        }
        emit(f.mcus_y as usize - 1, &slots);
        Ok(Samples {
            bytes,
            width: out_w,
            height: out_h,
            #[cfg(test)]
            channels,
        })
    }
}

/// How a component's plane is widened to the pixels of the image, chosen by
/// its sampling against the largest one as `jpeg-decoder` chooses.
#[derive(Clone, Copy)]
enum Widen {
    /// The plane has a sample for every pixel.
    Same,
    /// Half the samples across: each pixel is blended from the two nearest
    /// samples, three parts to one.
    H2,
    /// Half the lines: each line is blended from the two nearest, three parts
    /// to one.
    V2,
    /// Half the samples across and down, both blends.
    H2V2,
    /// Any other whole ratio: each sample is repeated.
    Repeat { h: usize, v: usize },
}

impl Widen {
    fn of(h: usize, v: usize, hmax: usize, vmax: usize, out_w: u32, out_h: u32) -> Result<Self> {
        let h1 = h == hmax || out_w == 1;
        let v1 = v == vmax || out_h == 1;
        let (h2, v2) = (h * 2 == hmax, v * 2 == vmax);
        Ok(if h1 && v1 {
            Self::Same
        } else if h2 && v1 {
            Self::H2
        } else if h1 && v2 {
            Self::V2
        } else if h2 && v2 {
            Self::H2V2
        } else if hmax % h != 0 || vmax % v != 0 {
            return Err(Error::Image("a JPEG whose chroma is not a whole ratio of its luma".to_string()));
        } else {
            Self::Repeat { h: hmax / h, v: vmax / v }
        })
    }

    /// Output line `y` of the plane, whose line `l` is `plane(l)`, `size` its
    /// (samples across, lines down).
    fn line<'s>(self, plane: &dyn Fn(usize) -> &'s [u8], size: (usize, usize), y: usize, out: &mut [u8]) {
        let (w, h) = size;
        match self {
            Self::Same => out[..w].copy_from_slice(&plane(y)[..w]),
            Self::H2 => {
                let input = plane(y);
                if w == 1 {
                    out[0] = input[0];
                    out[1] = input[0];
                    return;
                }
                out[0] = input[0];
                out[1] = ((u32::from(input[0]) * 3 + u32::from(input[1]) + 2) >> 2) as u8;
                for i in 1..w - 1 {
                    let sample = 3 * u32::from(input[i]) + 2;
                    out[i * 2] = ((sample + u32::from(input[i - 1])) >> 2) as u8;
                    out[i * 2 + 1] = ((sample + u32::from(input[i + 1])) >> 2) as u8;
                }
                out[(w - 1) * 2] = ((u32::from(input[w - 1]) * 3 + u32::from(input[w - 2]) + 2) >> 2) as u8;
                out[(w - 1) * 2 + 1] = input[w - 1];
            },
            Self::V2 | Self::H2V2 => {
                let near = y as f32 / 2.0;
                // A whole `near` takes the line above, a half one the line below.
                let far = (near + near.fract() * 3.0 - 0.25).min((h - 1) as f32);
                let (near, far) = (plane(near as usize), plane(far as usize));
                if matches!(self, Self::V2) {
                    for i in 0..w {
                        out[i] = ((3 * u32::from(near[i]) + u32::from(far[i]) + 2) >> 2) as u8;
                    }
                    return;
                }
                if w == 1 {
                    let value = ((3 * u32::from(near[0]) + u32::from(far[0]) + 2) >> 2) as u8;
                    out[0] = value;
                    out[1] = value;
                    return;
                }
                let mut t1 = 3 * u32::from(near[0]) + u32::from(far[0]);
                out[0] = ((t1 + 2) >> 2) as u8;
                for i in 1..w {
                    let t0 = t1;
                    t1 = 3 * u32::from(near[i]) + u32::from(far[i]);
                    out[i * 2 - 1] = ((3 * t0 + t1 + 8) >> 4) as u8;
                    out[i * 2] = ((3 * t1 + t0 + 8) >> 4) as u8;
                }
                out[w * 2 - 1] = ((t1 + 2) >> 2) as u8;
            },
            Self::Repeat { h, v } => {
                let input = plane(y / v);
                for (i, value) in input[..w].iter().enumerate() {
                    out[i * h..(i + 1) * h].fill(*value);
                }
            },
        }
    }
}

const FIXED_POINT_OFFSET: i32 = 20;
const HALF: i32 = (1 << FIXED_POINT_OFFSET) / 2;

/// `jpeg-decoder`'s conversion of one YCbCr pixel to RGB, in fixed point.
fn ycbcr_to_rgb(y: u8, cb: u8, cr: u8) -> (u8, u8, u8) {
    let f2f = |x: f32| (x * ((1 << FIXED_POINT_OFFSET) as f32) + 0.5) as i32;
    let clamp = |v: i32| (v >> FIXED_POINT_OFFSET).clamp(0, 255) as u8;
    let y = i32::from(y) * (1 << FIXED_POINT_OFFSET) + HALF;
    let (cb, cr) = (i32::from(cb) - 128, i32::from(cr) - 128);
    (clamp(y + f2f(1.402) * cr), clamp(y - f2f(0.344_14) * cb - f2f(0.714_14) * cr), clamp(y + f2f(1.772) * cb))
}

// The inverse DCTs at 4, 2 and 1 samples a block side, after `jpeg-decoder`
// 0.3.2 (`idct.rs`, MIT OR Apache-2.0), which reduce a JPEG by the same
// rounding, so a reduced decode is the one that decoder gives. The 4 and 2 are
// Rakesh Dugad and Narendra Ahuja, "A Fast Scheme for Image Size Change in the
// Compressed Domain" (2001). Coefficients and table are in the natural order of
// a block; the output rows are `linestride` apart.

fn clamp_sample(x: Wrapping<i32>) -> u8 {
    x.0.clamp(0, 255) as u8
}

fn fixed(x: f32) -> Wrapping<i32> {
    Wrapping((x * 4096.0 + 0.5) as i32)
}

fn idct_4x4(coefficients: &[i16; 64], quant: &[u16; 64], linestride: usize, output: &mut [u8]) {
    const CONST_BITS: usize = 12;
    const PASS1_BITS: usize = 2;
    const FINAL_BITS: usize = CONST_BITS + PASS1_BITS + 3;
    let at = |i: usize| Wrapping(i32::from(coefficients[i]) * i32::from(quant[i]));
    let mut temp = [Wrapping(0i32); 16];
    for i in 0..4 {
        let (s0, s1, s2, s3) = (at(i), at(i + 8), at(i + 16), at(i + 24));
        let x0 = (s0 + s2) << PASS1_BITS;
        let x2 = (s0 - s2) << PASS1_BITS;
        let p1 = (s1 + s3) * fixed(0.541_196_1);
        let t0 = (p1 + s3 * fixed(-1.847_759_065) + Wrapping(512)) >> (CONST_BITS - PASS1_BITS);
        let t2 = (p1 + s1 * fixed(0.765_366_865) + Wrapping(512)) >> (CONST_BITS - PASS1_BITS);
        temp[i] = x0 + t2;
        temp[i + 12] = x0 - t2;
        temp[i + 4] = x2 + t0;
        temp[i + 8] = x2 - t0;
    }
    for i in 0..4 {
        let (s0, s1, s2, s3) = (temp[i * 4], temp[i * 4 + 1], temp[i * 4 + 2], temp[i * 4 + 3]);
        let x0 = (s0 + s2) << CONST_BITS;
        let x2 = (s0 - s2) << CONST_BITS;
        let p1 = (s1 + s3) * fixed(0.541_196_1);
        let t0 = p1 + s3 * fixed(-1.847_759_065);
        let t2 = p1 + s1 * fixed(0.765_366_865);
        // The constants scale by 1 << 12, the first pass by 1 << 2, and the two
        // passes by sqrt(8) each: 1 << 17 comes off, rounded, and the 128 that
        // moves -128..127 to 0..255 goes in before the shift.
        let x0 = x0 + Wrapping(1 << (FINAL_BITS - 1)) + Wrapping(128 << FINAL_BITS);
        let x2 = x2 + Wrapping(1 << (FINAL_BITS - 1)) + Wrapping(128 << FINAL_BITS);
        let row = &mut output[i * linestride..][..4];
        row[0] = clamp_sample((x0 + t2) >> FINAL_BITS);
        row[3] = clamp_sample((x0 - t2) >> FINAL_BITS);
        row[1] = clamp_sample((x2 + t0) >> FINAL_BITS);
        row[2] = clamp_sample((x2 - t0) >> FINAL_BITS);
    }
}

fn idct_2x2(coefficients: &[i16; 64], quant: &[u16; 64], linestride: usize, output: &mut [u8]) {
    const SCALE_BITS: usize = 3;
    let at = |i: usize| Wrapping(i32::from(coefficients[i]) * i32::from(quant[i]));
    let (s00, s10, s01, s11) = (at(0), at(8), at(1), at(9));
    let (x0, x2) = (s00 + s10, s00 - s10);
    let (x1, x3) = (s01 + s11, s01 - s11);
    let x0 = x0 + Wrapping(1 << (SCALE_BITS - 1)) + Wrapping(128 << SCALE_BITS);
    let x2 = x2 + Wrapping(1 << (SCALE_BITS - 1)) + Wrapping(128 << SCALE_BITS);
    output[0] = clamp_sample((x0 + x1) >> SCALE_BITS);
    output[1] = clamp_sample((x0 - x1) >> SCALE_BITS);
    output[linestride] = clamp_sample((x2 + x3) >> SCALE_BITS);
    output[linestride + 1] = clamp_sample((x2 - x3) >> SCALE_BITS);
}

fn idct_1x1(coefficients: &[i16; 64], quant: &[u16; 64], output: &mut [u8]) {
    let dc = (Wrapping(i32::from(coefficients[0]) * i32::from(quant[0])) + Wrapping(128 * 8)) / Wrapping(8);
    output[0] = clamp_sample(dc);
}
