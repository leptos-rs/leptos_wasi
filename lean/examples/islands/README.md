# lean-islands

Islands app on the lean adapter: a lazy `#[island(lazy)]` counter that
calls a typed `#[server]` function, a page without islands (`/about`), a
`Toggle` island in the shared nav, the islands router for client-side
navigation, a 404 fallback, a per-page CSP nonce, and the browser build
embedded and served from `/pkg`.

## Build

Needs `cargo-leptos` 0.3.13 and `wasm-tools`.

```sh
# 1. Browser build: target/site/pkg with islands.js, islands.wasm, the
#    lazy chunks, __wasm_split_manifest.json and the split loader.
cargo leptos build --release --split --frontend-only

# 2. Server build: build.rs embeds target/site/pkg (LEAN_ISLANDS_PKG
#    overrides the directory).
cargo build --release --lib --target wasm32-wasip2 \
  --no-default-features --features ssr
```

`src/main.rs` is empty; cargo-leptos only requires a bin target to exist.

## Run

```sh
wasmtime serve -S cli --addr 127.0.0.1:8091 \
  target/wasm32-wasip2/release/lean_islands.wasm

# or the custom host
wasm-tools component unbundle target/wasm32-wasip2/release/lean_islands.wasm \
  --module-dir target/run/core -o target/run/shell.wasm
../../wasmtime-host/target/release/lean-wasmtime-host --threads 2 \
  --addr 127.0.0.1:8090 target/run/core/unbundled-module0.wasm
```

## Browser test

```sh
pip install playwright
python3 browser_test.py http://127.0.0.1:8090              # bundled Chromium
python3 browser_test.py http://127.0.0.1:8091 --cdp http://localhost:9222
```

It checks that `/` renders without JS and sends a nonce CSP, that `/about`
loads the main wasm but no split chunk, that `/` fetches the island's chunk
and the counter increments twice through the server function, and that no
console error (which includes CSP violations) is reported. It then
navigates `/` → `/about` → `/` → back through the islands router and
checks that the document is not reloaded, the `/about` fetch carries
`Islands-Router`, the nav `Toggle` keeps its state, and the counter
rehydrates on return.
