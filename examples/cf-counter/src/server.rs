use leptos::config::get_configuration;
use leptos::prelude::provide_context;
use leptos_wasi::{App, workers::init_workers_spawner};
use std::rc::Rc;

use crate::app::{GetCount, IncrementCount, shell};

fn build_app() -> Result<App, String> {
    let conf = get_configuration(None).map_err(|e| e.to_string())?;
    let leptos_options = conf.leptos_options;
    Ok(App::new()
        .server_fn::<GetCount>()
        .server_fn::<IncrementCount>()
        .meta()
        .ssr(move || shell(leptos_options.clone())))
}

thread_local! {
    static APP: Result<Rc<App>, String> = build_app().map(Rc::new);
}

/// The worker fetch event: Leptos SSR and server functions, no axum.
///
/// Static assets never reach this handler. The `[assets]` section of
/// `wrangler.toml` serves `target/site` directly, so `/pkg/...` hydration
/// files and `/style.css` are answered by the platform.
#[worker::event(fetch)]
async fn fetch(
    req: worker::web_sys::Request,
    env: worker::Env,
    _ctx: worker::Context,
) -> worker::Result<worker::web_sys::Response> {
    console_error_panic_hook::set_once();
    init_workers_spawner().map_err(worker_error)?;

    let app = APP.with(|res| res.clone()).map_err(worker_error)?;

    // `Env` is `Send + Sync` (the isolate is single-threaded), so it can be
    // captured directly; server functions recover it with `use_context`.
    app.handle_web_with_context(req, move || {
        provide_context(env);
    })
    .await
}

fn worker_error(error: impl std::fmt::Display) -> worker::Error {
    worker::Error::RustError(format!("leptos cf-counter error: {error}"))
}
