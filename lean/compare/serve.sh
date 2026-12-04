#!/usr/bin/env bash
# Starts all five servers for manual or browser checks:
#   3001 axum, 3002 ntex, 3003 leptos_wasi (wasmtime serve),
#   3004 lean (wasmtime serve), 3005 lean (custom host).
# Usage: WASMTIME=/path/to/wasmtime ./serve.sh [stop]
set -euo pipefail
cd "$(dirname "$0")"
logs=${LOGS:-target/logs}
pkill -f "[r]elease/compare-" || true
pkill -f "[w]asmtime serve .*compare_" || true
pkill -f "[l]ean-wasmtime-host .*compare" || true
[ "${1:-}" = stop ] && exit 0
mkdir -p "$logs"
site=$PWD/target/site
wasmtime=${WASMTIME:-wasmtime}
serve=("$wasmtime" serve -S cli=y --dir "$site::/site")
start() { local log=$1; shift; nohup "$@" >"$logs/$log.log" 2>&1 & }
start axum target/release/compare-axum 127.0.0.1:3001
WORKERS=${WORKERS:-2} start ntex ntex/target/release/compare-ntex 127.0.0.1:3002
start leptos_wasi "${serve[@]}" --addr 127.0.0.1:3003 \
  target/wasi/wasm32-wasip2/release/compare_wasi.wasm
start lean_serve "${serve[@]}" --addr 127.0.0.1:3004 \
  lean/target/wasm32-wasip2/release/compare_lean.wasm
start lean_host ../wasmtime-host/target/release/lean-wasmtime-host --threads 2 \
  --assets "/pkg=$site/pkg" --addr 127.0.0.1:3005 \
  lean/target/run/core/unbundled-module0.wasm
for port in 3001 3002 3003 3004 3005; do
  for _ in $(seq 50); do
    curl -sf -o /dev/null "http://127.0.0.1:$port/" && break
    sleep 0.2
  done
  echo "127.0.0.1:$port $(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$port/")"
done
