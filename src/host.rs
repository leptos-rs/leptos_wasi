//! Async host I/O for handlers. Each helper waits through [`wait`], so a
//! request only pays for a `poll` when it really has to wait.

pub use crate::exec::{Wait, wait};
use bytes::Bytes;
use std::time::Duration;
use wasi::{
    http::{
        outgoing_handler,
        types::{ErrorCode, IncomingResponse, OutgoingRequest, Scheme},
    },
    io::streams::StreamError,
};

/// Sleeps on the host's monotonic clock.
pub async fn sleep(duration: Duration) {
    let nanos = u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX);
    wait(wasi::clocks::monotonic_clock::subscribe_duration(nanos)).await;
}

/// Sends an outbound request and waits for the response head.
///
/// # Errors
/// The host's error code when the request cannot be sent or fails.
pub async fn send(
    request: OutgoingRequest,
) -> Result<IncomingResponse, ErrorCode> {
    let future = outgoing_handler::handle(request, None)?;
    loop {
        match future.get() {
            Some(result) => {
                return result
                    .map_err(|()| ErrorCode::InternalError(None))
                    .flatten();
            }
            None => wait(future.subscribe()).await,
        }
    }
}

/// Reads a whole response body.
///
/// # Errors
/// `InternalError` when the body cannot be read.
pub async fn read_body(response: IncomingResponse) -> Result<Bytes, ErrorCode> {
    let internal = |()| ErrorCode::InternalError(None);
    let body = response.consume().map_err(internal)?;
    let stream = body.stream().map_err(internal)?;
    let mut bytes = Vec::new();
    loop {
        match stream.read(64 * 1024) {
            Ok(chunk) if chunk.is_empty() => wait(stream.subscribe()).await,
            Ok(chunk) => bytes.extend_from_slice(&chunk),
            Err(StreamError::Closed) => break,
            Err(StreamError::LastOperationFailed(_)) => {
                return Err(ErrorCode::InternalError(None));
            }
        }
    }
    drop(stream);
    drop(body);
    Ok(bytes.into())
}

/// `GET`s a URL and returns its status and body.
///
/// # Errors
/// `HttpRequestUriInvalid` for a URL the host cannot request, or the
/// error from [`send`] or [`read_body`].
pub async fn get(url: &str) -> Result<(u16, Bytes), ErrorCode> {
    let invalid = || ErrorCode::HttpRequestUriInvalid;
    let uri: http::Uri = url.parse().map_err(|_| invalid())?;
    let request = OutgoingRequest::new(wasi::http::types::Fields::new());
    let scheme = match uri.scheme_str() {
        Some("https") => Scheme::Https,
        _ => Scheme::Http,
    };
    request.set_scheme(Some(&scheme)).map_err(|()| invalid())?;
    request
        .set_authority(uri.authority().map(http::uri::Authority::as_str))
        .map_err(|()| invalid())?;
    request
        .set_path_with_query(
            uri.path_and_query().map(http::uri::PathAndQuery::as_str),
        )
        .map_err(|()| invalid())?;
    let response = send(request).await?;
    let status = response.status();
    Ok((status, read_body(response).await?))
}
