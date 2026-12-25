//! The rows `snap_baselines_to_rows` gives are the ones the pass gave before
//! it found its candidate rows by two ordered sets, on layouts drawn at random:
//! runs of nine heights, some blank, some turned, on pages from crowded to
//! sparse.

use crate::geometry::Rect;
use crate::layout::TextSpan;

fn rand(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

fn layout(state: &mut u64, count: usize, spread: f32) -> Vec<TextSpan> {
    (0..count)
        .map(|_| {
            let mut pick = |n: u64| (rand(state) % n) as f32;
            let height = [6.0, 8.0, 10.0, 12.0, 12.0, 12.0, 19.0, 30.0, 0.0][pick(9) as usize];
            TextSpan {
                text: if pick(8) == 0.0 { " ".into() } else { "ab".into() },
                bbox: Rect::new(pick(400), pick(2000) * spread / 2000.0, pick(60), height),
                font_size: if height > 0.0 { height } else { 9.0 },
                rotation_degrees: if pick(10) == 0.0 { 90.0 } else { 0.0 },
                ..TextSpan::default()
            }
        })
        .collect()
}

/// The digest of the rows of 3,000 layouts, recorded with the pass as it was
/// before. No Dart battery can observe the rows.
#[test]
fn the_rows_of_a_page_are_the_ones_the_pass_gave_before() {
    let mut state = 0x9E37_79B9_7F4A_7C15;
    let mut digest = 0u64;
    for round in 0..3000 {
        let spans = layout(&mut state, 5 + round % 120, [40.0, 200.0, 900.0][round % 3]);
        let indices: Vec<usize> = (0..spans.len()).collect();
        for y in crate::utils::snap_baselines_to_rows(&spans, &indices) {
            digest = digest.wrapping_mul(1_099_511_628_211) ^ u64::from(y.to_bits());
        }
    }
    assert_eq!(digest, 0x3388_b3d5_7c37_16d1);
}
