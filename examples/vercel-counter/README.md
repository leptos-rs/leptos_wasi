# vercel-counter: Leptos SSR in a Vercel Edge Function

The [`leptos_wasi`](https://crates.io/crates/leptos-wasi-runtime) `edge`
adapter end to end: the entire application - SSR, server functions, the
counter backend - compiles to **one wasm module** running inside the
isolate, speaking the standard Fetch API. No compatibility shim, no
vendor crate: Vercel Edge is a standards-based V8 isolate, so the export signature
*is* the contract.

## How the edge targets differ

- **Everything is wasm here.** Unlike the native-binary platforms, the
  server side compiles to `wasm32-unknown-unknown` and runs single-threaded
  on the isolate's microtask queue - the same execution model as the
  Cloudflare adapter, without the `worker` crate.
- **Bodies stream in both directions.** Request bodies flow through the
  shared ingest with the size policy and read deadline applied while bytes
  arrive; rendered responses leave as a `ReadableStream` through
  `wasm-streams`, so progressive SSR flushing reaches the client.
- **Non-Send JavaScript values are sound anyway.** reqwest's wasm backend
  holds JS objects across awaits; server functions must produce `Send`
  futures. `SendWrapper` witnesses that inside an isolate nothing crosses
  threads because no second thread exists - the same invariant the
  `worker` crate relies on.
- **`LEPTOS_OUTPUT_NAME` is compile-time env.** wasm has no runtime
  environment, so leptos bakes the output name into the binary when the
  wasm is built. The build commands below set it; forgetting it produces
  pages whose hydration references are empty.

## The backend

Upstash Redis over REST - the canonical Netlify/Vercel pairing. `INCR` is
atomic on the server by Redis's single-threaded command execution, so the
counter needs neither transactions nor ETag retries: one roundtrip returns
the authoritative total, the same contract every platform in this series
has. `std::env` is empty on wasm, so the configuration reaches
`process.env` through JavaScript reflection - honest about its target,
since the Vercel edge runtime polyfills it.

## Building

```sh
# Hydration bundle + static assets into target/site
cargo leptos build

# The edge module itself: wasm with the output name baked in, then
# wasm-bindgen glue for Deno
LEPTOS_OUTPUT_NAME=vercel_counter cargo build \
  --features ssr --target wasm32-unknown-unknown --profile wasm-release
wasm-bindgen target/wasm32-unknown-unknown/wasm-release/vercel_counter.wasm \
  --out-dir api/pkg --target web
```

## Local validation

The module is validated inside the `edge-runtime` npm package - the same
V8 isolate implementation Vercel ships - with a harness that embeds the
wasm bytes across the isolate boundary and mimics the CDN/edge split.
Instantiation is synchronous (`initSync`) because the runtime honors
listeners registered during evaluation. Validated: SSR 200 with correct
hydration references, increments distinct and sequential through the wasm
module against the Upstash REST shape, streaming SSR carrying both
fallback and resolution.

## Deploying

`vercel.json` routes everything except `/pkg/*` through the edge
function while the CDN serves `target/site` directly. Set the two
Upstash variables in the Vercel environment and `vercel deploy`.
