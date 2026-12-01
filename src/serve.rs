//! Native HTTP server harness for container-shaped platforms.
//!
//! Cloud Run, Azure Container Apps, Fly, a bare VPS - every target that
//! hands the application a port and expects it to listen is the same shape:
//! no wasm, no event envelope, just HTTP. This module bundles the boilerplate
//! those targets share into one harness: install the tokio spawner, bind the
//! listener, serve each connection with hyper, stop accepting on the
//! shutdown signal so the platform's termination grace period belongs to
//! in-flight requests.
//!
//! Applications that need their own listener logic - TLS termination,
//! multiple sockets, integration into an existing server - use
//! [`Handler`](crate::handler::serve::Handler) directly and drive hyper
//! themselves; the harness is convenience, not a cage.

use crate::executor::init_serve_spawner;
use crate::response::Body;
use http::{Request, Response};
use hyper::body::Incoming;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto;
use thiserror::Error;

/// Errors returned by the bundled server harness.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ServeError {
    /// The tokio spawner could not be installed because a different
    /// executor was already initialized.
    #[error("failed to install the tokio spawner: {0}")]
    Spawner(#[from] crate::executor::ExecutorError),

    /// Binding the listen socket failed.
    #[error("failed to bind the listener: {0}")]
    Bind(#[source] std::io::Error),
}

/// Serves `service` on `addr` until the shutdown signal, then stops accepting.
///
/// `service` is called once per request and typically builds a
/// [`Handler`](crate::handler::serve::Handler), registers server functions
/// and routes on it, and renders. Connections already in flight when the
/// signal arrives are left to finish: the process exits only when they do,
/// which is exactly what container platforms expect during their
/// termination grace period. The signal is SIGTERM or SIGINT on unix and
/// Ctrl+C elsewhere, matching what Cloud Run and Kubernetes send.
///
/// # Errors
///
/// Returns [`ServeError::Spawner`] if a different executor was installed
/// first, or [`ServeError::Bind`] if the socket cannot be bound.
pub async fn run<F, Fut, E>(
    addr: impl Into<std::net::SocketAddr>,
    service: F,
) -> Result<(), ServeError>
where
    F: Fn(Request<Incoming>) -> Fut + Clone + Send + 'static,
    Fut: std::future::Future<Output = Result<Response<Body>, E>>
        + Send
        + 'static,
    E: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    init_serve_spawner()?;
    let listener = tokio::net::TcpListener::bind(addr.into())
        .await
        .map_err(ServeError::Bind)?;

    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _peer)) = accepted else {
                    continue;
                };
                let service = service.clone();
                tokio::spawn(async move {
                    let io = TokioIo::new(stream);
                    let service_fn =
                        hyper::service::service_fn(move |request| {
                            let response = service(request);
                            async move {
                                response.await.map(|response| {
                                    response.map(|body| {
                                        // `throw_error::Error` deliberately
                                        // implements no `std::error::Error`,
                                        // which hyper requires of body
                                        // streams; rewrap the failure into
                                        // an io error. A body that fails
                                        // mid-stream kills the connection
                                        // either way, so the representation
                                        // only carries the message.
                                        http_body_util::BodyExt::map_err(
                                            body,
                                            |error| {
                                                std::io::Error::other(
                                                    error.to_string(),
                                                )
                                            },
                                        )
                                    })
                                })
                            }
                        });
                    // A connection-level error - the client vanished, the
                    // protocol was violated - ends that connection only; it
                    // is not a server failure.
                    let _ = auto::Builder::new(TokioExecutor::new())
                        .serve_connection(io, service_fn)
                        .await;
                });
            }
            () = shutdown_signal() => break,
        }
    }
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        // unix SIGTERM is the container-platform shutdown contract; SIGINT
        // covers the interactive Ctrl+C case. Either one ends the accept
        // loop, so listen for both rather than first-one-wins racily.
        use tokio::signal::unix::{SignalKind, signal};
        // Signal registration failing is exotic enough that waiting on
        // ctrl-c alone is the honest fallback either way.
        let Ok(mut term) = signal(SignalKind::terminate()) else {
            let _ = tokio::signal::ctrl_c().await;
            return;
        };
        let Ok(mut int) = signal(SignalKind::interrupt()) else {
            let _ = tokio::signal::ctrl_c().await;
            return;
        };
        tokio::select! {
            _ = term.recv() => {}
            _ = int.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
