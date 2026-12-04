# Custom Wasmtime host

`lean-wasmtime-host` serves apps built with `leptos-wasi-lean`. It calls the
app's `wasi:http` handler on the core module directly, with its own HTTP/1.1
server, and keeps the guest sandboxed with memory limits, timeouts and
instance recycling. It runs only modules built with this adapter.

```sh
cargo build --release
wasm-tools component unbundle app.wasm --module-dir core -o core/shell.wasm
target/release/lean-wasmtime-host --threads 4 --addr 127.0.0.1:8080 \
  core/unbundled-module0.wasm
```

Options, behaviour and limits: [docs/custom-host.md](../docs/custom-host.md).
Results: [docs/benchmarks.md](../docs/benchmarks.md).
