//! A gray or RGB JPEG is decoded by MCU rows to the samples `jpeg-decoder`
//! gives, at every inverse DCT size.

use crate::host::images::dct::Jpeg;
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use std::io::{Cursor, Read};

const W: usize = 203;
const H: usize = 131;

/// A smooth picture: a diagonal ramp per channel and a disc cut into it.
fn picture(channels: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(W * H * channels);
    for y in 0..H {
        for x in 0..W {
            let disc = (x as i64 - 100).pow(2) + (y as i64 - 60).pow(2) < 35 * 35;
            let ramp = ((x * 200 / W + y * 55 / H) as u8).wrapping_add(if disc { 40 } else { 0 });
            match channels {
                1 => out.push(ramp),
                _ => out.extend_from_slice(&[ramp, (y * 255 / H) as u8, (255 - x * 255 / W) as u8]),
            }
        }
    }
    out
}

fn encode(channels: usize, progressive: bool, sampling: SamplingFactor) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, 85);
    encoder.set_progressive(progressive);
    encoder.set_sampling_factor(sampling);
    let color = if channels == 1 { ColorType::Luma } else { ColorType::Rgb };
    encoder.encode(&picture(channels), W as u16, H as u16, color).unwrap();
    out
}

/// `jpeg-decoder`'s samples, at the size it chooses for `want`.
fn reference(bytes: &[u8], want: Option<(u16, u16)>) -> (Vec<u8>, usize, usize) {
    let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    decoder.read_info().unwrap();
    let (w, h) = match want {
        Some((w, h)) => decoder.scale(w, h).unwrap(),
        None => (W as u16, H as u16),
    };
    (decoder.decode().unwrap(), w as usize, h as usize)
}

/// The largest and the mean difference between two sample runs.
fn difference(ours: &[u8], theirs: &[u8]) -> (u8, f64) {
    assert_eq!(ours.len(), theirs.len());
    let diffs = ours.iter().zip(theirs).map(|(a, b)| a.abs_diff(*b));
    let max = diffs.clone().max().unwrap_or(0);
    (max, diffs.map(f64::from).sum::<f64>() / ours.len() as f64)
}

fn check(bytes: &[u8], channels: usize, want: Option<(u16, u16)>, max: u8, mean: f64, what: &str) {
    let open = || Ok(Box::new(Cursor::new(bytes.to_vec())) as Box<dyn Read>);
    let jpeg = Jpeg::read_with(&open).unwrap();
    assert!(jpeg.has_pixels(), "{what}");
    let ours = jpeg.samples(&open, want.map(|(w, h)| (u32::from(w), u32::from(h)))).unwrap();
    let (theirs, w, h) = reference(bytes, want);
    assert_eq!((ours.width as usize, ours.height as usize, ours.channels), (w, h, channels), "{what}: size");
    let (largest, average) = difference(&ours.bytes, &theirs);
    println!("jpeg rows {what}: largest {largest}, mean {average:.3}");
    assert!(largest <= max && average <= mean, "{what}: largest {largest}, mean {average:.3}");
}

/// The rows of a frame are the samples `jpeg-decoder` decodes, for a gray and
/// an RGB picture, baseline and progressive, with and without chroma
/// subsampling, at full size and at 1/2, 1/4 and 1/8. No Dart battery can
/// observe this: Dart sees the pixels a render paints, within the audit's own
/// tolerance, and only this proof compares the decoders sample by sample.
#[test]
fn the_rows_of_a_jpeg_are_the_samples_the_other_decoder_gives() {
    for (channels, sampling, name) in [
        (1, SamplingFactor::R_4_4_4, "gray"),
        (3, SamplingFactor::R_4_4_4, "rgb 4:4:4"),
        (3, SamplingFactor::R_4_2_0, "rgb 4:2:0"),
        (3, SamplingFactor::R_4_2_2, "rgb 4:2:2"),
    ] {
        // Both decoders widen chroma by the same blend and convert by the same
        // formula. A reduction uses the same integer inverse DCT, so it is
        // exact; the full size keeps a float one, which rounds apart by a few
        // levels at most.
        let (max, mean) = (3, 0.1);
        for progressive in [false, true] {
            let bytes = encode(channels, progressive, sampling);
            let kind = if progressive { "progressive" } else { "baseline" };
            check(&bytes, channels, None, max, mean, &format!("{name} {kind} 1/1"));
            for want in [(W as u16 / 2, H as u16 / 2), (W as u16 / 4, H as u16 / 4), (W as u16 / 8, H as u16 / 8)] {
                check(&bytes, channels, Some(want), 0, 0.0, &format!("{name} {kind} to {want:?}"));
            }
        }
    }
}
