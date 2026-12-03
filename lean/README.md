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
  task queue. Only when nothing can progress does the guest make one `poll`
  call, shared by every waiting future.
- **Streaming only when waiting.** A response that is ready goes out in one
  write. If the guest has to wait, the head and the body produced so far are
  flushed first, so `<Suspense>` pages and streamed server functions arrive
  in pieces.
- **Route table built once** per component instance (`thread_local`), with
  exact-match server functions, prefix `GET` handlers, and SSR as fallback.

## Host I/O

`host::sleep`, `host::send`, `host::read_body` and `host::get` are futures
over `wasi:clocks` and `wasi:http/outgoing-handler`. Use them from server
functions and resources.

## Response options

`use_response()` works in server functions and components: `set_status`,
`insert_header`, `append_header` (for `set-cookie`) and `redirect`. On a
streamed page they must run before the first flush.

## Tests

`cargo test -p leptos-wasi-lean` runs natively against a fake request and
response sink. `host` and the real sink in `io.rs` are only exercised by the
bench guest under Wasmtime (`/sleep`, `/fetch`, `/slow`, `/old`, `/teapot`).

## Not implemented yet

Streaming request bodies (they are read in full), `leptos_meta`, static
files, and WASIp3. A future that waits on nothing the host knows about
returns 500. Unmatched paths render the router fallback with status 200
unless the fallback sets a status.

## Build and run

```sh
cargo build --release --target wasm32-wasip2 -p lean-parity
wasmtime serve -S cli=y --max-instance-reuse-count 20000 \
  target/wasm32-wasip2/release/lean_parity.wasm
```

Results are in `RESULTS.md`.

## Patched router

`vendor/leptos_router` is `leptos_router` 0.8.17 with a cheaper server render
path (plain URL fast path, no per-route memos or loader futures during SSR).
The workspace uses it through `[patch.crates-io]`; an application that depends
on this crate needs the same patch entry to get the routed-SSR gain. See
`RESULTS.md`, round 5.
