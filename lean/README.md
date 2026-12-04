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

## Request handling

- **Headers on demand.** `request_header(name)`, `request_headers()` and
  `with_headers(f)` fetch the headers on first use, once per request.
  `provide_parts()` puts `http::request::Parts` in context for every request
  instead, at the cost of the header calls on every request.
- **Body policy.** Bodies over `max_body` (default 16 MiB) are a 413, and an
  invalid or conflicting `Content-Length` is a 400.
  `body_timeout(d)` makes a body that has not fully arrived after `d` a 408;
  it is off by default, because the host is the better place to bound slow
  clients.
- **`HEAD`** is answered as `GET` without a body.
- **404.** The route table is discovered from the shell on the first page
  request; a path no route matches gets the router fallback with 404.
  `validate_routes()` discovers it at startup and reports duplicate routes
  (including params that differ only by name) and `SsrMode::Static` routes,
  which this adapter does not serve; both answer 404.
- **Route modes.** Each route renders in its `ssr=SsrMode::…`:
  - `OutOfOrder` (default) and `PartiallyBlocked`: Suspense fallbacks first,
    resolved parts later as `<template>` plus an inline script with the page
    nonce. Leptos 0.8 treats `PartiallyBlocked` the same way.
  - `InOrder`: the page streams in document order and waits at each
    Suspense.
  - `Async`: one write once everything has loaded, so status and headers set
    by resources still apply.

  `App::mode(mode)` sets the mode for apps without a `<Router>` and for
  unmatched paths. Pages in `cache_ssr` are rendered in order. The mode comes
  from the route lookup the 404 check already does, so it costs nothing.
- **Form redirects.** A successful server function called by an HTML form
  (`Accept: text/html`, a `Referer`, no `Location` of its own) answers 302 to
  the referring path. Every redirect `Location` from a server function is
  reduced to a same-origin path, or `/`.

## Static assets

`App::assets(prefix, assets)` serves `GET` and `HEAD` under `prefix`:

- `Assets::embedded(&[(path, bytes)])`: compiled into the component, no host
  calls.
- `Assets::callback(f)`: `f` receives the normalized path.
- `Assets::dir(root)`: read through `wasi:filesystem` from a preopened
  directory.

The path is percent-decoded once and normalized. Malformed escapes, encoded
`/` or `\`, backslashes, control characters, absolute or drive paths, `.` and
`..` segments, and double-encoded forms of any of these are a 400 before a
source sees them. Responses carry `Content-Type`, `Content-Length` and
`X-Content-Type-Options: nosniff`. `cache_control(value)` and, for embedded
files, `revalidate()` (strong `ETag`, `If-None-Match` answered with 304) are
opt-in. Requests outside the prefix pay nothing; for high asset volume a CDN
or host file server is still the better place.

`Assets::dir` needs a host that provides `wasi:filesystem` (`wasmtime serve
--dir`). The custom host in `wasmtime-host/` does not; it serves directories
itself with `--assets /prefix=dir`, before the guest is called.

## Metadata (`meta` feature)

`App::meta()` injects `leptos_meta` tags (`<Title>`, `<Meta>`, `<Link>`,
`<Stylesheet>`, `<Html>` and `<Body>` attributes) into the page's `<head>`.
The shell renders `<head>` and calls `provide_meta_context()`. Apps without
the feature compile the same page path as before.

## CSP nonce (`nonce` feature)

`App::nonce()` provides a fresh `Nonce` to every rendered page, so
`HydrationScripts` and `use_nonce()` mark inline and preload scripts.
`App::csp(policy)` does the same and sends `Content-Security-Policy` with
each `{nonce}` in `policy` replaced, for example
`"script-src 'self' 'nonce-{nonce}' 'wasm-unsafe-eval'"`. Nonces are 16
bytes from `rand`'s thread RNG (ChaCha12), which reseeds from
`wasi:random` every 64 KiB, so one host call per 4096 pages. Pages in
`cache_ssr` are replayed byte for byte and get no nonce or header.
Leptos 0.8 `HydrationScripts` writes the nonce into `crossorigin`; on pages
with a nonce the adapter rewrites that to `crossorigin="" nonce="…"`.

## Islands and split WASM (`islands` feature)

The `islands` feature passes `leptos/islands` through; islands render like
any other SSR page, and the app renders
`<HydrationScripts options islands=true/>`.
`App::split_manifest(pkg, manifest)` takes the contents of
`__wasm_split_manifest.json` from `cargo leptos build --split` (built with
`hash-files = false`, because Leptos finds hashed names through
`current_exe()`). Each page then collects the `#[lazy]` functions it runs
during SSR and adds `<link rel="preload">` for their chunks and
`<link rel="modulepreload">` for the split loader before `</head>`, with
the page nonce. A page that runs no lazy function gets no extra markup.

`#[island(lazy)]` islands only become lazy in the browser build, so they
add no preload: the browser fetches the island's chunk when it hydrates
an island of that kind, and pages without one never fetch it. This matches
`leptos_axum`.

`HydrationScripts` also tries to read the manifest from
`site-root/pkg` with `std::fs` once per instance. Without a preopened
directory that read fails, which is harmless; the custom host answers
`wasi:filesystem/preopens` with no directories for this reason.

The `islands-router` feature adds Leptos' branch markers to SSR output
and treats a request with an `Islands-Router` header as a client
navigation (`IslandsRouterNavigation` in context); the app renders
`<HydrationScripts options islands=true islands_router=true/>`. The check
is one `fields.has` (3 host calls with the `headers` handle and its drop),
not a copy of the headers, and only on uncached pages; without the
feature it is compiled out. Navigations to an out-of-order route are
rendered in order, so they get no Suspense fallbacks or templates.

The feature is not free: Leptos' branch markers (`<!--bo-TypeId(…)-->`,
formatted per branch) make native SSR about 33% slower (8.3 → 11.0 µs for
the routed bench page), and the inlined router script grows a page by
about 11 KB, 3 more 4 KiB writes. On `examples/islands` the custom host
serves `/` at 54k instead of 70k req/s
(`benchmark/results/phase6-islands-router-ab.csv`). Leptos 0.8's page diff overwrites an island that is the last
child of its parent, so keep a sibling after islands in shared layout.

`examples/islands` is a complete app (lazy island, typed server function,
CSP, embedded `/pkg`, two routes); its README covers the build and the
browser test.

## Request contract

Which layer enforces each limit. Under `wasmtime serve` or another host,
only the adapter column applies; set the host's own limits there.

| Limit | Adapter | Custom host (`wasmtime-host/`) |
|---|---|---|
| Request head size | n/a | 64 KiB, 431 |
| Chunked request body | read like any body | refused, 411 |
| Invalid or conflicting `Content-Length` | 400 | 400 |
| Body size | `max_body`, default 16 MiB, 413 | `--max-body-mib`, default 16, 413 |
| Slow request | `body_timeout(d)`, off, 408 | `--read-timeout-ms`, default 10 s, 408 |
| Idle keep-alive connection | n/a | `--idle-timeout-ms`, default 60 s, closed |
| Time per request | n/a | `--timeout-ms`, default 30 s, 504 |
| CPU loop in the guest | n/a | epoch interruption at the same deadline, 504 |
| Guest memory | n/a | `--max-memory-mib`, default 256; a trap gives 500 |
| Guest trap or panic | n/a | 500; the next request still succeeds |
| A future that can never finish | 500 | n/a |
| Asset paths | traversal and encoding checks, 400 | same checks for `--assets` |
| Server-function redirect targets | reduced to a same-origin path | n/a |

Server functions keep the status they produce: an error is a 500, and a
status set with `use_response()` applies before a no-JS form's success
becomes a redirect. For a form post (`Accept: text/html` and a
`Referer`), `server_fn` itself answers an error with a 302 back to the
form, carrying the error in `__err` for `ActionForm`.

## Tracing (`tracing` feature)

Each request gets a `request` span (`method`, `path` without the query),
a `server_fn` span (`path`) or a `render` span (`mode`), and a `response`
event with the status. The app installs its own subscriber. Without the
feature none of this is compiled.

## Router redirects

`<Redirect>` during SSR answers 302 with the resolved path. The hook is set
once per process in `App::ssr`, through `set_default_server_redirect` in the
patched router, instead of a context per request.

## Tests

`cargo test -p leptos-wasi-lean` runs natively against a fake request and
response sink. `host` and the real sink in `io.rs` are only exercised by the
bench guest under Wasmtime (`/sleep`, `/fetch`, `/slow`, `/old`, `/teapot`).

## Not implemented yet

Streaming request bodies (they are read in full) and WASIp3. A future that
waits on nothing the host knows about returns 500. See `PLAN.md` for the
remaining phases.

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

## Patched tachys

`vendor/tachys` is `tachys` 0.2.19 with one change: with `islands-router`,
each `AnyView` branch marker formatted its `TypeId` into a new `String` on
every render. The vendored copy formats each type once per thread and reuses
it; the marker text is unchanged. Builds without `islands-router` are
unaffected. Routed SSR with `islands-router` (native `ssr_cost`): 10.9 →
9.3 µs/request. Islands example on the custom host (`ab1.sh`, 5 rounds):
`/` +4.1%, `/about` +3.3%. Apps need the same `[patch.crates-io]` entry.
