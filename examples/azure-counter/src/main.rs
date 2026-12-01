//! Cloud Run entrypoint: Leptos SSR and server functions, no framework.
//!
//! Static assets never leave the process either: the hydration bundle and
//! stylesheet are embedded into the binary at compile time and served by
//! the handler's static-file callback. Build order therefore matters -
//! `cargo leptos build` must produce `target/site` before the release
//! binary embeds it.

#[cfg(feature = "ssr")]
use azure_counter::app::{App, GetCount, IncrementCount, shell};
#[cfg(feature = "ssr")]
use leptos::config::get_configuration;
#[cfg(feature = "ssr")]
use leptos_wasi::serve::prelude::{Handler, run};

#[cfg(feature = "ssr")]
#[derive(rust_embed::Embed)]
#[folder = "target/site"]
struct Assets;

#[cfg(feature = "ssr")]
fn serve_embedded(path: String) -> Option<leptos_wasi::response::Body> {
    // The callback receives the request path with the `/pkg` prefix already
    // stripped. Everything leptos emits - the hydration bundle and the
    // compiled css - lives under that prefix, so the lookup mirrors
    // target/site/pkg directly.
    let file = Assets::get(&format!("pkg/{path}"))?;
    Some(leptos_wasi::response::Body::Sync(
        file.data.to_vec().into(),
    ))
}

#[cfg(feature = "ssr")]
type ServiceError = Box<dyn std::error::Error + Send + Sync>;

#[cfg(feature = "ssr")]
fn handle(
    leptos_options: leptos::config::LeptosOptions,
) -> impl Fn(
    http::Request<leptos_wasi::serve::Incoming>,
) -> std::pin::Pin<
    Box<
        dyn std::future::Future<
                Output = Result<http::Response<leptos_wasi::response::Body>, ServiceError>,
            > + Send,
    >,
> + Clone
+ Send
+ 'static {
    move |request| {
        let leptos_options = leptos_options.clone();
        Box::pin(async move {
            let handler = Handler::build(request).await?;
            // The static handler is scoped to `/pkg`: a catch-all at the
            // root would shadow the SSR router, which only sees requests
            // no handler claimed.
            let handler = handler
                .static_files_handler("/pkg", serve_embedded)?
                .with_server_fn::<GetCount>()
                .with_server_fn::<IncrementCount>()
                .generate_routes(App)?;
            let response = handler
                .handle_with_context(move || shell(leptos_options.clone()), || {})
                .await?;
            Ok(response)
        })
    }
}

#[cfg(feature = "ssr")]
#[tokio::main]
async fn main() {
    console_error_panic_hook::set_once();
    let conf = get_configuration(None).expect("leptos configuration must load");
    let leptos_options = conf.leptos_options;

    // Cloud Run injects PORT; everything else about the listen address is
    // the container-platform default. 8080 is the local-development
    // fallback, matching what Cloud Run itself uses.
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|port| port.parse().ok())
        .unwrap_or(8080);
    let addr = std::net::SocketAddr::from(([0, 0, 0, 0], port));

    if let Err(error) = run(addr, handle(leptos_options)).await {
        eprintln!("leptos azure-counter failed to serve: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(feature = "ssr"))]
fn main() {}
