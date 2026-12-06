# Optimizations

Each change below was measured against the build before it, in the same run.
Raw CSVs are in [`benchmarks/host/results`](../benchmarks/host/results); the
setup is in [benchmarks.md](benchmarks.md#methodology).

Two rules applied throughout:

- **Fewer host calls.** Each call crosses the guest/host boundary, which is
  where most of the time goes on a small request.
- **No cost for unused features.** A request that doesn't use a feature
  must not pay for it. Every feature was gated on the 3% regression rule in
  [benchmarks.md](benchmarks.md#regression-gate).

## Adapter

### 9 host calls per request

A buffered `GET` makes `path-with-query`, `method`, `fields.from-list`,
`outgoing-response`, `outgoing-response.body`, `outgoing-body.write`,
`response-outparam.set`, one `blocking-write-and-flush` and
`outgoing-body.finish`.

| Stack | `/plain` | `/json` | `/users/12345` | SSR `/` |
|---|---:|---:|---:|---:|
| Bare `wasi:http` guest, no Leptos | 9 | 9 | 9 | – |
| This adapter | 9 | 9 | 9 | 9 |
| Original leptos_wasi | 15 | 15 | 13 | 15 |

How:

- **Lazy request.** Only the target and method are read up front. Headers
  are fetched the first time something reads them; `scheme` and `authority`
  are never read.
- **One call for response headers** (`fields.from-list`), and no
  `set-status-code` for 200.
- **One write per 4096 bytes** (`blocking-write-and-flush`) instead of
  `check-write`, `write` and `blocking-flush`.
- **No pollables on the fast path.** Futures are polled inside the guest.
  Only when nothing can make progress does the guest make one `poll`, shared
  by every waiting future.

On `wasmtime serve` (4 CPUs) this took `/plain` from 63,012 to 102,406
req/s and SSR `/` from 43,322 to 63,446, against the original leptos_wasi.

### Ready responses in one write

A body that is ready without waiting is taken directly and written once,
without going through the executor; a single chunk is written without a
copy. The response streams only when the guest has to wait, and then flushes
what it has first.

### No per-request allocations for unused features

- `ResponseOptions` is a handle to thread-local state that is only allocated
  when a handler changes the response, instead of an `Arc<Mutex<…>>` put in
  context on every request.
- The executor reuses one waker per thread instead of one per `drive`.
- The route table is built once per component instance.
- A per-request router redirect hook cost 4% on SSR; it was replaced with
  one process-wide hook.

### Patched `leptos_router`

`vendor/leptos_router` changes two things on the server only:

- `RequestUrl::parse` splits plain `/path?query` targets itself and only
  falls back to the `url` crate when a byte needs normalising or decoding.
  It was 12% of a routed request.
- Nested routes render with their params and matched path as plain data,
  instead of two memos, a URL signal and a boxed loader future per route
  level. Hooks build a memo only when a component asks for one.

| Measure | Stock router | Patched |
|---|---:|---:|
| Native SSR, routed `/` | 10,928 ns | 7,817 ns |
| Native SSR, routed `/?a=1` | 11,547 ns | 8,092 ns |
| `wasmtime serve`, SSR `/`, req/s | 56,240 | 69,768 |

### `cache_ssr`

Opt-in: a listed page is rendered once per instance and its HTML replayed.
On `wasmtime serve`, `/cached` did 109,661 req/s against 62,070 for the same
page uncached, still with 9 host calls. Only for pages that don't depend on
the request.

### Islands router

Leptos' `islands-router` branch markers formatted a type name into a new
`String` on every render. `vendor/tachys` formats each once per thread:

- Native routed SSR with `islands-router`: 10.9 → 9.3 µs per request.
- Islands example on the custom host: `/` +4.1%, `/about` +3.3%.

The markers themselves still cost about 33% of render time (8.3 → 11.0 µs
before the patch), so the feature is opt-in.

### One scan of `<head>`

The comparison app's `<head>` is about 13 KB, nearly all of it the inline
islands script from `HydrationScripts`. Each page searched it for `</head>`
up to four times: twice in `leptos_meta`, once to add the split-wasm
preload links and once to move the CSP nonce out of `crossorigin`, which
then ran `contains` and `replace` over the same bytes. In wasm one
`str::find("</head>")` over it takes 7.6 µs (3.2 µs native).

- `vendor/leptos_meta` (0.8.7) inserts tags after the `<!--HEAD-->` marker
  that `<MetaTags/>` writes without also searching for `</head>`, and looks
  for `<body` only after the head.
- The adapter makes both of its edits in one `memchr::memmem` scan of the
  head and at most one copy.

The HTML is byte-identical apart from the per-build `TypeId`s in branch
markers. Custom host, median of 5 rounds, req/s
([`ab-custom-host.sh`](../benchmarks/compare/ab-custom-host.sh)):

| Endpoint | 1 CPU before | 1 CPU after | Change | 4 CPUs before | 4 CPUs after | Change |
|---|---:|---:|---:|---:|---:|---:|
| Counter page | 6,860 | 8,514 | +24.1% | 27,991 | 33,725 | +20.5% |
| About page | 9,947 | 13,117 | +31.9% | 39,533 | 52,678 | +33.3% |
| Islands-router nav | 9,903 | 13,157 | +32.9% | 39,310 | 52,854 | +34.5% |
| `get_count` | 51,661 | 51,552 | −0.2% | 179,335 | 180,402 | +0.6% |
| `increment_count` | 43,501 | 43,633 | +0.3% | 146,922 | 146,543 | −0.3% |
| `hello` (JSON) | 87,502 | 85,807 | −1.9% | 354,520 | 370,969 | +4.6% |
| Static `counter.js` | 80,243 | 77,915 | −2.9% | 296,450 | 291,878 | −1.5% |

Server functions and static files don't render a page, so they don't
change; static files never enter the guest. On `wasmtime serve` (1 CPU,
median of 3) the counter page went from 4,868 to 5,237 req/s; the original
leptos_wasi does 5,600 in the same run.

Raw data:
[`head-scan-custom-host-1cpu.csv`](../benchmarks/compare/results/head-scan-custom-host-1cpu.csv),
[`head-scan-custom-host-4cpu.csv`](../benchmarks/compare/results/head-scan-custom-host-4cpu.csv).

### SIMD128, `talc`, external `HydrationScripts`, and lighter SSR router

Four further changes were kept after one-by-one 1-CPU A/B probing on the
comparison app:

- **Wasm SIMD128** (`.cargo/config.toml` sets `-C target-feature=+simd128`
  for `wasm32-wasip2`): Wasmtime compiles SIMD128 to native SSE/AVX.
  1-CPU A/B: counter +6.9%, about +13.1%, islands-router nav +15.5%.
- **`talc` wasm allocator** (`benchmarks/compare/lean` sets
  `talc::wasm::WasmDynamicTalc` as `#[global_allocator]` on single-threaded
  wasm): replaces `std`'s `dlmalloc`. 1-CPU A/B on top of SIMD128: counter
  +15.6%, about +12.2%.
- **Cached + external `HydrationScripts`** (`vendor/leptos` caches the
  formatted bootstrap JS once per process via `OnceLock` and supports
  `<script type="module" src="/__leptos_hydration.{hash}.js">`;
  `App::external_hydration_scripts`, behind the `external-hydration`
  feature, registers the shell's configuration and serves that file with
  an immutable cache lifetime, since the URL carries a hash of the body):
  avoids formatting and copying ~13 KB of inline JS into every `<head>`. 1-CPU A/B on top of `talc`: counter +31.4%,
  about +47.0%, islands-router nav +35.8%.
- **Lighter SSR router** (`vendor/leptos_router` builds `Location` and
  `State` lazily via `OnceLock` in `RouterContext` on SSR, skips the no-op
  redirect hook, and resolves an `<A>` whose `href` is a fixed string once
  on SSR, without an `ArcMemo` per link; a closure `href` is still read
  when the attributes render): 1-CPU A/B on top of external `HydrationScripts`: counter +8.7%,
  about +16.6%, islands-router nav +16.2%.

Combined custom host A/B against post-PR #60 `ultra`, median of 5 rounds,
req/s ([`ab-custom-host.sh`](../benchmarks/compare/ab-custom-host.sh)):

| Endpoint | 1 CPU before | 1 CPU after | Change | 4 CPUs before | 4 CPUs after | Change |
|---|---:|---:|---:|---:|---:|---:|
| Counter page | 8,137 | 13,768 | +69.2% | 29,320 | 46,642 | +59.1% |
| About page | 12,129 | 23,429 | +93.2% | 42,623 | 79,063 | +85.5% |
| Islands-router nav | 12,298 | 22,988 | +86.9% | 42,254 | 76,807 | +81.8% |
| `get_count` | 50,105 | 49,578 | −1.1% | 154,216 | 157,138 | +1.9% |
| `increment_count` | 41,474 | 40,990 | −1.2% | 124,592 | 129,392 | +3.9% |
| `hello` (JSON) | 84,913 | 84,321 | −0.7% | 278,597 | 286,244 | +2.7% |
| Static `counter.js` | 73,875 | 75,342 | +2.0% | 238,161 | 240,918 | +1.2% |

Raw data:
[`ultra-probe-custom-host-1cpu.csv`](../benchmarks/compare/results/ultra-probe-custom-host-1cpu.csv),
[`ultra-probe-custom-host-4cpu.csv`](../benchmarks/compare/results/ultra-probe-custom-host-4cpu.csv).

### Optional features at zero cost

| Feature | Cost when off | Cost when on |
|---|---|---|
| Static assets | None outside the prefix | Embedded: no host calls |
| `meta` | Not compiled | One executor tick, no host call |
| `nonce` | Not compiled | RNG reseeds from the host once per 4096 pages |
| `islands-router` | Not compiled | One `fields.has` per uncached page, plus the markers |
| `tracing` | Not compiled | Spans in the app's subscriber |
| Route modes | The mode comes from the existing 404 lookup | `Async` pages: about 5% slower than out of order |

## Custom host

### Direct calls instead of the component model

The host instantiates the core module and calls
`wasi:http/incoming-handler#handle` directly. Imports are plain host
functions over a small resource table, with fixed handles for the
per-request request, headers, body and response.

Same app (round 3 adapter build), 4 CPUs, same run:

| Endpoint | Custom host | `wasmtime serve` |
|---|---:|---:|
| `/plain` | 364,846 | 101,599 |
| SSR `/` | 138,606 | 63,369 |
| SSR `/cached` | 387,200 | 109,027 |

At about 390k req/s every fast endpoint reaches what one `oha` process on 4
CPUs can send, so those rows show a ceiling, not a ranking.

### Instance pool

- Each worker keeps its own pool of instances and reuses them up to
  `--max-instance-reuse-count`.
- The pooling allocator is on by default. Without it, fiber stacks come
  from `mmap` and SSR drops to about 45k req/s.
- Recycling after a trap, timeout or memory limit is per instance; the next
  request gets a fresh one.

### Mailbox: no host calls for ready responses

The adapter exports `lean:mailbox`, the address of a fixed block in its
memory: a layout version, a state word, the method, the target (up to 4096
bytes), and the reply's status and header/body pointers. The host finds it
once per instance. For each request it writes the method and target there
and calls `handle`. When the response is ready without waiting, the
adapter encodes its headers as `name: value\r\n` lines and leaves the status
and pointers in the mailbox. The host checks the status, the bounds and every
header line, drops `content-length` and `transfer-encoding`, and does the
HTTP framing itself.

| | Host calls (buffered `GET`) | Calls into wasm |
|---|---:|---:|
| `wasi:http` imports | 11 (9 plus 2 resource drops) | 2 (`cabi_realloc`, `handle`) |
| Mailbox | 0 | 1 |

What still goes through `wasi:http`, unchanged: request headers and bodies
(read only when used), streamed or waiting responses (`/slow` 12 calls,
`/sleep` 3), outbound HTTP, targets over 4096 bytes and unknown methods.

Other hosts never set the state word, so on `wasmtime serve` the same
component pays one memory read per request. A custom import was ruled out:
`wasm-component-ld` refuses to encode a component that imports anything
outside its WIT world.

One worker on one CPU, 5 rounds, candidate host and guest against the
previous ones
([CSV](../benchmarks/host/results/abi-mailbox-1thread.csv)):

| Endpoint | Before | Mailbox | Change |
|---|---:|---:|---:|
| `/json` | 80,741 | 88,542 | +9.7% |
| `/users/12345` | 94,513 | 107,540 | +13.8% |
| SSR `/` | 41,872 | 44,911 | +7.3% |
| SSR `/cached` | 91,386 | 104,776 | +14.7% |

Same, 4 workers on 4 CPUs, 64 connections
([CSV](../benchmarks/host/results/abi-mailbox-4thread.csv)):

| Endpoint | Before | Mailbox | Change |
|---|---:|---:|---:|
| `/plain` | 363,183 | 372,428 | +2.5% |
| `/json` | 354,909 | 369,670 | +4.2% |
| `/users/12345` | 368,672 | 372,872 | +1.1% |
| SSR `/` | 171,467 | 182,598 | +6.5% |
| SSR `/cached` | 372,301 | 372,582 | +0.1% |

Every row except SSR `/` sits at the load generator's ceiling of about
370–390k req/s, so on 4 CPUs only uncached SSR shows the gain.

The new host running a module without the mailbox stays within the gate:
−1.5% to +2.9%
([CSV](../benchmarks/host/results/abi-mailbox-fallback-1thread.csv)).

Comparison app on the custom host, 4 CPUs, 64 connections, 5 rounds
([CSV](../benchmarks/compare/results/abi-mailbox-custom-host-4cpu.csv),
[script](../benchmarks/compare/ab-custom-host.sh)):

| Endpoint | Before | Mailbox | Change |
|---|---:|---:|---:|
| Counter page | 28,341 | 28,103 | −0.8% |
| About page | 40,603 | 40,770 | +0.4% |
| Islands-router nav | 40,356 | 40,639 | +0.7% |
| `POST /api/get_count` | 166,572 | 180,863 | +8.6% |
| `POST /api/increment_count` | 141,784 | 148,373 | +4.6% |
| `GET /api/hello` (JSON) | 356,789 | 369,094 | +3.4% |
| Static `counter.js` (host `--assets`) | 301,675 | 299,506 | −0.7% |

The counter page is bound by rendering, so removing 11 calls doesn't show
there. These runs use their own same-run base, so they are not comparable
with the five-server table.

### Mailbox v2: inline request headers and body

Mailbox v1 carried only the request method and target, so `POST` server
functions still fell back to `wasi:http` (`incoming-request.headers`,
`fields.entries`, `incoming-request.consume`, `input-stream.blocking-read`,
plus `1 + 2*H` nested `cabi_realloc` re-entries for headers and 1 for a
non-empty body): 8–9 host calls per `POST`.

Mailbox v2 extends the `lean:mailbox` ABI with independent 4 KiB request
headers and 8 KiB request body buffers and presence flags. Either section
falls back independently to `wasi:http` if it exceeds capacity, and the host
still supports v1 guests. `POST /api/get_count` and
`POST /api/increment_count` drop from 8–9 host calls to **0**, and
`islands-router` header probes on SSR pages scan the raw inline headers
without allocating a `HeaderMap` or calling `wasi:http`.

Comparison app on the custom host, median of 5 rounds, req/s
([1-CPU CSV](../benchmarks/compare/results/abi-mailbox-v2-custom-host-1cpu.csv),
[4-CPU CSV](../benchmarks/compare/results/abi-mailbox-v2-custom-host-4cpu.csv)):

| Endpoint | 1 CPU before | 1 CPU v2 | Change | 4 CPUs before | 4 CPUs v2 | Change |
|---|---:|---:|---:|---:|---:|---:|
| Counter page | 13,008 | 13,267 | +2.0% | 40,600 | 41,629 | +2.5% |
| About page | 21,876 | 22,362 | +2.2% | 66,735 | 69,312 | +3.9% |
| Islands-router nav | 22,280 | 22,319 | +0.2% | 69,660 | 68,998 | −1.0% |
| `POST /api/get_count` | 43,648 | 64,353 | +47.4% | 141,884 | 208,905 | +47.2% |
| `POST /api/increment_count` | 39,441 | 53,658 | +36.1% | 119,461 | 180,984 | +51.5% |
| `GET /api/hello` (JSON) | 83,975 | 79,751 | −5.0% | 262,029 | 253,243 | −3.4% |
| Static `counter.js` (host `--assets`) | 69,687 | 76,941 | +10.4% | 220,932 | 205,765 | −6.9% |

The v2 host running a v1 guest passes `browser_test.py` and stays within
noise on 1 CPU (`hello` −0.5%, `about` −0.9%, `islands-router nav` +3.1%,
`get_count` −2.7%, `increment_count` +7.4%, `static counter.js` −1.0%).

### Request target preloaded

Without the mailbox, the target is copied into guest memory before `handle` instead of through a
nested `cabi_realloc` call inside the import, which avoids a second fiber
stack per request. `--no-epoch` SSR went from 159k to 166k req/s (different
runs).

### Path-scoped epoch interruption

Epoch checks cost about 13% on uncached SSR. `--epoch-path /prefix` compiles
a second engine without them and uses it for every other path. One worker on
one CPU, against the default host: `/` +13.0%, `/json` +6.0%, `/cached`
+8.9%. With the option unused, the default host reads −0.2% to +2.6%.

### Native static files

`--assets` serves files from memory before the guest runs. On the comparison
app's `counter.js`: 297,796 req/s on 4 CPUs and 79,523 on 1 CPU, against
29,435 and 15,888 for Axum's `ServeDir`.

### Phase 0 host

Moving the zero-cost host I/O, streaming, response options and the router
patch onto the round 3 adapter took uncached SSR on the custom host from
133k to 175k req/s.

## Tried and not kept

| Change | Result |
|---|---|
| Caching the converted response header list | No gain outside ±10% spread |
| Polling with a no-op waker first | No gain |
| Rendering with synchronous `to_html()` | 64,502 vs 63,112 req/s, within spread |
| Wasmtime `pooling-allocator`, memory reservation, guard sizes | Within ±5% |
| Wasmtime `-C inlining=y` | SSR 62,353 → 53,676 req/s |
| 8 worker threads on 4 CPUs | SSR 62,353 → 58,605 req/s |
| `memchr::memmem` in `vendor/leptos_meta` (on top of SIMD128) | Counter +0.5% (8,257 → 8,297), about +3.7%, nav +0.9%; overlapping rounds, within noise |
| Sailfish-style `StreamBuilder` capacity hint + `memchr` `escape_attr`/text escape in `vendor/tachys` (on top of `talc` + external `HydrationScripts`) | Counter −0.4% (12,377 → 12,325), about +1.7%; overlapping rounds, within noise |

### Mailbox reply after `exec::drive` + lightweight SSR nested routing

Two routed-SSR bottlenecks remained after mailbox v2:

1. **`deliver` bypassed `out.send()` after `exec::drive` (`src/lib.rs`)**:
   `leptos_meta::ServerMetaContextOutput::inject_meta_context` yields once on
   `leptos::task::tick().await`, causing `deliver`'s initial `now_or_never()`
   check to fall into `exec::drive`. Even though `exec::drive` finished
   synchronously with `!out.started()`, `deliver` called `flush(true)` +
   `end()` (falling back to 7 `wasi:http` host calls) instead of `out.send()`
   through the mailbox. Using `out.send()` when `finished.is_some() &&
   !out.started()` restored the mailbox reply path for `.meta()` pages
   (+3.8% on about, +4.1% on islands-router nav, +1.4% on counter on 1 CPU).
2. **Client-side `RouteContext`/`Suspend` plumbing on SSR
   (`vendor/leptos_router`)**: `server_nested_route` still allocated a full
   client `RouteContext` (`ArcTrigger`, two unused `ArcRwSignal`s, `Mutex`es,
   dummy `Box<dyn FnMut>`, separate `preload_owner`, `Vec<RouteContext>`, and
   boxed `Suspend<Pin<Box<dyn Future>>>`), and `RouterContext` allocated three
   separate lazy `Arc`s on SSR. Replacing this with `ServerRouteView` /
   `ServerChildRoute` (polling sync `view.choose()` in-place in one route
   owner, falling back to `Suspend` only if pending), bundling SSR lazy fields
   into `Arc<ServerRouterLazy>`, reusing static empty `ParamsMap`/`Arc<str>`,
   and caching `MatchedRoute::branch_name` cut native `ssr_cost` for `routed /`
   from **6,938 → 3,704 ns/request** (−46.6%).

Combined 4-CPU A/B vs post-#64 `ultra`, median of 5 rounds (req/s):

| Endpoint | 4 CPUs before | 4 CPUs after | Change |
|---|---:|---:|---:|
| Counter page | 49,365 | 55,833 | +13.1% |
| About page | 85,900 | 100,124 | +16.6% |
| Islands-router nav | 84,692 | 97,629 | +15.3% |
| `POST /api/get_count` | 270,603 | 265,240 | −2.0% |
| `POST /api/increment_count` | 220,940 | 225,040 | +1.9% |
| `GET /api/hello` (JSON) | 322,842 | 314,059 | −2.7% |
| Static `counter.js` | 262,958 | 265,760 | +1.1% |

### Lazy SSR `Url` signal, direct `ServerNestedRoutesView`, and `POST` fast path

Three additional optimizations trimmed the remaining routed-SSR gap and closed the last `POST` gap vs ntex:

1. **Lazy `ArcRwSignal<Url>` + direct `ServerNestedRoutesView` (`vendor/leptos_router`)**:
   - Stored the parsed `Url` directly in `ServerRouterLazy` on SSR and deferred `ArcRwSignal<Url>` allocation to a `OnceLock` (only created if a hook calls `use_url_raw`/`use_location`/`navigate`), avoiding an `ArcRwSignal` + `Url` clone on every SSR request.
   - Replaced `<Routes>`'s reactive closure + `NestedRoutesView` on SSR with `ServerNestedRoutesView` (no `ArcRwSignal` tracking, no `BrowserUrl` context lookup, no `Oco` base upgrade), folded `ServerChildRoute` into `ServerRoute` (one `provide_context` per route instead of two), and skipped `form_urlencoded::parse` when `search` is empty.
   - Cut native `ssr_cost` for `routed /` from **3,542 → 2,724 ns/request** (−23.1%) and `routed /?a=1` from **3,882 → 2,909 ns/request** (−25.1%).
2. **Host direct mailbox reply + first-poll sync timeout bypass (`host/src/mailbox.rs`, `host/src/main.rs`)**:
   - Added `Mailbox::write_reply` to format status, headers, and body straight from guest memory into the connection's wire `Vec<u8>`, eliminating the intermediate copy into `Host::{response_headers, response_body}`.
   - Polled `guest.handle.call_async` once with `Waker::noop()` before registering a `tokio::time::timeout` timer entry, bypassing Tokio's timer wheel for synchronous mailbox requests, and fast-skipped non-`c`/`t` request headers during framing parsing.
3. **Single-pass inline `POST` header parse + zero-alloc single-frame body drain (`src/request.rs`, `src/lib.rs`)**:
   - Combined `Content-Length` validation, `Accept: text/html` probing, and `HeaderMap` construction into one pass over inline mailbox headers (`read_post_headers_and_body`) with fast `const HeaderName` matching for common headers.
   - Drained `AxumBody` via `HttpBody::poll_frame` into `Option<Bytes>` without `into_data_stream()` or `Vec::new()` for single-frame server-function replies.

Combined 4-CPU A/B vs post-#65 `ultra` (`6007d50`), median of 5 rounds (req/s):

| Endpoint | 4 CPUs before | 4 CPUs after | Change | Rounds won |
|---|---:|---:|---:|---|
| Counter page | 56,044 | 56,678 | +1.1% | 3/5 |
| About page | 97,817 | 105,947 | **+8.3%** | 5/5 |
| Islands-router nav | 99,444 | 105,605 | **+6.2%** | 5/5 |
| `POST /api/get_count` | 266,123 | 276,876 | **+4.0%** | 4/5 |
| `POST /api/increment_count` | 224,776 | 235,552 | **+4.8%** | 5/5 |
| `GET /api/hello` (JSON) | 317,972 | 324,255 | +2.0% | 4/5 |
| Static `counter.js` | 260,908 | 263,192 | +0.9% | 4/5 |

Head-to-head 4-CPU `bench.py` (`c=64`, 3 rotated rounds) against native `ntex`: `lean (custom host)` now beats `ntex` on **7/7 endpoints** in 3/3 rounds (`increment_count` **233,781** vs 217,349 = **1.08×**; `get_count` **281,354** vs 249,175 = **1.13×**; `about` **105,978** vs 42,005 = **2.52×**; `counter` **56,103** vs 29,430 = **1.91×**).

### Cloudflare Workers support (`workers` feature, zero WASI regression)

Added Cloudflare Workers support (`wasm32-unknown-unknown`, `worker = "0.9"`) while keeping `default = ["wasi"]` so WASI/custom-host builds compile the exact same code path with zero overhead:

- **Feature gating (`Cargo.toml`, `src/lib.rs`, `src/request.rs`, `src/io.rs`)**: WASI modules (`io`, `direct`, `exec`, `host`) and `App::handle` are gated under `wasi` (default); `workers` enables `src/workers.rs` (`WorkersExecutor`, `WorkerBody`, `App::handle_worker`, `App::handle_worker_with_context`, plus zero-bridge `App::handle_web` / `App::handle_web_with_context`) with `Owner`-scoped lazy request headers and `ResponseOptions` overrides so concurrent interleaved `fetch()` calls inside one V8 isolate never leak state across `.await` points.
- **Direct Web API fast path (`handle_web` / `handle_web_js`)**: `worker`'s `http::Request`/`http::Response` bridge eagerly iterates JS `Headers` on every request and pipes even ready `Body::Full` responses through a JS `ReadableStream` + `BigInt` + `FixedLengthStream`, and `#[worker::event(fetch)]` wraps every request in an `async` `Proxy` + `future_to_promise` JS `Promise`. Bypassing both with `App::handle_web` / `App::handle_web_js` (lazy headers with 1-crossing `flatten_web_headers` on POST, `array_buffer()` for `Content-Length`-bounded POSTs, synchronous `SYNC_QUEUE` drain for `leptos::task::tick()` inside `leptos_meta::inject_meta_context` so synchronous `.meta()` pages land in `Body::Full` with exact `Content-Length`, direct `Uint8Array::view` `Response` for ready bodies, `ReadableStream` only for real `<Suspense>` streams, and sync-first `Response | Promise<Response>` return) lifted raw 1-CPU `workerd serve` throughput **2.21×–4.20×** (bare JS `workerd` ceiling on this box: 18,719 req/s):
  - `benchmarks/compare/workers` (islands + islands-router + external `HydrationScripts` + split wasm + CSP nonce, `browser_test.py` **PASS**, raw 1-CPU `workerd serve`, `oha -c 16 -z 8s`): counter `2,796 → 6,172` (**2.21×**), about `3,334 → 8,678` (**2.60×**), islands-router `3,377 → 8,396` (**2.49×**), `POST /api/get_count` `2,978 → 11,487` (**3.86×**), `POST /api/increment_count` `2,944 → 7,957` (**2.70×**), `GET /api/hello` `3,239 → 13,609` (**4.20×**), static `counter.js` `3,142 → 11,625` req/s (**3.70×**).
  - `examples/cf-counter` (full hydration + `<Suspense>` + `<Resource>` + Durable Object `Counter` + 404): Chromium CDP verification **PASS** (increment + reload persistence + 404 + 0 errors).
- **Wasmtime custom-host zero-regression check** (`ab-custom-host.sh` vs `origin/ultra`, 1-CPU median of 3 rounds): counter `+1.22%`, about `+1.25%`, islands-router `+0.04%`, `get_count` `+1.10%`, `increment_count` `+2.29%`, `hello` `+2.51%`, static `-0.32%`.

### Spin 4.3.0 / SpinKube WASIp3 support (`wasip3` feature, 4.9×–20.2× over WASIp2 on Spin)

Added WASI Preview 3 (`wasi:http/handler@0.3.2`, `wasip3 = "0.10.0"`, compiled with `wasm32-wasip2`) behind an opt-in `wasip3` feature while keeping `default = ["wasi"]` untouched for Wasmtime/custom-host builds:

- **Why WASIp3 matters on Spin / SpinKube**: Spin 4.3.0 runs existing WASIp2 (`wasi:http/incoming-handler@0.2.12`) components out of the box, but forces `max-instance-reuse-count = 1` on WASIp2, so every request pays full Wasm instantiation + `App::new()` + split manifest parsing. WASIp3 (`wasi:http/handler@0.3.2`) enables instance reuse (`128` requests / `16` concurrent by default, tunable via `--max-instance-reuse-count` and `--max-instance-concurrent-reuse-count`), amortizing instantiation and `App` setup to ~0.
- **Adapter (`src/wasip3.rs`)**: `Wasip3Executor` (`any_spawner::CustomExecutor` backed by `wasip3::spawn_local` + synchronous `SYNC_QUEUE` drain so synchronous `.meta()` pages settle into `Body::Full` with exact `Content-Length`), `App::handle_wasip3` / `App::handle_wasip3_with_context`, `Owner`-scoped lazy request headers (`LazyWorkerHeaders::lazy_p3`) and `ResponseOptions` overrides for concurrent interleaved requests inside a reused instance, and `wasip3::clocks::monotonic_clock::wait_for` body timeouts.
- **Comparison app (`benchmarks/compare/spin-p3/`)**: `spin.toml`, `spinkube.yaml` (`core.spinkube.dev/v1alpha1` `SpinApp`, `executor: containerd-shim-spin`, verified with `spin kube scaffold`), embedded `/pkg` assets, `wasm-tools component wit` verified exporting `wasi:http/handler@0.3.2`, Chromium `browser_test.py` **PASS** (`PASS spin_p3`).
- **1-CPU Spin 4.3.0 throughput** (`RUST_LOG=error`, `oha -c 16 -z 6s --http-version 1.1`, 100% HTTP 200):

| Endpoint | WASIp2 on Spin 4.3.0 (`compare_lean`) | WASIp3 default (`reuse=128`) | WASIp3 (`reuse=10000`) | Speedup |
|---|---:|---:|---:|---:|
| Counter page (`GET /`) | 1,004 | **4,428** (p99 7.94 ms) | **4,933** (p99 5.39 ms) | **4.9×** |
| About page (`GET /about`) | 1,068 | **5,682** (p99 6.67 ms) | **5,702** (p99 5.73 ms) | **5.3×** |
| Islands-router nav | 919 | **5,478** (p99 6.90 ms) | **5,514** (p99 4.08 ms) | **6.0×** |
| `POST /api/get_count` | 1,166 | **6,207** (p99 6.17 ms) | **6,299** (p99 3.41 ms) | **5.4×** |
| `POST /api/increment_count` | 1,149 | **5,668** (p99 6.44 ms) | **5,767** (p99 3.88 ms) | **5.0×** |
| `GET /api/hello` (JSON) | 1,255 | **8,002** (p99 5.43 ms) | **7,964** (p99 2.36 ms) | **6.4×** |
| Static `counter.js` | 389–395 | **7,856** (p99 5.64 ms) | **7,773** (p99 2.29 ms) | **20.2×** |

## Open

- Routed SSR now costs about 2.7 µs against 0.9 µs without a router (down from
  7.8 µs); the remaining ~1.8 µs gap is `Owner` creation/teardown and
  `RouteDefs` matching.
