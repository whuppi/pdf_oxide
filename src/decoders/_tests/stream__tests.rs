//! A stream reads the same in pieces as whole: its bytes, what is reported
//! about it, and whether it is refused.
//!
//! This file is fork-only code (NOT upstream).

use super::*;
use crate::extractors::warnings::drain_global_warnings;
use std::io::Write;

type Filters = Vec<(String, Option<DecodeParams>)>;

/// Hands out at most this many bytes a read.
struct Pieces<'a>(&'a [u8], usize);

impl Read for Pieces<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(self.1);
        self.0.read(&mut buf[..n])
    }
}

fn filters(names: &[&str]) -> Filters {
    names.iter().map(|n| (n.to_string(), None)).collect()
}

fn predicted(name: &str, predictor: i64, columns: usize, colors: usize, bits: usize) -> Filters {
    let params = DecodeParams {
        predictor,
        columns,
        colors,
        bits_per_component: bits,
    };
    vec![(name.to_string(), Some(params))]
}

/// Bytes that compress a little, with content operators among them.
fn sample(len: usize) -> Vec<u8> {
    let mut state = 0x2545_F491u32;
    let mut out = Vec::with_capacity(len + 40);
    while out.len() < len {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        out.extend_from_slice(format!("BT {} Td ({}) Tj ET\n", state >> 24, state >> 7).as_bytes());
        out.push((state >> 16) as u8);
    }
    out.truncate(len);
    out
}

fn encode(filter: &str, data: &[u8]) -> Vec<u8> {
    match filter {
        "FlateDecode" => {
            let mut out = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            out.write_all(data).expect("compress");
            out.finish().expect("compress")
        },
        "LZWDecode" => weezl::encode::Encoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8)
            .encode(data)
            .expect("compress"),
        "ASCIIHexDecode" => {
            let digits: String = data.iter().map(|b| format!("{b:02x}")).collect();
            format!("{digits} >trailing").into_bytes()
        },
        "ASCII85Decode" => {
            let mut out = Vec::new();
            for group in data.chunks(4) {
                let mut four = [0; 4];
                four[..group.len()].copy_from_slice(group);
                let mut value = u32::from_be_bytes(four);
                let mut five = [0; 5];
                for digit in five.iter_mut().rev() {
                    *digit = (value % 85) as u8 + b'!';
                    value /= 85;
                }
                out.extend_from_slice(&five[..group.len() + 1]);
            }
            out.extend_from_slice(b"~>trailing");
            out
        },
        "RunLengthDecode" => {
            let mut out = Vec::new();
            for (i, chunk) in data.chunks(100).enumerate() {
                out.push(chunk.len() as u8 - 1);
                out.extend_from_slice(chunk);
                if i % 3 == 0 {
                    out.extend_from_slice(&[200, b'x']);
                }
            }
            out.push(128);
            out
        },
        "BrotliDecode" => {
            let mut out = Vec::new();
            brotli::CompressorWriter::new(&mut out, 4096, 5, 22)
                .write_all(data)
                .expect("compress");
            out
        },
        other => panic!("no encoder for {other}"),
    }
}

const FILTERS: [&str; 6] = [
    "FlateDecode",
    "LZWDecode",
    "ASCIIHexDecode",
    "ASCII85Decode",
    "RunLengthDecode",
    "BrotliDecode",
];

/// Both ways of reading `input`: bytes or refusal, and the reports.
type Outcome = (std::result::Result<Vec<u8>, String>, Vec<String>);

fn whole(input: &[u8], filters: &Filters, early: &[bool]) -> Outcome {
    drain_global_warnings();
    let got = super::super::decode_stream_chain_with_early_change(input, filters, early);
    (got.map_err(|e| e.to_string()), reports())
}

fn in_pieces(input: &[u8], filters: &Filters, early: &[bool], piece: usize) -> Outcome {
    drain_global_warnings();
    let mut out = Vec::new();
    let got = chain(filters, early, || Ok(Box::new(Pieces(input, piece))))
        .and_then(|mut r| r.read_to_end(&mut out).map_err(from_io));
    (got.map(|_| out).map_err(|e| e.to_string()), reports())
}

fn reports() -> Vec<String> {
    drain_global_warnings().into_iter().map(|w| w.message).collect()
}

/// The two agree in everything, at every piece size.
fn assert_same(what: &str, input: &[u8], filters: &Filters, early: &[bool]) {
    let want = whole(input, filters, early);
    for piece in [1, 7, 4096, usize::MAX] {
        if piece < 64 && input.len() > 50_000 {
            continue;
        }
        let got = in_pieces(input, filters, early, piece);
        assert!(got == want, "{what}, pieces of {piece}: {} against {}", brief(&got), brief(&want));
    }
}

fn brief(outcome: &Outcome) -> String {
    let result = match &outcome.0 {
        Ok(bytes) => format!("{} bytes", bytes.len()),
        Err(e) => format!("error {e}"),
    };
    format!("{result}, reports {:?}", outcome.1)
}

#[test]
fn every_filter_reads_a_sound_stream_as_its_whole_decoder_does() {
    for filter in FILTERS {
        for len in [0, 1, 5, 1000, 65_535, 65_536, 65_537, 300_000] {
            let data = sample(len);
            let input = encode(filter, &data);
            let chain = filters(&[filter]);
            assert_same(&format!("{filter} of {len}"), &input, &chain, &[]);
            let (got, reported) = in_pieces(&input, &chain, &[], 4096);
            assert!(reported.is_empty(), "{filter} of {len}: {reported:?}");
            if len > 0 {
                let got = got.expect(filter);
                // The run-length sample has runs of its own.
                assert!(filter == "RunLengthDecode" || got == data, "{filter} of {len}");
            }
        }
    }
}

/// A sound stream of any size is read in pieces: opened once, and never read
/// further ahead of what it has served than the reader's window. Sending it
/// through a whole decoder, here or by way of a recovery, reads it to its end
/// before the first byte comes out.
#[test]
fn a_large_sound_stream_is_never_held() {
    /// The encoded bytes behind `PROBE` decoded ones, for the encodings that
    /// write two bytes a byte, and what a decoder asks for ahead.
    const WINDOW: usize = 4 * PROBE as usize;
    let data = sample(4_000_000);
    let armoured = encode("ASCII85Decode", &encode("FlateDecode", &data));
    let mut rows = data.clone();
    rows.chunks_mut(1001).for_each(|row| row[0] = 2);
    let mut cases: Vec<(String, Filters, Vec<u8>)> = FILTERS
        .iter()
        .map(|filter| (filter.to_string(), filters(&[filter]), encode(filter, &data)))
        .collect();
    cases.push(("a chain".to_string(), filters(&["ASCII85Decode", "FlateDecode"]), armoured));
    cases.push((
        "predicted rows".to_string(),
        predicted("FlateDecode", 15, 1000, 1, 8),
        encode("FlateDecode", &rows),
    ));
    for (what, chain_of, input) in cases {
        let (opened, taken) = (Cell::new(0), Cell::new(0));
        struct Counted<'a>(&'a [u8], &'a Cell<usize>);
        impl Read for Counted<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let n = self.0.read(buf)?;
                self.1.set(self.1.get() + n);
                Ok(n)
            }
        }
        assert!(input.len() > 4 * WINDOW, "{what}: {} encoded bytes prove nothing", input.len());
        let mut reader = chain(&chain_of, &[], || {
            opened.set(opened.get() + 1);
            Ok(Box::new(Counted(&input, &taken)))
        })
        .expect("a reader");
        let mut piece = [0; 4096];
        let mut served = 0;
        // Each filter's encoding is even enough for the share read to follow
        // the share served.
        let total = whole(&input, &chain_of, &[]).0.expect("sound").len();
        loop {
            let n = reader.read(&mut piece).expect("sound");
            if n == 0 {
                break;
            }
            served += n;
            let due = (input.len() as f64 * served as f64 / total as f64) as usize;
            assert!(taken.get() < due + WINDOW, "{what}: {} read for {served} served", taken.get());
        }
        drop(reader);
        assert_eq!((served, opened.get()), (total, 1), "{what}");
    }
}

/// A recovery that would hold more than its limit fails the job, with an error
/// that names the limit: not damage, and not a shorter stream.
#[test]
fn a_recovery_past_its_limit_is_a_limit() {
    for filter in FILTERS {
        let sound = encode(filter, &sample(300_000));
        let cut = match filter {
            // Cut between two runs, a stream is whole: this one ends inside one.
            "RunLengthDecode" => [&sound[..sound.len() - 1], &[200]].concat(),
            _ => sound[..sound.len() / 2].to_vec(),
        };
        let cut = &cut[..];
        let read = |input: &[u8], limit: u64| {
            let mut out = Vec::new();
            chain_within(&filters(&[filter]), &[], limit, || Ok(Box::new(Pieces(input, 4096))))
                .and_then(|mut r| r.read_to_end(&mut out).map_err(from_io))
                .map(|_| out.len())
        };
        // A sound stream never asks, whatever the limit.
        assert!(read(&sound, 10).is_ok(), "{filter}");
        // A cut of these encodings can be a whole stream.
        if matches!(filter, "LZWDecode" | "ASCIIHexDecode" | "ASCII85Decode") {
            continue;
        }
        // Too much encoded data, then too much decoded.
        for limit in [1000, cut.len() as u64] {
            let decodes_to = whole(cut, &filters(&[filter]), &[]).0.map_or(0, |out| out.len() as u64);
            if limit > 1000 && decodes_to <= limit {
                continue;
            }
            let got = read(cut, limit);
            assert!(
                matches!(&got, Err(Error::ResourceLimit(m)) if m.contains("a damaged stream is recovered")),
                "{filter} at {limit}: {got:?}"
            );
        }
    }
}

/// Damage inside what the reader holds back is recovered from exactly as the
/// whole decoder recovers, cuts and wrong bytes alike.
#[test]
fn a_damaged_stream_is_recovered_as_its_whole_decoder_recovers_it() {
    for filter in FILTERS {
        let sound = encode(filter, &sample(3000));
        let chain = filters(&[filter]);
        for at in (0..40).chain((40..sound.len()).step_by(sound.len() / 60 + 1)) {
            let at = at.min(sound.len() - 1);
            assert_same(&format!("{filter} cut at {at}"), &sound[..at], &chain, &[]);
            for wrong in [0x00, 0xFF, sound[at] ^ 0x10] {
                let mut input = sound.clone();
                input[at] = wrong;
                assert_same(&format!("{filter} with {wrong} at {at}"), &input, &chain, &[]);
            }
        }
    }
}

/// Past what is held back, bytes are already served. The stream goes on with
/// the recovery where that agrees with them, and is refused where it does
/// not; it never serves a mixture.
#[test]
fn damage_past_the_served_bytes_never_mixes_two_readings() {
    let mut went_on = 0;
    for filter in FILTERS {
        let sound = encode(filter, &sample(300_000));
        let chain = filters(&[filter]);
        for tenth in 5..10 {
            let at = sound.len() * tenth / 10;
            let mut wrong = sound.clone();
            wrong[at] ^= 0xFF;
            for (what, input) in [("cut", &sound[..at]), ("wrong byte", &wrong[..])] {
                let (want, want_reports) = whole(input, &chain, &[]);
                let (got, got_reports) = in_pieces(input, &chain, &[], 4096);
                let what = format!("{filter}, {what} at {tenth} tenths");
                match (got, want) {
                    // The reader keeps every byte before the fault; the whole
                    // decoder may drop the last few it had decoded.
                    (Ok(got), Ok(want)) => {
                        assert!(got.starts_with(&want), "{what}: other bytes");
                        assert!(got.len() - want.len() < 128 * 1024, "{what}: {} more", got.len() - want.len());
                        assert_eq!(got_reports, want_reports, "{what}");
                        went_on += 1;
                    },
                    (Err(got), Ok(_)) => assert!(got.contains("other bytes"), "{what}: {got}"),
                    (Err(_), Err(_)) => {},
                    (Ok(got), Err(want)) => panic!("{what}: {} bytes, not {want}", got.len()),
                }
            }
        }
    }
    assert!(went_on > 20, "only {went_on} went on");
}

/// Flate streams that decode only another way: a wrong method in the header,
/// no header, a damaged checksum, bytes before the data.
#[test]
fn flate_streams_that_need_a_recovery_read_as_they_do_whole() {
    let zlib = encode("FlateDecode", &sample(5000));
    let mut method = zlib.clone();
    method[0] = 0x79;
    let mut checksum = zlib.clone();
    *checksum.last_mut().expect("a stream") ^= 0xFF;
    let raw = zlib[2..zlib.len() - 4].to_vec();
    let shifted = [b"\r\nxyz".to_vec(), raw.clone()].concat();
    let followed = [zlib.clone(), b"\r\nmore".to_vec()].concat();
    for (what, input) in [
        ("a wrong method", method),
        ("a wrong checksum", checksum),
        ("no header", raw),
        ("bytes before", shifted),
        ("bytes after", followed),
        ("noise", vec![0xA7; 500]),
    ] {
        assert_same(what, &input, &filters(&["FlateDecode"]), &[]);
    }
}

/// An LZW stream that both `/EarlyChange` switches read alike for 95,132
/// bytes and then differently, the wrong one for four bytes until it meets an
/// invalid code. Those four are served when the recovery finds the right
/// switch, so the stream is refused.
#[test]
fn a_recovery_that_contradicts_served_bytes_is_refused() {
    // Each run's codes add a byte to the string before, all nine bits long.
    let run = [256u32, 65].into_iter().chain(258..508).map(|code| (code, 9));
    let letters = (0..258u32).map(|i| (65 + i % 26, if i < 255 { 9 } else { 10 }));
    let codes = std::iter::repeat_n(run, 3)
        .flatten()
        .chain([(256, 9)])
        .chain(letters)
        .chain([(500, 10), (500, 10), (500, 10), (257, 10)]);
    let bits: Vec<u8> = codes
        .flat_map(|(code, width)| (0..width).rev().map(move |b| (code >> b & 1) as u8))
        .collect();
    let input: Vec<u8> = bits
        .chunks(8)
        .map(|c| c.iter().enumerate().fold(0, |byte, (i, bit)| byte | bit << (7 - i)))
        .collect();

    let chain_of_one = filters(&["LZWDecode"]);
    assert_same("the right switch", &input, &chain_of_one, &[false]);
    let (want, _) = whole(&input, &chain_of_one, &[true]);
    assert_eq!(want.expect("the other switch reads it").len(), 95_142);
    let (got, _) = in_pieces(&input, &chain_of_one, &[true], 4096);
    let refused = got.expect_err("four served bytes are wrong");
    assert!(refused.contains("after 95136 bytes") && refused.contains("other bytes"), "{refused}");
}

#[test]
fn both_lzw_switches_and_a_wrongly_declared_one_read_as_they_do_whole() {
    let data = sample(20_000);
    let early = encode("LZWDecode", &data);
    let late = weezl::encode::Encoder::new(weezl::BitOrder::Msb, 8)
        .encode(&data)
        .expect("compress");
    let chain = filters(&["LZWDecode"]);
    for (what, input) in [("early", &early), ("late", &late)] {
        for declared in [true, false] {
            assert_same(&format!("{what} read with {declared}"), input, &chain, &[declared]);
        }
    }
}

#[test]
fn predicted_rows_read_as_they_do_whole() {
    let mut rows = sample(200_000);
    for (bits, colors) in [(1, 1), (2, 3), (4, 1), (8, 1), (8, 4), (16, 3)] {
        for columns in [1usize, 37, 1000, 40_000] {
            let png = (columns * colors * bits).div_ceil(8) + 1;
            for (i, row) in rows.chunks_mut(png).enumerate() {
                // Every tag, and now and then one that §7.4.4.4 does not name.
                row[0] = if i == 11 { 9 } else { (i % 5) as u8 };
            }
            // Whole rows, a short last one, and a tag alone.
            for len in [0, png, png * 3, rows.len() / png * png, 150_001, png * 2 + 1] {
                let input = encode("FlateDecode", &rows[..len.min(rows.len())]);
                for predictor in [2, 12, 15] {
                    let chain = predicted("FlateDecode", predictor, columns, colors, bits);
                    let what = format!("predictor {predictor}, {columns}x{colors}x{bits}, {len} bytes");
                    let want = whole(&input, &chain, &[]);
                    let got = in_pieces(&input, &chain, &[], usize::MAX);
                    assert!(got == want, "{what}: {} against {}", brief(&got), brief(&want));
                }
            }
        }
    }
}

#[test]
fn parameters_no_data_can_be_read_with_are_refused() {
    let input = encode("FlateDecode", b"abc");
    for chain in [
        predicted("FlateDecode", 7, 1, 1, 8),
        predicted("FlateDecode", 12, 0, 1, 8),
        predicted("FlateDecode", 12, usize::MAX, 1, 8),
        predicted("FlateDecode", 2, 4, 1, 5),
    ] {
        assert!(whole(&input, &chain, &[]).0.is_err());
        assert!(in_pieces(&input, &chain, &[], 4096).0.is_err());
    }
}

#[test]
fn chained_filters_read_as_they_do_whole() {
    let data = sample(100_000);
    let flate = encode("FlateDecode", &data);
    let chain = filters(&["ASCII85Decode", "FlateDecode"]);
    let armoured = encode("ASCII85Decode", &flate);
    assert_same("85 then flate", &armoured, &chain, &[]);
    // The armour is sound and what it holds is cut.
    let cut = encode("ASCII85Decode", &flate[..700]);
    assert_same("85 then cut flate", &cut, &chain, &[]);
    // An image codec's data comes through as it is encoded.
    let chain = filters(&["AHx", "DCTDecode"]);
    assert_same("hex then a codec", &encode("ASCIIHexDecode", &data[..500]), &chain, &[]);
    assert_same("no filter", &data[..500], &filters(&[]), &[]);
    let long = filters(&["AHx"; MAX_FILTER_CHAIN + 1]);
    assert_same("too many filters", b"41>", &long, &[]);
    assert_same("an unknown filter", b"41>", &filters(&["NoSuchDecode"]), &[]);
}

/// An error of the input itself is not damage: it comes through as it is,
/// and nothing is recovered in its place.
#[test]
fn an_input_that_fails_is_not_recovered_from() {
    struct Failing<'a>(&'a [u8]);
    impl Read for Failing<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.0.read(buf)? {
                0 => Err(io::Error::from(io::ErrorKind::PermissionDenied)),
                n => Ok(n),
            }
        }
    }
    for filter in FILTERS {
        let input = encode(filter, &sample(3000));
        let half = &input[..input.len() / 2];
        let got = chain(&filters(&[filter]), &[], || Ok(Box::new(Failing(half))))
            .and_then(|mut r| r.read_to_end(&mut Vec::new()).map_err(from_io));
        let Err(Error::Io(e)) = got else {
            panic!("{filter}: {got:?}");
        };
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{filter}");
    }
}

#[test]
fn a_streams_object_reads_as_it_decodes() {
    let name = |n: &str| Object::Name(n.to_string());
    let data = sample(5000);
    let stream = |entries: &[(&str, Object)], data: Vec<u8>| {
        Object::stream(entries.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(), data)
    };
    for object in [
        stream(&[], data.clone()),
        stream(&[("Filter", name("Fl"))], encode("FlateDecode", &data)),
        stream(&[("Filter", name("Fl")), ("F", Object::String(b"elsewhere".to_vec()))], Vec::new()),
        stream(&[("Filter", name("DCT")), ("Subtype", name("Image"))], data.clone()),
        stream(&[("Filter", name("DCT"))], data.clone()),
        stream(&[("Filter", Object::Integer(3))], data.clone()),
        Object::Dictionary(HashMap::new()),
        Object::Integer(3),
    ] {
        let mut out = Vec::new();
        let got = decoded_reader(&object).and_then(|mut r| r.read_to_end(&mut out).map_err(from_io));
        let want = object.decode_stream_data();
        assert_eq!(got.map(|_| out).map_err(|e| e.to_string()), want.map_err(|e| e.to_string()));
    }
}
