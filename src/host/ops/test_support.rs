// Ops that exist only to let a test drive a failure no real input can reach
// on demand. Built under the `test-support` feature, never in a shipped
// engine; outside the wire contract, so the Dart op enum does not name them.

use crate::host::ops::op_unit;

op_unit!(PANIC, "testPanic", pdf_op_test_panic_anchor, |_ctx| {
    panic!("testPanic: deliberate engine panic")
});

// A stack overflow is the one failure a web worker does not report as a trap.
// Only the web battery calls it: on native it ends the process.
op_unit!(OVERFLOW, "testOverflow", pdf_op_test_overflow_anchor, |_ctx| {
    // The frames must hold nothing in linear memory, or wasm's own stack there
    // runs out first and traps. A call through a pointer read from an atomic
    // keeps the recursion from being turned into a loop.
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    fn dive(n: u64) -> u64 {
        // SAFETY: NEXT only ever holds `dive`, stored below before the first call.
        let again: fn(u64) -> u64 = unsafe { std::mem::transmute(NEXT.load(Relaxed)) };
        again(n.wrapping_add(1)).wrapping_add(n)
    }
    NEXT.store(dive as fn(u64) -> u64 as usize, Relaxed);
    if cfg!(target_arch = "wasm32") {
        std::hint::black_box(dive(0));
    }
    panic!("testOverflow: only the web engine overflows")
});
