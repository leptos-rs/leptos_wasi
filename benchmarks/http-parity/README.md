# Leptos WASI HTTP benchmark

This fixture builds Preview 2 and final Preview 3 components against the checkout's `leptos-wasi-runtime`. Both hosts can run both ABIs. See [RESULTS.md](RESULTS.md) for measurements.

See [Direct Wasmtime](direct-wasmtime/README.md) for the standalone WASI HTTP guest and the shorter, matched Wasmtime tuning runs.

`/plain` and `/json` are typed Leptos server functions. `/users/<id>` echoes one segment using the same prefix callback on both ABIs; no file is opened. `/` renders a small SSR page through a cached route table. No hydration or database work is included.

## Reproduce

From this directory, using oha 1.17.0, Wasmtime 50.0.0 and Spin 4.3.0:

```sh
for profile in release bench-optimized; do
  for abi in p2 p3; do
    cargo build --locked --profile "$profile" --target wasm32-wasip2 \
        --no-default-features --features "$abi"
    cp "target/wasm32-wasip2/$profile/leptos_http_parity.wasm" \
        "target/wasm32-wasip2/$profile/$abi.wasm"
  done
done

wasmtime compile -O opt-level=2 -C cache=y \
    target/wasm32-wasip2/bench-optimized/p2.wasm \
    -o target/wasm32-wasip2/bench-optimized/p2.cwasm
cc -O2 -shared -fPIC -o target/tcp-nodelay.so tcp-nodelay.c -ldl

python3 matrix.py --wasmtime /path/to/wasmtime --spin /path/to/spin \
    --spin-fixture /path/to/leptos-spin/benchmarks/http-parity \
    --ruvel /path/to/parity_benchmark --laravel /path/to/laravel-parity-benchmark \
    --ntex /path/to/ntex-parity-benchmark --p2-build precompiled \
    --nodelay "$PWD/target/tcp-nodelay.so" > plan.json
python3 run.py --plan plan.json --oha /path/to/oha --output results-oha/parity
```

The default plan pairs 20 and 64 HTTP/1.1 keep-alive connections, three alternating rounds, a 25-second load warmup and a 15-second timed window. Server/client CPU masks default to 0–3/4–7. It sets Wasmtime P2 to reuse 20,000 with 64 HTTP body buffer chunks and P3 to reuse 128 with 16 in flight. Both enable native speed codegen and the compile cache. Spin's cache is enabled by default.

Omit `--nodelay` for stock Spin on every ABI. The local socket experiment changes only the two WASIp3 Spin configurations in the full plan; the WASIp2 Spin measurement uses the stock trigger. Do not precompile untrusted code into an artifact used with `--allow-precompiled`; only use the locally built artifact here.

For the short build/transport pilot, pass `--pilot` to `matrix.py` and `--path /plain --concurrency 64 --rounds 1 --warmup 2 --duration 5` to `run.py`. The optional Binaryen build needs the core linker wrapper (below); the pilot includes it if `p2-opt.wasm` is present.

```sh
export WASM_LD="$(rustc --print sysroot)/lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld/wasm-ld"
export WASM_OPT=/path/to/binaryen-133/bin/wasm-opt
cargo rustc --locked --target wasm32-wasip2 --profile bench-optimized \
    --no-default-features --features p2 -- \
    "-Clink-arg=--wasm-ld-path=$PWD/wasm-ld-opt"
cp target/wasm32-wasip2/bench-optimized/leptos_http_parity.wasm \
   target/wasm32-wasip2/bench-optimized/p2-opt.wasm
```
