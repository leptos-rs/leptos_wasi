//! A shared mailbox that lets the custom host pass a request in and take a
//! ready response out without any host call.
//!
//! The module exports `lean:mailbox`, which returns the mailbox address.
//! Before calling `handle`, the host writes the method and target and sets
//! `state` to [`REQUEST`]. A response whose body is ready is written back
//! as pointers to its encoded headers and body, with `state` set to
//! [`REPLY`]. Everything else goes through `wasi:http` as usual. Other
//! hosts never set `state`, so for them this is one memory read.

use crate::{Output, io::Sink};
use bytes::Bytes;
use http::{HeaderMap, Method, StatusCode};
use std::cell::{Cell, RefCell, UnsafeCell};

/// Layout version, checked by the host.
const VERSION: u32 = 2;
/// Bytes of target the mailbox holds; longer targets use `wasi:http`.
const TARGET_CAPACITY: usize = 4096;
/// Bytes of raw request headers the mailbox holds; larger headers fall back
/// to `wasi:http`.
const HEADERS_CAPACITY: usize = 4096;
/// Bytes of request body the mailbox holds; larger bodies fall back to
/// `wasi:http`.
const BODY_CAPACITY: usize = 8192;
/// `state`: the host wrote a request.
const REQUEST: u32 = 1;
/// `state`: the guest wrote a reply.
const REPLY: u32 = 2;
/// `req_flags`: `req_headers` holds the request's raw header block.
const FLAG_HEADERS: u32 = 1;
/// `req_flags`: `req_body` holds the request's complete body.
const FLAG_BODY: u32 = 2;

/// Request fields passed through the mailbox without `wasi:http` calls.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DirectRequest {
    pub(crate) method: Method,
    pub(crate) target: &'static str,
    pub(crate) headers: Option<&'static [u8]>,
    pub(crate) body: Option<&'static [u8]>,
}

/// Shared with the host; every field is a little-endian `u32` at a fixed
/// offset, followed by the inline request buffers at offset 60. The host
/// writes it only between calls into the guest, so `Cell` is enough.
#[repr(C)]
struct Mailbox {
    version: Cell<u32>,
    state: Cell<u32>,
    method: Cell<u32>,
    target_len: Cell<u32>,
    target_capacity: Cell<u32>,
    status: Cell<u32>,
    headers_ptr: Cell<u32>,
    headers_len: Cell<u32>,
    body_ptr: Cell<u32>,
    body_len: Cell<u32>,
    req_flags: Cell<u32>,
    req_headers_len: Cell<u32>,
    req_headers_capacity: Cell<u32>,
    req_body_len: Cell<u32>,
    req_body_capacity: Cell<u32>,
    target: UnsafeCell<[u8; TARGET_CAPACITY]>,
    req_headers: UnsafeCell<[u8; HEADERS_CAPACITY]>,
    req_body: UnsafeCell<[u8; BODY_CAPACITY]>,
}

struct Shared(Mailbox);

// SAFETY: the guest is single-threaded and the host only touches the
// mailbox between calls into the guest.
unsafe impl Sync for Shared {}

#[expect(
    clippy::cast_possible_truncation,
    clippy::as_conversions,
    reason = "small power-of-two constants; `TryFrom` is not const"
)]
static MAILBOX: Shared = Shared(Mailbox {
    version: Cell::new(VERSION),
    state: Cell::new(0),
    method: Cell::new(0),
    target_len: Cell::new(0),
    target_capacity: Cell::new(TARGET_CAPACITY as u32),
    status: Cell::new(0),
    headers_ptr: Cell::new(0),
    headers_len: Cell::new(0),
    body_ptr: Cell::new(0),
    body_len: Cell::new(0),
    req_flags: Cell::new(0),
    req_headers_len: Cell::new(0),
    req_headers_capacity: Cell::new(HEADERS_CAPACITY as u32),
    req_body_len: Cell::new(0),
    req_body_capacity: Cell::new(BODY_CAPACITY as u32),
    target: UnsafeCell::new([0; TARGET_CAPACITY]),
    req_headers: UnsafeCell::new([0; HEADERS_CAPACITY]),
    req_body: UnsafeCell::new([0; BODY_CAPACITY]),
});

thread_local! {
    /// The last reply's encoded headers and body, kept until the next
    /// request so the host can copy them after `handle` returns.
    static LAST: RefCell<(Vec<u8>, Bytes)> = const {
        RefCell::new((Vec::new(), Bytes::new()))
    };
}

/// The mailbox address, for the host.
#[cfg_attr(target_arch = "wasm32", unsafe(export_name = "lean:mailbox"))]
#[cfg_attr(
    not(target_arch = "wasm32"),
    expect(dead_code, reason = "only exported on wasm32")
)]
extern "C" fn mailbox() -> u32 {
    address(&raw const MAILBOX.0)
}

fn address<T>(ptr: *const T) -> u32 {
    u32::try_from(ptr.addr()).unwrap_or(0)
}

fn len(bytes: &[u8]) -> u32 {
    u32::try_from(bytes.len()).unwrap_or(0)
}

/// The request the host left in the mailbox, if any. Clears `state`.
pub(crate) fn take_request() -> Option<DirectRequest> {
    let mailbox = &MAILBOX.0;
    if mailbox.state.get() != REQUEST {
        return None;
    }
    mailbox.state.set(0);
    // The host copied the last reply before this request; holding it while
    // the next one renders would double the peak memory.
    LAST.with_borrow_mut(|(_, body)| *body = Bytes::new());
    let target_len = usize::try_from(mailbox.target_len.get())
        .ok()
        .filter(|len| *len <= TARGET_CAPACITY)?;
    // SAFETY: the host wrote the target before this call and does not
    // write it again until the next request, after this one is done.
    let target: &'static [u8; TARGET_CAPACITY] =
        unsafe { &*mailbox.target.get() };
    let target = std::str::from_utf8(&target[..target_len]).ok()?;
    let method = match mailbox.method.get() {
        0 => Method::GET,
        1 => Method::HEAD,
        2 => Method::POST,
        3 => Method::PUT,
        4 => Method::DELETE,
        5 => Method::CONNECT,
        6 => Method::OPTIONS,
        7 => Method::TRACE,
        8 => Method::PATCH,
        _ => return None,
    };
    let flags = mailbox.req_flags.get();
    let headers = if flags & FLAG_HEADERS != 0 {
        let len = usize::try_from(mailbox.req_headers_len.get())
            .ok()
            .filter(|len| *len <= HEADERS_CAPACITY)?;
        // SAFETY: the host wrote the headers before this call and does not
        // write them again until the next request, after this one is done.
        let bytes: &'static [u8; HEADERS_CAPACITY] =
            unsafe { &*mailbox.req_headers.get() };
        Some(&bytes[..len])
    } else {
        None
    };
    let body = if flags & FLAG_BODY != 0 {
        let len = usize::try_from(mailbox.req_body_len.get())
            .ok()
            .filter(|len| *len <= BODY_CAPACITY)?;
        // SAFETY: the host wrote the body before this call and does not
        // write it again until the next request, after this one is done.
        let bytes: &'static [u8; BODY_CAPACITY] =
            unsafe { &*mailbox.req_body.get() };
        Some(&bytes[..len])
    } else {
        None
    };
    Some(DirectRequest {
        method,
        target,
        headers,
        body,
    })
}

fn put_reply(status: StatusCode, headers: &HeaderMap, body: Bytes) {
    let mailbox = &MAILBOX.0;
    LAST.with_borrow_mut(|(encoded, kept)| {
        encoded.clear();
        for (name, value) in headers {
            encoded.extend_from_slice(name.as_str().as_bytes());
            encoded.extend_from_slice(b": ");
            encoded.extend_from_slice(value.as_bytes());
            encoded.extend_from_slice(b"\r\n");
        }
        *kept = body;
        mailbox.headers_ptr.set(address(encoded.as_ptr()));
        mailbox.headers_len.set(len(encoded));
        mailbox.body_ptr.set(address(kept.as_ptr()));
        mailbox.body_len.set(len(kept));
    });
    mailbox.status.set(u32::from(status.as_u16()));
    mailbox.state.set(REPLY);
}

/// Sends a ready reply through the mailbox, and anything streamed through
/// `wasi:http`.
pub(crate) struct Direct {
    inner: Sink,
    sent: bool,
}

impl Direct {
    pub(crate) fn new(inner: Sink) -> Self {
        Self { inner, sent: false }
    }

    /// Ends the request. After a mailbox reply the unused outparam is
    /// left to the host instead of costing a drop call.
    pub(crate) fn finish(self) {
        if self.sent {
            self.inner.forget();
        }
    }
}

impl Output for Direct {
    fn started(&self) -> bool {
        self.sent || self.inner.started()
    }
    fn start(&mut self, status: StatusCode, headers: &HeaderMap) {
        self.inner.start(status, headers);
    }
    fn write(&mut self, bytes: &[u8]) {
        self.inner.write(bytes);
    }
    fn end(&mut self) {
        self.inner.finish();
    }
    fn send(&mut self, status: StatusCode, headers: &HeaderMap, body: Bytes) {
        if self.started() {
            return;
        }
        put_reply(status, headers, body);
        self.sent = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderValue;

    fn request(
        method: u32,
        target: &[u8],
        len: u32,
        headers: Option<&[u8]>,
        body: Option<&[u8]>,
    ) {
        let mailbox = &MAILBOX.0;
        // SAFETY: this test is the only code touching the mailbox.
        let bytes = unsafe { &mut *mailbox.target.get() };
        bytes[..target.len()].copy_from_slice(target);
        mailbox.target_len.set(len);
        let mut flags = 0;
        if let Some(h) = headers {
            // SAFETY: this test is the only code touching the mailbox.
            let dst = unsafe { &mut *mailbox.req_headers.get() };
            dst[..h.len()].copy_from_slice(h);
            mailbox.req_headers_len.set(super::len(h));
            flags |= FLAG_HEADERS;
        } else {
            mailbox.req_headers_len.set(0);
        }
        if let Some(b) = body {
            // SAFETY: this test is the only code touching the mailbox.
            let dst = unsafe { &mut *mailbox.req_body.get() };
            dst[..b.len()].copy_from_slice(b);
            mailbox.req_body_len.set(super::len(b));
            flags |= FLAG_BODY;
        } else {
            mailbox.req_body_len.set(0);
        }
        mailbox.req_flags.set(flags);
        mailbox.method.set(method);
        mailbox.state.set(REQUEST);
    }

    #[test]
    fn mailbox_round_trip() {
        let mailbox = &MAILBOX.0;
        request(
            2,
            b"/a?b=1",
            6,
            Some(b"content-type: text/plain\r\n"),
            Some(b"payload"),
        );
        assert_eq!(
            take_request(),
            Some(DirectRequest {
                method: Method::POST,
                target: "/a?b=1",
                headers: Some(b"content-type: text/plain\r\n"),
                body: Some(b"payload"),
            })
        );
        assert_eq!(take_request(), None, "state is cleared after one read");

        // Independent header/body presence flags.
        request(2, b"/only-headers", 13, Some(b"x: 1\r\n"), None);
        assert_eq!(
            take_request(),
            Some(DirectRequest {
                method: Method::POST,
                target: "/only-headers",
                headers: Some(b"x: 1\r\n"),
                body: None,
            })
        );

        let mut headers = HeaderMap::new();
        headers.insert("content-type", HeaderValue::from_static("text/plain"));
        headers.append("set-cookie", HeaderValue::from_static("a=1"));
        headers.append("set-cookie", HeaderValue::from_static("b=2"));
        put_reply(StatusCode::CREATED, &headers, Bytes::from_static(b"hi"));
        assert_eq!(mailbox.state.get(), REPLY);
        assert_eq!(mailbox.status.get(), 201);
        LAST.with_borrow(|(encoded, body)| {
            assert_eq!(
                encoded.as_slice(),
                b"content-type: text/plain\r\nset-cookie: a=1\r\nset-cookie: b=2\r\n"
            );
            assert_eq!(body.as_ref(), b"hi");
        });

        // Unknown methods and oversized targets fall back to `wasi:http`.
        request(99, b"/", 1, None, None);
        assert_eq!(take_request(), None);
        request(0, b"/", 5000, None, None);
        assert_eq!(take_request(), None);
        assert_eq!(mailbox.state.get(), 0);
        LAST.with_borrow(|(_, body)| assert!(body.is_empty(), "released"));
    }
}
