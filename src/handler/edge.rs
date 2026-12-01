//! `WinterCG` edge request handler: Netlify Edge Functions, Vercel Edge
//! Functions, and any other runtime speaking the standard Fetch API.
//!
//! The adapter mirrors the Cloudflare Workers handler because both runtimes
//! are single-threaded wasm isolates hosting the standard web API surface.
//! The difference is the host binding: where Cloudflare ships the `worker`
//! crate, the `WinterCG` target has no vendor crate at all - the conversions
//! between `web_sys` types and `http` types are implemented here directly,
//! with `wasm-streams` bridging the stream orientations. Bodies stream in
//! both directions: request bodies flow through the shared ingest with the
//! size policy and read deadline applied while bytes arrive, and rendered
//! responses pass to the runtime as a `ReadableStream` without collection,
//! so progressive SSR flushing reaches the client.

use super::{
    builder::common_handler_methods,
    core::HandlerCore,
    ingest::{Ingested, ingest},
    policy::{HandlerConfig, RegistrationError, policy_response},
    server_fns::{ReqBody, ResBody},
};
use crate::{__private::ServerWithBody, response::Body};
use bytes::Bytes;
use http::{Request, Uri};
use http_body::Body as _;
use leptos::IntoView;
use server_fn::ServerFn;
use thiserror::Error;

/// Errors returned by the edge handler.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum HandlerError {
    /// Reading the request body failed for a reason other than the
    /// configured size or time limits. Those breaches are rejection
    /// responses, not errors.
    #[error("failed to read the request body: {0}")]
    BodyRead(#[source] Box<dyn std::error::Error + Send + Sync>),

    /// The request itself could not be represented in `http` types: an
    /// unparsable method, URI, or header. JavaScript hands the handler a
    /// `Request` the runtime already accepted, so reaching this is
    /// genuinely unusual.
    #[error("failed to convert the incoming request: {0}")]
    RequestConversion(String),

    /// The rendered response could not be represented as a JavaScript
    /// `Response`: a header the Fetch API forbids, or a stream the runtime
    /// rejected.
    #[error("failed to convert the rendered response: {0}")]
    ResponseConversion(String),
}

/// Copies a JavaScript `Headers` object into an `http` header map.
fn header_map_from_web_sys(
    from: &web_sys::Headers,
    to: &mut http::HeaderMap,
) -> Result<(), HandlerError> {
    use wasm_bindgen::JsCast;
    // The entries iterator always yields [name, value] string pairs per the
    // iteration protocol, and entries() itself does not error.
    for entry in from.entries() {
        let entry = entry.map_err(|error| {
            HandlerError::RequestConversion(format!(
                "headers iteration failed: {}",
                error.as_string().unwrap_or_default()
            ))
        })?;
        let pair: js_sys::Array = entry.unchecked_into();
        let name = pair.get(0).as_string().unwrap_or_default();
        let value = pair.get(1).as_string().unwrap_or_default();
        let name =
            http::HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
                HandlerError::RequestConversion(format!(
                    "unparsable header name: {error}"
                ))
            })?;
        let value = http::HeaderValue::from_str(&value).map_err(|error| {
            HandlerError::RequestConversion(format!(
                "unparsable header value: {error}"
            ))
        })?;
        to.append(name, value);
    }
    Ok(())
}

/// Builds a JavaScript `Headers` object from an `http` header map.
fn web_sys_headers_from_map(
    map: &http::HeaderMap,
) -> Result<web_sys::Headers, HandlerError> {
    let headers = web_sys::Headers::new().map_err(|error| {
        HandlerError::ResponseConversion(format!(
            "Headers construction failed: {}",
            error.as_string().unwrap_or_default()
        ))
    })?;
    for (name, value) in map {
        let value = std::str::from_utf8(value.as_bytes()).map_err(|error| {
            HandlerError::ResponseConversion(format!(
                "non-utf8 header value: {error}"
            ))
        })?;
        headers.append(name.as_str(), value).map_err(|error| {
            HandlerError::ResponseConversion(format!(
                "header append failed: {}",
                error.as_string().unwrap_or_default()
            ))
        })?;
    }
    Ok(headers)
}

/// A `futures::Stream` adapter over an `http_body::Body`, yielding each
/// data frame as a JavaScript `Uint8Array` chunk - the item shape
/// `wasm_streams::ReadableStream::from_stream` expects. The body is pinned
/// at construction so polling needs no pin projection: this crate forbids
/// `unsafe` outright.
struct BodyStream {
    inner: std::pin::Pin<Box<Body>>,
}

impl futures::Stream for BodyStream {
    type Item = Result<wasm_bindgen::JsValue, wasm_bindgen::JsValue>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        use wasm_bindgen::JsCast;
        self.inner.as_mut().poll_frame(cx).map(|frame| match frame {
            None => None,
            Some(Ok(frame)) => match frame.into_data() {
                Ok(bytes) => {
                    let length = u32::try_from(bytes.len())
                        .expect("a single body frame fits in u32");
                    let array = js_sys::Uint8Array::new_with_length(length);
                    array.copy_from(&bytes);
                    Some(Ok(array.unchecked_into()))
                }
                // Trailers carry no bytes the client can use; the stream
                // they rode in on is over either way.
                Err(_) => None,
            },
            Some(Err(_)) => Some(Err(wasm_bindgen::JsValue::from_str(
                "the rendered body stream failed",
            ))),
        })
    }
}

/// Leptos request handler for `WinterCG` edge runtimes.
pub struct Handler {
    core: HandlerCore,
}

impl Handler {
    /// Builds a handler using [`HandlerConfig::default`].
    ///
    /// # Errors
    ///
    /// Returns [`HandlerError::BodyRead`] if the request body cannot be
    /// read, or [`HandlerError::RequestConversion`] if the request cannot
    /// be represented in `http` types. A body that breaches the configured
    /// size or time budget is reported as a rejection response rather than
    /// an error.
    pub async fn build(
        request: web_sys::Request,
    ) -> Result<Self, HandlerError> {
        Self::build_with_config(request, HandlerConfig::default()).await
    }

    /// Builds a handler with an explicit request policy.
    ///
    /// # Errors
    ///
    /// Returns [`HandlerError::BodyRead`] if the request body cannot be
    /// read, or [`HandlerError::RequestConversion`] if the request cannot
    /// be represented in `http` types. A body that breaches `config` is
    /// reported as a rejection response rather than an error.
    pub async fn build_with_config(
        request: web_sys::Request,
        config: HandlerConfig,
    ) -> Result<Self, HandlerError> {
        use futures::StreamExt;
        use http_body_util::StreamBody;
        use wasm_bindgen::JsCast;

        let method: http::Method =
            request.method().parse().map_err(|error| {
                HandlerError::RequestConversion(format!(
                    "unparsable method: {error}"
                ))
            })?;
        let uri: Uri = request.url().parse().map_err(|error| {
            HandlerError::RequestConversion(format!("unparsable url: {error}"))
        })?;
        let mut headers = http::HeaderMap::new();
        header_map_from_web_sys(&request.headers(), &mut headers)?;

        // gloo-timers is millisecond-granular and clamps beyond u32::MAX;
        // shape the budget into what the timer can represent rather than
        // truncating or wrapping it.
        let expiry = config.request_body_timeout_ns().map(|nanoseconds| {
            let millis =
                (nanoseconds / 1_000_000).clamp(1, u64::from(u32::MAX));
            gloo_timers::future::TimeoutFuture::new(
                u32::try_from(millis).unwrap_or(u32::MAX),
            )
        });

        // The Fetch API hands request bodies over as a byte-oriented
        // ReadableStream: wasm-streams iterates it as Uint8Array chunks,
        // which reframe into the shared ingest's streaming body. Bodies
        // genuinely stream - a slow client consumes the read deadline.
        // JsValue errors are not Send, which the ingest boundary cannot
        // accept; they carry nothing beyond their message, so the boundary
        // stringifies them.
        let chunks: std::pin::Pin<
            Box<
                dyn futures::Stream<
                        Item = Result<http_body::Frame<Bytes>, std::io::Error>,
                    >,
            >,
        > = match request.body() {
            Some(stream) => Box::pin(
                wasm_streams::ReadableStream::from_raw(stream.unchecked_into())
                    .into_stream()
                    .map(|chunk| match chunk {
                        Ok(value) => {
                            let array: js_sys::Uint8Array =
                                value.unchecked_into();
                            let mut bytes = vec![0u8; array.length() as usize];
                            array.copy_to(&mut bytes);
                            Ok(http_body::Frame::data(Bytes::from(bytes)))
                        }
                        Err(error) => Err(std::io::Error::other(
                            error.as_string().unwrap_or_else(|| {
                                "request stream failed".to_owned()
                            }),
                        )),
                    }),
            ),
            None => Box::pin(futures::stream::empty()),
        };
        let body = StreamBody::new(chunks);

        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(map) = builder.headers_mut() {
            *map = headers;
        }
        let request = builder.body(body).map_err(|error| {
            HandlerError::RequestConversion(format!(
                "request assembly failed: {error}"
            ))
        })?;

        let ingested = ingest(request, config, expiry)
            .await
            .map_err(HandlerError::BodyRead)?;
        Ok(Self::from_ingested(ingested, config))
    }

    fn from_ingested(ingested: Ingested, config: HandlerConfig) -> Self {
        let core = match ingested {
            Ingested::Collected { parts, body } => {
                HandlerCore::new(Request::from_parts(parts, body), config)
            }
            Ingested::Rejected { parts, policy } => HandlerCore::new(
                Request::from_parts(parts, Bytes::new()),
                config,
            )
            .with_preset(policy_response(&policy), "request_policy"),
        };
        Self { core }
    }

    common_handler_methods!();

    /// Renders and returns the response as a JavaScript `Response` the edge
    /// runtime serves directly.
    ///
    /// The body is never collected: synchronous payloads ship as one chunk
    /// inside the same `ReadableStream` shape streaming SSR produces, so
    /// progressive flushing reaches the client - the property that
    /// distinguishes the isolate runtimes from Lambda's buffered responses.
    ///
    /// For SSR routes and registered server functions, `context` runs after
    /// standard request contexts such as [`http::request::Parts`] have been
    /// installed. This is the only handler hook for request-dependent
    /// application context; route-discovery context is request-independent.
    ///
    /// # Errors
    ///
    /// Returns [`HandlerError::ResponseConversion`] when a response header
    /// cannot cross the Fetch API boundary or the runtime rejects the
    /// response construction.
    pub async fn handle_with_context<IV>(
        self,
        app: impl Fn() -> IV + 'static + Send + Clone,
        context: impl Fn() + 'static + Clone + Send,
    ) -> Result<web_sys::Response, HandlerError>
    where
        IV: IntoView + 'static,
    {
        let response = self.core.render(app, context).await.0;
        let (parts, body) = response.into_parts();

        let headers = web_sys_headers_from_map(&parts.headers)?;
        let init = web_sys::ResponseInit::new();
        init.set_status(parts.status.as_u16());
        init.set_headers(&headers);

        let readable_stream = if http_body::Body::is_end_stream(&body) {
            None
        } else {
            let stream =
                wasm_streams::ReadableStream::from_stream(BodyStream {
                    inner: Box::pin(body),
                });
            Some(stream.into_raw())
        };

        web_sys::Response::new_with_opt_readable_stream_and_init(
            readable_stream.as_ref(),
            &init,
        )
        .map_err(|error| {
            HandlerError::ResponseConversion(format!(
                "response construction failed: {}",
                error.as_string().unwrap_or_default()
            ))
        })
    }
}
