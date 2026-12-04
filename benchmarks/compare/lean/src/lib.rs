//! The lean adapter serving the shared compare app, for `wasmtime serve`
//! and the custom Wasmtime host. `/pkg` is embedded by `build.rs`.

#![recursion_limit = "256"]

use compare_app::{GetCount, Hello, IncrementCount, options, shell};
use leptos_wasi_lean::{
    App, Assets, Hydration, IncomingRequest, ResponseOutparam,
};
use wasi::exports::wasi::http::incoming_handler::Guest;

#[cfg(all(not(target_feature = "atomics"), target_family = "wasm"))]
#[global_allocator]
static ALLOCATOR: talc::wasm::WasmDynamicTalc = talc::wasm::new_wasm_dynamic_allocator();

include!(concat!(env!("OUT_DIR"), "/pkg.rs"));

fn app() -> App {
    let app = App::new()
        .server_fn::<GetCount>()
        .server_fn::<IncrementCount>()
        .server_fn::<Hello>()
        .meta()
        // The other servers' integrations give every page a nonce too.
        .nonce()
        .assets("/pkg", Assets::embedded(PKG));
    let manifest = PKG
        .iter()
        .find(|(name, _)| *name == "__wasm_split_manifest.json")
        .and_then(|(_, bytes)| std::str::from_utf8(bytes).ok());
    let app = match manifest {
        Some(manifest) => app.split_manifest("/pkg", manifest),
        None => app,
    };
    // The same props as `<HydrationScripts>` in the shared shell.
    app.external_hydration_scripts(&options(), Hydration::IslandsRouter, "")
        .ssr(|| shell(options()))
}

thread_local! {
    static APP: App = app();
}

struct Server;

impl Guest for Server {
    fn handle(request: IncomingRequest, response: ResponseOutparam) {
        APP.with(|app| app.handle(request, response));
    }
}

wasi::http::proxy::export!(Server with_types_in wasi);
