# Getting started

This guide builds a Leptos app as a `wasi:http` component and serves it with
the custom host. [`examples/islands`](../examples/islands) is the same setup
with islands, split browser wasm and embedded assets.

## Requirements

- Rust, the version pinned in [`rust-toolchain.toml`](../rust-toolchain.toml),
  with the `wasm32-wasip2` target (`rustup target add wasm32-wasip2`).
- [`wasm-tools`](https://github.com/bytecodealliance/wasm-tools) 1.243 or
  later, to extract the core module the custom host runs.
- [`cargo-leptos`](https://github.com/leptos-rs/cargo-leptos) 0.3.13, only if
  the app has a browser build (hydration or islands).
- Wasmtime 50, only to run the component on `wasmtime serve`.

## 1. Create the crate

The server build is a `cdylib` for `wasm32-wasip2`:

```toml
[package]
name = "my-app"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
leptos = { version = "=0.8.22", features = ["ssr"] }
leptos_router = { version = "=0.8.17", features = ["ssr"] }
leptos-wasi-lean = { git = "https://github.com/codeitlikemiley/leptos_wasi", branch = "ultra" }
wasi = "=0.14.7"

# The patched router renders routed pages 11-24% faster. tachys is patched
# for islands-router builds. Both are optional, but use both or neither.
[patch.crates-io]
leptos_router = { git = "https://github.com/codeitlikemiley/leptos_wasi", branch = "ultra" }
tachys = { git = "https://github.com/codeitlikemiley/leptos_wasi", branch = "ultra" }
# Only for apps that use `App::meta`: injects tags with one scan of <head>.
leptos_meta = { git = "https://github.com/codeitlikemiley/leptos_wasi", branch = "ultra" }

[profile.release]
opt-level = 3
lto = "fat"
codegen-units = 1
panic = "abort"
```

The adapter pins exact Leptos versions, because the vendored router is a
patch of `leptos_router` 0.8.17.

## 2. Export the handler

Build the `App` once per component instance and hand every request to it:

```rust
use leptos::prelude::*;
use leptos_router::components::{Route, Router, Routes};
use leptos_router::path;
use leptos_wasi_lean::{App, IncomingRequest, ResponseOutparam};
use wasi::exports::wasi::http::incoming_handler::Guest;

#[server]
async fn add(a: i32, b: i32) -> Result<i32, ServerFnError> {
    Ok(a + b)
}

#[component]
fn Shell() -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <body>
                <Router>
                    <Routes fallback=|| "Not found">
                        <Route path=path!("/") view=|| "Home" />
                    </Routes>
                </Router>
            </body>
        </html>
    }
}

fn app() -> App {
    App::new().server_fn::<Add>().ssr(Shell)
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
```

`App` is a builder. Common calls:

| Call | Effect |
|---|---|
| `.server_fn::<F>()` | Serves a `#[server]` function at its path |
| `.ssr(shell)` | Renders every other `GET` with this shell |
| `.assets("/pkg", Assets::embedded(FILES))` | Serves static files under a prefix |
| `.get("/raw", handler)` | Plain synchronous handler for a path prefix |
| `.cache_ssr(&["/about"])` | Renders a static page once and replays it |
| `.validate_routes()` | Fails at startup on routes the adapter cannot serve |

All of them are described in [adapter.md](adapter.md).

## 3. Build

```sh
cargo build --release --target wasm32-wasip2
```

This produces a component, `target/wasm32-wasip2/release/my_app.wasm`, that
runs on any `wasi:http` host. The custom host runs the core module inside it:

```sh
wasm-tools component unbundle target/wasm32-wasip2/release/my_app.wasm \
  --module-dir core -o core/shell.wasm
```

`core/unbundled-module0.wasm` is the module to serve. `core/shell.wasm` is
not needed.

## 4. Run on the custom host

```sh
git clone -b ultra https://github.com/codeitlikemiley/leptos_wasi
cargo build --release --manifest-path leptos_wasi/host/Cargo.toml
leptos_wasi/host/target/release/lean-wasmtime-host \
  --threads 4 --addr 0.0.0.0:8080 core/unbundled-module0.wasm
```

The defaults are a 30 s limit per request, a 16 MiB body limit and 256 MiB
of memory per instance. Every option is listed in
[custom-host.md](custom-host.md).

Serve browser assets from disk before the guest runs:

```sh
lean-wasmtime-host --assets /pkg=target/site/pkg core/unbundled-module0.wasm
```

## 5. Or run on `wasmtime serve`

```sh
wasmtime serve -S cli --addr 0.0.0.0:8080 \
  target/wasm32-wasip2/release/my_app.wasm
```

`wasmtime serve` is portable to any `wasi:http` host. On the counter page it
does about 36% fewer requests per second than the custom host ([benchmarks](benchmarks.md)).

## Browser build

With hydration or islands, the app is built twice: once for the browser with
`cargo leptos build --release --frontend-only` (add `--split` for `#[lazy]`
code), and once for the server as above. The examples embed `target/site/pkg`
into the server component with a `build.rs` and serve it with
`Assets::embedded`; on the custom host `--assets` is faster.

- [`examples/islands`](../examples/islands): islands, lazy island, split
  wasm, islands router, CSP nonce.
- [`examples/hydrate`](../examples/hydrate): full hydration with nested
  routes and params.

Both have a Playwright browser test.
