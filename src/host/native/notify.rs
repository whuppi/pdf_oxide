//! How a thread of the engine tells the host that a channel has a request.
//!
//! The host is told by a message to a port, never by a call into Dart. A Dart
//! function pointer is dead once its isolate is gone, and calling it when the
//! VM has shut down aborts the process ("GetFfiCallbackMetadata called after
//! shutdown"); a thread cannot know that moment. A post to a port whose
//! isolate or VM is gone is refused, and nothing else happens.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).

/// The wake-up of one channel.
#[derive(Clone, Copy)]
pub struct Notify {
    call: unsafe extern "C" fn(i64),
    arg: i64,
}

impl Notify {
    /// Posts to the host's port `port`.
    pub fn port(port: i64) -> Self {
        Self { call: post_request, arg: port }
    }

    /// Calls `call` instead of posting, for a test that stands in for the
    /// host. `call` must be safe to call from any thread.
    #[cfg(test)]
    pub(crate) fn calling(call: unsafe extern "C" fn(i64)) -> Self {
        Self { call, arg: 0 }
    }

    /// Wakes the host.
    pub(crate) fn ring(self) {
        // Safe: `port` posts, and `calling` asks for a function that any
        // thread may call.
        unsafe { (self.call)(self.arg) }
    }
}

unsafe extern "C" fn post_request(port: i64) {
    // A refused post is an isolate that is gone: nothing waits for the answer.
    allo_isolate::Isolate::new(port).post(0_i64);
}
