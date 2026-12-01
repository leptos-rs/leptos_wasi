//! AWS Lambda entrypoint: Leptos SSR and server functions, no axum.
//!
//! Static assets never leave the process either: the hydration bundle and
//! stylesheet are embedded into the binary at compile time and served by
//! the handler's static-file callback. Build order therefore matters -
//! `cargo leptos build` must produce `target/site` before
//! `cargo lambda build --release` embeds it.

#[cfg(feature = "ssr")]
use leptos::config::get_configuration;
#[cfg(feature = "ssr")]
use leptos_wasi::aws::prelude::{Handler, init_aws_spawner};

#[cfg(feature = "ssr")]
use aws_counter::app::{App, GetCount, IncrementCount, shell};

#[cfg(feature = "ssr")]
#[derive(rust_embed::Embed)]
#[folder = "target/site"]
struct Assets;

#[cfg(feature = "ssr")]
fn serve_embedded(path: String) -> Option<leptos_wasi::response::Body> {
    // The callback receives the request path with the `/pkg` prefix already
    // stripped. Everything leptos emits - hydration bundle, compiled css,
    // verbatim assets from `public/pkg` - lives under that prefix, so the
    // lookup mirrors target/site/pkg directly.
    let file = Assets::get(&format!("pkg/{path}"))?;
    Some(leptos_wasi::response::Body::Sync(
        file.data.to_vec().into(),
    ))
}

#[cfg(feature = "ssr")]
async fn handle(
    request: lambda_http::Request,
) -> Result<http::Response<lambda_http::Body>, lambda_http::Error> {
    init_aws_spawner().map_err(lambda_error)?;

    let conf = get_configuration(None).map_err(lambda_error)?;
    let leptos_options = conf.leptos_options;

    let handler = Handler::build(request).await.map_err(lambda_error)?;
    // The static handler is scoped to `/pkg`: a catch-all at the root would
    // shadow the SSR router, which only sees requests no handler claimed.
    let handler = handler
        .static_files_handler("/pkg", serve_embedded)
        .map_err(lambda_error)?
        .with_server_fn::<GetCount>()
        .with_server_fn::<IncrementCount>()
        .generate_routes(App)
        .map_err(lambda_error)?;

    handler
        .handle_with_context(move || shell(leptos_options.clone()), || {})
        .await
        .map_err(lambda_error)
}

#[cfg(feature = "ssr")]
fn lambda_error(error: impl std::fmt::Display) -> lambda_http::Error {
    Box::new(std::io::Error::other(format!(
        "leptos aws-counter error: {error}"
    ))) as lambda_http::Error
}

#[cfg(feature = "ssr")]
#[tokio::main]
async fn main() -> Result<(), lambda_http::Error> {
    console_error_panic_hook::set_once();
    lambda_http::run(lambda_http::service_fn(handle)).await
}

#[cfg(not(feature = "ssr"))]
fn main() {}
