# Same-app comparison

One Leptos app (`app/`), served five ways, so every server renders the same
pages, calls the same server functions and serves the same split browser
assets.

The app is the original leptos_wasi counter example: a server-rendered page
with one lazy `#[island]` counter that loads through `get_count` and
increments through `increment_count`, plus an `/about` page for
`islands-router` navigation and a JSON `hello` server function. Like the
original example without its store, `get_count` returns 0 and
`increment_count` returns `current + 1`.

| Port | Server | Crate |
|---:|---|---|
| 3001 | Axum + `leptos_axum` | `axum/` |
| 3002 | ntex + [`leptos-ntex-unofficial`](https://crates.io/crates/leptos-ntex-unofficial) 0.8 | `ntex/` |
| 3003 | Original `leptos_wasi` on `wasmtime serve` | `wasi/` |
| 3004 | Lean adapter on `wasmtime serve` | `lean/` |
| 3005 | Lean adapter on the custom Wasmtime host (`../../host`) | `lean/` |

ntex has no official Leptos integration. `leptos-ntex-unofficial` is a
community port of `leptos_actix`: route registration, `/pkg` serving and an
ntex `server_fn` backend. The app picks that backend with the `ntex` feature.

## Run it

```sh
WASM_TOOLS=/path/to/wasm-tools ./build.sh       # browser assets + all servers
WASMTIME=/path/to/wasmtime ./serve.sh           # start all five; `./serve.sh stop`
python3 browser_test.py --cdp http://localhost:29229   # or without --cdp
python3 bench.py --oha /path/to/oha --wasmtime /path/to/wasmtime \
  --output results/4cpu                                 # 4 server CPUs, -c 64
python3 bench.py --oha ... --wasmtime ... --server-cpus 0 --concurrency 16 \
  --output results/1cpu                                 # 1 server CPU
python3 summarize.py results/4cpu/measurements.csv
```

`browser_test.py` checks each server in Chromium: both pages render without
JS and in standards mode, `/about` loads the main wasm but not the island
chunk, `/` fetches the chunk, the counter loads and increments twice through
the server functions, `islands-router` navigation sends `Islands-Router: true`
without reloading the document and keeps island state, back/forward work, and
no console or page errors appear. Screenshots go to `screenshots/`. A
recording of this check on all five servers is on
[PR #57](https://github.com/codeitlikemiley/leptos_wasi/pull/57#issuecomment-7400155872).

`bench.py` pins servers to `--server-cpus` (workers = CPU count) and `oha`
to `--client-cpus`, checks every endpoint returns 200 first, then runs a 2 s
warmup and an 8 s measurement per endpoint, per round. A run with errors or a
non-200 status is rejected.

## Results

### Latest custom host (after mailbox ABI and one-scan `<head>`)

8-CPU x86-64 VM, Wasmtime 50, `oha`, median of 5 rounds (`./ab-custom-host.sh`), req/s.
The other servers below were not re-measured for PR #59 and PR #60.

| Endpoint | 4 CPUs (64 conn) | 1 CPU (16 conn) |
|---|---:|---:|
| counter page | 33,725 | 8,514 |
| about page | 52,678 | 13,117 |
| islands-router nav | 52,854 | 13,157 |
| get_count | 180,402 | 51,552 |
| increment_count | 146,543 | 43,633 |
| hello (GET json) | 370,969 | 85,807 |
| static counter.js | 291,878 | 77,915 |

Raw data: `results/head-scan-custom-host-4cpu.csv`, `results/head-scan-custom-host-1cpu.csv`.

### Five-server baseline (before mailbox ABI and one-scan `<head>`)

8-CPU x86-64 VM, Wasmtime 50, oha. Median of 3 rounds, req/s (p99).

**4 server CPUs, 64 connections**

| Endpoint | Axum | ntex | leptos_wasi (wasmtime serve) | lean (wasmtime serve) | lean (custom host) |
|---|---:|---:|---:|---:|---:|
| counter page | 33,248 (3.47 ms) | 32,894 (3.32 ms) | 21,379 (6.15 ms) | 19,886 (5.74 ms) | 31,128 (2.55 ms) |
| about page | 49,835 (2.35 ms) | 46,401 (2.35 ms) | 26,286 (4.95 ms) | 23,860 (4.73 ms) | 46,720 (1.63 ms) |
| islands-router nav | 49,671 (2.32 ms) | 46,123 (2.36 ms) | 26,033 (5.00 ms) | 23,479 (4.88 ms) | 46,356 (2.01 ms) |
| get_count | 233,422 (0.49 ms) | 287,668 (0.35 ms) | 53,855 (2.46 ms) | 63,731 (1.98 ms) | 166,816 (0.56 ms) |
| increment_count | 218,837 (0.57 ms) | 254,348 (0.39 ms) | 46,371 (2.86 ms) | 60,091 (2.19 ms) | 138,688 (0.62 ms) |
| hello (GET json) | 241,050 (0.48 ms) | 295,810 (0.35 ms) | 61,167 (2.14 ms) | 96,706 (1.32 ms) | 341,742 (0.57 ms) |
| static counter.js | 29,435 (3.76 ms) | 35,702 (5.52 ms) | 22,698 (5.55 ms) | 50,456 (2.25 ms) | 297,796 (3.14 ms) |

**1 server CPU, 16 connections**

| Endpoint | Axum | ntex | leptos_wasi (wasmtime serve) | lean (wasmtime serve) | lean (custom host) |
|---|---:|---:|---:|---:|---:|
| counter page | 8,647 (2.11 ms) | 8,194 (3.34 ms) | 5,536 (4.87 ms) | 5,081 (4.66 ms) | 7,780 (2.14 ms) |
| about page | 13,412 (1.36 ms) | 11,674 (2.37 ms) | 6,745 (3.96 ms) | 6,195 (4.13 ms) | 11,708 (1.45 ms) |
| islands-router nav | 13,146 (1.38 ms) | 11,620 (2.38 ms) | 6,180 (4.22 ms) | 6,163 (3.74 ms) | 11,597 (1.45 ms) |
| get_count | 69,047 (0.28 ms) | 70,425 (0.32 ms) | 12,740 (1.53 ms) | 16,883 (1.26 ms) | 50,892 (0.34 ms) |
| increment_count | 61,507 (0.31 ms) | 61,564 (0.38 ms) | 12,430 (2.04 ms) | 15,446 (1.58 ms) | 43,034 (0.40 ms) |
| hello (GET json) | 71,026 (0.26 ms) | 71,687 (0.32 ms) | 15,496 (1.50 ms) | 26,691 (0.95 ms) | 82,256 (0.22 ms) |
| static counter.js | 15,888 (2.04 ms) | 11,303 (8.67 ms) | 6,644 (4.22 ms) | 14,281 (1.57 ms) | 79,523 (0.23 ms) |

Peak RSS (4 CPUs): Axum 13 MiB, ntex 19 MiB, each Wasmtime server about
71 MiB.

Notes:
- The custom host serves `/pkg` natively (`--assets`), before the guest
  runs, so its static row measures the host, not Leptos.
- The `hello` row on the custom host and the static rows at 4 CPUs are near
  what one `oha` process on 4 CPUs can send; they are not a ranking.
- On the pages, the lean adapter on `wasmtime serve` is 7–10% behind the
  original leptos_wasi. In a one-CPU A/B of `/` (16 connections), the
  original did 5,813 req/s, lean 5,081, and lean without `.meta()` 5,330.
  The rest of the gap is not explained yet.
