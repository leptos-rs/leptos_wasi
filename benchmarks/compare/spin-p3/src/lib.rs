//! WASI Preview 3 (`wasi:http/handler@0.3`) server for Spin 4.x and SpinKube.
//! Builds `App` once per Wasm instance and serves concurrent interleaved
//! requests across instance reuse (`--max-instance-reuse-count`).

#![recursion_limit = "256"]

use compare_app::{GetCount, Hello, IncrementCount, options, shell};
use leptos_wasi_lean::{
    App, Assets, Hydration, wasip3::init_wasip3_spawner,
};
use std::rc::Rc;
use wasip3::exports::http::handler::Guest;
use wasip3::http::types::{ErrorCode, Request, Response};

#[cfg(all(not(target_feature = "atomics"), target_family = "wasm"))]
#[global_allocator]
static ALLOCATOR: talc::wasm::WasmDynamicTalc =
    talc::wasm::new_wasm_dynamic_allocator();

include!(concat!(env!("OUT_DIR"), "/pkg.rs"));

fn build_app() -> App {
    let app = App::new()
        .server_fn::<GetCount>()
        .server_fn::<IncrementCount>()
        .server_fn::<Hello>()
        .meta()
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
    app.external_hydration_scripts(&options(), Hydration::IslandsRouter, "")
        .ssr(|| shell(options()))
}

thread_local! {
    static APP: Rc<App> = Rc::new(build_app());
}

struct Server;

impl Guest for Server {
    async fn handle(request: Request) -> Result<Response, ErrorCode> {
        let _ = init_wasip3_spawner();
        let app = APP.with(Rc::clone);
        app.handle_wasip3(request).await
    }
}

wasip3::http::service::export!(Server with_types_in wasip3);
