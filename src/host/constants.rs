//! Shared I/O buffer capacities for the pdf_manipulator bridge.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! BufReader wraps the host-provided reader to batch small engine reads
//! into fewer cross-boundary calls. BufWriter wraps the host-provided
//! writer to batch the engine's byte-by-byte serialization output.
//! Both sizes match the shared-buffer data capacities so one buffered
//! flush fills exactly one cross-boundary trip.

/// The least read window (64KB): the data capacity of a read channel whose
/// source is small or whose job has many sources.
pub const READ_BUF_CAPACITY: usize = 64 * 1024;

/// The bytes the readers of one web job may hold in read windows together:
/// each source's window is a share of it.
pub const READ_WINDOW_BUDGET: usize = 4 * 1024 * 1024;

/// The largest read window of one web source: what the worker serves from a
/// Blob, a copy or a file of its own in one call.
pub const READ_WINDOW_MAX: usize = 1024 * 1024;

/// The read window of each of `sources` sources on web out of `budget` bytes:
/// a share of it between [`READ_BUF_CAPACITY`] and [`READ_WINDOW_MAX`].
pub const fn read_window_in(budget: usize, sources: usize) -> usize {
    let share = budget / if sources == 0 { 1 } else { sources };
    if share < READ_BUF_CAPACITY {
        READ_BUF_CAPACITY
    } else if share > READ_WINDOW_MAX {
        READ_WINDOW_MAX
    } else {
        share
    }
}

/// The read window of each of `sources` sources on web when the whole budget
/// is free. `sources` windows are never more than the budget, except where
/// each takes the least window, `READ_BUF_CAPACITY`.
pub const fn read_window(sources: usize) -> usize {
    read_window_in(READ_WINDOW_BUDGET, sources)
}

/// The window of one source's reads: the source's length rounded up to a power
/// of two, at least [`READ_BUF_CAPACITY`] and at most its share of the budget
/// among `sources` sources ([`read_window`]). A small source is read in one
/// small window, a large one in up to [`READ_WINDOW_MAX`]. The host sizes the
/// read channel from it and the engine reads in the same blocks, so the two
/// sides never disagree on how many bytes a trip carries.
pub const fn source_window(length: u64, sources: usize) -> usize {
    let share = read_window(sources);
    let wanted = if length > READ_WINDOW_MAX as u64 {
        READ_WINDOW_MAX
    } else if length <= READ_BUF_CAPACITY as u64 {
        READ_BUF_CAPACITY
    } else {
        (length as usize).next_power_of_two()
    };
    if wanted < share { wanted } else { share }
}

/// BufWriter capacity (256KB) — one shared-buffer write trip.
pub const WRITE_BUF_CAPACITY: usize = 256 * 1024;

// ── Host I/O status codes (web executor bodies return these from
//    host_read_at / host_write_chunk; Dart mirrors them in
//    web/protocol.dart) ──────────────────────────────────────────

/// Host-side I/O failure (read error, missing source, dead sink).
pub const HOST_IO_ERROR: i32 = -1;

/// Host-side cancellation (job cancel or instance dispose). Mapped
/// to the non-retryable cancelled error — never to a plain failure.
pub const HOST_IO_CANCELLED: i32 = -2;

#[cfg(test)]
mod tests {
    use super::*;

    /// The windows of the sources of one web job hold at most the budget, but
    /// where each of them is the least window; and no window leaves its bounds.
    /// No Dart battery can observe this: the bytes read are the same whatever
    /// the window, and only the allocator counter of the worker sees its size.
    #[test]
    fn the_windows_of_a_job_never_pass_the_budget_but_by_the_least_window() {
        for sources in 1..=1000 {
            let window = read_window(sources);
            assert!((READ_BUF_CAPACITY..=READ_WINDOW_MAX).contains(&window), "{sources}: {window}");
            assert!(
                sources * window <= READ_WINDOW_BUDGET.max(sources * READ_BUF_CAPACITY),
                "{sources} sources of {window} bytes"
            );
        }
        assert_eq!(read_window(0), READ_WINDOW_MAX);
        assert_eq!(read_window(1), READ_WINDOW_MAX);
        assert_eq!(read_window(4), READ_WINDOW_MAX);
        assert_eq!(read_window(64), READ_BUF_CAPACITY);
    }

    /// The window of a source by its length and the sources of its job. The
    /// Dart side mirrors this table (`test/runtime/web/read_window_test.dart`):
    /// a host that sizes its channel differently from the engine's blocks
    /// shortens every trip.
    #[test]
    fn a_source_is_read_in_a_window_its_length_and_the_budget_allow() {
        let table: [(u64, usize, usize); 10] = [
            (0, 1, 65_536),
            (40_000, 1, 65_536),
            (65_536, 1, 65_536),
            (65_537, 1, 131_072),
            (300_000, 2, 524_288),
            (612_000, 1, 1_048_576),
            (150_000_000, 1, 1_048_576),
            (150_000_000, 4, 1_048_576),
            (150_000_000, 15, 279_620),
            (150_000_000, 100, 65_536),
        ];
        for (length, sources, window) in table {
            assert_eq!(source_window(length, sources), window, "{length} bytes, {sources} sources");
        }
    }
}
