//! Every `wasi:http` call the adapter makes lives in this file.

use crate::Reply;
use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Method};
use wasi::{
    http::types::{
        ErrorCode, Fields, IncomingRequest, Method as WasiMethod, OutgoingBody,
        OutgoingResponse, ResponseOutparam,
    },
    io::streams::StreamError,
};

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

pub fn read_headers(request: &IncomingRequest) -> HeaderMap {
    let entries = request.headers().entries();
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

pub fn read_body(request: &IncomingRequest) -> Option<Bytes> {
    let body = request.consume().ok()?;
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

pub fn send(out: ResponseOutparam, reply: Reply) {
    let fields: Vec<(String, Vec<u8>)> = reply
        .headers
        .iter()
        .map(|(name, value)| {
            (name.as_str().to_owned(), value.as_bytes().to_vec())
        })
        .collect();
    let prepared = Fields::from_list(&fields).ok().and_then(|fields| {
        let response = OutgoingResponse::new(fields);
        if reply.status != http::StatusCode::OK {
            response.set_status_code(reply.status.as_u16()).ok()?;
        }
        let body = response.body().ok()?;
        let stream = body.write().ok()?;
        Some((response, body, stream))
    });
    let Some((response, body, stream)) = prepared else {
        ResponseOutparam::set(out, Err(ErrorCode::InternalError(None)));
        return;
    };
    ResponseOutparam::set(out, Ok(response));
    let mut ok = true;
    // `blocking-write-and-flush` takes at most 4096 bytes per call.
    for chunk in reply.body.chunks(4096) {
        if stream.blocking_write_and_flush(chunk).is_err() {
            ok = false;
            break;
        }
    }
    drop(stream);
    if ok {
        let _ = OutgoingBody::finish(body, None);
    }
}
