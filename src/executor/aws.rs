//! AWS Lambda executor: task spawning delegated to the tokio runtime the
//! Lambda runtime crate already drives.
//!
//! Unlike the wasm adapters there is no single-threaded host to defer to;
//! the handler runs inside the multi-threaded runtime `lambda_http`
//! creates, so `any_spawner`'s tokio executor is the correct scheduling
//! primitive. Leptos 0.8 reactive primitives are `Send` on the server, so
//! tasks migrate across worker threads freely - the same property
//! `leptos_axum` relies on.

use super::{ExecutorError, tokio_spawner};

/// Installs the tokio task spawner as the global executor, once.
///
/// Must be called from inside the tokio runtime - in practice at the top of
/// `main` after `#[tokio::main]` or inside the Lambda handler - before the
/// first request is handled. Calling it after a genuinely different
/// executor was installed returns
/// [`ExecutorError::SpawnerAlreadyInitialized`]; calling it more than once
/// is harmless, as is initialization through another native adapter, since
/// the underlying spawner is the same.
///
/// # Errors
///
/// Returns [`ExecutorError::SpawnerAlreadyInitialized`] when another
/// executor was installed first.
pub fn init_aws_spawner() -> Result<(), ExecutorError> {
    tokio_spawner::init_tokio_spawner()
}
