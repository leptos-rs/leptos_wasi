//! Native server executor: task spawning delegated to the tokio runtime the
//! server harness drives.
//!
//! Same foundation as the AWS adapter - `any_spawner`'s tokio executor on
//! the multi-threaded runtime - because the server owns no scheduling
//! constraints of its own.

use super::{ExecutorError, tokio_spawner};

/// Installs the tokio task spawner as the global executor, once.
///
/// [`serve::run`](crate::serve) calls this internally before the first
/// connection is accepted, so applications using the bundled server never
/// call it themselves. It is public for applications that drive their own
/// server loop around [`serve::Handler`](crate::handler::serve::Handler).
/// Calling it more than once, or alongside another native adapter's
/// initializer, is harmless.
///
/// # Errors
///
/// Returns [`ExecutorError::SpawnerAlreadyInitialized`] when a genuinely
/// different executor was installed first.
pub fn init_serve_spawner() -> Result<(), ExecutorError> {
    tokio_spawner::init_tokio_spawner()
}
