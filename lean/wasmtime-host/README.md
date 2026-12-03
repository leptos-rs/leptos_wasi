# Custom Wasmtime host

Runs the lean adapter's core wasm module on the Wasmtime 50 library with
its own HTTP/1.1 event loop (mio, one thread and one guest instance per
CPU, `SO_REUSEPORT`). It calls the guest's
`wasi:http/incoming-handler#handle` export directly and implements the
`wasi:http` imports the buffered request path uses as plain host functions.
The guest stays sandboxed: Wasmtime bounds-checks its memory and turns
faults into traps.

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

`--pooling` enables the pooling allocator; `--static` answers every
request with a constant and loads no wasm (host-only ceiling).

## Results

Median of 3 runs: req/s / p50 ms / p99 ms. oha, 64 connections, 5 s
warmup, 10 s runs, server on CPUs 0-3, client on CPUs 4-7, all stacks in
the same run on the round 3 build.

| Endpoint | Custom Wasmtime host | wasm2c + C host | `wasmtime serve` |
|---|---:|---:|---:|
| `/plain` | 382,839 / 0.16 / 0.22 | 386,118 / 0.17 / 0.25 | 102,124 / 0.61 / 1.25 |
| `/json` | 391,368 / 0.16 / 0.23 | 393,819 / 0.17 / 0.22 | 103,477 / 0.61 / 1.24 |
| `/users/12345` | 393,677 / 0.17 / 0.22 | 386,531 / 0.16 / 0.25 | 111,613 / 0.56 / 1.14 |
| SSR `/` | 175,966 / 0.32 / 0.55 | 202,521 / 0.29 / 0.67 | 63,073 / 1.00 / 2.04 |
| SSR `/cached` | 389,838 / 0.17 / 0.22 | 390,493 / 0.16 / 0.23 | 109,475 / 0.57 / 1.18 |
| Peak RSS | 43 MiB | 4 MiB | 29-32 MiB |

`--static` on the same host does 387,055 req/s on `/plain`, so every row
except SSR `/` is limited by the host loop and load generator. Only SSR
`/` measures guest speed: Cranelift code is 13% slower than gcc there.

`wasmtime serve` runs the component through the canonical ABI, the
`wasi:http` resource table and a hyper/tokio server; this host skips all
three, which is where the ~3.8x comes from.

## Limits

- Not a general WASI host: runs only modules whose imports match this
  adapter's request path. Timers, pollables and outbound HTTP trap.
- One long-lived instance per thread, one request at a time; no instance
  recycling, memory limit, fuel or epoch timeout.
- Minimal HTTP/1.1: keep-alive with `content-length` bodies only, no
  chunked encoding, TLS or HTTP/2, and busy-wait on full send buffers.
- A guest trap exits the process.
