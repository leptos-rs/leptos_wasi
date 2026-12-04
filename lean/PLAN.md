# Lean adapter parity plan

Goal: give the lean adapter the application features of `leptos_wasi`
without giving back the round 3 fast path. Every feature is opt-in, and a
request that does not use a feature pays nothing for it: no extra host
calls and no measurable throughput loss.

The features are reimplemented from scratch. `leptos_wasi` is used only as
a behavior spec: what it accepts, what it rejects, and which headers it
sets. Its code is not reused.

## Starting point

| Branch | Contents |
|---|---|
| `devin/lean-round3` | Round 3 adapter: 9 host calls, opt-in SSR cache |
| `devin/wasm2c` | Round 3 + wasm2c host + custom Wasmtime host + `lean/benchmark` |
| `devin/1796297428-lean-adapter` | Host I/O, streaming, response options, tests, `leptos_router` patch, all made zero-cost when unused (`69ac898`) |

Work branches from `devin/wasm2c` so the harness and the custom host
come along. Each phase is one or more Conventional Commits and is pushed
to `codeitlikemiley/leptos_wasi`. `main` is not touched.

## What is missing

| # | Feature | `leptos_wasi` | Lean |
|---|---|---|---|
| 1 | Host I/O futures, streaming, response options, router patch | Yes | lean-full only |
| 2 | Request context: headers, `Parts`, per-request context | Yes | No (GET sees no headers) |
| 3 | Request policy: 413 body limit, 400 bad `Content-Length`, optional 408 body timeout | Yes | No |
| 4 | `HEAD`, route-table 404, server-function redirect back to a same-origin `Referer` | Yes | No (unmatched path is 200) |
| 5 | Static assets with path normalization | Yes | No |
| 6 | `leptos_meta` (`<Title>`, `<Stylesheet>`, `<Meta>`, `<Link>`) | Yes | No |
| 7 | CSP nonce on inline scripts and preloads | Yes | No |
| 8 | Islands SSR (`HydrationScripts islands=true`) | Yes | No |
| 9 | Split browser WASM: lazy island preload links | Yes | No |
| 10 | `islands-router` client navigation | Yes | No |
| 11 | Per-route `SsrMode`, route-table discovery and validation | Yes | Leptos default only |
| 12 | `tracing` spans | Yes | No |
| — | WASIp3, Workers, Lambda, native `serve`, edge adapters | Yes | Out of scope (see end) |

## Regression gate (applies to every phase)

Same-run A/B only: the previous phase's core module (`base`) and the new
one (`candidate`) are both built and measured in one `run.py` run, with
the rounds rotating between them. Earlier tables are never used as the
baseline, because machine speed has drifted 5–8% between sessions.

**Paths that must not regress:** `/plain`, `/json`, `/users/12345`, SSR
`/`, SSR `/cached`, on the custom host and on `wasmtime serve`.

**Pass rule**
- **Host calls:** unchanged for every existing path (9 today).
- **Throughput:** each candidate median within 3% of base.
- **2–5% lower:** rerun with 5 rounds. Pass if the 5-round median is
  within 3%.
- **More than 5% lower, or confirmed on rerun:** fix it or make the
  feature opt-in before merging the phase.

Uncached SSR `/` is the path that actually measures guest work. The other
four sit at the ~390k load-generator limit on the custom host, so on that
host they can only catch large regressions. `wasmtime serve` at ~100k is
the more sensitive check for them.

### Phase 0 work that makes the gate usable

- **Host-call counter:** add `--count-calls` to the custom host. It counts
  imports per request and prints a histogram on exit, so the counts come
  from the host instead of from reading code.
- **A/B plans:** let a plan take `$BASE_MODULE` and `$CANDIDATE_MODULE`,
  and add `plans/ab.json` with both on the custom host and on
  `wasmtime serve`.
- **`build.sh --ref <git-ref>`:** builds the bench guest of any commit
  into `out/<ref>/`, so `base` can be the previous phase.
- **New-path plan:** each phase adds its paths to `bench/` (for example
  `/pkg/app.js`, `/meta`, `/islands`) and to `plans/parity.json`. Each new
  path gets its own recorded baseline, so later phases cannot regress it
  either.

## Phases

Each phase lists its API, its host-call budget, tests, and its benchmark.
"+N" means extra host calls only on requests that use the feature.

### Phase 0: one base with the zero-cost lean-full features

1. **Port lean-full onto round 3:** port `69ac898` (host I/O, streaming,
   response options, tests) and `c04a1ba` (vendored `leptos_router`) onto
   `devin/wasm2c`.
2. **Explain or fix the `/cached` gap:** the 5–7% lower `/cached` against
   round 3. First compare the two builds' `/cached` code paths and
   allocations, then run a 5-round A/B.
3. **Gate tooling:** add the counter, A/B plan and `build.sh --ref`
   described above.

**Gate:** against `devin/lean-round3`. Routed SSR should improve, by about
+11% from the router patch.

### Phase 1: request context and policy

- **Lazy request handle:** while a request is being handled, keep the
  `IncomingRequest` alive and provide a `RequestContext` through Leptos
  context. Headers and the body are fetched from the host on first access
  and kept in memory. `use_context::<http::request::Parts>()` keeps
  working, built on first use.
  - Budget: +2 on first header access (`headers`, `entries`), 0 if nothing
    reads them.
- **`App::max_body(bytes)`, default 16 MiB (same as `leptos_wasi`):**
  - 413 when a known `Content-Length` is over the limit, or the body grows
    past it while being read.
  - 400 for an unparsable or duplicated `Content-Length`.
- **`App::body_timeout(Duration)`:** off by default. 408 when the body
  takes too long; uses a pollable, so +2 only when enabled.
- **`HEAD`:** same handler as `GET`, with the body dropped and
  `Content-Length` kept.
- **404:** the SSR shell renders only for paths the route table matches.
  Other paths get a 404 page, or the app's fallback with status 404. The
  route table is built once per instance, so this costs 0 per request.
- **Server-function redirects:** a no-JS HTML form `POST` that gets a
  redirect, or no `Location`, goes back to a same-origin `Referer`, and
  falls back to `/` otherwise. Cross-origin `Location`s are reduced to
  their path. JSON API clients keep an explicit `Location`. Error statuses
  are preserved.
  - Budget: +0, because form posts already read headers.

**Tests (native, against a fake request):**
- Lazy headers are not fetched on GET.
- 413 by `Content-Length` and by streamed size; 400 on a bad length.
- `HEAD` drops the body.
- 404 status for an unknown path.
- Referer redirect matrix: same-origin, cross-origin, missing referer,
  `q=0` Accept, 201 with an absolute `Location`.

**Bench:** gate plus `/missing` (404).

### Phase 2: static assets

**API**

```rust
App::new()
    .assets("/pkg", Assets::embedded(ASSETS))          // compiled in
    .assets("/files", Assets::callback(|path| ...))    // app-supplied
    .assets("/site", Assets::dir("/site/pkg"))         // wasi:filesystem preopen
```

- **Path normalization**, written fresh from these rules. Anything that
  fails is answered 400 before the source is called:
  - Percent-decode exactly once.
  - Reject malformed escapes, invalid UTF-8 and encoded `/` or `\`.
  - Reject a literal `\`, NUL and control characters.
  - Reject absolute paths, drive prefixes, and `.` or `..` components.
  - Reject residual encodings that would decode to any of the above, with
    the number of decode passes bounded so the check stays linear.
  - Collapse repeated slashes.
- **Response:**
  - `GET` and `HEAD` only; other methods get 405.
  - `Content-Type` from an extension table that covers `wasm`, `js`,
    `css`, `html`, `svg`, `png`, `jpg`, `webp`, `woff2`, `json`, `ico`,
    `txt` and `map`.
  - `X-Content-Type-Options: nosniff` and `Content-Length`.
- **Beyond `leptos_wasi` (opt-in):**
  - `Assets::cache_control(..)`.
  - A strong `ETag` computed once per file for embedded assets, and `304`
    on a matching `If-None-Match`. Reading `If-None-Match` costs +2 host
    calls on asset requests only.
- **Sources:**
  - Embedded: a `const` table generated by a small build helper from
    `target/site/pkg`. It costs 0 extra host calls and is the fastest.
  - Callback: same contract as `leptos_wasi`.
  - Directory: `wasi:filesystem`, about +6 to +8 calls (open, stat, read,
    drop). It documents that symlinks under the root are the deployer's
    responsibility.
- **Custom host:** `--assets /pkg=DIR` serves files natively before the
  guest is called, preloaded into memory at startup. It is the high-volume
  option for the non-portable host, so the guest and the sandbox are never
  involved for assets.

**Tests:**
- The full accept/reject matrix above, one test per rule.
- An exhaustive test over all short inputs from a small alphabet (`.`,
  `/`, `\`, `%`, `2`, `5`, `e`, `f`, `a`, NUL): an accepted path never
  contains `..`, a separator, a control byte or a residual escape.
- A long-chain test showing time stays linear in the path length.
- Callbacks are never invoked for a rejected path.
- `HEAD` returns `Content-Length` and no body.
- Unknown extensions get `application/octet-stream`.

**Bench:** `/pkg/app.wasm` (about 200 KiB) and `/pkg/app.js` (about
5 KiB), embedded, on the custom host and `wasmtime serve`. Also the
custom host's `--assets` against embedded. The gate checks that the
existing paths do not move.

### Phase 3: `leptos_meta`

- **`App::meta()`:** creates a `ServerMetaContext` per request, renders,
  then injects `<title>`, `<meta>`, `<link>` and stylesheets into the
  first chunk's `<head>`.
- **Without `App::meta()`:** no context is created, so it costs 0.
- **Budget:** +0 host calls; the work is in the guest only.
- **Cache:** works with `cache_ssr`, because meta output is part of the
  cached HTML.

**Tests:**
- Title, meta and stylesheet land in `<head>`.
- A nested route overrides the title.
- Output is identical with streaming on and off.

**Bench:** SSR `/meta` with and without `App::meta()`. The cost on
uncached SSR is recorded; the existing paths are gated.

### Phase 4: CSP nonce

- **`App::csp(policy)`:** takes a template with `{nonce}`. Per request it
  creates a nonce, provides it through `leptos::nonce`, and sets the
  `Content-Security-Policy` header.
- **Nonce source:** a ChaCha20 CSPRNG per instance, seeded once from
  `wasi:random` at instance start. That is +0 per request instead of one
  `get-random-bytes` call per request, and the nonce is still
  unpredictable per response.
- **`crossorigin` workaround:** Leptos 0.8.22 `HydrationScripts` writes the
  nonce into `crossorigin`. The adapter emits its own preload links with a
  correct `nonce` and leaves `crossorigin` as a CORS mode.
  - This needs a check against the exact Leptos version, so it is pinned
    with a test.

**Tests:**
- The nonce differs between two requests.
- The header nonce equals the nonce on the `<script>`.
- `crossorigin` never carries the nonce.

**Bench:** SSR `/csp`; existing paths gated.

### Phase 5: islands SSR and split browser WASM

- **Feature `islands`:** passes `leptos/islands` through. The adapter
  renders islands exactly like normal SSR, and the app renders
  `<HydrationScripts options islands=true/>`.
- **Split WASM:**
  - Provide `PrefetchLazyFn` in the request owner.
  - After the render, read `WasmSplitManifest` and emit
    `<link rel="preload" as="fetch" type="application/wasm">` for each
    requested lazy module, plus `<link rel="modulepreload">` for the split
    loader, with the request nonce.
  - Insert them before `</head>` in the first chunk. Skip them if the
    first chunk has no `<head>`.
  - With no lazy islands on the page it costs 0.
- **Example `lean/examples/islands`:**
  - Content: one SSR page, one `#[island(lazy)]` counter, one typed
    `#[server]` function.
  - Server build: `wasm32-wasip2`.
  - Browser build: `cargo leptos build --release --split --frontend-only`,
    with `hash-files` off. Leptos hash discovery needs `current_exe()`,
    which WASI does not have.
  - Assets: `target/site/pkg` served through Phase 2, embedded.
- **Browser test:** a Playwright script against the custom host and
  `wasmtime serve`. It checks that:
  - The page renders without JS.
  - The lazy island's `.wasm` chunk is fetched only when needed.
  - The counter hydrates and increments through the server function.
  - There are no CSP violations.

**Tests (native):**
- Empty prefetch gives no markup.
- A missing manifest gives no markup.
- Preloads carry the nonce and no `crossorigin` nonce.
- Insertion happens before `</head>`.

**Bench:** SSR `/islands`, with the browser assets on `/pkg/*` from Phase
2; existing paths gated.

**Outcome:** `#[island(lazy)]` only registers a lazy function in the
browser build, so lazy islands get no server preload (as in
`leptos_axum`); preloads apply to `#[lazy]` functions run during SSR.
`HydrationScripts` reads the manifest with `std::fs`, so the custom host
now answers `wasi:filesystem/preopens` (no directories) and
`wasi:random/random` (nonce seeding) instead of trapping.

### Phase 6: `islands-router`

- **Feature `islands-router`:** passes `tachys/islands` through.
- **Navigation requests:** an `Islands-Router` request header marks a
  client navigation. Such requests downgrade out-of-order streaming to
  in-order, with no deferred templates, Suspense fallbacks or stream
  markers.
- **Header read:**
  - With the feature off it costs 0.
  - With it on, every SSR GET would read headers (+2). Instead, read only
    the one header through `IncomingRequest::headers().get()`, about +2
    with no entries copy.
  - Measure both ways and keep the cheaper one.
- **Example and test:** extend the islands example with two pages and an
  `<A>` link. The browser test navigates client-side, the island state
  survives, and only the HTML fragment is fetched.

**Tests:**
- A navigation request produces no out-of-order markers.
- A normal request is unchanged.

**Bench:** the islands-router build on SSR `/` and `/islands`. The +2 cost
is recorded and documented; the build without the feature is gated.

**Outcome:** the header check is `fields.has`, 3 host calls on uncached
pages only. Branch markers cost about 33% native SSR time and the router
script adds about 11 KB per page, so `examples/islands` drops from 70k to
54k req/s on `/` with the feature on. The build without it passes the
gate. Leptos' page diff overwrites an island that is its parent's last
child, so the example keeps a sibling after its nav island.

### Phase 7: route modes and route table

- **Route discovery:** discover the route list once per instance by
  rendering the app with a discovery owner.
- **Per-route `SsrMode`:**
  - `OutOfOrder` (default), `InOrder`, `Async` and `PartiallyBlocked`.
  - `Static` routes are rejected at startup with a clear error.
- **`App::validate_routes()`:** fails at startup on duplicate paths, on
  params that differ only by name, and on unsupported modes.
- **Router patch:** check that every mode still works with the vendored
  `leptos_router`.

**Tests:**
- One page per mode: streaming boundaries are where the mode says.
- Validation errors fire.
- The 404 path from Phase 1 uses this table.

**Bench:** SSR `/` (OutOfOrder) and an `/async` route; existing paths
gated.

**Outcome:** the mode comes from the route lookup the 404 check already
does. Pages now render out of order by default, as in Leptos, and
`App::mode` sets the mode without a router. `PartiallyBlocked` renders as
`OutOfOrder`, as in Leptos 0.8. Cached pages and islands-router
navigations render in order. The gate against Phase 6 passes on every path
(`phase7-ab-1thread.csv`); the same page as `Async` is about 5% slower
than `/`, from collecting it into one chunk (`phase7-async-1thread.csv`).

### Phase 8: tracing and hardening

- **Feature `tracing`:** request and render spans. Compiled out when the
  feature is off.
- **Error responses:**
  - A guest panic becomes 500 from the custom host (already done).
  - Server-function errors keep their status.
- **Documentation:** a Request contract section in `lean/README.md` that
  covers limits, timeouts and which layer enforces each one.

**Outcome:** the `tracing` feature adds `request`, `server_fn` and `render`
spans and a `response` event with the status; the request path is recorded
without its query. With the feature off nothing is compiled in. Response
options now apply before a form post becomes a redirect, so a status the
function set (say 400) survives, and form errors redirect back with
`__err`. The custom host adds a 64 KiB head limit (431), rejects
conflicting `Content-Length` (400) and chunked bodies (411), times out a
started request after `--read-timeout-ms` (408) and closes keep-alive
connections idle for `--idle-timeout-ms`. Gates, 1 thread, 5 rounds:
the Phase 8 guest against Phase 7 is within 1.6% on `/json`,
`/users/12345` and `/`; `/cached` read −3.1% and then +4.8% on a rerun
(`phase8-guest-ab-1thread.csv`). The host with timeouts against the
Phase 7 host read −4.8% on `/cached` once and +1.8% on a rerun, with
`/json` within 2% both times (`phase8-host-ab-1thread*.csv`).

## Out of scope, and why

| Item | Reason |
|---|---|
| WASIp3 | Wasmtime 50 support is still moving. The lean design is P2 host-call minimization; a p3 build would be a separate adapter. Revisit when P3 is stable in Wasmtime and Spin. |
| Workers, Lambda, native `serve`, edge | Not WASI. `leptos_wasi` already covers them. Native serving is what ntex and Ruvel are for. |
| Hashed asset filenames | Blocked by Leptos needing `current_exe()` on WASI. Use `ETag` (Phase 2) instead. |

## Order and size

| Phase | Depends on | Size |
|---|---|---|
| 0 Base + gate tooling | — | M |
| 1 Request context + policy | 0 | M |
| 2 Static assets | 1 (HEAD, 405) | M |
| 3 `leptos_meta` | 0 | S |
| 4 CSP nonce | 3 | S |
| 5 Islands + split WASM | 2, 3, 4 | L (browser build + Playwright) |
| 6 `islands-router` | 5 | M |
| 7 Route modes + table | 1 | M |
| 8 Tracing + hardening | — | S |

Phases 3 and 7 can run in parallel with 2.

**Done means:**
- Every row of "What is missing" is implemented, apart from the
  out-of-scope items.
- Each phase passed its same-run gate, with numbers recorded in
  `lean/RESULTS.md` and the raw CSVs in `lean/benchmark/results/`.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and
  `cargo test` pass.
- The islands browser test passes on both the custom host and
  `wasmtime serve`.
