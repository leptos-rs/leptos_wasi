# Leptos WASI and Spin: matched HTTP benchmark

## Results

Median of three release-mode runs per endpoint. Latencies are milliseconds; RSS is sampled peak resident size in MiB. The native rows are from the previous benchmark on this machine, not reruns.

| Endpoint | Stack | Requests/s | p50 (ms) | p99 (ms) | Peak RSS (MiB) |
|---|---|---:|---:|---:|---:|
| `/plain` | ntex | 465,678 | 0.129 | 0.181 | 10.5 |
| `/plain` | Ruvel | 409,464 | 0.146 | 0.441 | 7.2 |
| `/plain` | Laravel Rust | 167,470 | 0.376 | 0.680 | 20.0 |
| `/plain` | leptos_wasi + Wasmtime | 31,594 | 2.010 | 3.760 | 33.8 |
| `/plain` | leptos_wasi + Spin (final WASIp3) | 1,560 | 41.010 | 42.420 | 89.8 |
| `/plain` | leptos-spin + Spin (March RC) | 1,539 | 41.110 | 43.980 | 143.7 |
| `/json` | ntex | 466,091 | 0.129 | 0.191 | 10.6 |
| `/json` | Ruvel | 415,769 | 0.144 | 0.279 | 7.2 |
| `/json` | Laravel Rust | 166,999 | 0.377 | 0.677 | 20.4 |
| `/json` | leptos_wasi + Wasmtime | 31,744 | 2.010 | 3.700 | 34.8 |
| `/json` | leptos_wasi + Spin (final WASIp3) | 1,565 | 41.000 | 42.270 | 97.2 |
| `/json` | leptos-spin + Spin (March RC) | 1,537 | 41.140 | 44.000 | 156.4 |
| `/users/12345` | ntex | 456,695 | 0.130 | 0.195 | 10.7 |
| `/users/12345` | Ruvel | 409,286 | 0.148 | 0.279 | 7.3 |
| `/users/12345` | Laravel Rust | 155,966 | 0.405 | 0.726 | 20.8 |
| `/users/12345` | leptos_wasi + Wasmtime | 31,407 | 2.030 | 3.730 | 34.6 |
| `/users/12345` | leptos_wasi + Spin (final WASIp3) | 1,561 | 41.000 | 42.210 | 97.5 |
| `/users/12345` | leptos-spin + Spin (March RC) | 1,536 | 41.120 | 43.150 | 172.4 |

A same-session Ruvel plaintext sanity run returned 403,189 req/s (p50 0.146 ms, p99 0.504 ms, 7.1 MiB), 1.5% below its earlier median. The previous native-only SQLite lookup results were Laravel Rust 21,746, Ruvel 15,043, and ntex 11,324 req/s; there is no equivalent SQLite fixture in the Leptos runs.

## What the measurements show

- Wasmtime was about 20× faster than Spin **for the identical final-WASIp3 binary**. The final-WASIp3 and template-RC Spin guests both land near 1.55k req/s and 41 ms p50. Updating the ABI alone did not remove that latency under this load.
- The Spin loopback HTTP/1.1 path shows a delayed-ACK interaction. [Spin 4.3.0 hands the accepted TCP stream to Hyper without setting TCP_NODELAY](https://github.com/spinframework/spin/blob/83b512fdf5a11783fde1d8546117b672fe9dd46e/crates/trigger-http/src/server.rs#L287-L293), whereas [Wasmtime 50.0.0 sets it](https://github.com/bytecodealliance/wasmtime/blob/v50.0.0/src/commands/serve.rs#L1540-L1547). With the identical final-WASIp3 guest on Spin, a separate persistent-connection plaintext probe (36 serial requests per setting, first sample discarded) measured 41.717 ms median response read with default client ACK behavior, 0.324 ms with Linux `TCP_QUICKACK` set before each read, then 41.003 ms with default behavior on a fresh connection. This was a diagnostic, not a tuned benchmark or a direct measurement of guest execution time.
- The template guest exports `wasi:http/handler@0.3.0-rc-2026-03-15`. Spin [dispatches that ABI through its compatibility executor](https://github.com/spinframework/spin/blob/83b512fdf5a11783fde1d8546117b672fe9dd46e/crates/trigger-http/src/server.rs#L418-L438), which [instantiates the guest per request](https://github.com/spinframework/spin/blob/83b512fdf5a11783fde1d8546117b672fe9dd46e/crates/trigger-http/src/wasi.rs#L72-L80). The final-WASIp3 Spin guest uses the reuse path. Its lower measured process RSS is a useful signal, but the builds also differ in SDK and adapter versions, so this does not isolate the memory cost of instantiation.
- First follow-up: test the same Spin binary/guest with server-side `TCP_NODELAY` and rerun the matched load; then measure the cost of instance reuse and run a representative SSR workload. These results do not rank browser rendering, application performance, production deployment, or framework internals in isolation.

## Method and inputs

- Ubuntu 22.04.5 LTS, Linux 6.8.0-1060-aws, x86_64 Intel Xeon Platinum 8259CL @ 2.50 GHz, 8 vCPUs, 31 GiB RAM, no cgroup CPU quota. Server CPUs 0–3, client CPUs 4–7; `TOKIO_WORKER_THREADS=4` for the new runs.
- Plain HTTP/1.1 keep-alive on loopback, no TLS, reverse proxy, compression, or pipelining. `wrk` 4.2.0, 4 client threads, 64 connections, 2 s warmup, 5 s timed, 2 s client timeout, one server at a time. No per-request info logging for the Leptos runs (`RUST_LOG=warn`). Before each round checked HTTP 200, response body and content type on all three endpoints and on a second path ID. All 27 Leptos timed runs plus the Ruvel sanity run completed without reported client socket errors, timeouts, or non-2xx/3xx responses.
- `/plain` returns `Hello, World!`; `/json` serializes `{"message":"Hello, World!"}`; `/users/<id>` returns the matched segment. The fixtures invoke typed server functions; the path wrapper passes the segment in request context. No SSR, hydration, assets, or database. The native apps use their own normal handlers.
- RSS is sampled every 250 ms during each timed run and reported as the median of per-run peaks. For Wasmtime it is the `wasmtime serve` process; for Spin it is the HTTP trigger child only (launcher excluded); native benchmarks sample the application process. These are process RSS numbers, not a whole-process-tree total or live heap measurement.
- Wasmtime 50.0.0 (`ebe5e8df1`): `-S cli=y --max-instance-reuse-count 128 --max-instance-concurrent-reuse-count 16` for final WASIp3. Spin 4.3.0 (`83b512f`): default trigger settings (128 lifetime/16 concurrent reuse for final WASIp3 only). Both fixtures compile to `wasm32-wasip2`; the guest exports, not the Rust target name, determine the HTTP ABI.

| Stack | Source revision and build |
|---|---|
| leptos_wasi | `71816db2910c102bb47c061c2858b2a3bdcdc5a9`; local `leptos-wasi-runtime` 0.5.5, `wasip3` 0.9.0, Rust 1.99.0; same component on both hosts |
| leptos-spin | `64e371d235318cc53770e262970033a809a82f3a`; template's `leptos_wasi` 0.3.1, `spin-sdk` 6.0.0 and `wasip3` 0.6.0, Rust 1.100.0 |
| Ruvel | 0.19.1, `07f245d985645942c196e669962ede5101b2b42a`, Rust 1.100.0 |
| Laravel Rust | 0.1.5, `8e5cd9b7918d1bc53e1bda85065f3d4a66903118`, Rust 1.100.0 |
| ntex | 4.12.0, `ed233d9b2be20c22e02f4671e856b3b564d9b448`, Rust 1.100.0 |

See [README.md](README.md) for commands and [reference-results.csv](reference-results.csv) for per-run Leptos measurements and the one Ruvel sanity measurement. The prior native figures come from the Ruvel parity benchmark at `4562b0afaa9bf9ed14cc8391dfb1e4876aefc53f`.
