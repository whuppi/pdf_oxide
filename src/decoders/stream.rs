//! Stream filters as readers.
//!
//! This file is fork-only code (NOT upstream).
//!
//! [`reader`] runs the filters of a stream dictionary, in `/Filter` order,
//! over the stream's data and yields the decoded bytes as they are produced:
//! nothing is held beyond a filter's own window.
//!
//! Only a sound stream is decoded here. How a damaged one is recovered is
//! decided in one place, the crate's whole decoders: at the first fault a
//! filter's input is read whole and handed to its whole decoder, and the
//! reader goes on with that decoder's result from the byte it had reached. So
//! a stream reads the same, and reports the same, whichever way it is read.
//! The input is given as a function that opens it, since that second read
//! starts over.

use super::flate::{decompression_limit, limit_reached};
use super::predictor::{decode_predictor, DecodeParams};
use super::{create_decoder, lzw, normalize_filter_name, StreamDecoder, MAX_FILTER_CHAIN};
use crate::encryption::stream::from_io;
use crate::error::{Error, Result};
use crate::object::{Object, StreamBody};
use flate2::{Decompress, FlushDecompress, Status};
use std::cell::Cell;
use std::collections::HashMap;
use std::io::{self, Read};
use std::rc::Rc;

/// The decoded bytes held back before any is served. A fault inside them is
/// recovered from however its decoder likes; past them, the recovery has to
/// agree with what was served.
const PROBE: u64 = 64 * 1024;
/// The most a damaged stream may take to be recovered: its encoded data, and
/// what that decodes to, are each held whole up to this.
const RECOVERY_LIMIT_BYTES: u64 = 256 * 1024 * 1024;

fn past_recovery_limit(limit: u64) -> Error {
    Error::ResourceLimit(format!(
        "a damaged stream is recovered from no more than {} MB, encoded or decoded",
        limit.div_ceil(1024 * 1024)
    ))
}

/// What a filter asks its input for at a time.
const PULL: usize = 8 * 1024;

/// A fault in a stream's data, which its whole decoder judges. An error of
/// the input itself is never one.
#[derive(Debug)]
struct Fault;

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the stream's data is damaged")
    }
}

impl std::error::Error for Fault {}

fn fault() -> io::Error {
    io::Error::other(Fault)
}

/// One filter of a chain with the parameters paired with it.
struct Stage {
    filter: &'static str,
    predictor: Option<DecodeParams>,
    early_change: bool,
}

struct Chain<'a> {
    stages: Vec<Stage>,
    open: Box<dyn Fn() -> Result<Box<dyn Read + 'a>> + 'a>,
    limit: u64,
    recovery_limit: u64,
}

/// The decoded data of the stream described by `dict`, whose stored data
/// `open` opens from its first byte.
pub(crate) fn reader<'a>(
    dict: &HashMap<String, Object>,
    open: impl Fn() -> Result<Box<dyn Read + 'a>> + 'a,
) -> Result<Box<dyn Read + 'a>> {
    chain(
        &crate::object::filter_chain(dict)?,
        &crate::object::lzw_early_changes(dict),
        open,
    )
}

/// [`super::decode_stream_chain_with_early_change`] as a reader.
pub(crate) fn chain<'a>(
    filters: &[(String, Option<DecodeParams>)],
    early_change: &[bool],
    open: impl Fn() -> Result<Box<dyn Read + 'a>> + 'a,
) -> Result<Box<dyn Read + 'a>> {
    chain_within(filters, early_change, RECOVERY_LIMIT_BYTES, open)
}

/// [`chain`] that recovers a damaged stream of up to `recovery_limit` bytes.
fn chain_within<'a>(
    filters: &[(String, Option<DecodeParams>)],
    early_change: &[bool],
    recovery_limit: u64,
    open: impl Fn() -> Result<Box<dyn Read + 'a>> + 'a,
) -> Result<Box<dyn Read + 'a>> {
    if filters.len() > MAX_FILTER_CHAIN {
        return Err(Error::Decode(format!(
            "filter chain of {} filters is longer than the {MAX_FILTER_CHAIN} a stream may name",
            filters.len()
        )));
    }
    let mut stages = Vec::with_capacity(filters.len());
    for (i, (name, params)) in filters.iter().enumerate() {
        let filter = normalize_filter_name(name)?;
        let predicted = matches!(filter, "FlateDecode" | "LZWDecode");
        let predictor = params
            .as_ref()
            .filter(|p| predicted && p.predictor != 1)
            .cloned();
        if let Some(params) = &predictor {
            // Refuses parameters no data can be read with.
            decode_predictor(&[], params)?;
        }
        stages.push(Stage {
            filter,
            predictor,
            early_change: early_change.get(i).copied().unwrap_or(true),
        });
    }
    let upto = stages.len();
    let chain = Rc::new(Chain {
        stages,
        open: Box::new(open),
        limit: decompression_limit(),
        recovery_limit,
    });
    build(&chain, upto, &Rc::new(Cell::new(0)))
}

/// The decoded data of the stream `object`, in pieces: what
/// [`Object::decode_stream_data`] returns whole.
pub(crate) fn decoded_reader(object: &Object) -> Result<Box<dyn Read + '_>> {
    if let Object::Stream { dict, body } = object {
        if !dict.contains_key("F") && !ends_in_samples(dict)? {
            return reader(dict, move || StreamBody::raw_reader(body));
        }
    }
    Ok(Box::new(io::Cursor::new(object.decode_stream_data()?)))
}

/// Whether the last filter is an image codec whose samples
/// [`Object::decode_stream_data`] decodes, the stream being no image.
fn ends_in_samples(dict: &HashMap<String, Object>) -> Result<bool> {
    let chain = crate::object::filter_chain(dict)?;
    let Some((last, _)) = chain.last() else {
        return Ok(false);
    };
    Ok(is_codec(normalize_filter_name(last)?) && !crate::object::is_image_stream(dict))
}

/// The image codecs, whose data a chain passes on as it is encoded.
fn is_codec(filter: &str) -> bool {
    matches!(filter, "DCTDecode" | "CCITTFaxDecode" | "JBIG2Decode" | "JPXDecode")
}

/// The first `upto` stages over a freshly opened input. `layers` counts what
/// the stages before the last produce, which the chain bounds together.
fn build<'a>(chain: &Rc<Chain<'a>>, upto: usize, layers: &Rc<Cell<u64>>) -> Result<Box<dyn Read + 'a>> {
    let Some(at) = upto.checked_sub(1) else {
        return (chain.open)();
    };
    let stage = &chain.stages[at];
    let up = build(chain, at, layers)?;
    let mut out: Box<dyn Read + 'a> = if is_codec(stage.filter) {
        up
    } else {
        Box::new(Recovering {
            clean: clean(stage, up),
            chain: Rc::clone(chain),
            stage: at,
            decoded: 0,
            held: Vec::new(),
            at: 0,
            state: State::Probe,
        })
    };
    if let Some(params) = &stage.predictor {
        out = Box::new(Pulled::new(Predictor::new(out, params.clone())));
    }
    if upto < chain.stages.len() {
        out = Box::new(Layer {
            up: out,
            produced: Rc::clone(layers),
            limit: chain.limit,
        });
    }
    Ok(out)
}

/// The decoder of a sound stream: a [`Fault`] at the first thing wrong.
fn clean<'a>(stage: &Stage, up: Box<dyn Read + 'a>) -> Box<dyn Read + 'a> {
    match stage.filter {
        "FlateDecode" => Box::new(Pulled::new(Flate::new(up))),
        "LZWDecode" => Box::new(Pulled::new(Lzw::new(up, stage.early_change))),
        "ASCIIHexDecode" => Box::new(Pulled::new(Hex { up, high: None })),
        "ASCII85Decode" => Box::new(Pulled::new(Ascii85 {
            up,
            group: 0,
            count: 0,
        })),
        "RunLengthDecode" => Box::new(Pulled::new(RunLength {
            up,
            state: Run::Length,
        })),
        _ => Box::new(Brotli(brotli::Decompressor::new(up, 4096))),
    }
}

/// A filter's output, with its whole decoder taking over at a fault.
struct Recovering<'a> {
    clean: Box<dyn Read + 'a>,
    chain: Rc<Chain<'a>>,
    stage: usize,
    /// Bytes the clean decoder has produced.
    decoded: u64,
    /// Bytes to serve before anything else is read.
    held: Vec<u8>,
    at: usize,
    state: State,
}

enum State {
    /// Nothing is served yet.
    Probe,
    /// The clean decoder's output goes straight through.
    Clean,
    /// `held` is the last of the output.
    Last,
}

impl<'a> Recovering<'a> {
    fn filter(&self) -> &'static str {
        self.chain.stages[self.stage].filter
    }

    /// Goes on from byte `served` with the whole decoder's result.
    fn recover(&mut self, served: u64) -> Result<()> {
        self.state = State::Last;
        self.held.clear();
        self.at = 0;
        let input = self.input()?;
        let stage = &self.chain.stages[self.stage];
        let limit = self.chain.recovery_limit;
        let decoded = match stage.filter {
            "LZWDecode" => lzw::decode_lzw(&input, stage.early_change),
            "FlateDecode" => super::FlateDecoder::with_limit(limit.saturating_add(1)).decode(&input),
            other => create_decoder(other)?.decode(&input),
        };
        let mut whole = match decoded {
            Err(Error::ResourceLimit(_)) => return Err(past_recovery_limit(limit)),
            Ok(whole) if whole.len() as u64 > limit => return Err(past_recovery_limit(limit)),
            other => other?,
        };
        // The clean decoder keeps what it decoded up to the very fault; the
        // whole one may keep a little less, and then the stream ends here.
        let common = served.min(whole.len() as u64);
        let again = clean(stage, Box::new(&input[..])).take(common);
        if !crate::extent::same_bytes(&whole[..common as usize], again) {
            return Err(Error::Decode(format!(
                "{}: the stream is damaged after {served} bytes that were read, and its \
                 recovery decodes other bytes in their place",
                self.filter()
            )));
        }
        whole.drain(..common as usize);
        self.held = whole;
        Ok(())
    }

    /// The filter's whole input, read again from its start.
    fn input(&self) -> Result<Vec<u8>> {
        let limit = self.chain.recovery_limit;
        let mut input = Vec::new();
        build(&self.chain, self.stage, &Rc::new(Cell::new(0)))?
            .take(limit.saturating_add(1))
            .read_to_end(&mut input)
            .map_err(from_io)?;
        if input.len() as u64 > limit {
            return Err(past_recovery_limit(limit));
        }
        Ok(input)
    }

    /// Counts what the clean decoder produced against the limit.
    fn count(&mut self, n: usize) -> io::Result<()> {
        self.decoded += n as u64;
        if self.decoded >= self.chain.limit {
            self.state = State::Last;
            return Err(io::Error::other(limit_reached(self.filter(), self.chain.limit)));
        }
        Ok(())
    }
}

impl Read for Recovering<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            if out.is_empty() {
                return Ok(0);
            }
            if self.at < self.held.len() {
                let n = (&self.held[self.at..]).read(out)?;
                self.at += n;
                return Ok(n);
            }
            let served = match self.state {
                State::Last => return Ok(0),
                State::Clean => match self.clean.read(out) {
                    Ok(n) => {
                        self.count(n)?;
                        return Ok(n);
                    },
                    Err(e) if is_fault(&e) => self.decoded,
                    Err(e) => return Err(e),
                },
                State::Probe => {
                    let mut held = Vec::new();
                    let read = (&mut self.clean).take(PROBE).read_to_end(&mut held);
                    match read {
                        Ok(n) => {
                            self.state = if (n as u64) < PROBE {
                                State::Last
                            } else {
                                State::Clean
                            };
                            self.held = held;
                            self.count(n)?;
                            continue;
                        },
                        Err(e) if is_fault(&e) => 0,
                        Err(e) => return Err(e),
                    }
                },
            };
            self.recover(served).map_err(io::Error::other)?;
        }
    }
}

fn is_fault(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|inner| inner.is::<Fault>())
}

/// The output of a filter another one reads: all of them together are held to
/// the limit, so a stack of filters cannot multiply a stream's cost.
struct Layer<'a> {
    up: Box<dyn Read + 'a>,
    produced: Rc<Cell<u64>>,
    limit: u64,
}

impl Read for Layer<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.up.read(out)?;
        self.produced.set(self.produced.get() + n as u64);
        if self.produced.get() > self.limit {
            return Err(io::Error::other(Error::ResourceLimit(format!(
                "filter chain produced {} bytes of intermediate layers, over its decompression \
                 budget of {} bytes (PDF_OXIDE_MAX_DECOMPRESS_MB)",
                self.produced.get(),
                self.limit
            ))));
        }
        Ok(n)
    }
}

/// A filter that turns the next piece of its input into output.
trait Refill {
    /// Appends what the next piece decodes to; `Ok(false)` at the end of the
    /// data, which may still have appended its last bytes.
    fn refill(&mut self, out: &mut Vec<u8>) -> io::Result<bool>;
}

/// Serves a [`Refill`] as a reader. What a failing refill appended is served
/// first, the error after it.
struct Pulled<T> {
    filter: T,
    buf: Vec<u8>,
    at: usize,
    ended: bool,
    error: Option<io::Error>,
}

impl<T: Refill> Pulled<T> {
    fn new(filter: T) -> Self {
        Self {
            filter,
            buf: Vec::new(),
            at: 0,
            ended: false,
            error: None,
        }
    }
}

impl<T: Refill> Read for Pulled<T> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            if out.is_empty() {
                return Ok(0);
            }
            if self.at < self.buf.len() {
                let n = (&self.buf[self.at..]).read(out)?;
                self.at += n;
                return Ok(n);
            }
            if let Some(e) = self.error.take() {
                self.ended = true;
                return Err(e);
            }
            if self.ended {
                return Ok(0);
            }
            self.buf.clear();
            self.at = 0;
            match self.filter.refill(&mut self.buf) {
                Ok(more) => self.ended = !more,
                Err(e) => self.error = Some(e),
            }
        }
    }
}

/// One read of `up` into `piece`; 0 at its end.
fn pull(up: &mut dyn Read, piece: &mut [u8]) -> io::Result<usize> {
    loop {
        match up.read(piece) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {},
            other => return other,
        }
    }
}

struct Flate<'a> {
    up: Box<dyn Read + 'a>,
    state: Decompress,
    input: Vec<u8>,
    at: usize,
    end: usize,
    started: bool,
    /// The last step filled its room, so it may have more to give.
    full: bool,
}

impl<'a> Flate<'a> {
    fn new(up: Box<dyn Read + 'a>) -> Self {
        Self {
            up,
            state: Decompress::new(true),
            input: vec![0; PULL],
            at: 0,
            end: 0,
            started: false,
            full: false,
        }
    }
}

impl Refill for Flate<'_> {
    fn refill(&mut self, out: &mut Vec<u8>) -> io::Result<bool> {
        if self.at == self.end && !self.full {
            self.at = 0;
            self.end = pull(&mut *self.up, &mut self.input)?;
            if self.end == 0 {
                // A stream of no bytes is a stream of no data; one that stops
                // before its checksum is cut.
                return if self.started { Err(fault()) } else { Ok(false) };
            }
            self.started = true;
        }
        out.reserve(4 * PULL);
        let before = self.state.total_in();
        let input = &self.input[self.at..self.end];
        let step = self.state.decompress_vec(input, out, FlushDecompress::None);
        self.at += (self.state.total_in() - before) as usize;
        self.full = out.len() == out.capacity();
        match step {
            Ok(Status::StreamEnd) => Ok(false),
            Ok(_) => Ok(true),
            Err(_) => Err(fault()),
        }
    }
}

struct Hex<'a> {
    up: Box<dyn Read + 'a>,
    high: Option<u8>,
}

impl Refill for Hex<'_> {
    fn refill(&mut self, out: &mut Vec<u8>) -> io::Result<bool> {
        let mut piece = [0; PULL];
        let n = pull(&mut *self.up, &mut piece)?;
        let mut ended = n == 0;
        for &c in &piece[..n] {
            if c == b'>' {
                ended = true;
                break;
            }
            if crate::lexer::is_pdf_whitespace(c) {
                continue;
            }
            let digit = super::ascii_hex::hex_digit_to_value(c).ok_or_else(fault)?;
            match self.high.take() {
                None => self.high = Some(digit),
                Some(high) => out.push((high << 4) | digit),
            }
        }
        if ended {
            // The digit missing at the end is a 0.
            out.extend(self.high.take().map(|high| high << 4));
        }
        Ok(!ended)
    }
}

struct Ascii85<'a> {
    up: Box<dyn Read + 'a>,
    group: u32,
    count: usize,
}

impl Ascii85<'_> {
    fn push(&mut self, digit: u8) -> io::Result<()> {
        self.group = self
            .group
            .checked_mul(85)
            .and_then(|v| v.checked_add(u32::from(digit)))
            .ok_or_else(fault)?;
        self.count += 1;
        Ok(())
    }
}

impl Refill for Ascii85<'_> {
    fn refill(&mut self, out: &mut Vec<u8>) -> io::Result<bool> {
        let mut piece = [0; PULL];
        let n = pull(&mut *self.up, &mut piece)?;
        let mut ended = n == 0;
        for &byte in &piece[..n] {
            match byte {
                b'~' => {
                    ended = true;
                    break;
                },
                b'z' if self.count == 0 => out.extend_from_slice(&[0; 4]),
                b'!'..=b'u' => {
                    self.push(byte - b'!')?;
                    if self.count == 5 {
                        out.extend_from_slice(&self.group.to_be_bytes());
                        (self.group, self.count) = (0, 0);
                    }
                },
                _ if crate::lexer::is_pdf_whitespace(byte) => {},
                _ => return Err(fault()),
            }
        }
        if ended && self.count > 0 {
            let kept = self.count - 1;
            if kept == 0 {
                return Err(fault());
            }
            while self.count < 5 {
                self.push(84)?;
            }
            out.extend_from_slice(&self.group.to_be_bytes()[..kept]);
        }
        Ok(!ended)
    }
}

enum Run {
    Length,
    Literal(usize),
    Repeat(usize),
}

struct RunLength<'a> {
    up: Box<dyn Read + 'a>,
    state: Run,
}

impl Refill for RunLength<'_> {
    fn refill(&mut self, out: &mut Vec<u8>) -> io::Result<bool> {
        let mut piece = [0; PULL];
        let n = pull(&mut *self.up, &mut piece)?;
        if n == 0 {
            return match self.state {
                Run::Length => Ok(false),
                _ => Err(fault()),
            };
        }
        let mut rest = &piece[..n];
        while let [first, after @ ..] = rest {
            match self.state {
                Run::Length => {
                    self.state = match *first {
                        128 => return Ok(false),
                        n @ 0..=127 => Run::Literal(usize::from(n) + 1),
                        n => Run::Repeat(257 - usize::from(n)),
                    };
                    rest = after;
                },
                Run::Literal(left) => {
                    let (data, after) = rest.split_at(left.min(rest.len()));
                    out.extend_from_slice(data);
                    rest = after;
                    self.state = match left - data.len() {
                        0 => Run::Length,
                        left => Run::Literal(left),
                    };
                },
                Run::Repeat(count) => {
                    out.resize(out.len() + count, *first);
                    rest = after;
                    self.state = Run::Length;
                },
            }
        }
        Ok(true)
    }
}

const LZW_CLEAR: u16 = 256;
const LZW_END: u16 = 257;
const LZW_FIRST: u16 = 258;
const LZW_CODES: usize = 4096;

/// §7.4.4.2, with the table of [`lzw`]: each string is its prefix's code and
/// its last byte.
struct Lzw<'a> {
    up: Box<dyn Read + 'a>,
    early_change: bool,
    prefix: Vec<u16>,
    suffix: Vec<u8>,
    length: Vec<u16>,
    next_code: u16,
    code_bits: u32,
    previous: Option<u16>,
    /// Bits read and not yet part of a code, the last `bit_count` of them.
    bits: u32,
    bit_count: u32,
}

impl<'a> Lzw<'a> {
    fn new(up: Box<dyn Read + 'a>, early_change: bool) -> Self {
        let mut suffix = vec![0; LZW_CODES];
        let mut length = vec![0; LZW_CODES];
        for byte in 0..=255u8 {
            suffix[usize::from(byte)] = byte;
            length[usize::from(byte)] = 1;
        }
        Self {
            up,
            early_change,
            prefix: vec![0; LZW_CODES],
            suffix,
            length,
            next_code: LZW_FIRST,
            code_bits: 9,
            previous: None,
            bits: 0,
            bit_count: 0,
        }
    }

    /// The next code grows a bit once the table is as long as its codes can
    /// tell apart, one entry earlier with `/EarlyChange` 1.
    fn grow(&mut self) {
        if self.code_bits < 12 && u32::from(self.next_code) == (1 << self.code_bits) - u32::from(self.early_change) {
            self.code_bits += 1;
        }
    }

    /// Writes the string of `code` and returns its first byte.
    fn emit(&self, code: u16, out: &mut Vec<u8>) -> u8 {
        let start = out.len();
        let len = usize::from(self.length[usize::from(code)]);
        out.resize(start + len, 0);
        let mut code = usize::from(code);
        for slot in out[start..].iter_mut().rev() {
            *slot = self.suffix[code];
            code = usize::from(self.prefix[code]);
        }
        out[start]
    }

    /// Decodes one code; `false` at the end code.
    fn code(&mut self, code: u16, out: &mut Vec<u8>) -> io::Result<bool> {
        match code {
            LZW_END => return Ok(false),
            LZW_CLEAR => {
                (self.code_bits, self.next_code, self.previous) = (9, LZW_FIRST, None);
                return Ok(true);
            },
            _ => {},
        }
        let first = match self.previous {
            _ if code < self.next_code => self.emit(code, out),
            // The string being defined: the one before and its first byte.
            Some(previous) if code == self.next_code => {
                let first = self.emit(previous, out);
                out.push(first);
                first
            },
            _ => return Err(fault()),
        };
        if let Some(previous) = self.previous {
            let at = usize::from(self.next_code);
            if at < LZW_CODES {
                self.prefix[at] = previous;
                self.suffix[at] = first;
                self.length[at] = self.length[usize::from(previous)] + 1;
                self.next_code += 1;
            }
        }
        self.previous = Some(code);
        Ok(true)
    }
}

impl Refill for Lzw<'_> {
    fn refill(&mut self, out: &mut Vec<u8>) -> io::Result<bool> {
        let mut piece = [0; PULL / 8];
        let n = pull(&mut *self.up, &mut piece)?;
        for &byte in &piece[..n] {
            self.bits = (self.bits << 8) | u32::from(byte);
            self.bit_count += 8;
            loop {
                self.grow();
                if self.bit_count < self.code_bits {
                    break;
                }
                self.bit_count -= self.code_bits;
                let code = (self.bits >> self.bit_count) & ((1 << self.code_bits) - 1);
                self.bits &= (1 << self.bit_count) - 1;
                let code = u16::try_from(code).map_err(|_| fault())?;
                if !self.code(code, out)? {
                    return Ok(false);
                }
            }
        }
        // A stream may end without its end code.
        Ok(n != 0)
    }
}

struct Brotli<'a>(brotli::Decompressor<Box<dyn Read + 'a>>);

impl Read for Brotli<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.read(out).map_err(|e| match e.kind() {
            // The decoder's own; an error of the input comes through as it is.
            io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof if e.get_ref().is_none_or(|inner| !inner.is::<Error>()) => fault(),
            _ => e,
        })
    }
}

/// [`decode_predictor`] over whole rows at a time.
struct Predictor<'a> {
    up: Box<dyn Read + 'a>,
    params: DecodeParams,
    /// One row as it is stored, its PNG tag included.
    row: usize,
    /// The last decoded PNG row, stored as a row that needs no decoding.
    above: Vec<u8>,
}

impl<'a> Predictor<'a> {
    fn new(up: Box<dyn Read + 'a>, params: DecodeParams) -> Self {
        Self {
            up,
            row: params.bytes_per_row(),
            params,
            above: Vec::new(),
        }
    }
}

impl Refill for Predictor<'_> {
    fn refill(&mut self, out: &mut Vec<u8>) -> io::Result<bool> {
        let rows = (4 * PULL / self.row).max(1) * self.row;
        let mut batch = std::mem::take(&mut self.above);
        let above = batch.len();
        let read = (&mut self.up).take(rows as u64).read_to_end(&mut batch)?;
        if read == 0 {
            return Ok(false);
        }
        *out = decode_predictor(&batch, &self.params).map_err(io::Error::other)?;
        out.drain(..above.saturating_sub(1));
        if self.params.predictor >= 10 {
            let last = out.len().saturating_sub(self.row - 1);
            self.above = [&[0], &out[last..]].concat();
        }
        Ok(read == rows)
    }
}

#[cfg(test)]
#[path = "_tests/stream__tests.rs"]
mod tests;
