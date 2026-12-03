# Direct WASI HTTP and Leptos on Wasmtime

All runs used oha 1.17.0, HTTP/1.1 keep-alive, 64 connections, a 5-second
warmup and a 10-second timed window, with server/client CPUs pinned to
0–3/4–7. All warmup and timed responses were HTTP 200 without client errors.
Wasmtime 50.0.0 ran both locally precompiled P2 guests with speed codegen,
the compiler cache enabled, reuse 20,000 and 64 outgoing-body chunks.
The [stopped parity matrix](../RESULTS.md#full-parity-protocol) includes the
native and Spin stacks under a longer protocol; those are not matched short runs.

## Matched direct vs. Leptos (three runs)

The direct stack ran first in each round.

Each cell is **req/s / p50 ms / p99 ms / peak RSS MiB**, each the median of three runs.

| Stack | Plaintext | JSON | Path |
|---|---:|---:|---:|
| Direct WASI HTTP P2 | 101,212 / 0.605 / 1.370 / 24.3 | 91,776 / 0.665 / 1.580 / 25.0 | 101,637 / 0.605 / 1.396 / 25.0 |
| Leptos WASI P2 tuned (reference) | 61,739 / 0.994 / 2.348 / 32.0 | 59,687 / 1.038 / 2.330 / 33.1 | 67,041 / 0.934 / 2.042 / 33.8 |

The direct guest does not render SSR and returns fixed JSON bytes; Leptos
serializes a typed result. This is a framework-free lower-overhead control,
not a claim that the guests perform equal work internally.

## Leptos Wasmtime tuning

Plaintext flag screening was a single timed sample per setting, compared
with a JIT baseline using the same guest and base settings. Treat near ties as noise.

| Configuration | req/s / p50 ms / p99 ms / RSS MiB |
|---|---:|
| Default tuned JIT | 65,413 / 0.961 / 1.969 / 32.8 |
| Bounded pool | 63,016 / 0.995 / 2.096 / 35.7 |
| On-demand allocator | 69,529 / 0.909 / 1.832 / 36.6 |
| Large guards | 67,966 / 0.919 / 1.935 / 39.8 |
| Bounded pool and large guards | 70,020 / 0.908 / 1.765 / 31.5 |
| Explicit fast defaults | 63,829 / 0.985 / 2.041 / 35.5 |
| Fuel enabled | 55,002 / 1.131 / 2.460 / 36.3 |
| Deterministic NaNs/SIMD | 66,229 / 0.949 / 1.951 / 33.5 |
| Signal traps off | 62,417 / 1.014 / 2.074 / 40.8 |
| Cranelift opt level 0 | 61,833 / 1.016 / 2.120 / 35.2 |
| Explicit host ISA features | 64,872 / 0.961 / 2.060 / 35.4 |
| Epoch interruption | Not measured: failed preflight |

Enabling epoch interruption alone returned HTTP 500 in preflight; it is not an overhead measurement.

Candidate: **Bounded pool and large guards**.

Additional CLI flags: `-O pooling-allocator=y,pooling-total-component-instances=128,pooling-total-core-instances=512,pooling-total-memories=256,pooling-total-tables=256,pooling-total-stacks=256 -O signals-based-traps=y,memory-reservation=4294967296,memory-guard-size=4294967296`.

Three-run confirmation (separate from the direct comparison):
Artifact mode: AOT for both configurations.

| Configuration | Plaintext | SSR |
|---|---:|---:|
| Leptos WASI P2 tuned (reference) | 58,422 / 1.059 / 2.409 / 30.8 | 40,264 / 1.565 / 3.283 / 29.7 |
| Leptos WASI P2 selected | 62,115 / 0.996 / 2.258 / 31.2 | 38,675 / 1.624 / 3.527 / 34.1 |

Candidate request-rate change: +6.3% plaintext, -3.9% SSR.
Retain the existing tuned flags; the candidate did not improve both workloads by at least 3%.

Startup timing and guest profiling were omitted to keep this follow-up short.
Raw measurements: [direct comparison](reference-comparison.csv),
[flag screen](reference-pilot.csv), and [confirmation](reference-confirmation.csv).
