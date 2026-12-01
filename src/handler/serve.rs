//! Native HTTP server request handler.
//!
//! The generic server target is the inverse of Lambda in everything that
//! shapes an adapter. Bodies genuinely stream in both directions: hyper
//! hands the request body to the application as it arrives, so the shared
//! ingest path applies its size policy while the bytes flow and the
//! configured read deadline is a real defense against stalled clients,
//! not a formality. Responses stream back out the same way - the rendered
//! body passes to hyper uncollected, so progressive SSR flushing reaches
//! the client on this target exactly as it does on the wasm runtimes.
//!
//! The runtime shape matches the AWS adapter: multi-threaded tokio,
//! `Send` reactive primitives, one task per connection.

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

/// Errors returned by the native server handler.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum HandlerError {
    /// Reading the request body failed for a reason other than the
    /// configured size limit. Size breaches are rejection responses, not
    /// errors. On a streaming target this also covers bodies that never
    /// finished arriving before the configured read deadline.
    #[error("failed to read the request body: {0}")]
    BodyRead(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// Leptos request handler for native HTTP servers.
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
        request: Request<hyper::body::Incoming>,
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
        request: Request<hyper::body::Incoming>,
        config: HandlerConfig,
    ) -> Result<Self, HandlerError> {
        // hyper bodies stream, so the configured read deadline is real: a
        // client that stops sending mid-body must not pin a connection
        // forever. tokio's timer is the deadline source on this target.
        let timeout = config
            .request_body_timeout_ns()
            .map(|ns| tokio::time::sleep(std::time::Duration::from_nanos(ns)));
        let ingested = match timeout {
            Some(expiry) => ingest(request, config, Some(expiry)).await,
            None => {
                ingest(request, config, None::<std::future::Ready<()>>).await
            }
        }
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

    /// Renders and returns the response as a streaming body.
    ///
    /// Unlike the Lambda adapter nothing is collected: hyper serves any
    /// body implementing `http_body::Body`, so the rendered stream passes
    /// through and progressive SSR flushing reaches the client. Static
    /// files registered through the builder are already complete byte
    /// strings inside the same body type.
    ///
    /// For SSR routes and registered server functions, `context` runs after
    /// standard request contexts such as [`http::request::Parts`] have been
    /// installed. This is the only handler hook for request-dependent
    /// application context; route-discovery context is request-independent.
    ///
    /// # Errors
    ///
    /// Rendering cannot currently fail on this target - nothing is
    /// collected the way Lambda requires - so the `Result` is uniform with
    /// the other adapters rather than load-bearing: applications targeting
    /// more than one platform write the same handler chain everywhere.
    pub async fn handle_with_context<IV>(
        self,
        app: impl Fn() -> IV + 'static + Send + Clone,
        context: impl Fn() + 'static + Clone + Send,
    ) -> Result<http::Response<Body>, HandlerError>
    where
        IV: IntoView + 'static,
    {
        Ok(self.core.render(app, context).await.0)
    }
}
