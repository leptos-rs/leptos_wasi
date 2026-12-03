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

## Recorded runs

`results/` holds the raw `measurements.csv` of each run in
`../wasmtime-host/README.md`:

- `run14.csv`: async host vs sync host vs `wasmtime serve`, 5 paths
- `run16.csv`: epoch interruption ablation, `/plain` and SSR `/`
- `run17.csv`: ntex and Ruvel vs the custom host

The `/plain`, `/json`, `/users/12345` and `/cached` rows of every fast
stack sit at about 390k req/s, which is also what the host does with no
wasm (`--static`). That is the load generator's limit on 4 CPUs, so those
rows cannot rank the fast stacks; uncached SSR `/` is the row that
measures guest work.
