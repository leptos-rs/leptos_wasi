//! The lean adapter serving the shared compare app on Cloudflare Workers
//! (`wasm32-unknown-unknown` via `worker` + `workerd`).

#![recursion_limit = "256"]

use compare_app::{GetCount, Hello, IncrementCount, options, shell};
use leptos_wasi_lean::{App, Assets, Hydration, workers::init_workers_spawner};
use std::rc::Rc;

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

#[worker::wasm_bindgen::prelude::wasm_bindgen(wasm_bindgen = worker::wasm_bindgen)]
pub fn fetch(
    req: worker::web_sys::Request,
    _env: worker::Env,
    _ctx: worker::wasm_bindgen::JsValue,
) -> worker::wasm_bindgen::JsValue {
    let _ = init_workers_spawner();
    let app = APP.with(Rc::clone);
    App::handle_web_js(app, req)
}
