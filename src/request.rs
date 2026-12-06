//! The request being handled, readable from server functions and
//! components. Headers and the body cost host calls, so they are fetched
//! on first use and kept for the rest of the request.

#[cfg(feature = "wasi")]
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, StatusCode, header};
#[cfg(feature = "wasi")]
use std::cell::RefCell;
use std::time::Duration;

/// The parts of a request that cost a host call to read.
#[cfg(feature = "wasi")]
pub(crate) trait Source {
    fn headers(&self) -> HeaderMap;
    /// One presence check, without copying the header list.
    fn has_header(&self, name: &str) -> bool {
        self.headers().contains_key(name)
    }
    fn body(&self, policy: BodyPolicy) -> Result<Bytes, Refused>;
}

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

#[cfg(feature = "wasi")]
pub(crate) enum Held {
    Wasi(wasi::http::types::IncomingRequest),
    #[cfg(test)]
    Fake(std::rc::Rc<dyn Source>),
}

#[cfg(feature = "wasi")]
impl Held {
    fn source(&self) -> &dyn Source {
        match self {
            Self::Wasi(request) => request,
            #[cfg(test)]
            Self::Fake(fake) => &**fake,
        }
    }
}

#[cfg(feature = "wasi")]
struct Current {
    held: Held,
    inline_headers: Option<&'static [u8]>,
    inline_body: Option<&'static [u8]>,
    headers: Option<HeaderMap>,
}

#[cfg(feature = "wasi")]
thread_local! {
    static CURRENT: RefCell<Option<Current>> = const { RefCell::new(None) };
}

/// Per-request headers installed on the reactive [`leptos::prelude::Owner`]
/// under `workers` or `wasip3` so concurrent interleaved requests in one
/// instance never share `thread_local!` request state.
#[cfg(any(feature = "workers", feature = "wasip3"))]
#[derive(Clone)]
pub(crate) struct WorkerRequestHeaders(
    pub(crate) std::sync::Arc<LazyWorkerHeaders>,
);

#[cfg(any(feature = "workers", feature = "wasip3"))]
pub(crate) struct LazyWorkerHeaders {
    loaded: std::sync::OnceLock<HeaderMap>,
    #[cfg(all(
        feature = "workers",
        target_arch = "wasm32",
        not(target_feature = "atomics")
    ))]
    raw: Option<SyncWebRequest>,
    #[cfg(all(
        feature = "wasip3",
        target_arch = "wasm32",
        not(target_feature = "atomics")
    ))]
    raw_p3: Option<SyncP3Headers>,
}

#[cfg(all(
    feature = "wasip3",
    target_arch = "wasm32",
    not(target_feature = "atomics")
))]
struct SyncP3Headers(wasip3::http::types::Headers);

#[cfg(all(
    feature = "wasip3",
    target_arch = "wasm32",
    not(target_feature = "atomics")
))]
// SAFETY: `wasm32` without `atomics` is single-threaded; `Owner` context is
// only ever accessed on the same instance thread that received the request.
unsafe impl Send for SyncP3Headers {}

#[cfg(all(
    feature = "wasip3",
    target_arch = "wasm32",
    not(target_feature = "atomics")
))]
// SAFETY: `wasm32` without `atomics` is single-threaded; see `Send` above.
unsafe impl Sync for SyncP3Headers {}

#[cfg(all(
    feature = "workers",
    target_arch = "wasm32",
    not(target_feature = "atomics")
))]
struct SyncWebRequest(worker::web_sys::Request);

#[cfg(all(
    feature = "workers",
    target_arch = "wasm32",
    not(target_feature = "atomics")
))]
// SAFETY: `wasm32` without `atomics` is single-threaded; `Owner` context is
// only ever accessed on the same isolate thread that received the request.
unsafe impl Send for SyncWebRequest {}

#[cfg(all(
    feature = "workers",
    target_arch = "wasm32",
    not(target_feature = "atomics")
))]
// SAFETY: `wasm32` without `atomics` is single-threaded; see `Send` above.
unsafe impl Sync for SyncWebRequest {}

#[cfg(any(feature = "workers", feature = "wasip3"))]
impl LazyWorkerHeaders {
    pub(crate) fn eager(headers: HeaderMap) -> Self {
        let loaded = std::sync::OnceLock::new();
        let _ = loaded.set(headers);
        Self {
            loaded,
            #[cfg(all(
                feature = "workers",
                target_arch = "wasm32",
                not(target_feature = "atomics")
            ))]
            raw: None,
            #[cfg(all(
                feature = "wasip3",
                target_arch = "wasm32",
                not(target_feature = "atomics")
            ))]
            raw_p3: None,
        }
    }

    #[cfg(all(
        feature = "workers",
        target_arch = "wasm32",
        not(target_feature = "atomics")
    ))]
    pub(crate) fn lazy(request: worker::web_sys::Request) -> Self {
        Self {
            loaded: std::sync::OnceLock::new(),
            raw: Some(SyncWebRequest(request)),
            #[cfg(feature = "wasip3")]
            raw_p3: None,
        }
    }

    #[cfg(all(
        feature = "wasip3",
        target_arch = "wasm32",
        not(target_feature = "atomics")
    ))]
    pub(crate) fn lazy_p3(headers: wasip3::http::types::Headers) -> Self {
        Self {
            loaded: std::sync::OnceLock::new(),
            #[cfg(feature = "workers")]
            raw: None,
            raw_p3: Some(SyncP3Headers(headers)),
        }
    }

    pub(crate) fn get(&self) -> &HeaderMap {
        self.loaded.get_or_init(|| {
            #[cfg(all(
                feature = "workers",
                target_arch = "wasm32",
                not(target_feature = "atomics")
            ))]
            if let Some(req) = &self.raw {
                return crate::workers::header_map_from_web_headers(
                    &req.0.headers(),
                );
            }
            #[cfg(all(
                feature = "wasip3",
                target_arch = "wasm32",
                not(target_feature = "atomics")
            ))]
            if let Some(headers) = &self.raw_p3 {
                return crate::wasip3::header_map_from_p3_headers(&headers.0);
            }
            HeaderMap::new()
        })
    }
}

/// Makes `held` the current request until [`end`].
#[cfg(feature = "wasi")]
pub(crate) fn begin(held: Held) {
    begin_direct(held, None, None);
}

/// Makes `held` the current request with optional mailbox-inlined raw
/// headers and body until [`end`].
#[cfg(feature = "wasi")]
pub(crate) fn begin_direct(
    held: Held,
    inline_headers: Option<&'static [u8]>,
    inline_body: Option<&'static [u8]>,
) {
    CURRENT.set(Some(Current {
        held,
        inline_headers,
        inline_body,
        headers: None,
    }));
}

/// Ends the current request and returns it, so it is dropped by the caller.
#[cfg(feature = "wasi")]
pub(crate) fn end() -> Option<Held> {
    CURRENT.take().map(|current| current.held)
}

/// Runs `f` with the request headers, fetching them on first use.
/// Outside a request, `f` sees an empty map.
pub fn with_headers<T>(f: impl FnOnce(&HeaderMap) -> T) -> T {
    #[cfg(any(feature = "workers", feature = "wasip3"))]
    if let Some(headers) =
        leptos::prelude::use_context::<WorkerRequestHeaders>()
    {
        return f(headers.0.get());
    }
    #[cfg(feature = "wasi")]
    {
        let fetched = CURRENT.with_borrow(|current| match current {
            Some(current) if current.headers.is_none() => {
                Some(match current.inline_headers {
                    Some(raw) => parse_raw_headers(raw),
                    None => current.held.source().headers(),
                })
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
    #[cfg(not(feature = "wasi"))]
    {
        f(&HeaderMap::new())
    }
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
/// headers if present, scans inline mailbox headers if available, or else
/// asks the host for this one name only.
#[cfg(feature = "wasi")]
#[cfg_attr(
    not(any(test, feature = "islands-router")),
    expect(dead_code, reason = "only the islands router asks for one header")
)]
pub(crate) fn has_header(name: &str) -> bool {
    CURRENT.with_borrow(|current| match current {
        Some(Current {
            headers: Some(headers),
            ..
        }) => headers.contains_key(name),
        Some(Current {
            inline_headers: Some(raw),
            ..
        }) => raw_has_header(raw, name.as_bytes()),
        Some(current) => current.held.source().has_header(name),
        None => false,
    })
}

/// Whether the headers have been fetched from the host yet.
#[cfg(feature = "wasi")]
pub(crate) fn headers_loaded() -> bool {
    CURRENT.with_borrow(|current| {
        current
            .as_ref()
            .is_some_and(|current| current.headers.is_some())
    })
}

/// Returns an owned `HeaderMap` for a server-function `Request`.
///
/// When headers arrived inline via the mailbox and have not been cached in
/// `CURRENT.headers` yet, parses directly into a fresh `HeaderMap` instead
/// of populating the cache and immediately cloning it.
#[cfg(feature = "wasi")]
pub(crate) fn headers_for_request() -> HeaderMap {
    let inline = CURRENT.with_borrow(|current| match current {
        Some(Current {
            headers: None,
            inline_headers: Some(raw),
            ..
        }) => Some(*raw),
        _ => None,
    });
    match inline {
        Some(raw) => parse_raw_headers(raw),
        None => request_headers(),
    }
}

/// Fast zero-allocation check for whether inline mailbox headers might
/// accept HTML (used to decide whether `forms::apply` needs full headers).
#[cfg(feature = "wasi")]
pub(crate) fn inline_may_accept_html() -> bool {
    CURRENT.with_borrow(|current| match current {
        Some(Current {
            inline_headers: Some(raw),
            ..
        }) => raw.split(|byte| *byte == b'\n').any(|line| {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let Some(colon) = line.iter().position(|byte| *byte == b':') else {
                return false;
            };
            if !line[..colon].eq_ignore_ascii_case(b"accept") {
                return false;
            }
            let value = &line[colon + 1..];
            contains_ascii_ignore_case(value, b"text/html")
                || contains_ascii_ignore_case(value, b"application/xhtml+xml")
        }),
        _ => false,
    })
}

#[cfg(feature = "wasi")]
fn contains_ascii_ignore_case(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

/// Single-pass header parse, `Content-Length` check, `Accept: text/html`
/// probe, and body read for non-GET server functions.
#[cfg(feature = "wasi")]
pub(crate) fn read_post_headers_and_body(
    policy: BodyPolicy,
) -> Result<(HeaderMap, Bytes, bool), Refused> {
    let inline_raw = CURRENT.with_borrow(|current| match current {
        Some(Current {
            headers: None,
            inline_headers: Some(raw),
            ..
        }) => Some(*raw),
        _ => None,
    });
    let Some(raw) = inline_raw else {
        let body = read_body(policy)?;
        let headers = headers_for_request();
        let may_accept_html = inline_may_accept_html();
        return Ok((headers, body, may_accept_html));
    };

    let mut map = HeaderMap::with_capacity(8);
    let mut declared = None;
    let mut may_accept_html = false;
    for line in raw.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some(colon) = line.iter().position(|byte| *byte == b':') else {
            continue;
        };
        let name = &line[..colon];
        let value = &line[colon + 1..];
        let start = value
            .iter()
            .position(|byte| *byte != b' ')
            .unwrap_or(value.len());
        let value_bytes = &value[start..];
        let header_name = if let Some(std_name) = fast_header_name(name) {
            if std_name == header::CONTENT_LENGTH {
                parse_content_length_value(value_bytes, &mut declared)?;
            } else if std_name == header::ACCEPT
                && (contains_ascii_ignore_case(value_bytes, b"text/html")
                    || contains_ascii_ignore_case(
                        value_bytes,
                        b"application/xhtml+xml",
                    ))
            {
                may_accept_html = true;
            }
            std_name
        } else {
            let Ok(parsed) = header::HeaderName::from_bytes(name) else {
                continue;
            };
            parsed
        };
        let Ok(header_value) = HeaderValue::from_bytes(value_bytes) else {
            continue;
        };
        map.append(header_name, header_value);
    }

    if declared.is_some_and(|len| {
        usize::try_from(len).map_or(true, |len| len > policy.max_bytes)
    }) {
        return Err(Refused::TooLarge);
    }
    let body = read_body_unchecked(policy)?;
    Ok((map, body, may_accept_html))
}

/// Checks `Content-Length` against the policy, then reads the body.
#[cfg(feature = "wasi")]
pub(crate) fn read_body(policy: BodyPolicy) -> Result<Bytes, Refused> {
    let inline_raw = CURRENT.with_borrow(|current| match current {
        Some(Current {
            headers: None,
            inline_headers: Some(raw),
            ..
        }) => Some(*raw),
        _ => None,
    });
    let declared = match inline_raw {
        Some(raw) => raw_content_length(raw)?,
        None => with_headers(content_length)?,
    };
    if declared.is_some_and(|len| {
        usize::try_from(len).map_or(true, |len| len > policy.max_bytes)
    }) {
        return Err(Refused::TooLarge);
    }
    read_body_unchecked(policy)
}

#[cfg(feature = "wasi")]
fn read_body_unchecked(policy: BodyPolicy) -> Result<Bytes, Refused> {
    CURRENT.with_borrow(|current| match current {
        Some(Current {
            inline_body: Some(body),
            ..
        }) => {
            if body.len() > policy.max_bytes {
                return Err(Refused::TooLarge);
            }
            // Copy out of the shared mailbox buffer before returning: the
            // host reuses it on the next request.
            Ok(if body.is_empty() {
                Bytes::new()
            } else {
                Bytes::copy_from_slice(body)
            })
        }
        Some(current) => current.held.source().body(policy),
        None => Ok(Bytes::new()),
    })
}

#[cfg(feature = "wasi")]
#[cfg_attr(
    not(any(test, feature = "islands-router")),
    expect(dead_code, reason = "only the islands router asks for one header")
)]
fn raw_has_header(raw: &[u8], name: &[u8]) -> bool {
    raw.split(|byte| *byte == b'\n').any(|line| {
        line.iter()
            .position(|byte| *byte == b':')
            .is_some_and(|colon| line[..colon].eq_ignore_ascii_case(name))
    })
}

#[cfg(feature = "wasi")]
fn raw_content_length(raw: &[u8]) -> Result<Option<u64>, Refused> {
    let mut declared = None;
    for line in raw.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some(colon) = line.iter().position(|byte| *byte == b':') else {
            continue;
        };
        if !line[..colon].eq_ignore_ascii_case(b"content-length") {
            continue;
        }
        let value = &line[colon + 1..];
        let start = value
            .iter()
            .position(|byte| *byte != b' ')
            .unwrap_or(value.len());
        let Ok(value) = HeaderValue::from_bytes(&value[start..]) else {
            continue;
        };
        parse_content_length_value(value.as_bytes(), &mut declared)?;
    }
    Ok(declared)
}

#[cfg(feature = "wasi")]
fn fast_header_name(name: &[u8]) -> Option<header::HeaderName> {
    match name.len() {
        4 if name.eq_ignore_ascii_case(b"host") => Some(header::HOST),
        6 if name.eq_ignore_ascii_case(b"accept") => Some(header::ACCEPT),
        7 if name.eq_ignore_ascii_case(b"referer") => Some(header::REFERER),
        10 if name.eq_ignore_ascii_case(b"user-agent") => {
            Some(header::USER_AGENT)
        }
        12 if name.eq_ignore_ascii_case(b"content-type") => {
            Some(header::CONTENT_TYPE)
        }
        14 if name.eq_ignore_ascii_case(b"content-length") => {
            Some(header::CONTENT_LENGTH)
        }
        _ => None,
    }
}

#[cfg(feature = "wasi")]
fn parse_raw_headers(raw: &[u8]) -> HeaderMap {
    let mut map = HeaderMap::with_capacity(8);
    for line in raw.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some(colon) = line.iter().position(|byte| *byte == b':') else {
            continue;
        };
        let name = &line[..colon];
        let value = &line[colon + 1..];
        let start = value
            .iter()
            .position(|byte| *byte != b' ')
            .unwrap_or(value.len());
        let header_name = fast_header_name(name)
            .or_else(|| header::HeaderName::from_bytes(name).ok());
        if let (Some(name), Ok(value)) =
            (header_name, HeaderValue::from_bytes(&value[start..]))
        {
            map.append(name, value);
        }
    }
    map
}

/// The declared body length. Repeated headers must agree, and each value
/// must be plain decimal digits.
pub(crate) fn content_length(
    headers: &HeaderMap,
) -> Result<Option<u64>, Refused> {
    let mut declared = None;
    for value in headers.get_all(header::CONTENT_LENGTH) {
        parse_content_length_value(value.as_bytes(), &mut declared)?;
    }
    Ok(declared)
}

fn parse_content_length_value(
    bytes: &[u8],
    declared: &mut Option<u64>,
) -> Result<(), Refused> {
    for part in bytes.split(|byte| *byte == b',') {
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
        *declared = Some(len);
    }
    Ok(())
}

#[cfg(all(test, feature = "wasi"))]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    struct PanicSource {
        headers_calls: Cell<usize>,
        has_header_calls: Cell<usize>,
        body_calls: Cell<usize>,
        fallback_headers: HeaderMap,
        fallback_body: Bytes,
    }

    impl PanicSource {
        fn new(fallback_headers: HeaderMap, fallback_body: Bytes) -> Rc<Self> {
            Rc::new(Self {
                headers_calls: Cell::new(0),
                has_header_calls: Cell::new(0),
                body_calls: Cell::new(0),
                fallback_headers,
                fallback_body,
            })
        }
    }

    impl Source for PanicSource {
        fn headers(&self) -> HeaderMap {
            self.headers_calls.set(self.headers_calls.get() + 1);
            self.fallback_headers.clone()
        }
        fn has_header(&self, name: &str) -> bool {
            self.has_header_calls.set(self.has_header_calls.get() + 1);
            self.fallback_headers.contains_key(name)
        }
        fn body(&self, policy: BodyPolicy) -> Result<Bytes, Refused> {
            self.body_calls.set(self.body_calls.get() + 1);
            if self.fallback_body.len() > policy.max_bytes {
                return Err(Refused::TooLarge);
            }
            Ok(self.fallback_body.clone())
        }
    }

    fn fake(source: &Rc<PanicSource>) -> Held {
        let cloned = Rc::clone(source);
        Held::Fake(cloned)
    }

    #[test]
    fn inline_headers_and_body_skip_wasi_source() {
        let source = PanicSource::new(HeaderMap::new(), Bytes::new());
        let raw_headers: &'static [u8] =
            b"Content-Type: application/x-www-form-urlencoded\r\nX-Repeat: one\r\nX-Repeat: two\r\nIslands-Router: true\r\nContent-Length: 4\r\n";
        let raw_body: &'static [u8] = b"a=12";
        begin_direct(fake(&source), Some(raw_headers), Some(raw_body));

        // Zero-alloc scan does not trigger HeaderMap parsing or WASI calls.
        assert!(has_header("islands-router"));
        assert!(!has_header("missing"));
        assert!(!headers_loaded());
        assert_eq!(source.has_header_calls.get(), 0);
        assert_eq!(source.headers_calls.get(), 0);

        // Reading body checks Content-Length without populating CURRENT.headers.
        let body = read_body(BodyPolicy::default()).unwrap();
        assert_eq!(body.as_ref(), b"a=12");
        assert!(!headers_loaded());
        assert!(!inline_may_accept_html());
        assert_eq!(source.headers_calls.get(), 0);
        assert_eq!(source.body_calls.get(), 0);

        // headers_for_request parses directly without caching + cloning.
        let owned = headers_for_request();
        assert_eq!(
            owned.get("content-type").and_then(|v| v.to_str().ok()),
            Some("application/x-www-form-urlencoded")
        );
        assert!(!headers_loaded());

        // Repeated headers are preserved when with_headers caches them.
        let repeats: Vec<_> = with_headers(|h| {
            h.get_all("x-repeat")
                .iter()
                .map(|v| v.to_str().unwrap().to_owned())
                .collect()
        });
        assert!(headers_loaded());
        assert_eq!(repeats, vec!["one", "two"]);

        // Policy limits still apply to inline bodies.
        assert_eq!(
            read_body(BodyPolicy {
                max_bytes: 3,
                timeout: None
            }),
            Err(Refused::TooLarge)
        );
        let _ = end();

        // inline_may_accept_html detects HTML form posts.
        begin_direct(
            fake(&source),
            Some(b"Accept: text/html, application/xhtml+xml\r\n"),
            Some(b""),
        );
        assert!(inline_may_accept_html());
        let _ = end();
    }

    #[test]
    fn inline_body_rejects_bad_content_length_and_falls_back_independently() {
        // Conflicting Content-Length is refused even with inline body.
        let source = PanicSource::new(HeaderMap::new(), Bytes::new());
        begin_direct(
            fake(&source),
            Some(b"content-length: 2\r\ncontent-length: 4\r\n"),
            Some(b"hi"),
        );
        assert_eq!(read_body(BodyPolicy::default()), Err(Refused::BadLength));
        let _ = end();

        // Inline headers + WASI fallback body.
        let source =
            PanicSource::new(HeaderMap::new(), Bytes::from_static(b"large"));
        begin_direct(fake(&source), Some(b"content-length: 5\r\n"), None);
        assert_eq!(
            read_body(BodyPolicy::default()).unwrap().as_ref(),
            b"large"
        );
        assert_eq!(source.headers_calls.get(), 0);
        assert_eq!(source.body_calls.get(), 1);
        let _ = end();

        // WASI fallback headers + inline body.
        let mut fallback = HeaderMap::new();
        fallback.insert(header::CONTENT_LENGTH, HeaderValue::from_static("2"));
        let source = PanicSource::new(fallback, Bytes::new());
        begin_direct(fake(&source), None, Some(b"ok"));
        assert_eq!(read_body(BodyPolicy::default()).unwrap().as_ref(), b"ok");
        assert_eq!(source.headers_calls.get(), 1);
        assert_eq!(source.body_calls.get(), 0);
        let _ = end();
    }
}
