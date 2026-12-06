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

### Latest five-server comparison

8-CPU x86-64 VM, Wasmtime 50.0.0, `oha`, median of 3 rotated rounds (`bench.py`), req/s (p99).

**4 server CPUs, 64 connections**

| Endpoint | Axum | ntex | leptos_wasi (wasmtime serve) | lean (wasmtime serve) | lean (custom host) |
|---|---:|---:|---:|---:|---:|
| counter page | 31,735 (3.73 ms) | 31,617 (3.61 ms) | 22,104 (5.58 ms) | 35,620 (3.48 ms) | 61,584 (1.69 ms) |
| about page | 49,402 (2.37 ms) | 45,588 (2.65 ms) | 25,951 (4.97 ms) | 51,120 (2.46 ms) | 108,760 (0.98 ms) |
| islands-router nav | 48,086 (2.43 ms) | 45,709 (2.36 ms) | 24,801 (5.24 ms) | 46,575 (2.83 ms) | 107,127 (1.01 ms) |
| get_count | 220,238 (0.56 ms) | 268,515 (0.44 ms) | 51,842 (2.51 ms) | 66,541 (1.96 ms) | 275,087 (0.47 ms) |
| increment_count | 216,761 (0.60 ms) | 250,951 (0.49 ms) | 44,059 (3.00 ms) | 57,494 (2.26 ms) | 232,445 (0.51 ms) |
| hello (GET json) | 235,802 (0.57 ms) | 274,552 (0.43 ms) | 59,889 (2.25 ms) | 95,943 (1.36 ms) | 356,857 (1.25 ms) |
| static counter.js | 27,624 (4.03 ms) | 35,428 (5.28 ms) | 22,112 (5.61 ms) | 49,065 (2.35 ms) | 296,339 (3.18 ms) |

**1 server CPU, 16 connections**

| Endpoint | Axum | ntex | leptos_wasi (wasmtime serve) | lean (wasmtime serve) | lean (custom host) |
|---|---:|---:|---:|---:|---:|
| counter page | 8,520 (2.83 ms) | 8,067 (3.36 ms) | 5,549 (5.22 ms) | 8,982 (3.18 ms) | 14,449 (1.55 ms) |
| about page | 13,372 (1.53 ms) | 11,411 (2.54 ms) | 6,878 (4.24 ms) | 11,532 (2.35 ms) | 26,489 (0.92 ms) |
| islands-router nav | 12,960 (1.92 ms) | 10,713 (2.86 ms) | 6,435 (4.20 ms) | 11,410 (2.27 ms) | 26,888 (0.86 ms) |
| get_count | 68,979 (0.32 ms) | 68,208 (0.36 ms) | 12,989 (2.00 ms) | 14,757 (1.51 ms) | 67,062 (0.36 ms) |
| increment_count | 61,518 (0.40 ms) | 60,743 (0.38 ms) | 11,235 (2.25 ms) | 12,894 (1.86 ms) | 59,515 (0.30 ms) |
| hello (GET json) | 71,344 (0.27 ms) | 70,153 (0.32 ms) | 15,301 (1.81 ms) | 23,249 (1.26 ms) | 90,189 (0.24 ms) |
| static counter.js | 15,825 (2.08 ms) | 10,940 (8.42 ms) | 5,688 (5.25 ms) | 13,345 (1.96 ms) | 79,680 (0.29 ms) |

Peak RSS:
- 4 CPUs: Axum 12.6 MiB, ntex 19.8 MiB, original `leptos_wasi` 66.3 MiB, lean (`wasmtime serve`) 67.8 MiB, lean (custom host) 73.8 MiB.
- 1 CPU: Axum 8.2 MiB, ntex 9.2 MiB, original `leptos_wasi` 37.6 MiB, lean (`wasmtime serve`) 36.9 MiB, lean (custom host) 54.6 MiB.

Raw data: `results/4cpu/measurements.csv`, `results/1cpu/measurements.csv`.

Notes:
- The custom host serves `/pkg` natively (`--assets`), before the guest
  runs, so its static row measures the host, not Leptos.
- The `hello` row on the custom host and the static rows at 4 CPUs are near
  what one `oha` process on 4 CPUs can send; they are not a ranking.
- On stock `wasmtime serve`, the lean adapter now beats the original
  `leptos_wasi` on all 7/7 endpoints (1.61× on the counter page and 1.97× on
  the about page at 4 CPUs; 1.62× and 1.68× at 1 CPU).
- `spin-p3/` serves the same `compare-app` as a WASIp3 component
  (`wasi:http/handler@0.3.2`) for Spin 4.x / SpinKube (`spin.toml`,
  `spinkube.yaml`), lifting 1-CPU Spin 4.3.0 throughput 4.9×–20.2× over WASIp2
  via instance reuse (4,428–4,933 req/s counter, 5,682–5,702 req/s about,
  6,207–6,299 req/s `get_count`, 5,668–5,767 req/s `increment_count`,
  7,964–8,002 req/s `hello`, 7,773–7,856 req/s static `counter.js`).
