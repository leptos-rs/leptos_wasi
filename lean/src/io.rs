//! Every `wasi:http` call the adapter makes for the incoming request and
//! its response lives in this file.

use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use wasi::{
    http::types::{
        ErrorCode, Fields, IncomingRequest, Method as WasiMethod, OutgoingBody,
        OutgoingResponse, ResponseOutparam,
    },
    io::streams::{OutputStream, StreamError},
};

/// The parts of a request that cost a host call to read.
pub trait Source {
    fn headers(&self) -> HeaderMap;
    fn body(&self) -> Option<Bytes>;
}

pub fn method(request: &IncomingRequest) -> Method {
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

    fn body(&self) -> Option<Bytes> {
        let body = self.consume().ok()?;
        let stream = body.stream().ok()?;
        let mut bytes = Vec::new();
        loop {
            match stream.blocking_read(64 * 1024) {
                Ok(chunk) => bytes.extend_from_slice(&chunk),
                Err(StreamError::Closed) => break,
                Err(StreamError::LastOperationFailed(_)) => return None,
            }
        }
        drop(stream);
        Some(bytes.into())
    }
}

/// Writes one response. `start` sends the head, `write` sends and flushes
/// body bytes, `finish` ends the body.
pub struct Sink {
    out: Option<ResponseOutparam>,
    body: Option<(OutgoingBody, OutputStream)>,
    failed: bool,
}

impl Sink {
    pub fn new(out: ResponseOutparam) -> Self {
        Self {
            out: Some(out),
            body: None,
            failed: false,
        }
    }

    pub fn started(&self) -> bool {
        self.out.is_none()
    }

    pub fn start(&mut self, status: StatusCode, headers: &HeaderMap) {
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
        match prepared {
            Some((response, body, stream)) => {
                ResponseOutparam::set(out, Ok(response));
                self.body = Some((body, stream));
            }
            None => {
                ResponseOutparam::set(out, Err(ErrorCode::InternalError(None)));
                self.failed = true;
            }
        }
    }

    pub fn write(&mut self, bytes: &[u8]) {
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

    /// Ends the body. Without this the host reports a truncated response.
    pub fn finish(&mut self) {
        if let Some((body, stream)) = self.body.take() {
            drop(stream);
            if !self.failed {
                let _ = OutgoingBody::finish(body, None);
            }
        }
    }
}
