# leptos-wasi-lean

A from-scratch Leptos adapter for `wasi:http` Preview 2, designed around the
number of host calls per request. It shares no code with the main crate.

## Design

- **Lazy request.** Only `path-with-query` and `method` are read up front.
  Headers are fetched for requests with a body (or always, with
  `RequestHeaders::Always`); `scheme` and `authority` are never read.
- **One call for response headers.** `fields.from-list`, and no
  `set-status-code` for 200.
- **Buffered body.** One `blocking-write-and-flush` per 4096 bytes instead of
  `check-write` + `write` + `blocking-flush`.
- **No pollables on the fast path.** Futures are polled inline with a guest
  task queue; the host is not asked to wait for anything.
- **Route table built once** per component instance (`thread_local`), with
  exact-match server functions, prefix `GET` handlers, and SSR as fallback.

## Not implemented yet

Futures that need host I/O (outbound HTTP, timers), streaming responses,
response status/headers set from SSR (`ResponseOptions`), `leptos_meta`,
static files, and WASIp3. A stalled future returns 500.

## Build and run

```sh
cargo build --release --target wasm32-wasip2 -p lean-parity
wasmtime serve -S cli=y --max-instance-reuse-count 20000 \
  target/wasm32-wasip2/release/lean_parity.wasm
```

Results are in `RESULTS.md`.
