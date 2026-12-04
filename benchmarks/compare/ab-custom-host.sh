#!/bin/bash
# A/B of every compare-app endpoint on the custom host; 4 CPUs by default.
# Usage: ./ab-custom-host.sh <base-host> <base-core.wasm> <cand-host> <cand-core.wasm> [rounds]
# One CPU: SERVER_CPUS=0 THREADS=1 CONNECTIONS=16 ./ab-custom-host.sh ...
# Prints round,side,endpoint,req/s. Run ./build.sh first for target/site.
set -euo pipefail
declare -A HOSTS=([base]=$(realpath "$1") [cand]=$(realpath "$3"))
declare -A CORES=([base]=$(realpath "$2") [cand]=$(realpath "$4"))
cd "$(dirname "$0")"
OHA=${OHA:-oha}
SITE=$PWD/target/site
pid=
stop() { [ -z "$pid" ] || kill "$pid" 2>/dev/null || true; }
trap stop EXIT
trap 'exit 130' INT TERM
ROUNDS=${5:-5}
SERVER_CPUS=${SERVER_CPUS:-0-3}
THREADS=${THREADS:-4}
CONNECTIONS=${CONNECTIONS:-64}
ADDR=127.0.0.1:18096
FORM="Content-Type: application/x-www-form-urlencoded"
run() { # name method path body header...
  local name=$1 m=$2 path=$3 body=$4; shift 4
  local args=(--no-tui --http-version 1.1 -c "$CONNECTIONS" -m "$m")
  for h in "$@"; do args+=(-H "$h"); done
  [ "$m" = POST ] && args+=(-d "$body")
  taskset -c 4-7 "$OHA" "${args[@]}" -z 2s "http://$ADDR$path" >/dev/null
  taskset -c 4-7 "$OHA" "${args[@]}" --output-format json -z 8s "http://$ADDR$path" | python3 -c "import json,sys;d=json.load(sys.stdin);c=d['statusCodeDistribution'];assert list(c)==['200'],c;print('$round,$side,$name,'+str(round(d['summary']['requestsPerSec'])))"
}
for round in $(seq "$ROUNDS"); do
  for side in base cand; do
    taskset -c "$SERVER_CPUS" "${HOSTS[$side]}" --threads "$THREADS" --assets "/pkg=$SITE/pkg" --addr $ADDR "${CORES[$side]}" >/dev/null 2>&1 &
    pid=$!; sleep 0.7
    run "counter page" GET / ""
    run "about page" GET /about ""
    run "islands-router nav" GET /about "" "Islands-Router: true"
    run "get_count" POST /api/get_count "" "$FORM"
    run "increment_count" POST /api/increment_count "current=41&operation_id=bench" "$FORM"
    run "hello (GET json)" GET /api/hello ""
    run "static counter.js" GET /pkg/counter.js ""
    kill $pid; wait $pid 2>/dev/null || true; pid=
  done
done
