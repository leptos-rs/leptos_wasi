#!/usr/bin/env bash
# Builds every server the plans run into $BENCH_OUT (default: ./out).
#
#   build.sh                  guest from the working tree + all servers
#   build.sh --guest-only     only the guest (lean.cwasm, lean-core.wasm)
#   build.sh --ref <git-ref>  guest of <git-ref> into $BENCH_OUT/<git-ref>/
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$here/../.."
out="${BENCH_OUT:-$here/out}"
wasmtime="${WASMTIME:-wasmtime}"
guest_only=0
ref=""
while [ $# -gt 0 ]; do
  case "$1" in
    --guest-only) guest_only=1 ;;
    --ref) ref="$2"; guest_only=1; shift ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
  esac
  shift
done

src="$root"
dest="$out"
if [ -n "$ref" ]; then
  tree="$out/src/$ref"
  rm -rf "$tree"
  git -C "$root" worktree prune
  git -C "$root" worktree add --detach "$tree" "$ref" >/dev/null
  src="$tree"
  # refs from before the move to the repository root kept the adapter in lean/
  if [ -d "$tree/lean/src" ]; then src="$tree/lean"; fi
  dest="$out/$ref"
fi
mkdir -p "$dest"

cargo build --release --target wasm32-wasip2 -p lean-parity --manifest-path "$src/Cargo.toml"
component="$src/target/wasm32-wasip2/release/lean_parity.wasm"
"$wasmtime" compile -O opt-level=2 "$component" -o "$dest/lean.cwasm"
rm -rf "$dest/core" && mkdir -p "$dest/core"
wasm-tools component unbundle "$component" --module-dir "$dest/core" -o "$dest/core/shell.wasm"
cp "$dest/core/unbundled-module0.wasm" "$dest/lean-core.wasm"

if [ "$guest_only" = 0 ]; then
  cargo build --release --manifest-path "$root/host/Cargo.toml"
  cp "$root/host/target/release/lean-wasmtime-host" "$out/"
  cargo build --release --manifest-path "$here/servers/ntex/Cargo.toml"
  cp "$here/servers/ntex/target/release/ntex-parity-benchmark" "$out/"
  cargo build --release --manifest-path "$here/servers/ruvel/Cargo.toml"
  cp "$here/servers/ruvel/target/release/ruvel-parity-benchmark" "$out/"
fi
echo "built into $dest"
