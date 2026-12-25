//! How a thread of the engine tells the host that a channel has a request.
//!
//! The host is told by a message to a port, never by a call into Dart. A Dart
//! function pointer is dead once its isolate is gone, and calling it when the
//! VM has shut down aborts the process ("GetFfiCallbackMetadata called after
//! shutdown"); a thread cannot know that moment. A post to a port whose
//! isolate or VM is gone is refused, and nothing else happens. A terminate
//! cancels every channel before the host's finalizer returns, so a request is
//! never posted to a host that ended in order; the refused post is the second
//! wall, and it ends the trip.
//!
//! This file is part of the pdf_manipulator host layer (NOT upstream).

/// The wake-up of one channel.
#[derive(Clone, Copy)]
pub enum Notify {
    /// A post to the host's port.
    Port(i64),
    /// A function that stands in for the host, safe to call from any thread.
    #[cfg(test)]
    Call(unsafe extern "C" fn(i64)),
    /// A host whose isolate is gone: it takes no post.
    #[cfg(test)]
    Refusing,
}

impl Notify {
    /// Posts to the host's port `port`.
    pub fn port(port: i64) -> Self {
        Self::Port(port)
    }

    /// Calls `call` instead of posting, for a test that stands in for the
    /// host.
    #[cfg(test)]
    pub(crate) fn calling(call: unsafe extern "C" fn(i64)) -> Self {
        Self::Call(call)
    }

    /// Wakes the host; false when the post was refused, which means nothing
    /// will ever answer.
    pub(crate) fn ring(self) -> bool {
        match self {
            Self::Port(port) => allo_isolate::Isolate::new(port).post(0_i64),
            // Safe: `calling` asks for a function any thread may call.
            #[cfg(test)]
            Self::Call(call) => {
                unsafe { call(0) };
                true
            },
            #[cfg(test)]
            Self::Refusing => false,
        }
    }
}
