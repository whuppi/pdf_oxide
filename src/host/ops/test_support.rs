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
    #[allow(unconditional_recursion)]
    fn dive(n: u64) -> u64 {
        let frame = std::hint::black_box([n; 64]);
        dive(n + 1).wrapping_add(frame[0])
    }
    if cfg!(target_arch = "wasm32") {
        std::hint::black_box(dive(0));
    }
    panic!("testOverflow: only the web engine overflows")
});
