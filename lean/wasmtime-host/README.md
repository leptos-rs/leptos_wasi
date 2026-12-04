# Custom Wasmtime host

Runs the lean adapter's core wasm module on the Wasmtime 50 library with
its own HTTP/1.1 server (one current-thread tokio runtime per worker,
`SO_REUSEPORT`). It calls the guest's `wasi:http/incoming-handler#handle`
export directly and implements the `wasi:http`, `wasi:io` and
`wasi:clocks` imports the adapter uses as plain host functions. The guest
stays sandboxed: Wasmtime bounds-checks its memory and turns faults into
traps.

This is the same design as `../wasm2c/host.c`, so comparing the two
separates the cost of the host from the cost of the code generator.

## Run

```sh
cargo build --release --target wasm32-wasip2 -p lean-parity   # in lean/
wasm-tools component unbundle target/wasm32-wasip2/release/lean_parity.wasm \
  --module-dir core -o core/shell.wasm
cargo build --release --manifest-path wasmtime-host/Cargo.toml
wasmtime-host/target/release/lean-wasmtime-host --threads 4 \
  --addr 127.0.0.1:8080 core/unbundled-module0.wasm
```

| Option | Default | Meaning |
|---|---|---|
| `--threads` | 4 | worker threads, each with its own listener and instances |
| `--instances-per-thread` | 64 | concurrent guest instances per worker |
| `--max-instance-reuse-count` | 20000 | requests per instance before it is replaced |
| `--max-memory-mib` | 256 | linear memory limit per instance |
| `--max-body-mib` | 16 | request body limit (413 above it) |
| `--timeout-ms` | 30000 | wall-clock limit per request (504), also enforced by epoch interruption (504) |
| `--read-timeout-ms` | 10000 | a started request must arrive in full within this (408, then close) |
| `--idle-timeout-ms` | 60000 | close a keep-alive connection idle this long; 0 keeps it open |
| `--no-epoch` | off | skip epoch interruption (faster SSR, but CPU loops can no longer be stopped) |
| `--epoch-path` | none | repeatable; epoch interruption only for paths under this prefix (`/api` matches `/api` and `/api/...`). Other paths run on a second engine without epoch checks, so a CPU loop there is never stopped |
| `--no-pooling` | off | use on-demand allocation instead of the pooling allocator |
| `--static` | off | answer with a constant and load no wasm (host-only ceiling) |

## Behaviour

- **Fast path:** a request whose futures are ready makes the same 9 host
  calls as before; nothing async is created unless the guest polls.
- **Async host calls:** `monotonic-clock.subscribe-duration`, `poll`,
  `outgoing-handler.handle` (reqwest with rustls and webpki roots) and the
  incoming-response body stream. Checked over HTTPS against `example.com`
  and `httpbin.org`; expired, self-signed and wrong-host certificates come
  back as `TLS-certificate-error`, an unknown host as
  `destination-not-found`. While the guest waits, its worker keeps
  serving other connections with other instances.
- **Streaming:** if the guest polls after writing part of its body, the
  response switches to `transfer-encoding: chunked` and the written part
  is sent before waiting.
- **Instances:** idle instances are reused per worker up to the reuse
  count. An instance that traps, times out or returns no response is
  dropped and the client gets 500 or 504; the next request gets a fresh
  instance.

Checked by hand with the round 3 build (`/plain`, `/json`,
`/users/12345`, `/`, `/cached`, 405 on POST) and the `devin/lean-full`
build (`/sleep` 21 ms, `/fetch` against a local server and a refused
port, `/slow` streamed in two chunks 43 ms apart, 302 and 418 with
cookies, `--timeout-ms 10` on `/sleep` gives 504 and the next request
succeeds, a 6.7 MB fetch under `--max-memory-mib 2` traps to 500 and the
next request succeeds, reuse count 1).

## Results

Median of 3 runs: req/s / p50 ms / p99 ms. oha, 64 connections, 5 s
warmup, 10 s runs, server on CPUs 0-3, client on CPUs 4-7, all stacks in
the same run on the round 3 build.

Async host (this version, before the target preload below) against the
previous synchronous host and `wasmtime serve`:

| Endpoint | Async host | Sync host (`a2509ba`) | `wasmtime serve` |
|---|---:|---:|---:|
| `/plain` | 364,846 / 0.17 / 0.34 | 386,260 / 0.16 / 0.30 | 101,599 / 0.61 / 1.31 |
| `/json` | 361,370 / 0.16 / 0.29 | 388,614 / 0.16 / 0.29 | 102,321 / 0.61 / 1.28 |
| `/users/12345` | 387,586 / 0.16 / 0.28 | 386,998 / 0.17 / 0.26 | 108,025 / 0.57 / 1.23 |
| SSR `/` | 138,606 / 0.47 / 0.78 | 173,749 / 0.33 / 1.03 | 63,369 / 0.99 / 2.06 |
| SSR `/cached` | 387,200 / 0.15 / 0.27 | 392,320 / 0.17 / 0.23 | 109,027 / 0.57 / 1.21 |
| Peak RSS | 49 MiB | 44 MiB | 31-34 MiB |

Where the SSR cost goes (final code, separate run):

| Host | `/plain` | SSR `/` |
|---|---:|---:|
| Async, epoch interruption on (default) | 386,099 / 0.16 / 0.28 | 142,847 / 0.42 / 0.79 |
| Async, `--no-epoch` | 376,740 / 0.17 / 0.32 | 165,692 / 0.38 / 0.53 |
| Sync host (`a2509ba`) | 389,971 / 0.16 / 0.28 | 177,838 / 0.36 / 0.71 |

- **Epoch interruption** costs about 14% on uncached SSR: Cranelift adds a
  deadline check at every function entry and loop header. Without it a
  guest stuck in a CPU loop cannot be stopped (the wall-clock timeout only
  fires when the guest yields), so it stays on by default.
- **Async calls** account for the remaining ~7% (inferred, not
  profiled): the guest runs on a fiber stack and the host imports are
  async. The request target is copied into guest memory before `handle`
  instead of through a nested `cabi_realloc` call inside the import,
  which avoids a second fiber stack per request; `--no-epoch` SSR read
  159k before that change and 166k after, in different runs.
- **`--no-pooling`** drops to about 45k req/s. Reading Wasmtime's source,
  fiber stacks then come from `mmap` instead of a pool.
- `/plain`, `/json`, `/users/12345` and `/cached` stay at the host-loop
  ceiling on every variant.
- **`--epoch-path /api`** keeps the CPU-loop stop for `/api/...` only.
  `ab1.sh` (one worker, one CPU, 5 rounds) against the default host:
  `/` +13.0%, `/json` +6.0%, `/cached` +8.9%; the default host with the
  lane code but no `--epoch-path` reads −0.2% to +2.6%. The bench app's
  `/spin` loops forever: with `--epoch-path /spin --timeout-ms 1000` it
  returns 504 after about 1 s and the next request is served.

Against native frameworks (final code, separate run, same setup):

| Stack | `/plain` | `/json` | `/users/12345` | Peak RSS |
|---|---:|---:|---:|---:|
| ntex, native | 399,645 / 0.16 / 0.23 | 392,995 / 0.16 / 0.27 | 398,854 / 0.15 / 0.26 | 10 MiB |
| Ruvel, native | 368,517 / 0.16 / 0.36 | 370,457 / 0.16 / 0.38 | 361,215 / 0.17 / 0.44 | 7 MiB |
| Async host | 375,406 / 0.17 / 0.33 | 368,820 / 0.17 / 0.32 | 389,985 / 0.16 / 0.28 | 49 MiB |
| Async host, `--no-epoch` | 377,144 / 0.17 / 0.33 | 382,116 / 0.15 / 0.32 | 391,526 / 0.16 / 0.27 | 45 MiB |

All four are within about 8% of each other and close to what one oha
process on 4 CPUs can drive, so this shows the wasm stack has caught up
with native on these endpoints, not which is faster.

## Limits

- Not a general WASI host: runs only modules whose imports match this
  adapter. Unknown imports trap when called.
- Outbound HTTP: GET-style requests only (no outgoing request body or
  headers), whole response buffered before the guest sees it.
- Minimal HTTP/1.1: keep-alive with `content-length` request bodies only;
  no chunked requests, TLS or HTTP/2 on the server side.
- Not portable: the module only runs on this host, not on Spin or
  `wasmtime serve`.
