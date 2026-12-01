//! Shared Leptos request handling and runtime-specific WASI HTTP adapters.
//!
//! The submodules follow a request's shape: [`policy`] decides whether it is
//! allowed at all, [`core`] accumulates what will answer it, [`render`] turns
//! that into a response, and [`wasip2`]/[`wasip3`] carry it over the host's
//! own HTTP types. [`builder`] holds the registration methods both previews
//! share.
//!
//! Every item shared across submodules is `pub(super)` - the same access they
//! all had while this was a single file. Keep the tree one level deep: that
//! is what makes `pub(super)` mean `crate::handler` everywhere.

mod builder;
mod core;
mod http_util;
#[cfg(any(
    feature = "wasip3",
    feature = "workers",
    feature = "aws",
    feature = "serve",
    feature = "edge"
))]
mod ingest;
mod policy;
mod render;
mod routes;
mod server_fns;
#[cfg(test)]
mod test_support;
mod trace;

#[cfg(feature = "wasip2")]
pub mod wasip2;
#[cfg(feature = "wasip3")]
pub mod wasip3;
#[cfg(feature = "workers")]
pub mod workers;

#[cfg(feature = "aws")]
pub mod aws;

#[cfg(feature = "edge")]
pub mod edge;

#[cfg(feature = "serve")]
pub mod serve;

// Reached from `crate::request::p2`, which is the only consumer outside
// this module tree; Preview 3 calls it directly from `handler::wasip3`.
pub use core::StaticRequest;
pub(crate) use http_util::accepts_html;
#[cfg(feature = "wasip2")]
pub(crate) use policy::validate_content_length;
pub use policy::{
    DEFAULT_MAX_REQUEST_BODY_SIZE, HandlerConfig, RegistrationError,
    RequestPolicyError,
};
pub use routes::{RouteTable, validate_route_table};
