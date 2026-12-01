//! AWS Lambda executor: task spawning delegated to the tokio runtime the
//! Lambda runtime crate already drives.
//!
//! Unlike the wasm adapters there is no single-threaded host to defer to;
//! the handler runs inside the multi-threaded runtime `lambda_http`
//! creates, so `any_spawner`'s tokio executor is the correct scheduling
//! primitive. Leptos 0.8 reactive primitives are `Send` on the server, so
//! tasks migrate across worker threads freely - the same property
//! `leptos_axum` relies on.

use super::ExecutorError;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InitState {
    Initialized,
    Conflict,
}

static INITIALIZED: OnceLock<InitState> = OnceLock::new();

fn initialize_with(
    state: &OnceLock<InitState>,
    initialize: impl FnOnce() -> Result<(), any_spawner::ExecutorError>,
) -> Result<(), ExecutorError> {
    match state.get_or_init(|| match initialize() {
        Ok(()) => InitState::Initialized,
        Err(_) => InitState::Conflict,
    }) {
        InitState::Initialized => Ok(()),
        InitState::Conflict => Err(ExecutorError::SpawnerAlreadyInitialized),
    }
}

/// Installs the tokio task spawner as the global executor, once.
///
/// Must be called from inside the tokio runtime - in practice at the top of
/// `main` after `#[tokio::main]` or inside the Lambda handler - before the
/// first request is handled. Calling it after any other executor was
/// installed returns [`ExecutorError::SpawnerAlreadyInitialized`]; calling
/// it more than once is harmless.
///
/// # Errors
///
/// Returns [`ExecutorError::SpawnerAlreadyInitialized`] when another
/// executor was installed first.
pub fn init_aws_spawner() -> Result<(), ExecutorError> {
    initialize_with(&INITIALIZED, any_spawner::Executor::init_tokio)
}
