# Adapter

`leptos-wasi-lean` runs a Leptos app as a `wasi:http` (Preview 2) component.
It is designed around the number of host calls per request: a buffered `GET`
makes 9, the minimum for reading a request and writing a response through
`wasi:http`. On the [custom host](custom-host.md) it makes none, through a
shared mailbox in guest memory (see
[optimizations](optimizations.md#mailbox-no-host-calls-for-ready-responses)).

## Cargo features

All off by default. A build without a feature compiles none of its code.

| Feature | Adds |
|---|---|
| `meta` | `App::meta()`: `leptos_meta` tags injected into `<head>` |
| `nonce` | `App::nonce()` and `App::csp(policy)`: a CSP nonce per page |
| `islands` | Islands SSR (`leptos/islands`) |
| `islands-router` | Client-side islands navigation; implies `islands` |
| `tracing` | Request, server-function and render spans |
| `external-hydration` | `App::external_hydration_scripts(..)`: the `<HydrationScripts>` bootstrap as a cacheable file instead of inline in every page. Needs the `vendor/leptos` patch |

## Request handling

- **Lazy request.** Only `path-with-query` and `method` are read up front.
  Headers are fetched only for requests with a body, or for every
  server-function request with `request_headers(RequestHeaders::Always)`.
  `scheme` and `authority` are never read.
- **Headers on demand.** `request_header(name)`, `request_headers()` and
  `with_headers(f)` fetch the headers the first time one of them is called in
  a request. `provide_parts()` puts `http::request::Parts` in context for
  code written against other integrations, at the cost of the header calls on
  every request.
- **Body policy.** Bodies over `max_body` (default 16 MiB) get 413. An
  invalid or conflicting `Content-Length` gets 400. `body_timeout(d)` gives
  408 to a body that has not arrived after `d`; it is off by default because
  the host is the better place to bound slow clients.
- **`HEAD`** is answered like `GET`, without the body.
- **404.** The route table is discovered from the shell on the first page
  request. A path no route matches gets the router fallback with 404.

## Routing

- **Route modes.** Each route renders in its `ssr=SsrMode::…`:
  - `OutOfOrder` (the default) and `PartiallyBlocked`: Suspense fallbacks
    first, resolved parts later.
  - `InOrder`: streams in document order and waits at each Suspense.
  - `Async`: one write after everything has loaded, so status and headers
    set by resources still apply.

  `App::mode(mode)` sets the mode for apps without a `<Router>` and for
  unmatched paths. The mode comes from the route lookup the 404 check already
  does, so it costs nothing extra.
- **`validate_routes()`** discovers the table at startup and reports
  duplicate routes (including params that differ only by name) and
  `SsrMode::Static` routes, which this adapter does not serve.
- **`<Redirect>`** during SSR answers 302 with the resolved path.

## Server functions

- Registered with `App::server_fn::<F>()` and matched by exact path and
  method.
- `use_response()` works in server functions and components:
  `set_status`, `insert_header`, `append_header` (for `set-cookie`) and
  `redirect`. On a streamed page they must run before the first flush.
- **No-JS forms.** A successful server function called by an HTML form
  (`Accept: text/html`, a `Referer`, no `Location` of its own) answers 302
  back to the form. A status set with `use_response()` is kept. Errors
  redirect back with the error in `__err` for `ActionForm`.
- Every redirect `Location` from a server function is reduced to a
  same-origin path, or `/`.

## Host I/O

`host::sleep`, `host::send`, `host::read_body` and `host::get` are futures
over `wasi:clocks` and `wasi:http/outgoing-handler`, for server functions and
resources.

Futures are polled inside the guest. When nothing can make progress, the
guest makes one `poll` call shared by every waiting future, and first flushes
whatever body it has produced. A response that is ready without waiting goes
out in one write; a slow one streams.

## Static assets

`App::assets(prefix, assets)` serves `GET` and `HEAD` under `prefix`:

| Source | Use |
|---|---|
| `Assets::embedded(&[(path, bytes)])` | Compiled into the component; no host calls |
| `Assets::callback(f)` | `f` receives the normalized path |
| `Assets::dir(root)` | Read through `wasi:filesystem` from a preopened directory |

- The path is percent-decoded once and normalized. Malformed escapes,
  encoded `/` or `\`, backslashes, control characters, absolute or drive
  paths, `.` and `..` segments, and double-encoded forms of these all get 400
  before a source sees them.
- Responses carry `Content-Type`, `Content-Length` and
  `X-Content-Type-Options: nosniff`.
- `cache_control(value)` and, for embedded files, `revalidate()` (a strong
  `ETag`, with `If-None-Match` answered by 304) are opt-in.
- Requests outside the prefix pay nothing.

The custom host has no `wasi:filesystem`; it serves directories itself with
`--assets /prefix=dir`, before the guest runs.

## Metadata (`meta`)

`App::meta()` injects `leptos_meta` tags (`<Title>`, `<Meta>`, `<Link>`,
`<Stylesheet>`, `<Html>` and `<Body>` attributes) into the page's `<head>`.
The shell renders `<head>` with `<MetaTags />` and calls
`provide_meta_context()`. Pages are delivered after one extra executor tick,
with no extra host call.

## CSP nonce (`nonce`)

`App::nonce()` gives every rendered page a fresh `Nonce`, so
`HydrationScripts` and `use_nonce()` mark inline and preload scripts.
`App::csp(policy)` also sends `Content-Security-Policy` with each `{nonce}`
replaced, for example `"script-src 'self' 'nonce-{nonce}' 'wasm-unsafe-eval'"`.

- Nonces come from `rand`'s thread RNG, which reseeds from `wasi:random`
  once per 4096 pages.
- Pages in `cache_ssr` are replayed byte for byte and get no nonce.
- Leptos 0.8 `HydrationScripts` writes the nonce into `crossorigin`; the
  adapter rewrites that to `crossorigin="" nonce="…"`. Only the `<head>` is
  scanned.

## Islands and split wasm (`islands`, `islands-router`)

- Islands render like any other SSR page, with
  `<HydrationScripts options islands=true/>` in the shell.
- `App::split_manifest(pkg, manifest)` takes `__wasm_split_manifest.json`
  from `cargo leptos build --split`. Each page then adds
  `<link rel="preload">` for the `#[lazy]` chunks it ran during SSR and
  `<link rel="modulepreload">` for the split loader. A page that runs no lazy
  function gets no extra markup.
- `#[island(lazy)]` islands are only lazy in the browser build. The browser
  fetches their chunk when it hydrates one, as with `leptos_axum`.
- `islands-router` adds Leptos' branch markers and treats a request with an
  `Islands-Router` header as a client navigation. The header check is one
  `fields.has`, only on uncached pages.
- Leptos 0.8's page diff overwrites an island that is the last child of its
  parent, so keep a sibling after islands in a shared layout.

The branch markers make pages about 33% slower to render
([optimizations](optimizations.md#islands-router)), so enable
`islands-router` only if the app navigates client-side.

## Tracing (`tracing`)

Each request gets a `request` span (`method`, and `path` without the query),
then a `server_fn` span (`path`) or a `render` span (`mode`), and a
`response` event with the status. The app installs its own subscriber.

## Request contract

Which layer enforces each limit. On `wasmtime serve` or another host, only
the adapter column applies; set the host's own limits there.

| Limit | Adapter | Custom host |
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

## Patched dependencies

- **`vendor/leptos_router`** is `leptos_router` 0.8.17 with a cheaper server
  render path: a plain-URL fast path, and no per-route memos or loader
  futures during SSR.
- **`vendor/tachys`** is `tachys` 0.2.19, formatting each `islands-router`
  branch marker's type name once per thread instead of on every render.
- **`vendor/leptos_meta`** is `leptos_meta` 0.8.7, injecting tags after the
  `<!--HEAD-->` marker without also searching the page for `</head>`, and
  looking for `<body` only after the head.

- **`vendor/leptos`** is `leptos` 0.8.22 with one changed file,
  `src/hydration/mod.rs`: `<HydrationScripts>` formats its bootstrap once
  per process, and can serve one registered configuration as
  `{root}/__leptos_hydration.{hash}.js` (the `external-hydration` feature).
  Only an app that turns that feature on needs this patch. While the patch
  is in place, `cargo update -p leptos` changes nothing: a newer `leptos`
  has to be copied into `vendor/leptos` again with that file's changes.

An app gets these only through the same `[patch.crates-io]` entries. The
markup is unchanged.

## Tests

`cargo test` runs natively against a fake request and response sink. The
real `wasi:http` sink and `host` are exercised by the benchmark guest
(`benchmarks/guest`) under Wasmtime.

## Not supported yet

- Streaming request bodies: they are read in full.
- WASIp3.
- A future that waits on nothing the host knows about returns 500.
