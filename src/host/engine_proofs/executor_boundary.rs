//! A response the executor posts stays the executor's: Dart is handed bytes to
//! copy, never a buffer to free, and the thread's heap figure ends where it
//! began.

use crate::host::heap;
use crate::host::native::executor::post_result;
use allo_isolate::ffi::{DartCObject, DartCObjectType};
use std::sync::Mutex;

/// The port the proof posts to: a post of any other test is not its business.
const PORT: i64 = 0x5EEE_B0DA;

/// The type and bytes of the last message the fake Dart was given.
static SEEN: Mutex<Option<(bool, Vec<u8>)>> = Mutex::new(None);

/// A `Dart_PostCObject` as the VM answers once it has torn its ports down: it
/// drops the message, which runs the finalizer of any external data the message
/// holds, and still answers false, on which the poster runs that finalizer
/// itself (runtime/vm/port.cc, `PortMap::PostMessage` with no port set).
unsafe extern "C" fn dart_shutting_down(port: i64, message: *mut DartCObject) -> bool {
    if port != PORT {
        return true;
    }
    let message = &*message;
    match message.ty {
        DartCObjectType::DartExternalTypedData => {
            let external = message.value.as_external_typed_data;
            (external.callback)(external.data.cast(), external.peer);
            *SEEN.lock().unwrap() = Some((true, Vec::new()));
        },
        DartCObjectType::DartTypedData => {
            let data = message.value.as_typed_data;
            let bytes = std::slice::from_raw_parts(data.values, data.length as usize).to_vec();
            *SEEN.lock().unwrap() = Some((false, bytes));
        },
        _ => {},
    }
    false
}

/// Once a VM has torn its ports down, `Dart_PostCObject` runs the finalizer of
/// the message it drops and still answers false, so a buffer handed to Dart
/// would be freed twice. No Dart battery can observe this: it needs a VM
/// between the end of its ports and its own end, which no test can hold.
#[test]
fn a_response_posted_while_dart_shuts_down_is_freed_once() {
    unsafe { allo_isolate::store_dart_post_cobject(dart_shutting_down) };
    let response: Vec<u8> = (0..=255).cycle().take(1 << 20).collect();
    post_result(PORT, response.clone());
    let (external, seen) = SEEN.lock().unwrap().take().expect("the fake Dart was given the message");
    assert!(!external, "the response was handed over as a buffer for Dart to free");
    assert_eq!(seen, response);
    drop(seen);

    let before = heap::live();
    post_result(PORT, response.clone());
    SEEN.lock().unwrap().take();
    // The fake's copy and the response are both gone, to the allocator's rounding.
    assert!(heap::live().abs_diff(before) <= 4096, "a post left {} bytes", heap::live() as isize - before as isize);
}
