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
//! lands in a block already held, and the host sees only reads of at most one
//! block, as before. The blocks of a reader are a budget of the job: the more
//! sources a job reads, the fewer blocks each keeps (down to one).

use std::io;

use crate::host::constants::READ_BUF_CAPACITY;

/// The size of one block: the one trip the engine's read buffer fills.
pub(crate) const BLOCK: usize = READ_BUF_CAPACITY;

/// The bytes all the readers of one job may hold in blocks together.
const BLOCKS_BUDGET: usize = 4 * 1024 * 1024;

/// The most blocks one reader keeps.
const BLOCKS_MAX: usize = 4;

/// How many blocks each of `readers` readers keeps: as many as fit in the
/// job's budget, between one and [`BLOCKS_MAX`].
pub(crate) fn blocks_for(readers: usize) -> usize {
    (BLOCKS_BUDGET / (readers.max(1) * BLOCK)).clamp(1, BLOCKS_MAX)
}

struct Block {
    start: u64,
    len: usize,
    used: u64,
    data: Vec<u8>,
}

/// Up to a fixed number of blocks of one source, least recently used out.
pub(crate) struct Blocks {
    keep: usize,
    tick: u64,
    held: Vec<Block>,
}

impl Blocks {
    pub(crate) fn new(keep: usize) -> Self {
        Self { keep: keep.max(1), tick: 0, held: Vec::new() }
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
            return Block { start: 0, len: 0, used: 0, data: vec![0; BLOCK] };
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
        let mut start = pos - pos % BLOCK as u64;
        // A source that answers short leaves `pos` outside the block just
        // fetched: the next try starts at `pos` itself, as a reader that
        // keeps no alignment would.
        for _ in 0..2 {
            let count = BLOCK.min((length - start) as usize);
            let mut block = self.take();
            let got = fetch(start, count, &mut block.data[..count])?;
            self.put(block, start, got.min(count));
            let n = self.copy(pos, out);
            if n > 0 || got == 0 {
                return Ok(n);
            }
            start = pos;
        }
        Ok(0)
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

    /// The two shapes of a merge and of a rewrite of every page: two ascending
    /// runs far apart read in turn, and one run read backwards, each over a
    /// source of ten blocks. A reader asks the host for each block about once.
    /// No Dart battery sees how often the host is asked below the transport's
    /// own counts, which also include the engine's other reads.
    #[test]
    fn two_ascending_runs_and_a_backward_run_take_one_trip_a_block() {
        for readers in [1, 2, 8, 16] {
            let mut blocks = Blocks::new(blocks_for(readers));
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

            let mut blocks = Blocks::new(blocks_for(readers));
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
        assert_eq!(blocks_for(0), BLOCKS_MAX);
        assert_eq!(blocks_for(1), BLOCKS_MAX);
        assert_eq!(blocks_for(16), BLOCKS_MAX);
        assert_eq!(blocks_for(32), 2);
        assert_eq!(blocks_for(64), 1);
        assert_eq!(blocks_for(1000), 1);
        for readers in 1..=1000 {
            assert!(readers * blocks_for(readers) * BLOCK <= BLOCKS_BUDGET.max(readers * BLOCK));
        }
    }

    #[test]
    fn a_read_across_a_block_boundary_and_the_end_of_the_source_are_exact() {
        let len = 3 * BLOCK as u64 + 17;
        let mut blocks = Blocks::new(2);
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
            let mut blocks = Blocks::new(keep);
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
        let mut blocks = Blocks::new(4);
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
        let mut blocks = Blocks::new(2);
        let mut source = Counted::new(LEN);
        source.short = Some(100);
        let pos = 5_000;
        let mut out = [0u8; 50];
        let n = blocks.read(pos, &mut out, LEN, |o, c, into| source.fetch(o, c, into)).unwrap();
        assert_eq!(&out[..n], &expect(pos, n, LEN)[..]);
        assert!(n > 0 && source.trips <= 2, "{n} bytes in {} trips", source.trips);
    }
}
