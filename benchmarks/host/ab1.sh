#!/bin/bash
# Guest-bound A/B: one custom-host worker on one CPU, so throughput measures
# guest and host work per request instead of the load generator's ceiling.
# Usage: ./ab1.sh <base-out-dir> <candidate-out-dir> [rounds] [paths...]
set -euo pipefail
cd "$(dirname "$0")"
BASE=$1 CANDIDATE=$2 ROUNDS=${3:-3}
shift $(($# < 3 ? $# : 3))
PATHS=("$@")
[ ${#PATHS[@]} -eq 0 ] && PATHS=(/json /users/12345 / /cached)
OHA=${OHA:-oha}
HOST=${HOST:-${BENCH_OUT:-$PWD/out}/lean-wasmtime-host}
# Set these to compare host builds as well as guests.
BASE_HOST=${BASE_HOST:-$HOST} CANDIDATE_HOST=${CANDIDATE_HOST:-$HOST}
ADDR=127.0.0.1:18095
# Defaults are the one-CPU gate; SERVER_CPUS=0-3 THREADS=4 CONNECTIONS=64
# gives the 4-CPU setup.
SERVER_CPUS=${SERVER_CPUS:-0} THREADS=${THREADS:-1} CONNECTIONS=${CONNECTIONS:-16}
for round in $(seq "$ROUNDS"); do
  for side in base candidate; do
    dir=$BASE host=$BASE_HOST
    [ "$side" = candidate ] && dir=$CANDIDATE host=$CANDIDATE_HOST
    taskset -c "$SERVER_CPUS" "$host" --threads "$THREADS" --addr "$ADDR" "$dir/lean-core.wasm" \
      >/dev/null 2>&1 &
    pid=$!
    sleep 0.5
    for path in "${PATHS[@]}"; do
      taskset -c 4-7 "$OHA" --no-tui -z 3s -c "$CONNECTIONS" "http://$ADDR$path" >/dev/null
      rps=$(taskset -c 4-7 "$OHA" --no-tui --output-format json -z 8s -c "$CONNECTIONS" \
        "http://$ADDR$path" | python3 -c \
        "import json,sys;print(round(json.load(sys.stdin)['summary']['requestsPerSec']))")
      echo "$round,$side,$path,$rps"
    done
    kill "$pid"
    wait "$pid" 2>/dev/null || true
  done
done
