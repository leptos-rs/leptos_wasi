//! Cloudflare Workers request handler.
//!
//! The adapter mirrors the WASI Preview 3 handler because both runtimes
//! deliver the request body as an [`http_body::Body`] stream and expect the
//! response as a body stream. The difference is the host: `worker` crate
//! types replace the WASI bindings, the body deadline is a JavaScript timer
//! instead of the monotonic clock, and the rendered response needs no
//! conversion at all - `worker` already accepts any
//! `http::Response<B>` where `B: http_body::Body<Data = Bytes>`, which the
//! crate's own [`Body`] implements.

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
use leptos::IntoView;
use server_fn::ServerFn;
use thiserror::Error;

/// Errors returned by the Cloudflare Workers handler.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum HandlerError {
    /// Reading the request body failed for a reason other than the
    /// configured size or time limits. Those breaches are rejection
    /// responses, not errors.
    #[error("failed to read the request body: {0}")]
    BodyRead(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// Leptos request handler for Cloudflare Workers.
pub struct Handler {
    core: HandlerCore,
}

impl Handler {
    /// Builds a handler using [`HandlerConfig::default`].
    ///
    /// # Errors
    ///
    /// Returns [`HandlerError::BodyRead`] if the request body cannot be
    /// read. A body that breaches the configured size or time budget is
    /// reported as a rejection response rather than an error.
    pub async fn build(
        request: ::worker::HttpRequest,
    ) -> Result<Self, HandlerError> {
        Self::build_with_config(request, HandlerConfig::default()).await
    }

    /// Builds a handler with an explicit request policy.
    ///
    /// # Errors
    ///
    /// Returns [`HandlerError::BodyRead`] if the request body cannot be
    /// read. A body that breaches `config` is reported as a rejection
    /// response rather than an error.
    pub async fn build_with_config(
        request: ::worker::HttpRequest,
        config: HandlerConfig,
    ) -> Result<Self, HandlerError> {
        use http_body_util::BodyExt;

        // worker::Delay is millisecond-granular and wraps beyond i32::MAX
        // milliseconds; clamp the budget into the range the timer can
        // represent rather than truncating or wrapping it.
        let expiry = config.request_body_timeout_ns().map(|nanoseconds| {
            let millis = (nanoseconds / 1_000_000).clamp(1, 2_147_483_647);
            ::worker::Delay::from(std::time::Duration::from_millis(millis))
        });
        // `worker::Error` is not `Send`, which the shared ingest cannot
        // accept. The variants a request stream can raise carry nothing
        // beyond their message, so the boundary stringifies them.
        let (parts, body) = request.into_parts();
        let body =
            body.map_err(|error| std::io::Error::other(error.to_string()));
        let request = Request::from_parts(parts, body);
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

    /// Renders and returns the response as the `http` type the `worker`
    /// crate's fetch event already accepts.
    ///
    /// The body is the crate's own [`Body`]: synchronous payloads carry an
    /// exact size hint, so the worker runtime emits a `Content-Length` and
    /// streams them in one frame, while SSR streams pass through as chunked
    /// JavaScript `ReadableStream` data. Unlike the WASI adapters there is
    /// no host conversion step, so rendering cannot fail here; the worker
    /// runtime performs the final conversion itself.
    ///
    /// For SSR routes and registered server functions, `context` runs after
    /// standard request contexts such as [`http::request::Parts`] have been
    /// installed. This is the only handler hook for request-dependent
    /// application context; route-discovery context is request-independent.
    /// Use it to provide the worker's `worker::Env` to server functions.
    pub async fn handle_with_context<IV>(
        self,
        app: impl Fn() -> IV + 'static + Send + Clone,
        context: impl Fn() + 'static + Clone + Send,
    ) -> http::Response<Body>
    where
        IV: IntoView + 'static,
    {
        self.core.render(app, context).await.0
    }
}
