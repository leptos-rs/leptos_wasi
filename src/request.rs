//! The request being handled, readable from server functions and
//! components. Headers and the body cost host calls, so they are fetched
//! on first use and kept for the rest of the request.

use crate::io::Source;
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, StatusCode, header};
use std::{cell::RefCell, time::Duration};

/// Limits applied while reading a request body.
#[derive(Clone, Copy, Debug)]
pub struct BodyPolicy {
    /// The largest body accepted, in bytes.
    pub max_bytes: usize,
    /// How long the whole body may take to arrive.
    pub timeout: Option<Duration>,
}

impl Default for BodyPolicy {
    fn default() -> Self {
        Self {
            max_bytes: 16 * 1024 * 1024,
            timeout: None,
        }
    }
}

/// Why a request body was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Refused {
    /// `Content-Length` is malformed or repeated with different values.
    BadLength,
    /// The body is, or grew, larger than [`BodyPolicy::max_bytes`].
    TooLarge,
    /// The body did not arrive within [`BodyPolicy::timeout`].
    TimedOut,
    /// The host failed to deliver the body.
    Failed,
}

impl Refused {
    /// The status the request is answered with.
    pub fn status(self) -> StatusCode {
        match self {
            Self::BadLength | Self::Failed => StatusCode::BAD_REQUEST,
            Self::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Self::TimedOut => StatusCode::REQUEST_TIMEOUT,
        }
    }
}

pub(crate) enum Held {
    Wasi(wasi::http::types::IncomingRequest),
    #[cfg(test)]
    Fake(std::rc::Rc<dyn Source>),
}

impl Held {
    fn source(&self) -> &dyn Source {
        match self {
            Self::Wasi(request) => request,
            #[cfg(test)]
            Self::Fake(fake) => &**fake,
        }
    }
}

struct Current {
    held: Held,
    headers: Option<HeaderMap>,
}

thread_local! {
    static CURRENT: RefCell<Option<Current>> = const { RefCell::new(None) };
}

/// Makes `held` the current request until [`end`].
pub(crate) fn begin(held: Held) {
    CURRENT.set(Some(Current {
        held,
        headers: None,
    }));
}

/// Ends the current request and returns it, so it is dropped by the caller.
pub(crate) fn end() -> Option<Held> {
    CURRENT.take().map(|current| current.held)
}

/// Runs `f` with the request headers, fetching them on first use.
/// Outside a request, `f` sees an empty map.
pub fn with_headers<T>(f: impl FnOnce(&HeaderMap) -> T) -> T {
    let fetched = CURRENT.with_borrow(|current| match current {
        Some(current) if current.headers.is_none() => {
            Some(current.held.source().headers())
        }
        _ => None,
    });
    if let Some(headers) = fetched {
        CURRENT.with_borrow_mut(|current| {
            if let Some(current) = current {
                current.headers = Some(headers);
            }
        });
    }
    // Only shared borrows from here, so `f` may read headers again.
    CURRENT.with_borrow(|current| {
        match current
            .as_ref()
            .and_then(|current| current.headers.as_ref())
        {
            Some(headers) => f(headers),
            None => f(&HeaderMap::new()),
        }
    })
}

/// A copy of the request headers.
pub fn request_headers() -> HeaderMap {
    with_headers(Clone::clone)
}

/// One request header.
pub fn request_header(name: impl header::AsHeaderName) -> Option<HeaderValue> {
    with_headers(|headers| headers.get(name).cloned())
}

/// Whether the request has header `name` (lowercase). Uses the fetched
/// headers if present, or else asks the host for this one name only.
#[cfg_attr(
    not(feature = "islands-router"),
    expect(dead_code, reason = "only the islands router asks for one header")
)]
pub(crate) fn has_header(name: &str) -> bool {
    CURRENT.with_borrow(|current| match current {
        Some(Current {
            headers: Some(headers),
            ..
        }) => headers.contains_key(name),
        Some(current) => current.held.source().has_header(name),
        None => false,
    })
}

/// Whether the headers have been fetched from the host yet.
pub(crate) fn headers_loaded() -> bool {
    CURRENT.with_borrow(|current| {
        current
            .as_ref()
            .is_some_and(|current| current.headers.is_some())
    })
}

/// Checks `Content-Length` against the policy, then reads the body.
pub(crate) fn read_body(policy: BodyPolicy) -> Result<Bytes, Refused> {
    let declared = with_headers(content_length)?;
    if declared.is_some_and(|len| {
        usize::try_from(len).map_or(true, |len| len > policy.max_bytes)
    }) {
        return Err(Refused::TooLarge);
    }
    CURRENT.with_borrow(|current| match current {
        Some(current) => current.held.source().body(policy),
        None => Ok(Bytes::new()),
    })
}

/// The declared body length. Repeated headers must agree, and each value
/// must be plain decimal digits.
pub(crate) fn content_length(
    headers: &HeaderMap,
) -> Result<Option<u64>, Refused> {
    let mut declared = None;
    for value in headers.get_all(header::CONTENT_LENGTH) {
        for part in value.as_bytes().split(|byte| *byte == b',') {
            let part = part.trim_ascii();
            if part.is_empty() || !part.iter().all(u8::is_ascii_digit) {
                return Err(Refused::BadLength);
            }
            let len = std::str::from_utf8(part)
                .ok()
                .and_then(|text| text.parse::<u64>().ok())
                .ok_or(Refused::BadLength)?;
            if declared.is_some_and(|seen| seen != len) {
                return Err(Refused::BadLength);
            }
            declared = Some(len);
        }
    }
    Ok(declared)
}
