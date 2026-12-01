//! Shared tokio spawner initialization for the native-binary adapters.
//!
//! AWS Lambda and the generic HTTP server both run inside a tokio runtime
//! their respective harnesses drive, so both delegate to `any_spawner`'s
//! tokio executor. The initialization static lives here - not in either
//! adapter - because the underlying spawner is one global slot: installing
//! it through one adapter must not make the other's initializer report a
//! conflict when it installs the very same spawner.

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
/// Shared by every native adapter; calling it more than once, through more
/// than one adapter's initializer, is harmless because the underlying
/// executor is the same tokio spawner. The only conflict it reports is a
/// genuinely different executor installed first.
pub(crate) fn init_tokio_spawner() -> Result<(), ExecutorError> {
    initialize_with(&INITIALIZED, any_spawner::Executor::init_tokio)
}
