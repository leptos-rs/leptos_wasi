//! Cloudflare Workers executor: task spawning delegated to the JavaScript
//! microtask queue.
//!
//! A worker isolate is single-threaded and its host pumps the microtask
//! queue whenever Rust code yields to it, so `wasm_bindgen_futures`
//! `spawn_local` is the correct scheduling primitive. Tasks queued while a
//! response stream is being pulled keep the SSR pipeline moving without any
//! executor thread of our own.

use super::ExecutorError;
use any_spawner::CustomExecutor;
use std::sync::OnceLock;
use worker::wasm_bindgen_futures;

/// A custom executor that delegates Cloudflare Workers tasks to the host's
/// microtask queue.
#[derive(Clone, Copy)]
pub struct WorkersExecutor;

impl CustomExecutor for WorkersExecutor {
    fn spawn(&self, future: any_spawner::PinnedFuture<()>) {
        // A worker isolate never moves work between threads, so a `Send`
        // task is equally valid as a local one.
        wasm_bindgen_futures::spawn_local(future);
    }

    fn spawn_local(&self, future: any_spawner::PinnedLocalFuture<()>) {
        wasm_bindgen_futures::spawn_local(future);
    }

    fn poll_local(&self) {
        // The JavaScript host drives the microtask queue.
    }
}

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

/// Initializes the global task spawner for Cloudflare Workers.
///
/// Repeated calls return the result of the first initialization attempt.
///
/// # Errors
///
/// Returns
/// [`ExecutorError::SpawnerAlreadyInitialized`](crate::ExecutorError::SpawnerAlreadyInitialized)
/// when another global executor was installed before this function's first
/// call.
pub fn init_workers_spawner() -> Result<(), ExecutorError> {
    initialize_with(&INITIALIZED, || {
        any_spawner::Executor::init_local_custom_executor(WorkersExecutor)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn repeated_success_returns_success_without_reinitializing() {
        let state = OnceLock::new();
        let calls = Cell::new(0);
        let first = initialize_with(&state, || {
            calls.set(calls.get() + 1);
            Ok(())
        });
        let second = initialize_with(&state, || {
            calls.set(calls.get() + 1);
            Ok(())
        });

        assert_eq!((first, second, calls.get()), (Ok(()), Ok(()), 1));
    }

    #[test]
    fn repeated_conflict_returns_conflict_without_reinitializing() {
        let state = OnceLock::new();
        let calls = Cell::new(0);
        let first = initialize_with(&state, || {
            calls.set(calls.get() + 1);
            Err(any_spawner::ExecutorError::AlreadySet)
        });
        let second = initialize_with(&state, || {
            calls.set(calls.get() + 1);
            Ok(())
        });

        assert_eq!(
            (first, second, calls.get()),
            (
                Err(ExecutorError::SpawnerAlreadyInitialized),
                Err(ExecutorError::SpawnerAlreadyInitialized),
                1,
            )
        );
    }
}
