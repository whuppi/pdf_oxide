//! Shared I/O buffer capacities for the pdf_manipulator bridge.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).
//!
//! BufReader wraps the host-provided reader to batch small engine reads
//! into fewer cross-boundary calls. BufWriter wraps the host-provided
//! writer to batch the engine's byte-by-byte serialization output.
//! Both sizes match the shared-buffer data capacities so one buffered
//! flush fills exactly one cross-boundary trip.

/// BufReader capacity (64KB) — one shared-buffer read trip.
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
}
