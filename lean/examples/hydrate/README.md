# lean-hydrate

Full hydration (not islands) on the lean adapter with the vendored
`leptos_router`: nested routes with params (`/teams/:team/members/:id`), a
query string, a relative `<A>` link, client-side navigation, a local signal
and a `#[server]` counter. The browser build is embedded and served from
`/pkg`.

## Build

Needs `cargo-leptos` 0.3.13.

```sh
cargo leptos build --release --frontend-only
cargo build --release --lib --target wasm32-wasip2 \
  --no-default-features --features ssr
```

## Run

```sh
wasmtime serve -S cli --addr 127.0.0.1:8093 \
  target/wasm32-wasip2/release/lean_hydrate.wasm
```

or on the custom host:

```sh
wasm-tools component unbundle target/wasm32-wasip2/release/lean_hydrate.wasm \
  --module-dir target/run/core -o target/run/shell.wasm
../../wasmtime-host/target/release/lean-wasmtime-host --threads 2 \
  --addr 127.0.0.1:8092 target/run/core/unbundled-module0.wasm
```

## Browser test

```sh
python3 browser_test.py http://127.0.0.1:8092              # bundled Chromium
python3 browser_test.py http://127.0.0.1:8093 --cdp http://localhost:9222
```

It checks the no-JS render of `/teams/red/members/7?tab=info`, then in one
page: the server-function counter after hydration, `<A>` navigation between
teams and members (params, query, nested outlet), the relative
`members/1` link, a local signal, back/forward, and that the document was
loaded once with no console error. It passes on both hosts.
