#!/usr/bin/env bash
# Builds the shared compare app for every server:
#   target/site/pkg                         browser build (islands, split wasm)
#   target/release/compare-axum             Axum + leptos_axum
#   ntex/target/release/compare-ntex        ntex + leptos-ntex-unofficial
#   target/wasi/.../compare_wasi.wasm       original leptos_wasi (wasip2)
#   lean/target/.../compare_lean.wasm       lean adapter (wasmtime serve)
#   lean/target/run/core/unbundled-module0.wasm   lean core module (custom host)
#   ../wasmtime-host/target/release/lean-wasmtime-host
set -euo pipefail
cd "$(dirname "$0")"
here=$PWD
wasm_tools=${WASM_TOOLS:-wasm-tools}

# Leptos appends `_bg` to the wasm name unless this is set at compile time,
# which cargo-leptos does for its own server builds.
export LEPTOS_OUTPUT_NAME=counter

(cd app && cargo leptos build --release --split --frontend-only)

cargo build --release -p compare-axum
(cd ntex && cargo build --release --locked)

# The WASI guests read the split manifest from the preopened /site.
COMPARE_SITE_ROOT=/site CARGO_TARGET_DIR=target/wasi \
  cargo build --release -p compare-wasi --target wasm32-wasip2

(cd lean && COMPARE_PKG="$here/target/site/pkg" COMPARE_SITE_ROOT=/site \
  cargo build --release --target wasm32-wasip2)
rm -rf lean/target/run && mkdir -p lean/target/run/core
"$wasm_tools" component unbundle \
  lean/target/wasm32-wasip2/release/compare_lean.wasm \
  --module-dir lean/target/run/core -o lean/target/run/shell.wasm

(cd ../wasmtime-host && cargo build --release --locked)
