//! Every `wasi:http` call the adapter makes for the incoming request and
//! its response lives in this file.

use crate::request::{BodyPolicy, Refused};
use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use wasi::{
    clocks::monotonic_clock,
    http::types::{
        ErrorCode, Fields, IncomingRequest, Method as WasiMethod, OutgoingBody,
        OutgoingResponse, ResponseOutparam,
    },
    io::{
        poll,
        streams::{OutputStream, StreamError},
    },
};

/// The parts of a request that cost a host call to read.
pub(crate) trait Source {
    fn headers(&self) -> HeaderMap;
    /// One presence check, without copying the header list.
    fn has_header(&self, name: &str) -> bool {
        self.headers().contains_key(name)
    }
    fn body(&self, policy: BodyPolicy) -> Result<Bytes, Refused>;
}

pub(crate) fn method(request: &IncomingRequest) -> Method {
    match request.method() {
        WasiMethod::Get => Method::GET,
        WasiMethod::Head => Method::HEAD,
        WasiMethod::Post => Method::POST,
        WasiMethod::Put => Method::PUT,
        WasiMethod::Delete => Method::DELETE,
        WasiMethod::Connect => Method::CONNECT,
        WasiMethod::Options => Method::OPTIONS,
        WasiMethod::Trace => Method::TRACE,
        WasiMethod::Patch => Method::PATCH,
        WasiMethod::Other(name) => {
            Method::from_bytes(name.as_bytes()).unwrap_or(Method::GET)
        }
    }
}

impl Source for IncomingRequest {
    fn headers(&self) -> HeaderMap {
        let entries = IncomingRequest::headers(self).entries();
        let mut headers = HeaderMap::with_capacity(entries.len());
        for (name, value) in entries {
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_bytes(&value),
            ) {
                headers.append(name, value);
            }
        }
        headers
    }

    fn has_header(&self, name: &str) -> bool {
        IncomingRequest::headers(self).has(name)
    }

    fn body(&self, policy: BodyPolicy) -> Result<Bytes, Refused> {
        let body = self.consume().map_err(|()| Refused::Failed)?;
        let stream = body.stream().map_err(|()| Refused::Failed)?;
        let deadline = policy.timeout.map(|timeout| {
            let nanos = u64::try_from(timeout.as_nanos()).unwrap_or(u64::MAX);
            monotonic_clock::now().saturating_add(nanos)
        });
        let mut bytes = Vec::new();
        loop {
            // Without a deadline one blocking read per chunk is cheapest.
            let read = match deadline {
                None => stream.blocking_read(64 * 1024),
                Some(_) => stream.read(64 * 1024),
            };
            match read {
                Ok(chunk) if chunk.is_empty() => {
                    if let Some(deadline) = deadline {
                        let ready = stream.subscribe();
                        let timer =
                            monotonic_clock::subscribe_instant(deadline);
                        if !poll::poll(&[&ready, &timer]).contains(&0) {
                            return Err(Refused::TimedOut);
                        }
                    }
                }
                Ok(chunk) => {
                    if bytes.len() + chunk.len() > policy.max_bytes {
                        return Err(Refused::TooLarge);
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Err(StreamError::Closed) => break,
                Err(StreamError::LastOperationFailed(_)) => {
                    return Err(Refused::Failed);
                }
            }
        }
        drop(stream);
        Ok(bytes.into())
    }
}

/// Writes one response. `start` sends the head, `write` sends and flushes
/// body bytes, `finish` ends the body.
pub(crate) struct Sink {
    out: Option<ResponseOutparam>,
    body: Option<(OutgoingBody, OutputStream)>,
    failed: bool,
}

impl Sink {
    pub(crate) fn new(out: ResponseOutparam) -> Self {
        Self {
            out: Some(out),
            body: None,
            failed: false,
        }
    }

    pub(crate) fn started(&self) -> bool {
        self.out.is_none()
    }

    pub(crate) fn start(&mut self, status: StatusCode, headers: &HeaderMap) {
        let Some(out) = self.out.take() else { return };
        let fields: Vec<(String, Vec<u8>)> = headers
            .iter()
            .map(|(name, value)| {
                (name.as_str().to_owned(), value.as_bytes().to_vec())
            })
            .collect();
        let prepared = Fields::from_list(&fields).ok().and_then(|fields| {
            let response = OutgoingResponse::new(fields);
            if status != StatusCode::OK {
                response.set_status_code(status.as_u16()).ok()?;
            }
            let body = response.body().ok()?;
            let stream = body.write().ok()?;
            Some((response, body, stream))
        });
        if let Some((response, body, stream)) = prepared {
            ResponseOutparam::set(out, Ok(response));
            self.body = Some((body, stream));
        } else {
            ResponseOutparam::set(out, Err(ErrorCode::InternalError(None)));
            self.failed = true;
        }
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) {
        let Some((_, stream)) = &self.body else {
            return;
        };
        // `blocking-write-and-flush` takes at most 4096 bytes per call.
        for chunk in bytes.chunks(4096) {
            if self.failed || stream.blocking_write_and_flush(chunk).is_err() {
                self.failed = true;
                return;
            }
        }
    }

    /// Leaves an unused outparam to the host without a drop call.
    pub(crate) fn forget(mut self) {
        std::mem::forget(self.out.take());
    }

    /// Ends the body. Without this the host reports a truncated response.
    pub(crate) fn finish(&mut self) {
        if let Some((body, stream)) = self.body.take() {
            drop(stream);
            if !self.failed {
                let _ = OutgoingBody::finish(body, None);
            }
        }
    }
}
