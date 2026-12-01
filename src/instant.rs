//! `Instant` source selection for request tracing.
//!
//! `std::time::Instant::now` panics on `wasm32-unknown-unknown` because std
//! ships no clock for that target. Request tracing uses `web-time`'s drop-in
//! replacement there and std everywhere else. The re-export keeps the call
//! sites identical on every target.

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub(crate) use std::time::Instant;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub(crate) use web_time::Instant;
