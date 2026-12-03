# wasm2c experiment

Runs the lean adapter's core wasm module as native code: the module is
translated to C with wasm2c, compiled with gcc, and linked into a small
epoll HTTP/1.1 host (`host.c`) that implements the `wasi:http` imports the
request path uses. This is an experiment, not a production host.

## Build

Needs `wasm-tools` (1.243.0 used), WABT `wasm2c` (1.0.37 used) and gcc.

```sh
cargo build --release --target wasm32-wasip2 -p lean-parity
wasm-tools component unbundle target/wasm32-wasip2/release/lean_parity.wasm \
  --module-dir core -o core/shell.wasm
wasm2c core/unbundled-module0.wasm -n lean -o gen/lean.c
python3 wasm2c/gen_stubs.py gen/lean.h wasm2c/stubs.c
W=/path/to/wabt
gcc -O2 -pthread wasm2c/host.c wasm2c/stubs.c gen/lean.c \
  $W/share/wabt/wasm2c/wasm-rt-impl.c $W/share/wabt/wasm2c/wasm-rt-mem-impl.c \
  -I$W/include -I$W/share/wabt/wasm2c -Igen -lm -o lean-w2c
./lean-w2c --threads 4 --addr 127.0.0.1:8080
```

## Results

Median of 3 runs: req/s / p50 ms / p99 ms / peak RSS. oha, 64 connections,
5 s warmup, 10 s runs, server on CPUs 0-3, client on CPUs 4-7. Wasmtime
50.0.0 with `-O opt-level=2 -C cache=y --max-instance-reuse-count 20000
-S http-outgoing-body-buffer-chunks=64` and a precompiled component.

| Endpoint | wasm2c + C host | Wasmtime serve |
|---|---:|---:|
| `/plain` | 388,435 / 0.17 / 0.33 / 4.0 MiB | 96,190 / 0.64 / 1.37 / 31.0 MiB |
| `/json` | 388,938 / 0.17 / 0.26 / 4.0 MiB | 100,798 / 0.62 / 1.28 / 30.0 MiB |
| `/users/12345` | 392,351 / 0.15 / 0.26 / 4.0 MiB | 112,617 / 0.56 / 1.15 / 28.8 MiB |
| SSR `/` | 199,778 / 0.31 / 0.75 / 4.0 MiB | 61,802 / 1.01 / 2.18 / 30.5 MiB |
| SSR `/cached` | 385,584 / 0.16 / 0.24 / 4.0 MiB | 108,544 / 0.58 / 1.25 / 30.8 MiB |

The same C host answering `/plain` with a constant and no wasm (`--static`)
does 386,088 req/s, so on every endpoint except SSR `/` the wasm2c build is
limited by the host and load generator, not by the guest.

## Limits of the host

- One instance per worker thread lives forever; there is no per-request
  isolation, no instance recycling and no memory limit.
- Resource handles are constants; one request at a time per instance.
- Only the imports the buffered request path uses are implemented. Timers,
  pollables and outbound HTTP abort the process.
- HTTP parsing is minimal: HTTP/1.1 keep-alive with `content-length` bodies
  only, no chunked encoding, TLS or HTTP/2, and blocking sends.
- A guest trap ends the process.
