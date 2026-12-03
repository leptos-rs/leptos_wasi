#!/bin/bash
# usage: count.sh <wasm> <path>  -> prints host calls for one warm request
W=~/repos/wasi-benchmark-tools/wasmtime-v50.0.0-x86_64-linux/wasmtime
pkill -f "addr 127.0.0.1:18200" 2>/dev/null; sleep 0.3
(WASMTIME_LOG=trace $W serve -S cli=y --max-instance-reuse-count 20000 --addr 127.0.0.1:18200 "$1" > /tmp/trace.log 2>&1 &)
sleep 3; for i in 1 2 3; do curl -s 127.0.0.1:18200$2 >/dev/null; done; sleep 0.5
L1=$(wc -l </tmp/trace.log); curl -s 127.0.0.1:18200$2 >/dev/null; sleep 0.5
tail -n +$((L1+1)) /tmp/trace.log > /tmp/one.log
pkill -f "addr 127.0.0.1:18200"
grep -o 'function="[^"]*"}: [a-z_:0-9]*: call' /tmp/one.log | sed 's/function="//; s/"}.*//' > /tmp/calls.txt
echo "$1 $2: $(wc -l < /tmp/calls.txt) host calls"; cat /tmp/calls.txt | tr '\n' ' '; echo
