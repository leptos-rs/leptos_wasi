# Standalone WASI HTTP on Wasmtime

See [RESULTS.md](RESULTS.md) for the measured comparison and tuning outcomes.

The direct guest uses the WASI Preview 2 HTTP proxy bindings and no Leptos,
`leptos-wasi-runtime`, executor, router, HTTP implementation, or host-side
custom embedder. Both guests run on the same Wasmtime 50.0.0 HTTP server. The
direct guest emits fixed plaintext and JSON bytes and echoes a dynamic path
segment. The JSON response is not serialized at request time in this
lower-overhead control. There is no direct SSR endpoint.

From this directory, after building the Leptos WASIp2 artifacts as in the
parent README:

```sh
cargo +1.99.0 build --manifest-path direct/Cargo.toml --locked --release --target wasm32-wasip2
wasmtime compile -O opt-level=2 -C cache=y \
    direct/target/wasm32-wasip2/release/direct_wasi_http.wasm \
    -o direct/target/direct.cwasm
python3 run-short.py --fixture .. --wasmtime "$(command -v wasmtime)" --oha "$(command -v oha)" \
    --output target/short --direct direct/target/direct.cwasm
python3 report-short.py target/short
```

Both reference components are precompiled locally with Cranelift speed
optimization. The runtime flags are reuse 20,000 and 64 outgoing body buffer
chunks. The comparison uses oha 1.17.0, 64 HTTP/1.1 keep-alive
connections, server/client CPUs 0–3/4–7, 5 seconds of concurrent warmup and
10 seconds timed, three runs with direct before Leptos in each round. It checks successful status
distributions and validates payloads including a second path parameter.

The one-run plaintext flag screen compares Wasmtime's default allocator, explicit pool limits and
on-demand allocation, signal traps and guard sizes, Cranelift settings, and
the costs of epoch, fuel, and deterministic modes where accepted by the CLI.
The host normally autodetects ISA features; explicit flags are only tested on
a VM with the required ISA. Pooling is already preferred by Wasmtime 50's
`serve` when its address-space probe succeeds. A smaller pool is a capacity
choice, not an automatic throughput gain. Up to one candidate is then
confirmed against the tuned reference on plaintext and SSR in three runs.

Startup and profiling are outside this short follow-up. The controls are from the Wasmtime guides for
[fast execution](https://docs.wasmtime.dev/examples-fast-execution.html),
[fast compilation](https://docs.wasmtime.dev/examples-fast-compilation.html),
[interruption](https://docs.wasmtime.dev/examples-interrupting-wasm.html),
[determinism](https://docs.wasmtime.dev/examples-deterministic-wasm-execution.html),
[cache configuration](https://docs.wasmtime.dev/cli-cache.html), and
[profiling](https://docs.wasmtime.dev/examples-profiling.html). Disabling
execution limits or determinism is not a deployment recommendation. Load
precompiled artifacts only when you trust their provenance and CPU target.
