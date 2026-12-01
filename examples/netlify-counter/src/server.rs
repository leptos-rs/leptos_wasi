use leptos::config::get_configuration;
use leptos_wasi::edge::prelude::{Handler, init_edge_spawner};
use wasm_bindgen::prelude::*;

use crate::app::{App, GetCount, IncrementCount, shell};

/// The edge fetch export: Leptos SSR and server functions in one wasm
/// module. The JavaScript glue in `netlify/edge-functions` imports this
/// symbol and forwards the platform's fetch event to it unchanged - both
/// sides speak the standard Fetch API, so the export signature is the
/// whole contract.
///
/// Static assets never reach this handler in production: `netlify.toml`
/// publishes `target/site` to the CDN and the edge function declaration
/// excludes `/pkg/*`, so hydration files are answered before the isolate
/// is even consulted. The local validation harness mimics the same split.
#[wasm_bindgen]
pub async fn fetch(request: web_sys::Request) -> Result<web_sys::Response, JsError> {
    console_error_panic_hook::set_once();
    init_edge_spawner().map_err(js_error)?;

    let conf = get_configuration(None).map_err(js_error)?;
    let leptos_options = conf.leptos_options;

    let handler = Handler::build(request).await.map_err(js_error)?;
    let handler = handler
        .with_server_fn::<GetCount>()
        .with_server_fn::<IncrementCount>()
        .generate_routes(App)
        .map_err(js_error)?;

    handler
        .handle_with_context(move || shell(leptos_options.clone()), || {})
        .await
        .map_err(js_error)
}

fn js_error(error: impl std::fmt::Display) -> JsError {
    JsError::new(&format!("leptos netlify-counter error: {error}"))
}
