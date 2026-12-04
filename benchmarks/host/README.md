# Benchmark harness

Reproduces the lean adapter benchmarks: the round 3 lean build on the
custom Wasmtime host and on `wasmtime serve`, against native ntex and
Ruvel serving the same endpoints.

## Requirements

- Linux with at least 8 CPUs (server pinned to 0-3, load generator to 4-7)
- Rust with `wasm32-wasip2`
- Wasmtime 50.0.0, `wasm-tools` 1.243.0, `oha` 1.17.0, Python 3

## Build

```sh
export BENCH_OUT=$PWD/out WASMTIME=/path/to/wasmtime   # wasm-tools on PATH
./build.sh
```

`build.sh` builds the lean bench guest, precompiles it for
`wasmtime serve` (`lean.cwasm`), extracts its core module for the custom
host (`lean-core.wasm`), and builds the custom host, `servers/ntex`
(ntex 4.12.0) and `servers/ruvel` (Ruvel at `hexuria/framework@4562b0a`).

## Run

```sh
python3 run.py --plan plans/regression.json --oha /path/to/oha --output results/latest
python3 summarize.py results/latest/measurements.csv
```

Defaults: 3 rounds, 64 connections, 5 s warmup, 10 s timed runs. Stack
order rotates each round. Each server is smoke-checked before it is
measured, and a run with any non-2xx response or client error is
rejected. `run.py` refuses to start if the port is already taken: the
custom host uses `SO_REUSEPORT`, so a leftover server would silently
take half the connections.

| Plan | Stacks | Paths | Time |
|---|---|---|---:|
| `regression.json` | custom host, `wasmtime serve` | 5 lean paths | ~8 min |
| `native.json` | ntex, Ruvel, custom host (epoch on/off) | 3 shared paths (5 for the hosts) | ~13 min |
| `full.json` | all of the above plus `--static` host ceiling | | ~17 min |

Use `regression.json` after an adapter change: compare its medians with
`results/run14.csv` (custom host) and the `wasmtime serve` column. Run-to-
run spread is about ±5%, so only treat larger moves as regressions.

## A/B gate for a change

Build the base and the candidate guest into separate directories, then
measure both in the same run:

```sh
BENCH_OUT=$PWD/out/base ./build.sh --guest-only --ref <base-ref>
BENCH_OUT=$PWD/out/cand ./build.sh --guest-only
# --ref builds into $BENCH_OUT/<base-ref>/
BASE=$PWD/out/base/<base-ref> CANDIDATE=$PWD/out/cand \
  python3 run.py --plan plans/ab.json --oha /path/to/oha --output results/ab
python3 compare.py results/ab/measurements.csv
```

`compare.py` passes a path whose candidate median is within 3% of base,
asks for a 5-round rerun (`--rounds 5`) between 3% and 5% lower, and fails
beyond that.

On 4 worker threads every fast path sits at the load generator's limit and
`wasmtime serve` spreads about ±7% between runs, so a few percent of guest
cost is invisible there. `ab1.sh` runs one custom-host worker on one CPU
against 16 connections, so throughput is bound by the guest and host work
per request; its spread is about ±3%:

```sh
OHA=/path/to/oha ./ab1.sh out/base/<base-ref> out/cand 5 /users/12345 /cached /
```

To compare host builds too, set `BASE_HOST` and `CANDIDATE_HOST` to the two
binaries; both default to `HOST`.

## Recorded runs

`results/` holds the raw `measurements.csv` of each run in
[`docs/benchmarks.md`](../../docs/benchmarks.md):

- `run14.csv`: async host vs sync host vs `wasmtime serve`, 5 paths
- `run16.csv`: epoch interruption ablation, `/plain` and SSR `/`
- `run17.csv`: ntex and Ruvel vs the custom host
- `phase0-ab.csv`: round 3 vs Phase 0 (zero-cost features, router patch)
- `phase1-4-ab-wasmtime.csv`: Phase 0 vs Phases 1–4, 5 rounds, 4 threads
- `phase1-4-ab-1thread.csv`: the same pair through `ab1.sh` (3 + 5 rounds)
- `phase5-ab-1thread.csv`: Phase 4 (`0bf521e`) vs Phase 5, `ab1.sh`, 5 rounds
- `phase5-islands-4thread.txt`: `examples/islands` on the custom host
  (4 threads, 64 connections): `/`, `/about` and embedded `/pkg/islands.js`
- `phase6-ab-1thread.csv`: Phase 5 vs Phase 6 (feature off), `ab1.sh`, 5 rounds
- `phase6-islands-router-ab.csv`: `examples/islands` with `islands-router`
  off and on, 4 threads, 3 rounds
- `phase6-islands-router-4thread.txt`: the same app with and without an
  `Islands-Router` header
- `phase7-ab-1thread.csv`: Phase 6 (`435eecc`) vs Phase 7, `ab1.sh`, 3 rounds
- `phase7-async-1thread.csv`: Phase 7, `/` (out of order) vs the same page
  as an `SsrMode::Async` route, `ab1.sh`, 2 rounds (both sides one build)
- `phase8-guest-ab-1thread.csv`: Phase 7 vs Phase 8 guest on the Phase 8
  host, `ab1.sh`, 5 rounds on four paths then 5 more on `/` and `/cached`
- `phase8-host-ab-1thread.csv`: Phase 7 host vs Phase 8 host (read and
  idle timeouts), Phase 7 guest, 5 rounds
- `phase8-host-ab-1thread-rerun.csv`: the same with the reusable deadline
  timer, plus the Phase 8 host with `--idle-timeout-ms 0`, 3 rounds
- `abi-mailbox-1thread.csv`: previous host and guest vs both with the
  `lean:mailbox` ABI, `ab1.sh`, 5 rounds
- `abi-mailbox-4thread.csv`: the same pair, 4 workers on 4 CPUs, 64
  connections, 5 rounds
- `abi-mailbox-fallback-1thread.csv`: previous vs mailbox host, both running
  the previous guest (no mailbox export), 3 rounds

The `/plain`, `/json`, `/users/12345` and `/cached` rows of every fast
stack sit at about 390k req/s, which is also what the host does with no
wasm (`--static`). That is the load generator's limit on 4 CPUs, so those
rows cannot rank the fast stacks; uncached SSR `/` is the row that
measures guest work.
