# Results

Wasmtime 50.0.0, WASIp2, precompiled (`wasmtime compile -O opt-level=2`),
`wasmtime serve -S cli=y -O opt-level=2 -C cache=y --max-instance-reuse-count 20000
-S http-outgoing-body-buffer-chunks=64`. `oha` 1.17.0, 64 keep-alive
connections, 5 s warmup, 10 s timed, server on CPUs 0-3, client on 4-7.
Median of 3 rounds; every run is in `results.csv`.

Each cell is requests/s / p50 ms / p99 ms.

| Stack | `/plain` | `/json` | `/users/12345` | SSR `/` |
|---|---:|---:|---:|---:|
| Bare `wasi:http` guest (no Leptos) | 109,855 / 0.57 / 1.17 | 113,521 / 0.56 / 1.10 | 107,014 / 0.58 / 1.24 | - |
| `leptos-wasi-lean` | 102,406 / 0.61 / 1.29 | 100,836 / 0.62 / 1.29 | 109,804 / 0.57 / 1.19 | 63,446 / 0.99 / 2.04 |
| `leptos_wasi` (main crate) | 63,012 / 0.99 / 2.09 | 62,722 / 0.99 / 2.12 | 70,098 / 0.90 / 1.89 | 43,322 / 1.46 / 2.99 |

`/plain` and `/json` are real `#[server]` functions in both Leptos rows; the
bare guest returns constant bytes. Peak RSS: bare 25 MiB, lean 30-31 MiB,
main crate 31-34 MiB.

## Host calls per warm request

Counted with `WASMTIME_LOG=trace` (`count-host-calls.sh`); resource drops are
not traced.

| Stack | `/plain` | `/json` | `/users/12345` | SSR `/` |
|---|---:|---:|---:|---:|
| Bare `wasi:http` guest | 9 | 9 | 9 | - |
| `leptos-wasi-lean` | 9 | 9 | 9 | 9 |
| `leptos_wasi` (main crate) | 15 | 15 | 13 | 15 |

## Round 2: closing the remaining gap

Wasmtime's guest profiler (`--profile=guest`) on `/plain` puts adapter and
server-function code at about 5% of guest samples and allocation at about
7%; the rest is the nine host calls the bare guest also makes. On SSR `/`,
Leptos rendering and routing is about 23% of guest samples.

- **Micro-optimizations, not kept:** caching the converted response header
  list and polling with a no-op waker first. Four interleaved A/B rounds on
  `/plain` and `/json` showed no gain; run-to-run spread on this machine is
  about +/-10% (`results-round2-micro-opts.csv` has the build with them).
- **`App::cache_ssr`, kept:** opt-in, renders a listed target once per
  component instance and serves the stored HTML afterwards. Median of 3:
  109,661 req/s / 0.57 ms p50 / 1.20 ms p99 for `/cached`, against 62,070
  for uncached `/` in the same run (`results-round2-cached-ssr.csv`), and
  108,105 for the bare guest's `/plain` in the run before it. Still 9 host
  calls.

## Round 3: where uncached SSR time goes

Same setup, `/` at 64 connections.

| Variant of `/` | req/s | Runs |
|---|---:|---:|
| `<Router>` + one `<Route>`, in-order stream (default) | 63,112 | median of 3 |
| Same, rendered with synchronous `to_html()` | 64,502 | median of 3 |
| Same page without `<Router>` (`NO_ROUTER=1` build of the bench guest) | 97,856 | mean of 2 |
| `cache_ssr` (no render) | 109,661 | median of 3 |

`leptos_router` accounts for roughly 21 of the 25 microseconds of CPU that
uncached SSR adds per request. Guest-profile split of one routed SSR
request: 44% rendering through `NestedRoutesView` (async route building,
memos), 29% building the view (12% is `url::Url::parse` of the request URL
against a constant base, redone every request), 18% dropping the reactive
owner. All of it is inside `leptos_router` 0.8.17, not the adapter.

## Round 4: host I/O, streaming and response options

Same setup (Wasmtime 50.0.0, oha, 64 connections, 5 s warmup, 10 s runs,
server CPUs 0-3, client CPUs 4-7), three stacks interleaved in one run.
req/s / p50 ms / p99 ms, median of 3.

| Stack | Plaintext | JSON | Path param | SSR `/` | SSR `/cached` |
|---|---:|---:|---:|---:|---:|
| Bare component | 111,177 / 0.56 / 1.18 | 110,829 / 0.56 / 1.17 | 111,040 / 0.56 / 1.14 | - | - |
| Lean, this round | 98,202 / 0.64 / 1.31 | 98,787 / 0.64 / 1.29 | 108,234 / 0.58 / 1.20 | 60,536 / 1.04 / 2.21 | 108,210 / 0.58 / 1.19 |
| Lean, previous round | 106,969 / 0.59 / 1.15 | 104,917 / 0.60 / 1.21 | 110,630 / 0.57 / 1.19 | 63,485 / 0.99 / 2.04 | 109,225 / 0.57 / 1.19 |

Peak RSS: lean 30-34 MiB, bare 25-26 MiB. Server functions and SSR are 5-8%
below the previous round on the median; individual runs overlap (plaintext
97-103k vs 101-108k). Those two paths now create a per-request scope for
`ResponseOptions` and go through the streaming body path.

Host calls for one warm request:

| Path | Calls | Extra over the 9 of the fast path |
|---|---:|---|
| `/plain`, `/json`, `/users/12345`, `/` | 9 | none |
| `/sleep` (server function awaiting a 20 ms timer) | 11 | `subscribe-duration`, `poll` |
| `/slow` (`<Suspense>` awaiting a 50 ms timer) | 12 | `subscribe-duration`, `poll`, second `blocking-write-and-flush` |

`/slow` arrived as two chunks 42 ms apart (136 bytes with the fallback, then
43 bytes). `/fetch` returned the body of a local HTTP server through
`outgoing-handler`. `/old` answered 302 with `location: /`; `/teapot`
answered 418 with two `set-cookie` headers.

## Round 5: patched `leptos_router` server render path

`vendor/leptos_router` is `leptos_router` 0.8.17 with two server-only changes,
wired in through `[patch.crates-io]`:

- `RequestUrl::parse` splits plain origin-form targets (`/path?query`) itself
  and only falls back to the `url` crate when a byte would need normalising or
  decoding.
- Nested routes render through `server_nested_route`, which provides the route
  params and matched path as plain data (`ServerRoute`) instead of building two
  memos, a URL signal copy and a boxed loader future per route level. Hooks
  build a memo only when a component asks for one.

Same setup as the earlier rounds (Wasmtime 50.0.0, precompiled P2 component,
`-O opt-level=2 -C cache=y --max-instance-reuse-count 20000
-S http-outgoing-body-buffer-chunks=64`, oha, 64 connections, 5 s warmup, 10 s
runs, server CPUs 0-3, client CPUs 4-7). Median of 3 runs, req/s / p50 / p99,
both builds measured in the same run:

| Endpoint | Patched router | Stock router |
|---|---:|---:|
| SSR `/` | 69,768 / 0.90 / 1.88 ms | 56,240 / 1.11 / 2.36 ms |
| Plaintext | 100,490 / 0.63 / 1.25 ms | 97,611 / 0.64 / 1.31 ms |
| SSR `/cached` | 104,852 / 0.59 / 1.25 ms | 110,448 / 0.57 / 1.16 ms |

Peak RSS was 30-35 MiB for both. Host calls are unchanged (9 on `/`).
Plaintext and `/cached` do not touch the router; their differences are
run-to-run spread.

Native per-request SSR cost (`cargo test --release ssr_cost -- --ignored`):

| Variant | Stock | URL fast path | + server route path |
|---|---:|---:|---:|
| Routed `/` | 10,928 ns | 9,893 ns | 7,817 ns |
| Routed `/?a=1` | 11,547 ns | 10,591 ns | 8,092 ns |
| No router `/` | 938 ns | 945 ns | 935 ns |

The rest of the routed cost is spread over reactive owner creation and
teardown, allocation, and the `Suspend`/`OwnedView` wrappers around each
outlet; no single item is above 7% of the profile.

Checks: the router's own 54 tests plus a parser equivalence test pass, and
`nested_route_sees_params_query_and_matched_path` passes against both the
stock and the patched router.

## Round 6: no cost for unused response options and streaming

Round 4 made every request pay for features it might not use. Removed:

- `ResponseOptions` is now a handle to per-request thread-local state that is
  only allocated when a handler changes the response, instead of an
  `Arc<Mutex<..>>` created and put in the reactive context on every request.
- The executor reuses one waker per thread instead of allocating one per
  `drive` call.
- A body that is ready without waiting is taken directly and written without
  going through the executor; a single chunk is written without a copy.

Same setup as before. Median of 3 runs, req/s / p50 / p99; all three builds
were measured in the same run. Two runs are shown because the machine was
5-8% slower overall during the second.

Run A (ready-body path in `deliver` only):

| Endpoint | Bare component | Lean now | Lean round 3 |
|---|---:|---:|---:|
| Plaintext | 113,578 / 0.56 / 1.09 | 102,155 / 0.61 / 1.26 | 105,415 / 0.59 / 1.23 |
| JSON | 112,588 / 0.56 / 1.13 | 98,628 / 0.63 / 1.30 | 100,811 / 0.62 / 1.29 |
| Path param | 111,582 / 0.56 / 1.15 | 109,896 / 0.57 / 1.18 | 109,645 / 0.57 / 1.17 |
| SSR `/` | – | 68,959 / 0.91 / 1.91 | 63,131 / 1.00 / 2.06 |
| SSR `/cached` | – | 107,735 / 0.58 / 1.20 | 112,991 / 0.55 / 1.11 |

Run B (final code, server-function bodies also taken directly):

| Endpoint | Bare component | Lean now | Lean round 3 |
|---|---:|---:|---:|
| Plaintext | 103,817 / 0.59 / 1.29 | 99,223 / 0.63 / 1.37 | 100,095 / 0.63 / 1.30 |
| JSON | 105,464 / 0.59 / 1.29 | 95,344 / 0.65 / 1.44 | 97,055 / 0.64 / 1.42 |
| Path param | 104,084 / 0.59 / 1.28 | 105,499 / 0.59 / 1.28 | 107,064 / 0.58 / 1.25 |
| SSR `/` | – | 64,037 / 0.96 / 2.27 | 57,496 / 1.09 / 2.34 |
| SSR `/cached` | – | 98,318 / 0.62 / 1.43 | 106,288 / 0.58 / 1.28 |

Plaintext and JSON are within 1-3% of round 3, inside the spread of single
runs. `/cached` reads 5-8% lower in both runs although its code path is the
same as in round 3 apart from clearing an empty thread-local; this is not
explained. Peak RSS was 30-34 MiB for the lean builds and 25 MiB for the bare
component.

## Wasmtime `Config` sweep (round 3 build)

Same setup as before; each row adds flags to the baseline
(`-O opt-level=2 -C cache=y --max-instance-reuse-count 20000
-S http-outgoing-body-buffer-chunks=64`). Median of 3 runs, req/s; RSS in MiB.
`wasmtime serve` already runs 4 worker threads when pinned to 4 CPUs.

| Config | Plaintext | SSR `/` | Peak RSS |
|---|---:|---:|---:|
| Baseline | 100,800 | 62,353 | 31-33 |
| `pooling-allocator=y` | 101,997 | 64,041 | 30 |
| Pooling + keep 64 MiB memory, 1 MiB tables and stacks resident, 1000 warm slots | 96,182 | 64,668 | 63-65 |
| `memory-reservation=8G`, `memory-guard-size=4G`, `memory-may-move=n` | 99,864 | 59,530 | 30-32 |
| `-C inlining=y` | 99,978 | 53,676 | 32 |
| All of the above | 103,931 | 55,265 | 55-63 |
| Baseline with 8 worker threads on 4 CPUs | 90,308 | 58,605 | 32 |

Run-to-run spread is about ±5%. No setting gives a gain outside that spread;
`inlining=y` and oversubscribed threads are clearly slower on SSR. With
instances reused 20000 times, instantiation and memory setup are rare, so the
memory options have little to act on.
