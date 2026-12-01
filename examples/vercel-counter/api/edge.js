// Vercel Edge Function: the whole contract is forwarding the platform's
// fetch event to the wasm module - both sides speak the standard Fetch
// API. The wasm-bindgen web-target glue instantiates once at module load;
// the bundler inlines the bytes per the build pipeline in the README.
import init, { fetch as handle } from "./pkg/vercel_counter.js";
import wasmUrl from "./pkg/vercel_counter_bg.wasm";

const ready = init({ module_or_path: wasmUrl });

export default async function edge(request) {
  await ready;
  return handle(request);
}

export const config = { runtime: "edge" };
