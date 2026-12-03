# Minimal WASIp3 HTTP benchmark

This fixture builds a component against the checkout's `leptos-wasi-runtime`, exports the final `wasi:http@0.3.0` guest and serves it on Wasmtime. See [RESULTS.md](RESULTS.md) for the matched native/Spin/Wasmtime comparison.

The three measured GETs are typed Leptos server functions, so they exercise the library's HTTP ingest, dispatch, context, serialization and response conversion. `/users/<id>` supplies one URL segment as request context to the fixed-path generated server function. This is not an SSR or hydration benchmark; nothing renders a page or loads an asset on the measured routes.

## Reproduce

From this directory, using `wrk` 4.2.0 and Wasmtime 50.0.0:

```sh
cargo build --locked --release --target wasm32-wasip2
python3 run.py --runtime wasmtime --label 'leptos_wasi + Wasmtime' \
    --server /path/to/wasmtime \
    --app target/wasm32-wasip2/release/leptos_http_parity.wasm \
    --wrk /path/to/wrk
```

The runner enables Wasmtime's WASI CLI imports (`-S cli=y`), pins server/client to CPUs 0–3/4–7, and explicitly sets the [Wasmtime WASIp3 instance reuse defaults](../../PRODUCTION.md#component-instance-reuse): 128 requests over an instance's lifetime, up to 16 in flight per instance. Adjust the CPU lists for a different host. New measurements and logs go to `results/`.

To test the **same final-WASIp3 component** on Spin 4.3.0 without recompiling:

```sh
python3 run.py --runtime spin --label 'leptos_wasi + Spin (final WASIp3)' \
    --server /path/to/spin --app spin.toml --wrk /path/to/wrk \
    --output results/spin-final
```
