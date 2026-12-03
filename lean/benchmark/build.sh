#!/usr/bin/env bash
# Builds every server the plans run into $BENCH_OUT (default: ./out).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
lean="$here/.."
out="${BENCH_OUT:-$here/out}"
wasmtime="${WASMTIME:-wasmtime}"
mkdir -p "$out"

cargo build --release --target wasm32-wasip2 -p lean-parity --manifest-path "$lean/Cargo.toml"
component="$lean/target/wasm32-wasip2/release/lean_parity.wasm"
"$wasmtime" compile -O opt-level=2 "$component" -o "$out/lean.cwasm"
rm -rf "$out/core" && mkdir -p "$out/core"
wasm-tools component unbundle "$component" --module-dir "$out/core" -o "$out/core/shell.wasm"
cp "$out/core/unbundled-module0.wasm" "$out/lean-core.wasm"

cargo build --release --manifest-path "$lean/wasmtime-host/Cargo.toml"
cp "$lean/wasmtime-host/target/release/lean-wasmtime-host" "$out/"
cargo build --release --manifest-path "$here/servers/ntex/Cargo.toml"
cp "$here/servers/ntex/target/release/ntex-parity-benchmark" "$out/"
cargo build --release --manifest-path "$here/servers/ruvel/Cargo.toml"
cp "$here/servers/ruvel/target/release/ruvel-parity-benchmark" "$out/"
echo "built into $out"
