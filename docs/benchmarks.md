# Benchmarks

Two sets of benchmarks, both reproducible from this repository:

| Set | What it compares | Setup |
|---|---|---|
| [Same-app comparison](#same-app-comparison) | One Leptos app on Axum, ntex, `wasmtime serve` and the custom host | [`benchmarks/compare`](../benchmarks/compare) |
| [Adapter and host](#adapter-and-host) | Adapter builds and host variants on a small bench app, plus native baselines | [`benchmarks/host`](../benchmarks/host) |

The browser recording of the comparison app on all five servers is on
[PR #57](https://github.com/codeitlikemiley/leptos_wasi/pull/57#issuecomment-7400155872).

## Methodology

- 8-CPU x86-64 Linux VM, Wasmtime 50.0.0, `oha` 1.17.0.
- Server pinned to CPUs 0–3, load generator to CPUs 4–7. One-CPU runs pin
  the server to CPU 0.
- Keep-alive connections: 64 on 4 CPUs, 16 on 1 CPU.
- Every endpoint is checked for 200 before it is measured. A run with any
  error or unexpected status is rejected.
- Stack order rotates between rounds. Tables show the median of 3 rounds
  unless stated otherwise.
- `wasmtime serve` runs a precompiled component with
  `-O opt-level=2 -C cache=y --max-instance-reuse-count 20000
  -S http-outgoing-body-buffer-chunks=64`.

**Load-generator ceiling.** One `oha` process on 4 CPUs sends about 390k
req/s. The host does the same with no wasm at all (`--static`), so any row
near that number shows the ceiling, not a ranking.

## Regression gate

Every feature was measured against the build before it, in the same run:

- Within 3% of base: pass.
- 3–5% lower: rerun with 5 rounds.
- Confirmed more than 5% lower: fix it or make it opt-in.

On 4 threads the fast paths sit at the ceiling and `wasmtime serve` varies
about ±7%, so small costs are invisible. `benchmarks/host/ab1.sh` runs one
custom-host worker on one CPU with 16 connections, where throughput is bound
by guest work and spread is about ±3%. That is the gate used for adapter
changes.

## Same-app comparison

The original leptos_wasi counter example: a server-rendered page with one
lazy `#[island]` counter (`get_count`, `increment_count`), an `/about` page
for `islands-router` navigation, a JSON `hello` server function and split
browser wasm. All five servers run the same crate.

### Latest custom host (after mailbox ABI and one-scan `<head>`)

Measured on `ultra` after [PR #59](https://github.com/codeitlikemiley/leptos_wasi/pull/59)
and [PR #60](https://github.com/codeitlikemiley/leptos_wasi/pull/60) with
[`ab-custom-host.sh`](../benchmarks/compare/ab-custom-host.sh) (median of 5
rounds, req/s). The other servers in the five-server tables below were not
re-measured for these changes.

| Endpoint | 4 CPUs (64 conn) | 1 CPU (16 conn) |
|---|---:|---:|
| counter page | 33,725 | 8,514 |
| about page | 52,678 | 13,117 |
| islands-router nav | 52,854 | 13,157 |
| get_count | 180,402 | 51,552 |
| increment_count | 146,543 | 43,633 |
| hello (GET json) | 370,969 | 85,807 |
| static counter.js | 291,878 | 77,915 |

Raw data:
[`head-scan-custom-host-4cpu.csv`](../benchmarks/compare/results/head-scan-custom-host-4cpu.csv),
[`head-scan-custom-host-1cpu.csv`](../benchmarks/compare/results/head-scan-custom-host-1cpu.csv).

### Five-server baseline (before mailbox ABI and one-scan `<head>`)

#### Counter page, req/s

| Server | 4 CPUs | 1 CPU |
|---|---:|---:|
| Axum | 33,248 | 8,647 |
| ntex | 32,894 | 8,194 |
| Original leptos_wasi, `wasmtime serve` | 21,379 | 5,536 |
| Lean, `wasmtime serve` | 19,886 | 5,081 |
| Lean, custom host | 31,128 | 7,780 |

#### All endpoints, 4 server CPUs, 64 connections

req/s (p99).

| Endpoint | Axum | ntex | leptos_wasi (`wasmtime serve`) | Lean (`wasmtime serve`) | Lean (custom host) |
|---|---:|---:|---:|---:|---:|
| counter page | 33,248 (3.47 ms) | 32,894 (3.32 ms) | 21,379 (6.15 ms) | 19,886 (5.74 ms) | 31,128 (2.55 ms) |
| about page | 49,835 (2.35 ms) | 46,401 (2.35 ms) | 26,286 (4.95 ms) | 23,860 (4.73 ms) | 46,720 (1.63 ms) |
| islands-router nav | 49,671 (2.32 ms) | 46,123 (2.36 ms) | 26,033 (5.00 ms) | 23,479 (4.88 ms) | 46,356 (2.01 ms) |
| get_count | 233,422 (0.49 ms) | 287,668 (0.35 ms) | 53,855 (2.46 ms) | 63,731 (1.98 ms) | 166,816 (0.56 ms) |
| increment_count | 218,837 (0.57 ms) | 254,348 (0.39 ms) | 46,371 (2.86 ms) | 60,091 (2.19 ms) | 138,688 (0.62 ms) |
| hello (GET json) | 241,050 (0.48 ms) | 295,810 (0.35 ms) | 61,167 (2.14 ms) | 96,706 (1.32 ms) | 341,742 (0.57 ms) |
| static counter.js | 29,435 (3.76 ms) | 35,702 (5.52 ms) | 22,698 (5.55 ms) | 50,456 (2.25 ms) | 297,796 (3.14 ms) |

#### All endpoints, 1 server CPU, 16 connections

| Endpoint | Axum | ntex | leptos_wasi (`wasmtime serve`) | Lean (`wasmtime serve`) | Lean (custom host) |
|---|---:|---:|---:|---:|---:|
| counter page | 8,647 (2.11 ms) | 8,194 (3.34 ms) | 5,536 (4.87 ms) | 5,081 (4.66 ms) | 7,780 (2.14 ms) |
| about page | 13,412 (1.36 ms) | 11,674 (2.37 ms) | 6,745 (3.96 ms) | 6,195 (4.13 ms) | 11,708 (1.45 ms) |
| islands-router nav | 13,146 (1.38 ms) | 11,620 (2.38 ms) | 6,180 (4.22 ms) | 6,163 (3.74 ms) | 11,597 (1.45 ms) |
| get_count | 69,047 (0.28 ms) | 70,425 (0.32 ms) | 12,740 (1.53 ms) | 16,883 (1.26 ms) | 50,892 (0.34 ms) |
| increment_count | 61,507 (0.31 ms) | 61,564 (0.38 ms) | 12,430 (2.04 ms) | 15,446 (1.58 ms) | 43,034 (0.40 ms) |
| hello (GET json) | 71,026 (0.26 ms) | 71,687 (0.32 ms) | 15,496 (1.50 ms) | 26,691 (0.95 ms) | 82,256 (0.22 ms) |
| static counter.js | 15,888 (2.04 ms) | 11,303 (8.67 ms) | 6,644 (4.22 ms) | 14,281 (1.57 ms) | 79,523 (0.23 ms) |

Peak RSS on 4 CPUs: Axum 13 MiB, ntex 19 MiB, each Wasmtime server about
71 MiB.

**Reading it:**

- **Pages:** the custom host is 6–10% behind Axum and level with ntex.
- **Server functions:** the custom host does 55–70% of Axum and ntex.
- **Static files:** the custom host serves `/pkg` natively (`--assets`), so
  its row measures the host, not Leptos.
- **Open regression:** on `wasmtime serve` the lean adapter rendered pages
  7–10% slower than the original in this run. The
  [one-scan `<head>`](optimizations.md#one-scan-of-head) change narrowed it
  to about 7% on the counter page. Lean is faster than the original on
  server functions, JSON and static files.

Raw data: [`results/4cpu`](../benchmarks/compare/results/4cpu),
[`results/1cpu`](../benchmarks/compare/results/1cpu).

## Adapter and host

A small bench app (`benchmarks/guest`): `/plain` and `/json` are
`#[server]` functions, `/users/12345` a path-param server function, `/` a
routed SSR page and `/cached` the same page through `cache_ssr`.

### Adapter vs the original, `wasmtime serve`

req/s / p50 ms / p99 ms, 4 CPUs.

| Stack | `/plain` | `/json` | `/users/12345` | SSR `/` |
|---|---:|---:|---:|---:|
| Bare `wasi:http` guest (no Leptos) | 109,855 / 0.57 / 1.17 | 113,521 / 0.56 / 1.10 | 107,014 / 0.58 / 1.24 | – |
| Lean adapter | 102,406 / 0.61 / 1.29 | 100,836 / 0.62 / 1.29 | 109,804 / 0.57 / 1.19 | 63,446 / 0.99 / 2.04 |
| Original leptos_wasi | 63,012 / 0.99 / 2.09 | 62,722 / 0.99 / 2.12 | 70,098 / 0.90 / 1.89 | 43,322 / 1.46 / 2.99 |

Peak RSS: bare 25 MiB, lean 30–31 MiB, original 31–34 MiB.

### Host calls per warm request

Counted with `WASMTIME_LOG=trace` (`benchmarks/host/count-host-calls.sh`);
resource drops are not traced.

| Stack | `/plain` | `/json` | `/users/12345` | SSR `/` |
|---|---:|---:|---:|---:|
| Bare `wasi:http` guest | 9 | 9 | 9 | – |
| Lean adapter | 9 | 9 | 9 | 9 |
| Original leptos_wasi | 15 | 15 | 13 | 15 |

On the custom host, with the mailbox, the buffered paths above make 0 host
calls (counted with the host's `count-calls` feature); see
[optimizations](optimizations.md#mailbox-no-host-calls-for-ready-responses).

Paths that wait add only what they wait on:

| Path | Calls | Extra |
|---|---:|---|
| `/sleep` (server function awaiting a 20 ms timer) | 11 | `subscribe-duration`, `poll` |
| `/slow` (`<Suspense>` awaiting a 50 ms timer) | 12 | `subscribe-duration`, `poll`, a second write |

### Where uncached SSR time goes

| Variant of `/` | req/s |
|---|---:|
| `<Router>` + one `<Route>`, streamed (default) | 63,112 |
| Same, synchronous `to_html()` | 64,502 |
| Same page without `<Router>` | 97,856 (mean of 2) |
| `cache_ssr` (no render) | 109,661 |

`leptos_router` was about 21 of the 25 µs of CPU that uncached SSR adds.
That led to the [router patch](optimizations.md#patched-leptos_router):

| Endpoint | Patched router | Stock router |
|---|---:|---:|
| SSR `/` | 69,768 / 0.90 / 1.88 | 56,240 / 1.11 / 2.36 |
| Plaintext | 100,490 / 0.63 / 1.25 | 97,611 / 0.64 / 1.31 |
| SSR `/cached` | 104,852 / 0.59 / 1.25 | 110,448 / 0.57 / 1.16 |

Native per-request cost (`cargo test --release ssr_cost -- --ignored`):

| Variant | Stock | URL fast path | + server route path |
|---|---:|---:|---:|
| Routed `/` | 10,928 ns | 9,893 ns | 7,817 ns |
| Routed `/?a=1` | 11,547 ns | 10,591 ns | 8,092 ns |
| No router `/` | 938 ns | 945 ns | 935 ns |

### Custom host vs `wasmtime serve`

Same run, round 3 build, 4 CPUs.

| Endpoint | Custom host | Sync host (`a2509ba`) | `wasmtime serve` |
|---|---:|---:|---:|
| `/plain` | 364,846 / 0.17 / 0.34 | 386,260 / 0.16 / 0.30 | 101,599 / 0.61 / 1.31 |
| `/json` | 361,370 / 0.16 / 0.29 | 388,614 / 0.16 / 0.29 | 102,321 / 0.61 / 1.28 |
| `/users/12345` | 387,586 / 0.16 / 0.28 | 386,998 / 0.17 / 0.26 | 108,025 / 0.57 / 1.23 |
| SSR `/` | 138,606 / 0.47 / 0.78 | 173,749 / 0.33 / 1.03 | 63,369 / 0.99 / 2.06 |
| SSR `/cached` | 387,200 / 0.15 / 0.27 | 392,320 / 0.17 / 0.23 | 109,027 / 0.57 / 1.21 |
| Peak RSS | 49 MiB | 44 MiB | 31–34 MiB |

The shipped host is async: it can wait on timers and outbound HTTP without
blocking its worker. The sync host was an earlier version that could not.

Epoch interruption cost, separate run:

| Host | `/plain` | SSR `/` |
|---|---:|---:|
| Epoch interruption on (default) | 386,099 / 0.16 / 0.28 | 142,847 / 0.42 / 0.79 |
| `--no-epoch` | 376,740 / 0.17 / 0.32 | 165,692 / 0.38 / 0.53 |
| Sync host (`a2509ba`) | 389,971 / 0.16 / 0.28 | 177,838 / 0.36 / 0.71 |

`--epoch-path` (one worker, one CPU, 5 rounds) against the default host:
`/` +13.0%, `/json` +6.0%, `/cached` +8.9%.

### Native baselines

Same endpoints on ntex and Ruvel, separate run, 4 CPUs:

| Stack | `/plain` | `/json` | `/users/12345` | Peak RSS |
|---|---:|---:|---:|---:|
| ntex, native | 399,645 / 0.16 / 0.23 | 392,995 / 0.16 / 0.27 | 398,854 / 0.15 / 0.26 | 10 MiB |
| Ruvel, native | 368,517 / 0.16 / 0.36 | 370,457 / 0.16 / 0.38 | 361,215 / 0.17 / 0.44 | 7 MiB |
| Custom host | 375,406 / 0.17 / 0.33 | 368,820 / 0.17 / 0.32 | 389,985 / 0.16 / 0.28 | 49 MiB |
| Custom host, `--no-epoch` | 377,144 / 0.17 / 0.33 | 382,116 / 0.15 / 0.32 | 391,526 / 0.16 / 0.27 | 45 MiB |

All four are within about 8% and at the load-generator ceiling, so this
shows the sandboxed stack has caught up with native on these endpoints, not
which is faster.

### Feature gates

Each feature phase against the one before it. One worker on one CPU unless
noted; raw CSVs in [`benchmarks/host/results`](../benchmarks/host/results).

| Phase | Result |
|---|---|
| 0: host I/O, streaming, router patch on round 3 | Custom-host uncached SSR 133k → 175k req/s (4 CPUs) |
| 1–4: request handling, assets, `meta`, nonce | Every path within 3%; closest SSR `/` −2.9% over 5 rounds |
| 5: islands, split wasm | `/json` −0.3%, `/users/12345` +1.8%, `/` +0.9%, `/cached` +3.9% |
| 6: `islands-router` | Feature off: within 3%. On: islands example `/` about 70k → 54k req/s (4 CPUs) |
| 6 follow-up: tachys marker patch | Islands example `/` +4.1%, `/about` +3.3% |
| 7: route modes | Every path within 3%; an `Async` route is about 5% slower than out of order |
| 8: tracing, hardening | App code within 1.6% (`/cached` −3.1%, rerun +4.8%); host timeouts within 2% on `/json` (`/cached` −4.8%, rerun +1.8%) |
| Mailbox ABI ([PR #59](https://github.com/codeitlikemiley/leptos_wasi/pull/59)) | 1 CPU: `/json` +9.7%, `/users/12345` +13.8%, SSR `/` +7.3%, `/cached` +14.7%; compare `get_count` +8.6% (4 CPUs) |
| One-scan `<head>` ([PR #60](https://github.com/codeitlikemiley/leptos_wasi/pull/60)) | Compare custom host (1 CPU / 4 CPUs): counter +24.1% / +20.5%, about +31.9% / +33.3%, nav +32.9% / +34.5%; `wasmtime serve` counter +7.6% (1 CPU) |

### Wasmtime `Config` sweep (`wasmtime serve`)

| Config | Plaintext | SSR `/` | Peak RSS (MiB) |
|---|---:|---:|---:|
| Baseline | 100,800 | 62,353 | 31–33 |
| `pooling-allocator=y` | 101,997 | 64,041 | 30 |
| Pooling + 64 MiB memory, 1 MiB tables and stacks resident, 1000 warm slots | 96,182 | 64,668 | 63–65 |
| `memory-reservation=8G`, `memory-guard-size=4G`, `memory-may-move=n` | 99,864 | 59,530 | 30–32 |
| `-C inlining=y` | 99,978 | 53,676 | 32 |
| All of the above | 103,931 | 55,265 | 55–63 |
| 8 worker threads on 4 CPUs | 90,308 | 58,605 | 32 |

No setting gives a gain outside the ±5% spread.

## Reproduce

- Same-app comparison: [`benchmarks/compare/README.md`](../benchmarks/compare/README.md)
- Adapter and host, including the A/B gate:
  [`benchmarks/host/README.md`](../benchmarks/host/README.md)
