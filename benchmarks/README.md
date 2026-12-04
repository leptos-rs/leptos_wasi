# Benchmarks

| Directory | What it is |
|---|---|
| [`compare/`](compare) | One Leptos counter app on Axum, ntex, the original leptos_wasi, and this adapter on `wasmtime serve` and the custom host, with a browser check for each |
| [`host/`](host) | Harness for adapter and host changes: plans, the one-CPU A/B gate, ntex and Ruvel baselines, and every recorded run |
| [`guest/`](guest) | The bench app used by `host/` |

Results and methodology: [docs/benchmarks.md](../docs/benchmarks.md).

The browser recording of the compare app on all five servers is on
[PR #57](https://github.com/codeitlikemiley/leptos_wasi/pull/57#issuecomment-7400155872).
