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

### Request target preloaded

The target is copied into guest memory before `handle` instead of through a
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

## Open

- On `wasmtime serve`, this adapter renders the comparison app's pages
  7–10% slower than the original leptos_wasi. `leptos_meta` explains about a
  third (5,081 → 5,330 req/s without `.meta()`, one CPU); the rest is not
  explained yet. On the custom host the same pages run 46–78% faster than
  the original on `wasmtime serve`.
- Routed SSR still costs about 7.8 µs against 0.9 µs without a router,
  mostly reactive owner setup and teardown.
