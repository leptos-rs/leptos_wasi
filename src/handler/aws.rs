//! AWS Lambda request handler.
//!
//! The Lambda programming model differs from the wasm runtimes in two ways
//! that shape this adapter. First, the event source - API Gateway, an ALB,
//! or a Lambda function URL - has already buffered the request body before
//! the invocation starts, so there is no streaming ingest and no read
//! deadline to enforce: the body converts to bytes eagerly and the shared
//! ingest path applies the size policy to an immediately-ready
//! [`http_body_util::Full`]. Second, Lambda responses are buffered whole
//! before the platform serializes them, so the rendered stream is collected
//! rather than passed through. SSR still produces the same markup and the
//! same hydration data; what is lost is progressive flushing, inherent to
//! the platform rather than to the adapter.
//!
//! Reactive primitives in Leptos 0.8 are `Send` on the server, so rendering
//! inside the multi-threaded runtime `lambda_http` drives is sound - the
//! same property `leptos_axum` relies on.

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
use http_body_util::{BodyExt, Full};
use leptos::IntoView;
use server_fn::ServerFn;
use thiserror::Error;

/// Errors returned by the AWS Lambda handler.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum HandlerError {
    /// Reading the request body failed for a reason other than the
    /// configured size limit. Size breaches are rejection responses, not
    /// errors.
    #[error("failed to read the request body: {0}")]
    BodyRead(#[source] Box<dyn std::error::Error + Send + Sync>),

    /// The rendered response stream failed while being collected. Lambda
    /// responses are buffered whole, so a streaming failure mid-render
    /// cannot become a partial response the way it would on a streaming
    /// host.
    #[error("failed to collect the rendered response body: {0}")]
    ResponseCollect(#[source] throw_error::Error),
}

/// Leptos request handler for AWS Lambda.
pub struct Handler {
    core: HandlerCore,
}

impl Handler {
    /// Builds a handler using [`HandlerConfig::default`].
    ///
    /// # Errors
    ///
    /// Returns [`HandlerError::BodyRead`] if the request body cannot be
    /// read. A body that breaches the configured size limit is reported as
    /// a rejection response rather than an error.
    pub async fn build(
        request: ::lambda_http::Request,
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
        request: ::lambda_http::Request,
        config: HandlerConfig,
    ) -> Result<Self, HandlerError> {
        let (parts, body) = request.into_parts();
        // The platform has already buffered the body; the enum is only a
        // representation split. `Full` is immediately ready, so the shared
        // ingest applies its size policy and no deadline is needed.
        let bytes = match body {
            ::lambda_http::Body::Empty => Bytes::new(),
            ::lambda_http::Body::Text(text) => Bytes::from(text),
            ::lambda_http::Body::Binary(bytes) => Bytes::from(bytes),
            // `lambda_http::Body` is non-exhaustive; a future variant the
            // platform has already buffered still converts eagerly, so
            // treating it as empty matches how an empty unknown body
            // behaves rather than rejecting the request.
            _ => Bytes::new(),
        };
        let request = Request::from_parts(parts, Full::new(bytes));
        let ingested = ingest(request, config, None::<std::future::Ready<()>>)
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

    /// Renders and returns the response in the representation Lambda
    /// expects.
    ///
    /// The rendered stream is collected in full, because the platform
    /// buffers responses before serializing them anyway. Valid UTF-8
    /// payloads become [`lambda_http::Body::Text`] and the rest
    /// [`lambda_http::Body::Binary`]; the bytes reaching the client are
    /// identical either way, the split only chooses the cheaper
    /// serialization.
    ///
    /// For SSR routes and registered server functions, `context` runs after
    /// standard request contexts such as [`http::request::Parts`] have been
    /// installed. This is the only handler hook for request-dependent
    /// application context; route-discovery context is request-independent.
    ///
    /// # Errors
    ///
    /// Returns [`HandlerError::ResponseCollect`] if the rendered stream
    /// fails mid-collection.
    pub async fn handle_with_context<IV>(
        self,
        app: impl Fn() -> IV + 'static + Send + Clone,
        context: impl Fn() + 'static + Clone + Send,
    ) -> Result<http::Response<::lambda_http::Body>, HandlerError>
    where
        IV: IntoView + 'static,
    {
        let response = self.core.render(app, context).await.0;
        let (parts, body) = response.into_parts();
        let collected = body
            .collect()
            .await
            .map_err(HandlerError::ResponseCollect)?
            .to_bytes();
        let body = match String::from_utf8(collected.to_vec()) {
            Ok(text) => ::lambda_http::Body::Text(text),
            Err(_) => ::lambda_http::Body::Binary(collected.to_vec()),
        };
        Ok(http::Response::from_parts(parts, body))
    }
}
