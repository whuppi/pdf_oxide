//! What the row snapping of a page keeps while it runs: a row that holds one
//! run holds no node of a map for it, and a row's search finds the members it
//! always found.

use super::own_process::alone;
use crate::geometry::Rect;
use crate::host::heap;
use crate::host::row_space::RowSpace;
use crate::layout::TextSpan;
use std::collections::BTreeMap;

const RUNS: usize = 20_000;

fn xorshift(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// `RUNS` runs on 700 baselines, all at one left edge, so that the runs of a
/// baseline overprint each other and each opens a row of its own: the page that
/// has the most rows a page of its runs can have.
fn overprinted_page() -> Vec<TextSpan> {
    (0..RUNS)
        .map(|i| TextSpan {
            text: "AB".to_string(),
            bbox: Rect::new(10.0, 780.0 - (i % 700) as f32, 20.0, 10.0),
            font_size: 10.0,
            sequence: i,
            ..TextSpan::default()
        })
        .collect()
}

/// Giving every run of a page of 20,000 runs the baseline of its row takes at
/// most 110 bytes a run and 256 KiB when each run opens a row of its own: a
/// row that holds one run keeps its extent where the row is, and builds a map
/// only when a second run joins it. Before, every row held a node of a map of
/// about 190 bytes for its one run. No Dart battery can observe this: the
/// baselines are the same, and only the allocator counter of the engine sees
/// what the snapping holds.
#[test]
fn a_row_of_one_run_holds_no_node_of_a_map() {
    alone(module_path!(), "a_row_of_one_run_holds_no_node_of_a_map", || {
        const K: usize = 110;
        const C: usize = 256 * 1024;
        let spans = overprinted_page();
        let indices: Vec<usize> = (0..spans.len()).collect();
        let (rows, growth) = heap::growth(|| crate::utils::snap_baselines_to_rows(&spans, &indices));
        println!("{RUNS} runs: the snapping grew by {growth} bytes, {:.1} a run", growth as f64 / RUNS as f64);
        assert_eq!(rows.len(), RUNS);
        assert!(growth <= RUNS * K + C, "grew by {growth} bytes, over {RUNS}*{K}+{C}");
    });
}

/// The row space as it was written before: every member in a map.
#[derive(Default)]
struct MapOnly {
    classes: u64,
    by_left: BTreeMap<(u8, u32, usize), ()>,
}

/// `total_cmp` order of an `f32` as an integer, the way the key of the map
/// orders it.
fn order_bits(x: f32) -> u32 {
    let bits = x.to_bits();
    if bits >> 31 == 1 {
        !bits
    } else {
        bits | 0x8000_0000
    }
}

impl MapOnly {
    const CLASSES: i32 = 64;
    const BIAS: i32 = 16;

    fn class(width: f32) -> u8 {
        ((width.log2().floor() as i32) + Self::BIAS).clamp(0, Self::CLASSES - 1) as u8
    }

    fn bound(class: u8) -> f32 {
        if i32::from(class) == Self::CLASSES - 1 {
            f32::INFINITY
        } else {
            2f32.powi(i32::from(class) - Self::BIAS + 1)
        }
    }

    fn insert(&mut self, id: usize, left: f32, right: f32) {
        let class = Self::class(right - left);
        self.classes |= 1 << class;
        self.by_left.insert((class, order_bits(left), id), ());
    }

    fn any_sharing(&self, left: f32, right: f32, shares: impl Fn(usize) -> bool) -> bool {
        for class in 0..Self::CLASSES as u8 {
            if self.classes & (1 << class) == 0 {
                continue;
            }
            let from = left - Self::bound(class) * 1.001 - 1e-3;
            let range = (class, order_bits(from), 0)..(class, order_bits(right), 0);
            if self.by_left.range(range).any(|(&(_, _, id), _)| shares(id)) {
                return true;
            }
        }
        false
    }
}

/// A row space with one, two, three and more members answers every probe as
/// the map of every member did: members of every width class, at every place,
/// with ties on the left edge, and probes whose extent reaches into them, past
/// them and between them. No Dart battery can observe this at every probe: it
/// sees the text of a page, not a search of one row.
#[test]
fn a_row_space_finds_the_members_it_always_found() {
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut probes = 0usize;
    for round in 0..600 {
        let members_n = 1 + round % 9;
        let mut now = RowSpace::default();
        let mut before = MapOnly::default();
        let mut members: Vec<(f32, f32)> = Vec::new();
        for _ in 0..members_n {
            let left = (xorshift(&mut state) % 600) as f32 / 10.0 - 20.0;
            let width = 2f32.powf((xorshift(&mut state) % 1_400) as f32 / 100.0 - 6.0);
            now.insert(members.len(), left, left + width);
            before.insert(members.len(), left, left + width);
            members.push((left, left + width));
        }
        for _ in 0..80 {
            let left = (xorshift(&mut state) % 600) as f32 / 10.0 - 20.0;
            let width = 2f32.powf((xorshift(&mut state) % 1_400) as f32 / 100.0 - 6.0);
            let right = left + width;
            let shares = |m: usize| {
                let (ml, mr) = members[m];
                let overlap = right.min(mr) - left.max(ml);
                let shorter = (right - left).min(mr - ml);
                overlap > 2.0f32.max(shorter * 0.25)
            };
            // Some probes accept any member the search offers, to see which it offers.
            let offered = |m: usize| {
                let (ml, _) = members[m];
                ml < right
            };
            for test in [&shares as &dyn Fn(usize) -> bool, &offered] {
                assert_eq!(
                    now.any_sharing(left, right, test),
                    before.any_sharing(left, right, test),
                    "round {round}, {members_n} members, probe {left}..{right}"
                );
                probes += 1;
            }
        }
    }
    println!("{probes} probes answered as the map of every member answered");
}
