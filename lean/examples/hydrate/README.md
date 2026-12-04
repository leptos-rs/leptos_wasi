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

or on the custom host after `wasm-tools component unbundle`, as in
`../islands/README.md`.
