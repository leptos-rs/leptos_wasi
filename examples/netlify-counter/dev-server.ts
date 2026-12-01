// Local validation harness: mimics the Netlify edge split in plain Deno.
// /pkg/* answers from target/site like the CDN would; everything else
// forwards to the wasm module exactly as the production glue does.
import { fetch as handle } from "./netlify/edge-functions/pkg/netlify_counter.js";

const SITE = "target/site";

Deno.serve({ port: 8791 }, async (request) => {
  const url = new URL(request.url);
  if (url.pathname.startsWith("/pkg/")) {
    try {
      const bytes = await Deno.readFile(SITE + url.pathname);
      const type = url.pathname.endsWith(".css")
        ? "text/css"
        : url.pathname.endsWith(".js")
          ? "application/javascript"
          : url.pathname.endsWith(".wasm")
            ? "application/wasm"
            : "application/octet-stream";
      return new Response(bytes, { headers: { "content-type": type } });
    } catch {
      return new Response("not found", { status: 404 });
    }
  }
  return handle(request);
});
