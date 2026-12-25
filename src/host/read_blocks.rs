//! The blocks a source reader keeps, so a read that comes back to a place the
//! engine has just left is a copy and not a trip to the host.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! The engine does not read a document front to back. A merge walks the page
//! dictionaries and the content streams of its pages in turn, two ascending
//! sequences far apart; a rewrite of the content of every page can walk the
//! streams back to front. A reader that keeps only the last block it fetched
//! misses on every read of both shapes and asks the host for the same block
//! over and over. A few aligned blocks, least recently used out, serve both:
//! the host is asked for each block of a source about once.
//!
//! A block is fetched at an aligned offset, so a read that goes backwards
//! lands in a block already held. The blocks of a reader are a budget of the
//! job: the more sources a job reads, the fewer blocks each keeps (down to
//! one). A block is as large as the reader's window, which the host and the
//! engine take from the source's length (`constants::source_window`): the
//! native channel moves one window a trip, and on web the worker serves a
//! window at once from a Blob or a copy it holds itself, or from the page's
//! shared buffer. A host that answers fewer bytes than asked shrinks the
//! window to what it answers.

use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::host::constants::READ_WINDOW_BUDGET;

/// The least window of a reader.
#[cfg(test)]
pub(crate) const BLOCK: usize = crate::host::constants::READ_BUF_CAPACITY;

/// The most blocks one reader keeps.
const BLOCKS_MAX: usize = 4;

/// The least a window shrinks to when its host answers short.
const WINDOW_MIN: usize = 4096;

thread_local! {
    /// The bytes the live readers of this executor may fill with blocks: each
    /// reserves its share when it is made and gives it back when it is dropped,
    /// so the readers a handle holds from earlier jobs count against the budget
    /// of the next. A reader keeps the budget it reserved from and gives its
    /// share back to that one, on whatever thread it is dropped: a handle can be
    /// disposed anywhere, and a share that stayed reserved would only ever make
    /// later readers smaller.
    static BUDGET: Arc<AtomicUsize> = Arc::new(AtomicUsize::new(0));
}

/// The window and the number of blocks each reader of a job gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) window: usize,
    pub(crate) keep: usize,
}

impl Plan {
    /// `keep` blocks of `window` bytes for each of `readers` readers: as many
    /// as fit in what the budget has left, between one and [`BLOCKS_MAX`].
    fn of(readers: usize, window: usize, left: usize) -> Self {
        let keep = (left / (readers.max(1) * window.max(1))).clamp(1, BLOCKS_MAX);
        Self { window, keep }
    }

    /// A native reader's blocks are the size of its channel's payload: the
    /// window the host sized the channel to (`constants::source_window`).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn native(readers: usize, window: usize) -> Self {
        Self::of(readers, window, budget_left())
    }

    /// A web reader's window is the one `constants::source_window` gives its
    /// length among `readers` sources, within what the budget has left.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn web(readers: usize, length: u64) -> Self {
        let window = crate::host::constants::source_window(length, readers);
        let left = budget_left();
        Self::of(readers, window.min(crate::host::constants::read_window_in(left, readers)), left)
    }
}

fn budget_left() -> usize {
    READ_WINDOW_BUDGET.saturating_sub(BUDGET.with(|b| b.load(Ordering::Relaxed)))
}

struct Block {
    start: u64,
    len: usize,
    used: u64,
    data: Vec<u8>,
}

/// Up to a fixed number of blocks of one source, least recently used out.
pub(crate) struct Blocks {
    window: usize,
    keep: usize,
    /// The budget the share was reserved from, and the share.
    budget: Arc<AtomicUsize>,
    reserved: usize,
    tick: u64,
    held: Vec<Block>,
}

impl Blocks {
    /// The blocks of a reader that follows `plan`; its share of the budget is
    /// reserved until it is dropped.
    pub(crate) fn new(plan: Plan) -> Self {
        let (window, keep) = (plan.window.max(1), plan.keep.max(1));
        let reserved = window * keep;
        let budget = BUDGET.with(Arc::clone);
        budget.fetch_add(reserved, Ordering::Relaxed);
        Self { window, keep, budget, reserved, tick: 0, held: Vec::new() }
    }

    /// Copies the bytes at `pos` that a held block has into `out`, and counts
    /// the block as used. Zero when no block holds `pos`.
    fn copy(&mut self, pos: u64, out: &mut [u8]) -> usize {
        self.tick += 1;
        let tick = self.tick;
        let Some(block) = self
            .held
            .iter_mut()
            .find(|b| pos >= b.start && pos < b.start + b.len as u64)
        else {
            return 0;
        };
        block.used = tick;
        let at = (pos - block.start) as usize;
        let n = out.len().min(block.len - at);
        out[..n].copy_from_slice(&block.data[at..at + n]);
        n
    }

    /// An empty block to fill: a fresh one while fewer than `keep` are held,
    /// otherwise the least recently used, which is dropped from the held set.
    fn take(&mut self) -> Block {
        if self.held.len() < self.keep {
            return Block { start: 0, len: 0, used: 0, data: vec![0; self.window] };
        }
        let oldest = (0..self.held.len()).min_by_key(|&i| self.held[i].used).unwrap_or(0);
        self.held.swap_remove(oldest)
    }

    fn put(&mut self, mut block: Block, start: u64, len: usize) {
        self.tick += 1;
        block.start = start;
        block.len = len;
        block.used = self.tick;
        self.held.push(block);
    }

    /// Reads at `pos` into `out` from a held block, or after `fetch` has
    /// filled one. `fetch(offset, count, into)` reads `count` bytes of the
    /// source at `offset` into the start of `into` and returns how many it
    /// got; `length` is the source's length. Returns 0 only at its end.
    pub(crate) fn read(
        &mut self,
        pos: u64,
        out: &mut [u8],
        length: u64,
        mut fetch: impl FnMut(u64, usize, &mut [u8]) -> io::Result<usize>,
    ) -> io::Result<usize> {
        if pos >= length {
            return Ok(0);
        }
        let n = self.copy(pos, out);
        if n > 0 {
            return Ok(n);
        }
        let mut start = pos - pos % self.window as u64;
        // A source that answers short leaves `pos` outside the block just
        // fetched: the next try starts at `pos` itself, as a reader that
        // keeps no alignment would.
        for _ in 0..2 {
            let count = count_for(self.window, length - start);
            let mut block = self.take();
            let got = fetch(start, count, &mut block.data[..count])?;
            if got < count && start + (got as u64) < length {
                // The host serves less than a window a trip: ask for that much.
                self.window = prev_power_of_two(got).max(WINDOW_MIN).min(self.window);
            }
            self.put(block, start, got.min(count));
            let n = self.copy(pos, out);
            if n > 0 {
                return Ok(n);
            }
            if got == 0 {
                // Read as the end, it would cut the document short unseen.
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("the source answered nothing at byte {pos} of {length}"),
                ));
            }
            start = pos;
        }
        Ok(0)
    }
}

impl Drop for Blocks {
    fn drop(&mut self) {
        self.budget.fetch_sub(self.reserved, Ordering::Relaxed);
    }
}

/// How many bytes a block asks the source for: the window, or what is left of
/// the source when that is less. What is left is compared as a `u64` and a
/// value too big for the word is bigger than any window: narrowing it first
/// wraps, and on a 32-bit word a source with 4 GiB and 4 KiB left would ask for
/// 4 KiB. Generic over the word so a test on any platform can stand a narrow
/// one in for `usize`.
fn count_for<W: Copy + Ord + TryFrom<u64>>(window: W, remaining: u64) -> W {
    W::try_from(remaining).map_or(window, |left| left.min(window))
}

/// The largest power of two that is at most `n` (0 for 0).
fn prev_power_of_two(n: usize) -> usize {
    if n == 0 {
        0
    } else {
        1 << (usize::BITS - 1 - n.leading_zeros())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A source of `len` bytes that counts its trips; byte `i` is `i % 251`.
    struct Counted {
        len: u64,
        trips: usize,
        short: Option<usize>,
    }

    impl Counted {
        fn new(len: u64) -> Self {
            Self { len, trips: 0, short: None }
        }

        fn fetch(&mut self, offset: u64, count: usize, into: &mut [u8]) -> io::Result<usize> {
            self.trips += 1;
            let got = count.min(self.short.unwrap_or(usize::MAX)).min((self.len - offset) as usize);
            for (i, byte) in into[..got].iter_mut().enumerate() {
                *byte = ((offset + i as u64) % 251) as u8;
            }
            Ok(got)
        }
    }

    fn read_at(blocks: &mut Blocks, source: &mut Counted, pos: u64, count: usize) -> Vec<u8> {
        let mut out = vec![0u8; count];
        let mut done = 0;
        let len = source.len;
        while done < count {
            let n = blocks
                .read(pos + done as u64, &mut out[done..], len, |o, c, into| source.fetch(o, c, into))
                .unwrap();
            if n == 0 {
                break;
            }
            done += n;
        }
        out.truncate(done);
        out
    }

    fn expect(pos: u64, count: usize, len: u64) -> Vec<u8> {
        (pos..(pos + count as u64).min(len)).map(|i| (i % 251) as u8).collect()
    }

    const LEN: u64 = 10 * BLOCK as u64;

    fn blocks(window: usize, keep: usize) -> Blocks {
        Blocks::new(Plan { window, keep })
    }

    fn reserved() -> usize {
        BUDGET.with(|b| b.load(Ordering::Relaxed))
    }

    /// A fetch that fails or is cancelled may have written part of a block:
    /// nothing of it is kept, so the next read of that place asks the source
    /// again and gets its own bytes. The blocks read before stay. No Dart
    /// battery can observe it: a job whose read failed ends, and the reader a
    /// handle holds answers a later job from what it kept.
    #[test]
    fn a_failed_fetch_leaves_no_half_filled_block() {
        let mut held = blocks(BLOCK, 2);
        let mut source = Counted::new(LEN);
        assert_eq!(read_at(&mut held, &mut source, 0, 16), expect(0, 16, LEN));

        for word in ["host read failed", "operation cancelled"] {
            let at = BLOCK as u64;
            let error = held
                .read(at, &mut [0u8; 16], LEN, |_, _, into| {
                    into[..64].fill(0xAA);
                    Err(io::Error::other(word))
                })
                .unwrap_err();
            assert_eq!(error.to_string(), word);

            let trips = source.trips;
            assert_eq!(read_at(&mut held, &mut source, at, 16), expect(at, 16, LEN));
            assert_eq!(source.trips, trips + 1, "the failed block was not kept");
            assert_eq!(read_at(&mut held, &mut source, 0, 16), expect(0, 16, LEN));
            assert_eq!(source.trips, trips + 1, "the block read before stays");
            held = blocks(BLOCK, 2);
            assert_eq!(read_at(&mut held, &mut source, 0, 16), expect(0, 16, LEN));
        }
    }

    /// The plan of a native reader whose channel holds the least window.
    fn native(readers: usize) -> Plan {
        Plan::native(readers, BLOCK)
    }

    /// The plan of a web reader over a source longer than any window.
    fn web(readers: usize) -> Plan {
        Plan::web(readers, u64::MAX)
    }

    /// The two shapes of a merge and of a rewrite of every page: two ascending
    /// runs far apart read in turn, and one run read backwards, each over a
    /// source of ten blocks. A reader asks the host for each block about once.
    /// No Dart battery sees how often the host is asked below the transport's
    /// own counts, which also include the engine's other reads.
    #[test]
    fn two_ascending_runs_and_a_backward_run_take_one_trip_a_block() {
        for readers in [1, 2, 8, 16] {
            let mut blocks = Blocks::new(native(readers));
            let mut source = Counted::new(LEN);
            for step in 0..1000u64 {
                let a = 8_000 + step * 166;
                let b = 177_000 + step * 426;
                assert_eq!(read_at(&mut blocks, &mut source, a, 160), expect(a, 160, LEN));
                assert_eq!(read_at(&mut blocks, &mut source, b, 400), expect(b, 400, LEN));
            }
            assert!(
                source.trips <= 12,
                "{readers} readers: {} trips for two runs over ten blocks",
                source.trips
            );

            let mut blocks = Blocks::new(native(readers));
            let mut source = Counted::new(LEN);
            for step in 0..1000u64 {
                let at = LEN - 4_000 - step * 428;
                assert_eq!(read_at(&mut blocks, &mut source, at, 300), expect(at, 300, LEN));
            }
            assert!(source.trips <= 10, "{} trips for a backward run", source.trips);
        }
    }

    #[test]
    fn the_budget_shares_out_between_readers_and_never_reaches_zero() {
        assert_eq!(native(0).keep, BLOCKS_MAX);
        assert_eq!(native(1).keep, BLOCKS_MAX);
        assert_eq!(native(16).keep, BLOCKS_MAX);
        assert_eq!(native(32).keep, 2);
        assert_eq!(native(64).keep, 1);
        assert_eq!(native(1000).keep, 1);
        for readers in 1..=1000 {
            let plan = native(readers);
            assert!(readers * plan.keep * plan.window <= READ_WINDOW_BUDGET.max(readers * BLOCK));
        }
    }

    /// The readers of a job, and the readers a handle holds from earlier jobs,
    /// hold the budget together and the least window of each reader on top. A
    /// hundred appends, one source a job, each held, are the case.
    #[test]
    fn the_readers_a_handle_holds_count_against_the_budget_of_the_next_job() {
        use crate::host::constants::READ_WINDOW_MAX;
        assert_eq!(reserved(), 0);
        for plan in [native as fn(usize) -> Plan, web] {
            let mut held = Vec::new();
            for _ in 0..100 {
                held.push(Blocks::new(plan(1)));
                assert!(reserved() <= READ_WINDOW_BUDGET + held.len() * BLOCK, "{} held", held.len());
            }
            assert!(held[0].window <= READ_WINDOW_MAX);
            drop(held);
            assert_eq!(reserved(), 0, "a dropped reader gives its share back");
        }
        let one = Blocks::new(web(1));
        assert_eq!(one.window, READ_WINDOW_MAX);
        assert_eq!(one.keep, BLOCKS_MAX);
    }

    /// A reader that is dropped on another thread than the one that made it
    /// gives back the share it reserved from the budget of the thread that made
    /// it: a handle can be disposed anywhere, and a budget that only shrinks
    /// would take a long-running app's read windows away a handle at a time. No
    /// Dart battery sees the budget, only the reads it changes.
    #[test]
    fn readers_dropped_on_another_thread_give_their_share_back() {
        assert_eq!(reserved(), 0);
        let readers: Vec<Blocks> = (0..8).map(|_| Blocks::new(native(8))).collect();
        assert!(budget_left() < READ_WINDOW_BUDGET, "the readers reserved a share");
        std::thread::spawn(move || drop(readers)).join().unwrap();
        assert_eq!(reserved(), 0, "the readers' share is back");
        assert_eq!(budget_left(), READ_WINDOW_BUDGET);
    }

    /// The same when the readers are made on a thread that stays alive and
    /// dropped on this one: it is the budget of the thread that made them that
    /// gets its share back.
    #[test]
    fn readers_made_on_another_thread_and_dropped_here_give_that_threads_budget_back() {
        use std::sync::mpsc::channel;
        let (readers_out, readers_in) = channel::<Vec<Blocks>>();
        let (dropped_out, dropped_in) = channel::<()>();
        let maker = std::thread::spawn(move || {
            let readers: Vec<Blocks> = (0..8).map(|_| Blocks::new(native(8))).collect();
            assert!(budget_left() < READ_WINDOW_BUDGET);
            readers_out.send(readers).unwrap();
            dropped_in.recv().unwrap();
            (reserved(), budget_left())
        });
        drop(readers_in.recv().unwrap());
        dropped_out.send(()).unwrap();
        let (reserved_there, left_there) = maker.join().unwrap();
        assert_eq!(reserved_there, 0, "the maker's share is back");
        assert_eq!(left_there, READ_WINDOW_BUDGET);
    }

    /// A share is given back once: dropping one of two readers gives back its
    /// share and not the other's.
    #[test]
    fn a_share_is_given_back_exactly_once() {
        let first = Blocks::new(Plan { window: BLOCK, keep: 2 });
        let second = Blocks::new(Plan { window: BLOCK, keep: 3 });
        assert_eq!(reserved(), 5 * BLOCK);
        drop(first);
        assert_eq!(reserved(), 3 * BLOCK, "only the first reader's share went back");
        std::thread::spawn(move || drop(second)).join().unwrap();
        assert_eq!(reserved(), 0, "the second reader's share went back once, from another thread");
    }

    /// Jobs of sixteen readers, half dropped here and half on another thread,
    /// over and over, leave the budget full and the plan of the next job what
    /// it was for the first.
    #[test]
    fn readers_made_and_dropped_across_threads_never_shrink_the_budget() {
        let first = native(16);
        for _ in 0..300 {
            let mut readers: Vec<Blocks> = (0..16).map(|_| Blocks::new(first)).collect();
            let elsewhere = readers.split_off(8);
            std::thread::spawn(move || drop(elsewhere)).join().unwrap();
            drop(readers);
        }
        assert_eq!(reserved(), 0);
        assert_eq!(native(16), first, "the plan of a job after three hundred jobs");
    }

    /// What a block asks for is the window or what is left, whichever is less,
    /// for every length around the largest value of every word: 8, 16, 32 and
    /// the platform's own. Narrowing what is left before comparing it wraps a
    /// source that passes the word by a little to a small count (4 GiB and 4 KiB
    /// on a 32-bit word asked for 4 KiB), and the narrow words here are what
    /// every platform has of that. The wrapped answer is shown to be wrong at
    /// those lengths, so the test cannot pass without the bound.
    #[test]
    fn a_block_asks_for_the_window_or_what_is_left_at_every_length_around_a_word() {
        fn check<W>(window: W, max: u64, widen: impl Fn(W) -> u64)
        where
            W: Copy + Ord + TryFrom<u64>,
        {
            let w = widen(window);
            let past = |by: u64| max.saturating_add(by);
            let lengths = [0, 1, w - 1, w, w + 1, max - 1, max, past(1), past(w), past(4096 + 1), past(max / 2 + 5), u64::MAX];
            for remaining in lengths {
                let want = w.min(remaining);
                assert_eq!(widen(count_for(window, remaining)), want, "window {w}, {remaining} left");
            }
        }
        check::<u8>(200, u64::from(u8::MAX), u64::from);
        check::<u16>(4096, u64::from(u16::MAX), u64::from);
        check::<u32>(64 * 1024, u64::from(u32::MAX), u64::from);
        check::<usize>(1 << 20, usize::MAX as u64, |w| w as u64);

        // The narrowing it replaces gives the wrong count where a source passes the word.
        let wrapped = |window: u32, remaining: u64| window.min(remaining as u32);
        assert_eq!(wrapped(64 * 1024, (1 << 32) + 4096), 4096, "the wrap that asked for 4 KiB");
        assert_eq!(count_for(64 * 1024u32, (1 << 32) + 4096), 64 * 1024);
        assert_ne!(wrapped(64 * 1024, (1 << 32) + 4096), count_for(64 * 1024u32, (1 << 32) + 4096));
    }

    #[test]
    fn the_blocks_of_a_web_job_hold_the_budget_but_by_the_least_window() {
        for sources in 1..=1000 {
            let plan = web(sources);
            let held = sources * plan.keep * plan.window;
            assert!(held <= READ_WINDOW_BUDGET.max(sources * BLOCK), "{sources} sources hold {held}");
        }
    }

    #[test]
    fn a_read_across_a_block_boundary_and_the_end_of_the_source_are_exact() {
        let len = 3 * BLOCK as u64 + 17;
        let mut blocks = blocks(BLOCK, 2);
        let mut source = Counted::new(len);
        let pos = BLOCK as u64 - 5;
        assert_eq!(read_at(&mut blocks, &mut source, pos, 40), expect(pos, 40, len));
        let tail = len - 30;
        assert_eq!(read_at(&mut blocks, &mut source, tail, 100), expect(tail, 100, len));
        assert!(read_at(&mut blocks, &mut source, len, 8).is_empty());
    }

    #[test]
    fn random_reads_match_the_source_for_every_number_of_blocks() {
        for keep in 1..=4 {
            let mut blocks = blocks(BLOCK, keep);
            let mut source = Counted::new(LEN);
            let mut state = 0x9E37_79B9_7F4A_7C15u64;
            for _ in 0..2000 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let pos = state % LEN;
                let count = 1 + (state >> 40) as usize % 3000;
                assert_eq!(read_at(&mut blocks, &mut source, pos, count), expect(pos, count, LEN));
            }
        }
    }

    /// A read the host abandons (a cancelled job) can still be answered later,
    /// and the bytes it leaves behind are the wrong ones for whoever reads that
    /// place next. They must never be kept as a block: the next read of the
    /// place asks the host again and gets the source's own bytes. No Dart
    /// battery sees the cache itself: the stale-answer battery proves the
    /// engine drops a late answer, and this proves the blocks do not keep one.
    #[test]
    fn the_late_bytes_of_an_abandoned_read_never_become_a_block() {
        let mut blocks = blocks(BLOCK, 4);
        let mut source = Counted::new(LEN);
        let at = 3 * BLOCK as u64 + 100;
        let abandoned = blocks.read(at, &mut [0u8; 64], LEN, |_, count, into| {
            // The late answer lands in the block, and the read ends cancelled.
            into[..count].fill(0);
            Err(io::Error::other("operation cancelled"))
        });
        assert!(abandoned.is_err());
        assert_eq!(read_at(&mut blocks, &mut source, at, 64), expect(at, 64, LEN), "the source's own bytes");
        assert_eq!(source.trips, 1, "the abandoned read left no block, so the read asked the host");
    }

    #[test]
    fn a_source_that_answers_short_is_read_from_the_place_asked_for() {
        let mut blocks = blocks(BLOCK, 2);
        let mut source = Counted::new(LEN);
        source.short = Some(100);
        let pos = 5_000;
        let mut out = [0u8; 50];
        let n = blocks.read(pos, &mut out, LEN, |o, c, into| source.fetch(o, c, into)).unwrap();
        assert_eq!(&out[..n], &expect(pos, n, LEN)[..]);
        assert!(n > 0 && source.trips <= 2, "{n} bytes in {} trips", source.trips);
    }

    fn read_through(blocks: &mut Blocks, source: &mut Counted, step: usize) -> usize {
        let len = source.len;
        let mut at = 0u64;
        let mut out = vec![0u8; step];
        while at < len {
            let n = blocks.read(at, &mut out, len, |o, c, into| source.fetch(o, c, into)).unwrap();
            assert_eq!(&out[..n], &expect(at, n, len)[..]);
            at += n as u64;
        }
        source.trips
    }

    /// A worker that serves a Blob or a copy answers a whole window: a source
    /// read front to back takes one trip a megabyte.
    #[test]
    fn a_window_of_a_megabyte_is_one_trip_a_megabyte() {
        use crate::host::constants::{read_window, READ_WINDOW_MAX};
        let mut source = Counted::new(8 * READ_WINDOW_MAX as u64);
        let window = read_window(1);
        assert_eq!(window, READ_WINDOW_MAX);
        let mut blocks = Blocks::new(web(1));
        assert_eq!(read_through(&mut blocks, &mut source, 4096), 8);
    }

    /// A source the page serves answers 64 KiB a trip, however much was asked
    /// for: the window falls to that, and the source takes one trip a block.
    #[test]
    fn a_host_that_answers_short_shrinks_the_window_to_its_answer() {
        use crate::host::constants::READ_WINDOW_MAX;
        let mut source = Counted::new(4 * READ_WINDOW_MAX as u64);
        source.short = Some(BLOCK);
        let mut blocks = blocks(READ_WINDOW_MAX, 1);
        let trips = read_through(&mut blocks, &mut source, 4096);
        assert!(trips <= 4 * READ_WINDOW_MAX / BLOCK + 2, "{trips} trips");
    }
}
