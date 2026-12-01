// The whole production contract: forward the platform's fetch event to the
// wasm module unchanged. Both sides speak the standard Fetch API, so there
// is nothing to translate - the Rust export signature is the contract.
import { fetch as handle } from "./pkg/netlify_counter.js";

export default async (request: Request): Promise<Response> => handle(request);

export const config = {
  path: "/*",
  // Static assets publish to the CDN from target/site and are answered
  // before the isolate is consulted; the exclusions keep it that way.
  excludedPath: ["/pkg/*"],
};
