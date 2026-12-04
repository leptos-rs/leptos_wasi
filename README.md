# leptos_wasi ultra

Leptos on WebAssembly servers at native speed. Two parts:

- **The adapter** (`leptos-wasi-lean`, this crate): runs a Leptos app as a
  `wasi:http` component, using 9 host calls per request, or none on the
  custom host.
- **The custom host** (`host/`): a Wasmtime server built for this adapter.
  It calls the app's handler directly instead of going through the full
  component-model HTTP stack. The app stays sandboxed, with memory limits,
  timeouts and instance recycling.

The same app also runs on any `wasi:http` host, such as `wasmtime serve`.

## Performance

The same Leptos app on five servers: the counter page with a lazy island,
in requests per second. Every server renders the same HTML and serves the same
split browser assets.

| Server | 4 CPUs | 1 CPU |
|---|---:|---:|
| Axum | 33,248 | 8,647 |
| ntex | 32,894 | 8,194 |
| Original leptos_wasi, `wasmtime serve` | 21,379 | 5,536 |
| Lean, `wasmtime serve` | 19,886 | 5,081 |
| Lean, custom host (same-run baseline) | 31,128 | 7,780 |
| Lean, custom host (latest `ultra`, separate run) | **33,725** | **8,514** |

The first five rows come from one same-run comparison before the
[mailbox ABI](docs/optimizations.md#mailbox-no-host-calls-for-ready-responses)
and [one-scan `<head>`](docs/optimizations.md#one-scan-of-head) changes. The
last row is the current custom host after both changes (median of 5 rounds);
the other servers were not re-measured.

Server functions, JSON, static files, latency and memory are covered in
[docs/benchmarks.md](docs/benchmarks.md). A browser recording of the app on
all five servers is on
[PR #57](https://github.com/codeitlikemiley/leptos_wasi/pull/57#issuecomment-7400155872).

## Get started

You need Rust (the version in `rust-toolchain.toml`) with the `wasm32-wasip2`
target, and [`wasm-tools`](https://github.com/bytecodealliance/wasm-tools).

**1. Write the app.** Add the adapter, and patch the router so routed pages
render faster:

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
leptos = { version = "=0.8.22", features = ["ssr"] }
leptos-wasi-lean = { git = "https://github.com/codeitlikemiley/leptos_wasi", branch = "ultra" }
wasi = "=0.14.7"

[patch.crates-io]
leptos_router = { git = "https://github.com/codeitlikemiley/leptos_wasi", branch = "ultra" }
tachys = { git = "https://github.com/codeitlikemiley/leptos_wasi", branch = "ultra" }
# Only for apps that use `App::meta`.
leptos_meta = { git = "https://github.com/codeitlikemiley/leptos_wasi", branch = "ultra" }
```

```rust
use leptos::prelude::*;
use leptos_wasi_lean::{App, IncomingRequest, ResponseOutparam};
use wasi::exports::wasi::http::incoming_handler::Guest;

#[server]
async fn hello() -> Result<String, ServerFnError> {
    Ok("hi".into())
}

fn app() -> App {
    App::new()
        .server_fn::<Hello>()
        .ssr(|| view! { <!DOCTYPE html><html><body><p>"Hello"</p></body></html> })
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

**2. Build it** and extract the core module the custom host runs:

```sh
cargo build --release --target wasm32-wasip2
wasm-tools component unbundle target/wasm32-wasip2/release/my_app.wasm \
  --module-dir core -o core/shell.wasm
```

**3. Run it on the custom host:**

```sh
cargo build --release --manifest-path host/Cargo.toml
host/target/release/lean-wasmtime-host --threads 4 \
  --addr 127.0.0.1:8080 core/unbundled-module0.wasm
```

Or run the component on any `wasi:http` host:

```sh
wasmtime serve -S cli target/wasm32-wasip2/release/my_app.wasm
```

The [examples](examples/) are complete apps with islands, split browser wasm,
hydration, CSP and embedded assets.

## Features

- Server-side rendering with streaming, `<Suspense>` and the route modes
  `OutOfOrder`, `InOrder` and `Async`.
- Server functions, response options, redirects, and no-JS form posts.
- Islands, split browser wasm (`#[lazy]`) and the islands router.
- `leptos_meta`, per-page CSP nonces and `tracing`.
- Static assets: embedded, from a callback or from a directory, with path
  traversal checks.
- Outbound HTTP/HTTPS, timers and streamed responses.
- Request limits: body size, `Content-Length` checks and timeouts.

Each optional feature is off by default, so requests that don't use it don't
pay for it.

## Documentation

| Guide | Contents |
|---|---|
| [Getting started](docs/getting-started.md) | Project setup, building, running, browser assets |
| [Adapter](docs/adapter.md) | Every adapter feature, Cargo feature flags and the request contract |
| [Custom host](docs/custom-host.md) | Options, security limits, instance pool, epoch interruption |
| [Optimizations](docs/optimizations.md) | What makes it fast, with the measured gain of each change |
| [Benchmarks](docs/benchmarks.md) | All results, methodology and how to reproduce them |

## Repository layout

| Path | Contents |
|---|---|
| `src/` | The adapter |
| `host/` | The custom Wasmtime host |
| `vendor/` | Patched `leptos`, `leptos_meta`, `leptos_router` and `tachys` |
| `examples/` | `islands` and `hydrate` example apps |
| `benchmarks/` | Same-app comparison, host benchmarks and the benchmark guest |
| `docs/` | Guides and full benchmark results |

## Limitations

- The custom host only runs apps built with this adapter. It is not a
  general-purpose WASI host.
- Request bodies are read in full before the handler runs; there is no
  streaming request body yet.
- WASIp3 is not supported yet.

## License

MIT
