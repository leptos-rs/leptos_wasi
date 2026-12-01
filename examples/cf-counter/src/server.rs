use leptos::config::get_configuration;
use leptos::prelude::provide_context;
use leptos_wasi::workers::prelude::{Handler, init_workers_spawner};

use crate::app::{App, GetCount, IncrementCount, shell};

/// The worker fetch event: Leptos SSR and server functions, no axum.
///
/// Static assets never reach this handler. The `[assets]` section of
/// `wrangler.toml` serves `target/site` directly, so `/pkg/...` hydration
/// files and `/style.css` are answered by the platform.
#[worker::event(fetch)]
async fn fetch(
    req: worker::HttpRequest,
    env: worker::Env,
    _ctx: worker::Context,
) -> worker::Result<http::Response<leptos_wasi::response::Body>> {
    console_error_panic_hook::set_once();
    init_workers_spawner().map_err(worker_error)?;

    let conf = get_configuration(None).map_err(worker_error)?;
    let leptos_options = conf.leptos_options;

    let handler = Handler::build(req).await.map_err(worker_error)?;
    let handler = handler
        .with_server_fn::<GetCount>()
        .with_server_fn::<IncrementCount>()
        .generate_routes(App)
        .map_err(worker_error)?;

    // `Env` is `Send + Sync` (the isolate is single-threaded), so it can be
    // captured directly; server functions recover it with `use_context`.
    let response = handler
        .handle_with_context(move || shell(leptos_options.clone()), move || {
            provide_context(env.clone());
        })
        .await;

    Ok(response)
}

fn worker_error(error: impl std::fmt::Display) -> worker::Error {
    worker::Error::RustError(format!("leptos cf-counter error: {error}"))
}

