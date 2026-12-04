# Custom host

`lean-wasmtime-host` (in [`host/`](../host)) serves apps built with this
adapter on the Wasmtime 50 library, with its own HTTP/1.1 server.

- It calls the guest's `wasi:http/incoming-handler#handle` export on the
  core module directly, and implements the `wasi:http`, `wasi:io`,
  `wasi:clocks` and `wasi:random` imports the adapter uses as plain host
  functions.
- Each worker thread runs a current-thread tokio runtime with its own
  `SO_REUSEPORT` listener and its own pool of guest instances.
- The guest stays sandboxed: Wasmtime bounds-checks its memory and turns
  faults into traps.

It runs only modules whose imports match this adapter. It is not a
general-purpose WASI host.

## Run

```sh
cargo build --release --manifest-path host/Cargo.toml
wasm-tools component unbundle app.wasm --module-dir core -o core/shell.wasm
host/target/release/lean-wasmtime-host --threads 4 \
  --addr 127.0.0.1:8080 core/unbundled-module0.wasm
```

## Options

| Option | Default | Meaning |
|---|---|---|
| `--addr` | `127.0.0.1:8080` | Listen address |
| `--threads` | 4 | Worker threads, each with its own listener and instances |
| `--instances-per-thread` | 64 | Concurrent guest instances per worker |
| `--max-instance-reuse-count` | 20000 | Requests per instance before it is replaced |
| `--max-memory-mib` | 256 | Linear memory limit per instance |
| `--max-body-mib` | 16 | Request body limit (413 above it) |
| `--timeout-ms` | 30000 | Wall-clock limit per request (504) |
| `--read-timeout-ms` | 10000 | A started request must arrive in full within this (408, then close) |
| `--idle-timeout-ms` | 60000 | Close a keep-alive connection idle this long; 0 keeps it open |
| `--assets /prefix=dir` | none | Repeatable; serve files under `prefix` from `dir` before the guest runs |
| `--assets-cache-control` | none | `Cache-Control` value for `--assets` files |
| `--epoch-path /prefix` | none | Repeatable; epoch interruption only for paths under this prefix |
| `--no-epoch` | off | No epoch interruption: faster SSR, but CPU loops can't be stopped |
| `--no-pooling` | off | On-demand allocation instead of the pooling allocator |
| `--static` | off | Answer with a constant and load no wasm (host-only ceiling) |

## Requests

- HTTP/1.1 with keep-alive and `content-length` request bodies.
- Request heads over 64 KiB get 431, chunked request bodies 411 and
  conflicting `Content-Length` 400.
- If the guest polls after writing part of its body, the response switches
  to `transfer-encoding: chunked` and the written part is sent before
  waiting. Streamed `HEAD` responses keep the connection open.

## Instances

- Idle instances are reused per worker up to `--max-instance-reuse-count`.
- With the pooling allocator (the default), memories, tables and fiber
  stacks come from a pool sized for `threads × instances-per-thread`.
- An instance that traps, times out, runs out of memory or returns no
  response is dropped. The client gets 500 or 504 and the next request gets
  a fresh instance.
- If the module exports `lean:mailbox`, the method and target are written
  into it before `handle` runs, and a response that was ready without
  waiting is read back from it, so a buffered request makes no host calls.
  Streamed or waiting responses, request headers and bodies still use the
  `wasi:http` imports. Without the export, or for a target over 4096 bytes,
  the target is copied into guest memory before `handle` instead of through
  a nested `cabi_realloc` call inside the import.

## Timeouts and epoch interruption

The wall-clock timeout fires only when the guest yields. A guest stuck in a
CPU loop is stopped by epoch interruption: Cranelift adds a deadline check at
every function entry and loop header, and the host advances the epoch on a
timer.

These checks cost about 13% on uncached SSR, so there are three settings:

| Setting | CPU loops stopped | Uncached SSR |
|---|---|---|
| Default | Everywhere | Baseline |
| `--epoch-path /api` | Only under `/api` | +13% elsewhere |
| `--no-epoch` | Never | +13% to +16% |

With `--epoch-path`, other paths run on a second engine compiled without the
checks.

## Async imports and outbound HTTP

- `monotonic-clock.subscribe-duration`, `poll`, `outgoing-handler.handle`
  and the incoming-response body stream are async. While a guest waits, its
  worker keeps serving other connections with other instances.
- Outbound requests use reqwest with rustls and the webpki roots. Bad
  certificates come back as `TLS-certificate-error` and unknown hosts as
  `destination-not-found`.
- Outbound requests are GET-style only (no request body or headers), and
  the whole response is buffered before the guest sees it.

## Static assets

`--assets /pkg=target/site/pkg` serves `GET` and `HEAD` under `/pkg`
without calling the guest. The directory is read into memory at startup;
symlinks that lead outside it are skipped, and symlink loops are walked once.
Request paths get the adapter's checks (encoded traversal, backslashes,
control characters, dot segments), and responses carry `Content-Type`,
`Content-Length` and `nosniff`. On the comparison app it serves `counter.js` at 297,796 req/s
on 4 CPUs, against 50,456 for embedded assets under `wasmtime serve`.

## Runtime imports

The host answers a few imports the Rust standard library and Leptos call:

- `wasi:random` seeds the guest's CSPRNG for CSP nonces.
- `wasi:filesystem/preopens` reports no directories, so Leptos'
  `HydrationScripts` manifest lookup fails with `ENOENT` instead of
  trapping.
- Environment, clocks and stderr.

## Limits

- Only modules built with this adapter. Unknown imports trap when called.
- No TLS or HTTP/2 on the server side; put it behind a proxy.
- No chunked request bodies.
- The core module is not portable: it runs only on this host. Keep the
  component for `wasmtime serve`, Spin or other hosts.
