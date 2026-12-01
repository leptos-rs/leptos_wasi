# Changelog

All notable changes to this project will be documented in this file.

## [0.5.5] - 2026-12-02

### Added

- `examples/vercel-counter`: the `edge` adapter on Vercel Edge. Same wasm
  module shape as the Netlify example - the adapter is unchanged because
  both runtimes speak the standard Fetch API, which is the WinterCG
  thesis. Validated inside the `edge-runtime` npm package, the same V8
  isolate implementation Vercel ships: SSR with correct hydration
  references, sequential increments through the wasm module, streaming
  SSR. Instantiation is synchronous because the runtime honors listeners
  registered during evaluation.

## [0.5.4] - 2026-12-02

### Added

- `edge` feature: the WinterCG adapter for Netlify Edge Functions, Vercel
  Edge, and other standard Fetch API isolate runtimes. Where the Cloudflare
  handler relies on the vendor's `worker` crate, this target carries none:
  the `web_sys`/`http` conversions are implemented directly, with
  `wasm-streams` bridging both directions. Request bodies stream through
  the shared ingest - size policy and read deadline apply while bytes
  arrive - and rendered responses leave as a `ReadableStream` uncollected,
  so progressive SSR flushing reaches the client.
- `examples/netlify-counter`: the whole application compiled to one wasm
  module running in the isolate. Validated end to end in real Deno: SSR
  with correct hydration references, atomic `INCR` increments through the
  Upstash REST shape, streaming SSR. Documents the edge-specific facts:
  `LEPTOS_OUTPUT_NAME` is compile-time env on wasm, and `SendWrapper`
  witnesses the single-threaded invariant for JavaScript-valued futures.

## [0.5.3] - 2026-12-02

### Added

- `examples/azure-counter`: the `serve` adapter on Azure Container Apps,
  with the counter persisted in Azure Table Storage. Tables have no atomic
  increment verb, so the example runs ETag optimistic concurrency with
  retry; with no maintained first-party Tables crate, it implements the
  five required REST operations directly, SharedKey signing included, and
  validates against azurite locally. The Dockerfile is the whole Container
  Apps artifact.

## [Unreleased]

## [0.5.2] - 2026-12-02

### Added

- Native HTTP server support behind the `serve` feature, the adapter for
  container-shaped platforms: Cloud Run, Azure Container Apps, Fly, bare
  VPSs. It is the inverse of Lambda in everything that shapes an adapter -
  request bodies genuinely stream, so the ingest size policy applies while
  bytes flow and the read deadline defends against stalled clients, and
  rendered responses pass to hyper uncollected, so progressive SSR flushing
  reaches the client. `serve::run` bundles the harness - spawner install,
  listener, per-connection serving, SIGTERM-aware accept shutdown - while
  `serve::Handler` stays available for applications driving their own
  listener. Tokio spawner initialization is shared across native adapters
  because the underlying executor is one global slot.
- `examples/gcp-counter`: streaming SSR on Cloud Run with server functions
  persisting the counter in Firestore transactions - contention retries
  the read-modify-write so increments never lose updates. Validated end to
  end against the Firestore emulator's real gRPC implementation.

### Fixed

- `examples/aws-counter`: the stylesheet moved to cargo-leptos' `style-file`
  pipeline. The layout it shipped put the css in `public/pkg`, which
  `cargo leptos build` refuses outright - the example never survived a
  rebuild in that shape.

## [0.5.1] - 2026-12-01

### Added

- AWS Lambda support behind the `aws` feature, the first native-binary
  serverless target: plain tokio under `lambda_http`, no wasm and no
  single-threaded executor constraint. Lambda event sources buffer the
  request body before invocation, so `aws::Handler` applies the shared
  ingest size policy to an immediately-ready body with no streaming
  deadline; responses are collected whole because the platform buffers
  them, costing progressive flushing but neither markup nor hydration
  data. The executor is any_spawner's tokio spawner, the same foundation
  `leptos_axum` relies on in production.
- `examples/aws-counter`: SSR inside Lambda with server functions
  persisting the counter in DynamoDB - atomic `ADD` increments cannot
  lose concurrent updates and return the post-update value, strongly
  consistent reads never show a stale count, and static assets embed in
  the deployment zip through rust-embed. Validated end to end in the
  cargo-lambda emulator: renders, increments, and embedded assets all
  roundtrip.

## [0.5.0] - 2026-12-01

### Added

- Cloudflare Workers support behind the `workers` feature, a third runtime
  target alongside the WASI adapters. workerd implements neither the
  component model nor WASI Preview 2/3, so the same application source
  compiles to `wasm32-unknown-unknown` with workers-rs 0.9 for Cloudflare
  and to `wasm32-wasip2` for Spin/SpinKube. `workers::Handler` mirrors the
  Preview 3 handler - both runtimes stream bodies through
  `http_body::Body` - and shares the ingest path with it through the new
  internal `handler::ingest` module: content-length validation, size and
  time limits, and policy rejection behave identically. The body deadline
  is a JavaScript timer clamped into the millisecond range `worker::Delay`
  can represent; task spawning goes to the JS microtask queue through
  `init_workers_spawner`. The `tracing` feature stays inert in this
  adapter because the runtime exposes no wall clock without constructing
  a `Date` per span. `getrandom`'s `wasm_js` backend is feature-unified on
  both getrandom generations, so applications only add the rustflags cfg.
- `examples/cf-counter`: streaming SSR inside a Cloudflare Worker with
  server functions backed by a Durable Object, verified in production.
  Warm increments complete in ~120-140 ms and concurrent clicks within
  one second return distinct sequential totals - the KV version needed
  ~1.5 s and lost increments to cross-region cache staleness. Static
  assets serve through Workers Static Assets without invoking the worker.
  A `workflow_dispatch` deploy workflow provisions nothing and deploys
  from a fork; Cloudflare's Deploy-button flow was evaluated and rejected
  because Workers Builds has no Rust toolchain.
- `ci-workers` and `workers-smoke` lanes: host and wasm-target clippy,
  tests and docs for the feature, plus a miniflare boot of the example in
  real workerd asserting SSR markup, streamed resource resolution, and
  sequential increments.


- `wasip3::HandlerError::into_error_code` so a Preview 3 guest can return a
  recovered WASI `ErrorCode` instead of wiping every handler failure to
  `InternalError(None)`. Policy 413/408/400 stay `Ok(Handler)` presets.
- `RouteTable::discover` and `Handler::generate_routes_from` so a reused
  component instance can discover routes once and install the table with an
  `Arc` clone per request. Existing `generate_routes*` still discover per
  request. Host-native, a 3–32 route table discovers in 7–37 us and clones
  in 41 ns; the in-guest test-app figure remains 183 us, amortized to
  ~1.4 us/request across `--max-instance-reuse-count 128`.
- `StaticRequest` and `Handler::static_files_handler_with`, so a static
  callback can implement 304 and compression from `If-None-Match`,
  `If-Modified-Since`, and `Accept-Encoding`. The crate still validates the
  prefix, rejects non-GET/HEAD, normalizes the path, blanks HEAD bodies, and
  fills `Content-Type` / `Content-Length` / `nosniff`.
- `HandlerConfig::with_request_body_timeout(Duration)` alongside the existing
  nanosecond builder. Values larger than `u64::MAX` nanoseconds saturate.

### Fixed

- The lazy split island is requested again. Cargo Leptos 0.3.6
  (`wasm_split_cli_support` 0.2.0) left `__wbindgen_placeholder__` imports in
  the hydrated `counter.wasm`. `--keep-lld-exports` kept them reachable from
  the exported function table, `WebAssembly.instantiate` rejected import
  `__wbindgen_describe`, and hydration never fetched `split_*.wasm`. The
  browser job now installs Cargo Leptos 0.3.11 (`wasm_split_cli_support`
  0.2.3), which shims the wasm-bindgen 0.2.128+ describe callers into the
  main module so those imports are deleted. `make verify-split` rejects a
  module that still contains the placeholder. CSP nonces and `wasip3`
  `=0.9.0` are unchanged.

### Changed

- Preview 2 rustdoc now matches the code. `Handler::build` size, time,
  `Content-Length`, and malformed-request failures stay `Ok` rejection
  presets. They are not `HandlerError::Request`. `from_wasi_request`
  names `RequestError::BodyTooLarge` for a collected overflow.
- In-repo guests adopt the reuse path: `examples/counter`, the soak/canary
  `tests/test-app`, and `tests/authz-fixture` discover once per instance and
  call `generate_routes_from`. Wasmtime Preview 2 candidate soaks pass
  `--max-instance-reuse-count 128` (or an explicit
  `WASMTIME_MAX_INSTANCE_REUSE_COUNT` / `LEPTOS_WASI_MAX_INSTANCE_REUSE`
  override) and print `instance reuse count: 128`. Preview 3 omits the flag
  so it stays on the host default. Immutable baseline worktrees keep the
  host default so the 0.3.2 Preview 2 baseline, which cannot call
  `Executor::new` twice, still runs.
- Preview 2 converts request parts once, then collects the body. Malformed
  method, URI, or headers (`Host: example.com/x`) now answer 400 instead of
  failing the handler. `Body::Sync` writes without wrapping a one-item stream.
  Static assets use a `from_static` mime table for the common web set, reserve
  the body from `Content-Length`, skip residual percent-decoding when `%` is
  absent, and emit `Content-Length` with `HeaderValue::from(len)`. GET and
  HEAD skip opening the Preview 2 incoming body stream.
- Docs now match behaviour: soak budgets are p2 12%/10% and p3 8%/8%; an
  absolute server-function `Location` is reduced to path-and-query;
  `redirect()` bypasses that sanitizer; RFC 9110 list-form `Content-Length`
  is accepted; `SsrMode::Async` buffers the page; the RSS gate is
  `min(32 MiB, 10%)`.
- `Response::extend_response` inserts singleton headers (so `Location` from
  `ResponseOptions` replaces) and appends list-valued names such as
  `Set-Cookie`.
- `redirect()` uses the crate's q-value `Accept` parser, so
  `text/html;q=0` is not treated as HTML.
- Preview 3 maps response-stream errors with
  `HandlerError::ResponseStream` instead of a `WasiBuf` wrapper.
- CI now lints, tests, and documents the default feature set (WASIp2 without
  `islands-router`). The MSRV job installs Clippy on 1.94.0 and runs Clippy
  plus rustdoc for every feature-matrix row. Advisory ignores live only in
  `deny.toml`; the duplicate `cargo audit --ignore` step is gone.
- `cargo-semver-checks` is pinned to 0.50.0 so the SemVer job can read rustdoc
  JSON v60 from Rust 1.99.0.
- `rust-toolchain.toml` pins the default toolchain to 1.99.0. `rust-version`
  is 1.94.0. The MSRV job invokes `cargo +1.94.0`.
- Direct `wasip3` is `=0.9.0` (`0.9.0+wasi-0.3.0`), which pins `wit-bindgen`
  0.62.0. `leptos` is 0.8.22 (not 0.9.0-rc0) and `leptos_macro` is `=0.8.19`.
  `server_fn` stays 0.8.13. The lock uses `server_fn_macro_default` 0.8.6
  because 0.8.5 is `syn` 2 while `server_fn_macro` 0.8.12 is `syn` 3.
  Transitive `wasm-bindgen` is 0.2.129. The counter pins `=0.2.129`.
  Package version stays 0.4.2; crates.io 0.4.2 (2026-08-05) is older than git
  `6727a21` and still declares `wasip3` 0.7.0. Downstream should git-depend
  on this revision until a release exists.
- `tests/identity-boundary` checks the sibling `wasi-auth` crates directly:
  an HMAC-shaped `x-wasi-auth-context` is not a portable `AuthContextV1`, and
  a portable blob is not an HMAC trusted context. That run used `wasi-auth`
  `bdfad80372287a3be4215aeefad534098ef6537b` (PR 17). The crate version in
  that tree is still `0.1.0-rc.5`. The unpublished release target is
  `0.1.0-rc.6`. Middleware crates in the same run were
  `wasi-http-middleware` `3df96c21a7906b885e67229e9a7c8c01b6497109` (PR 1),
  crate version still `0.2.0-alpha.3`. The unpublished middleware target is
  `v0.2.0-alpha.4`.
- Authorization fixtures git-depend on that `wasi-auth` revision at
  `=0.1.0-rc.5`. `tests/authz-fixture` path-patches `wasi-http-*` onto the
  `3df96c21` checkout because `bdfad803` still git-depends on middleware
  `896f8f54`. `tests/authz-lifecycle` git-depends on
  `wasi-http-middleware-component-support` at `3df96c21`. Every `Cargo.lock`
  resolves `wasip3` `0.9.0+wasi-0.3.0`. None resolve `0.7.0+wasi`.
  `components.lock.toml` records `wasip3_version` `0.9.0`. Published digests
  in `artifact-sets.toml` remain the previous `wasi-auth-v0.1.0-rc.3` and
  `wasi-http-middleware-v0.2.0-alpha.3` bundles and were not recomputed.
  After that pin, Wasmtime 50 ran the fault-PDP's four unit tests and the
  WASIp2 lifecycle fixture's two tests. The four ignored Spin 4.2.5 and
  Wasmtime 50 end-to-end filters passed again. Headless Chrome 154 rendered
  `GET /ssr/async` and enforced a nonce CSP in front of that document. The
  composed authorization lifecycle still needs published component artifacts.
- Spin 4.2.5 served body-consuming Preview 3 routes (`POST /api/post_test`,
  `GET /ssr/async`, a 60 KiB POST body) for git `6727a21` (`wasip3` 0.7.0,
  `wit-bindgen` 0.57.1) and for this revision (`wasip3` 0.9.0, `wit-bindgen`
  0.62.0). Agent 7 root-caused the fullstack waitable-set trap to
  wit-bindgen 0.57.1 `inter-task-wakeup` (fixed in 0.59+, wit-bindgen
  #1638), not to this crate's body collector. `wasip3` 0.9.0 depends on
  `wit-bindgen` 0.62.0. `tests/middleware/components.lock.toml`
  `wasip3_version` is `0.9.0`. Details are in `COMPATIBILITY.md`.
- `deny.toml` ignores `RUSTSEC-2026-0249` (`smartstring` via `routefinder`), an
  unmaintained advisory with no safe upgrade, documented in `PRODUCTION.md`.

### Fixed

- Lazy split-WASM preloads are registered on the request owner and emitted
  with `nonce` plus `crossorigin="anonymous"`. They no longer pass the nonce
  through `leptos_meta::Link`'s `crossorigin` attribute, which dropped the
  CSP nonce. Leptos 0.8.22 `HydrationScripts` still does that; that fix
  belongs in Leptos.
- Preview 2 pollable registration increments with a compare-exchange loop.
  `AtomicU64::try_update` is newer than the 1.94 MSRV, and `fetch_update` is
  deprecated on the 1.99 toolchain.
- Preview 3 task spawning calls `wasip3::spawn_local`. `wasip3` 0.8 renamed
  `wit_bindgen::spawn`, and 0.9 does not re-export the old name. Both
  `CustomExecutor::spawn` and `spawn_local` use that one host entry.
- SSR `from_app` keeps the `SsrSharedContext` it creates and no longer
  `expect`s a second lookup through `Owner`. A missing `pending_data`
  stream becomes an empty script stream instead of trapping the instance.
- Route-discovery counter tests take a mutex so parallel `cargo test` cannot
  observe another registration mid-assert.
- HTML error responses (401/403/422/500) no longer get promoted to 302 when a
  Referer is present. That promotion is axum-parity for successful form posts
  and real redirects, not for failures.
- `201 Created` keeps an absolute `Location`. Only 3xx responses run through
  the same-origin sanitizer.
- An explicit `Location: /` is a real app target and is no longer overwritten
  by Referer. Form posts that want a Referer bounce omit `Location`.
- Requests that only send the `Referrer` spelling have that value copied into
  `Referer` before the server function runs, so `form-redirects` does not fall
  back to `Location: /` and skip the alternate spelling.
- Invalid `redirect()` paths are logged with `escape_debug`, so a CR/LF in the
  path cannot split the log line.
- Policy-rejection HTTP bodies are fixed strings (`request body too large`,
  `request body timed out`, `invalid Content-Length`) and no longer echo the
  configured limit. `RequestPolicyError`'s `Display` still names the budget for
  tracing.
- A timed Preview 2 body read that keeps returning empty is abandoned after 64
  consecutive empty reads instead of spinning until the deadline.
- HEAD responses compute `Content-Length` from the original `Body::Sync`
  before the body is blanked, so HEAD and GET agree on 404, policy rejections,
  and 405.
- Preview 2 `run_until` now interleaves `try_recv → run_guest → try_recv →
  poll_host → try_recv`. `Mode::Preemptive` does a non-blocking `ready()`
  sweep after a runnable guest task and only blocking-polls when the pool is
  idle. Leftover pollables after the root completes are probed once and
  abandoned. `WaitPoll` uses the current executor's queue (falling back to the
  process queue). `poll_local` no longer swallows `TaskSpawnFailed`.
- A Preview 2 body whose collected length does not match a declared
  `Content-Length` is rejected with 400.

## [0.4.2] — 2026-08-05

### Fixed

- Bounded static asset path validation to a fixed number of residual
  percent-decoding passes. A path such as `/static/%2525…2541` previously drove
  a decode loop that shrank by two bytes per pass, costing time quadratic in
  the request path length; a 16 KiB path burned tens of milliseconds of CPU per
  unauthenticated `GET` and still resolved successfully. Chains longer than the
  budget are now rejected as residual percent-encoding.
- Removed the generated route-list cache. It was keyed by `TypeId`, which
  identifies behavior only for types with a single inhabitant, so two different
  applications coerced to the same `fn() -> _` pointer type shared one cached
  list and the second served the first's routes. That unsoundness was first
  narrowed to zero-sized closures, but the cache could never pay for itself:
  both supported hosts instantiate a fresh component per request, so a
  thread-local map starts empty on every lookup and is discarded with the
  instance. It only added a map allocation and a full deep clone of the route
  list to each request. Route discovery is now unconditional and correct by
  construction.
- Accepted a `v`-prefixed version when resolving a pinned tool. The whole-version
  rule required a non-version character immediately before the digits, and
  `cosign version` reports `GitVersion:    v3.1.1` and nothing else, so no cosign
  build that has ever shipped could satisfy it. Every gate that verifies a
  signature was unreachable as a result: both component sync scripts and, through
  them, the authorization browser lane failed at tool resolution with `cosign
  3.1.1 is required` while the correct cosign was on `PATH`. The rule is still a
  whole-version test — `4.0.2` continues to reject a reported `4.0.21`, and
  `3.1.1` rejects `v13.1.1`.

### Changed

- Split `handler.rs` (3,313 lines) into `src/handler/` and `executor.rs` into
  `src/executor/`. The handler file held seven unrelated concerns plus both
  host adapters; it is now a 37-line module root over eleven submodules, and
  the largest file in the crate is 1,026 lines. This is code movement only:
  the public API is unchanged (`cargo-semver-checks`: 223 pass, no update
  required), `lib.rs` and `request.rs` are untouched, and the lib test set is
  identical test-for-test. Items shared between submodules are `pub(super)`,
  which is the access they already had while everything lived in one file.
- Enabled `clippy::pedantic` and moved the lint configuration into
  `Cargo.toml`'s `[lints]` tables. `forbid(unsafe_code)` and
  `deny(missing_docs)` now cover tests, benches, and examples rather than the
  library target alone, and a plain `cargo clippy` reports exactly what CI
  enforces instead of the weaker default set. `clippy::unwrap_used` and
  `clippy::panic` are denied: both were already absent from production code,
  and a panic in a WASI component traps the instance rather than unwinding.
- Sixteen public fallible APIs now document how they fail. Both `Handler`
  constructors, both `handle_with_context`, the five route generators,
  `static_files_handler`, `from_wasi_request`, the two WASI-to-HTTP
  converters, and `Response::headers` gained `# Errors` sections naming the
  variants they return.
- `render_mode` takes `&SsrMode` rather than an owned value, dropping a clone
  on every SSR render, and the Preview 2 initializer no longer clones an
  executor it drops immediately afterwards.

- Route discovery no longer runs on requests that cannot use the SSR router. A
  server function, a static asset, and an already-selected response all resolve
  without it, but discovery renders the whole application to extract its
  `<Routes/>` — measured at 183 µs of a 1054 µs request, and paid on every
  request because both supported hosts instantiate a fresh component each time.
  0.3.2 skipped this and 0.4.0 stopped doing so; the results were generated and
  then discarded. Restoring the skip recovers 7.35pp on server-function and
  static-asset requests (13.13% → 5.78% slower than 0.3.2, paired, n=5), and
  leaves requests that do consult the router unchanged, as expected.

  This trades away a validation step: an application reached only through
  server functions and static assets no longer rejects a malformed route table
  at request time. `leptos_wasi::validate_route_table` is the replacement — call
  it once from a test to apply exactly the rules the request path applies.
- Every soak lane now compares against a baseline instead of only an absolute
  ceiling. The WASIp3 lane had no baseline at all — WASIp3 postdates 0.3.2, so
  there was nothing historical to compare it to — and its 150 ms ceiling left
  60 ms of headroom above the 88 ms observed, meaning a gradual regression
  could not have been detected there. Each lane now baselines at the oldest
  commit that supports its preview: WASIp2 at 0.3.2, WASIp3 at the final WASI
  0.3 migration. The absolute ceiling additionally runs on every lane, because
  a relative gate cannot see a slowdown that was already present when its own
  baseline was recorded.
- Soak latency and throughput budgets are set per lane rather than globally.
  The WASIp2 lanes span the 0.4 adapter rewrite and carry a measured, documented
  per-request cost, so their budgets clear it and catch anything worse; the
  WASIp3 baseline already contains that cost and keeps the tight defaults. See
  `PERFORMANCE.md` for the measurements behind each number.
- Every response the crate emits now carries `X-Content-Type-Options: nosniff`,
  not only static assets. The crate's own error bodies — 404, the static 405,
  and the 413/400 request-policy rejections — additionally declare
  `text/plain; charset=utf-8`; they previously carried no content type at all,
  which is the case content sniffing exploits. The default is applied once, at
  the end of the shared render path, and only when the header is absent, so an
  application that sets its own value through `ResponseOptions` still wins. The
  WASIp2 internal-error response is constructed outside that path and sets both
  headers itself. This also makes the 0.4.0 note about static routes adding
  `X-Content-Type-Options` true of the 405 response, which previously carried
  only `Allow`.

- Advanced the companion pin from `wasi-auth 0.1.0-alpha.4` to `0.1.0-rc.3`,
  pinned at the commit its release tag points at rather than at the branch tip.
  Every symbol the fixtures import is unchanged across the range — upstream
  reports no `.rs` file touched in any consumer-visible crate — so the move is
  version metadata, regenerated artifact records, and lockfiles, with no code
  change on either side. `wasi-http-authn` stays at `0.2.0-alpha.3`, because
  the legacy middleware subtree is byte-identical across the same range.

  The authorization artifact set is now recorded from the assets published on
  the upstream release for that tag, not from a local pipeline run. Upstream
  signs with a key generated per run and discarded, so the signature and key
  digests a local rerun produces can never match a previously recorded set;
  one immutable published bundle is the only thing those fields can pin. This
  also drops two revisions the lock could not resolve: an `artifact_revision`
  absent from `wasi-auth` history, and a `[middleware].baseline_revision` that
  belongs to the standalone `wasi-http-middleware` history and is now recorded
  with that provenance instead of presented as a `wasi-auth` commit.

- Pinned the companion surface by digest. The lock named two crates while the
  fixtures compile six, and the four beyond those must still exist in the
  checkout for a `--locked` build, so a rename or a version bump upstream
  reached this repository as a resolution failure inside a fixture build.
  `[authorization]` now records the companion's own `companion.toml` — which
  upstream generates from `cargo metadata` across both its workspaces and
  drift-checks in its CI — and `check-authz-companion.sh` verifies that digest
  before it builds anything.

  The digest alone would only report that something moved, so the same check
  then names what moved: every directly usable crate must sit on its own
  workspace's locked version line, the legacy workspace included on its
  independent one, and the recorded artifact identity and component list must
  agree with the lock. A bumped crate now fails as `companion crate
  wasi-authz-cedar is 0.1.0-rc.9, but wasi-auth is locked at 0.1.0-rc.3`.

- Recorded the `wasi-http-middleware` artifact set from a published release
  instead of from a local build. Its digests previously came from whoever last
  ran the upstream supply-chain script on their own machine, naming files that
  exist in no checkout — `artifacts/` and `reports/supply-chain/` are
  git-ignored upstream — so the signed-artifact gate for this bundle could not
  run at all. Upstream now cuts it from a tag, and the digests here come from
  those assets. The component digests moved, because they embed absolute source
  paths and so depend on where the build ran; the SBOM and WIT digests did not
  move at all, which is what a reproducible record should look like.

  This also corrects a claim made when the authorization pin advanced.
  `[middleware].baseline_revision` was described as resolvable only in the
  standalone `wasi-http-middleware` history and never in `wasi-auth`'s. It is
  reachable from `wasi-auth`'s `main`: the subtree import preserved that
  history rather than squashing it, and the same is true of the middleware
  `source_revision` and `artifact_revision`. The one revision that genuinely
  does not sit on mainline is the authorization `artifact_revision` this cycle
  already replaced, which is on a diverged branch.

- `scripts/verify-artifact-set.py` compares the authorization bundle's identity
  against the lock's `artifact_name`/`artifact_version` rather than its
  `name`/`version`. Those pairs deliberately differ — the `wasi-auth`
  repository ships a `wasi-authz` bundle — and the static manifest audit
  already required the `artifact_*` keys, so the signed-artifact gate could not
  pass at the same time as the audit. That was true of the records shipped
  before this change, not a consequence of it; the gate is satisfiable for the
  first time here. A lock section without `artifact_*` keys, such as the
  middleware one, still matches on `name`/`version`.

### Added

- `cargo make bench` runs a host-native route-discovery benchmark over 3, 8,
  and 32 routes. Route discovery is the largest in-guest cost of a request
  that renders — roughly 183 µs of 1054 µs — and most of it happens inside
  `leptos_router::RouteList::generate`, which this crate does not own. A
  leptos bump that regressed discovery by 40% would move an end-to-end request
  by about 7%, inside the soak job's 8–12% budget, so nothing in CI would see
  it. Deliberately not wired into push/PR CI: the soak job's own notes record
  a ±0.7pp measurement problem on shared runners over 600 seconds, which a
  microsecond-scale sample cannot survive.
- The public-API fixtures in `tests/api-fixtures/` exercise every builder
  method. All three previously called only `build`/`build_with_config`, and
  four of the seven registration methods had no call site anywhere in the
  repository, so the one CI job whose purpose is compiling external-consumer
  imports could not have caught a change to them.
- `HandlerConfig::with_request_body_timeout_ns` bounds how long a whole request
  body may take to arrive, and `request_body_timeout_ns` reads it back. It is
  `None` by default, so no existing deployment changes behaviour: request
  deadlines remain a deployment responsibility, and this is defense in depth
  for an ingress that cannot supply one. Exceeding the budget produces
  `408 Request Timeout`. Preview 2 polls the input stream against a monotonic
  timer instead of blocking on it, and Preview 3 races the length-limited
  collect against the same duration, so both previews apply one whole-body
  budget rather than a per-chunk one.
- `validate_route_table`, which checks an application's route table without
  serving a request. Route discovery is skipped on requests that cannot use the
  SSR router, so a route table reached only through server functions and static
  assets is never validated in production; calling this once from a test closes
  that gap. It shares its implementation with the request path, so the rules a
  deployment enforces and the rules a test suite checks cannot drift apart.
- Unit coverage for the previously untested request, response, redirect, and
  executor surfaces: WASI Preview 2 method and scheme conversion, `Accept`
  negotiation, referrer and `Location` sanitization, `utils::redirect`,
  `axum_core` and boxed-error body streaming, `ResponseOptions` application
  semantics, pollable dispatch through an injected poller, and both executor
  scheduling modes.
- An end-to-end regression asserting that a nested percent-encoding chain is
  rejected without a latency blow-up relative to a plain 404.
- Coverage for `Location` handling through the whole render path, rather than
  only through `apply_server_fn_redirect` in isolation: a `Location` written
  through `ResponseOptions` reaches the client unchanged, including an
  off-origin scheme and authority, while a `Location` set on a server
  function's own response is reduced to a same-origin path. The end-to-end
  open-redirect assertions now require an exact same-origin path instead of a
  matching suffix, which an absolute URL could satisfy.
- A `companion-authz` CI job, so the authorization companion gates run on every
  push instead of only from a maintainer's checkout. It reads the pinned
  revision out of `tests/middleware/components.lock.toml`, checks `wasi-auth`
  out beside this repository at that revision — the layout both the fixtures'
  relative path dependencies and `authz_repository` require — installs the
  bundle published for the matching tag, and runs
  `sync-authz-components.sh`: companion revision and version, baseline
  ancestry, a clean companion tree, locked fixture clippy, every digest in the
  artifact set, both `cosign verify-blob` calls, and per-component
  `wasm-tools validate` with the WIT stack-order assertions. It then builds the
  WASIp2 lifecycle fixture `--locked` against the same companion.

  Advancing the pin stays a lock edit: the workflow names no revision, version,
  or tag of its own. The bundle is fetched from the release rather than rebuilt
  because the upstream signing key is ephemeral per run, so a rebuild could
  never reproduce the recorded signature digests.

  The same job also verifies the `wasi-http-middleware` bundle, on its own
  version line and its own release tag, so both signed artifact sets are now
  enforced on every push and no gate is left claiming it cannot run.

### Documentation

- Documented `validate_route_table` and `with_request_body_timeout_ns` in the
  README and the production contract. Both shipped in this cycle without
  reaching either document, and `validate_route_table` in particular is the
  mitigation for route-table validation no longer running on claimed requests,
  so its absence from the operational contract was the more consequential gap.
- Rewrote the companion-pin sections of the README and `MIDDLEWARE.md`. They
  described the pin as deliberately held behind upstream and the authorization
  bundle as an unregenerated pre-consolidation set, which the pin move in this
  same cycle made false. They now state where the bundle comes from and why it
  cannot be reproduced locally, which is the part a reader needs in order to
  re-verify it.
- Reorganised the README's runtime section, which had grown into a single
  paragraph covering composition, Spin canaries, companion components, and
  post-0.5 scope. It is now split by subject, with the per-runtime composition
  status as a table.
- Documented component instance reuse, which is the largest throughput lever
  available to a WASIp2 deployment and is not controlled by this crate.
  `wasmtime serve --max-instance-reuse-count` defaults to 1 for WASIp2 and 128
  for WASIp3, so a Preview 2 deployment rebuilds the component for every
  request unless it opts out: measured at roughly 107 µs per request, about 14%
  of throughput at low concurrency, which exceeds any single change this crate
  has made to its own request path. The pooling allocator was measured
  alongside it and is indistinguishable from noise, so it is not recommended.
  Reuse makes guest statics outlive a request, so `PRODUCTION.md` records both
  the win and the obligation to test for it; `LEPTOS_WASI_MAX_INSTANCE_REUSE`
  runs this repository's e2e suite under reuse, where both previews pass.
- Corrected `PERFORMANCE.md`, which presented 779 µs of a 1054 µs request as
  though instantiation dominated it. Instantiation is roughly 107 µs; the rest
  is the host HTTP path, the socket, and the probe's own client overhead. An
  earlier revision used the larger figure to argue that module size drove the
  regression, which the arithmetic never supported.
- Documented the per-request Leptos nonce the handler already provides and a
  recipe for emitting a `Content-Security-Policy` from the application through
  `ResponseOptions`, including the `'wasm-unsafe-eval'` requirement for
  hydration and the fact that `leptos_meta`'s `Stylesheet` and `Link`
  components accept no nonce attribute.
- Recorded that guest-served static responses carry no `Cache-Control`,
  `ETag`, or `Last-Modified` and answer no conditional request with `304`, and
  that the Spin manifests obtain `Cache-Control` from `spin-fileserver` rather
  than from this crate.
- Separated body size, which is bounded on both previews, from body read time,
  which is bounded on neither. The host supplies the request-read/idle deadline
  and the concurrent-instance cap in addition to a size limit.
- Documented that a server-function response has its `Location` reduced to a
  same-origin path, that a `Location` written through `ResponseOptions`
  bypasses that reduction, and that both differ from `leptos_axum` and
  `leptos_actix`.

## [0.4.2-rc.1] — 2026-07-12

### Added

- Restored durable counter state through one private SQLite service shared by
  Wasmtime and pinned Spin main, including idempotent operation replay,
  cross-runtime browser verification, restart persistence, and controlled
  fail-closed outage behavior.
- Added a checked compatibility guide and executable toolchain validation for
  Rust 1.93, final `wasip3` 0.7.0, Wasmtime 46.0.1, pinned Spin
  `4.1.0-pre0`, Cargo Leptos 0.3.7, and `wasm-bindgen` 0.2.126.
- Added a machine-readable trusted-ingress soak gate covering configured
  duration, status/transport/cancellation accounting, three p99 budgets,
  process liveness, and bounded final-quarter RSS growth.

### Changed

- Retained the previous route-context method names as compatibility aliases so
  `0.4.2` remains source compatible with `0.4.1` while documenting their
  route-discovery-only lifecycle.
- Replaced the disconnected PostgreSQL counter-store example with the
  SQLite-backed service used by the supported counter Make targets.
- Documented that the `wasm-bindgen` WASI regression was fixed in 0.2.123, so
  the temporary 0.2.114 workaround is no longer required.
- Hardened terminal selection against concurrent health-state changes and
  corrected the closed-loop load driver so its drain timeout begins after the
  configured load duration instead of truncating long soaks at 30 seconds.

## [0.4.2-alpha.3] — 2026-07-11

### Added

- Added the executable native trusted-ingress topology, isolated Cedar,
  SpiceDB, and hybrid authorization scenarios, browser coverage, deployment
  bypass audits, and promotion benchmark/soak runners.

### Security

- Strip bearer and spoofed trusted metadata at ingress, fail closed with
  generic no-store responses, and require a concrete private terminal network
  descriptor for the production profile.

## [0.4.2-alpha.2] — 2026-07-11

### Changed

- Made private trusted ingress the production authentication profile and kept
  guest component middleware as an experimental portability fallback.
- Promoted validated authentication into typed request extensions before
  `Handler::build` without changing the public handler API.
- Embedded Cedar for local RBAC/ABAC evaluation and retained SpiceDB only for
  relationship-sensitive authorization.

### Security

- Added deployment-policy checks for private terminal exposure, explicit
  authentication mode, direct bypass, and public split-asset exemptions.

## [0.4.2-alpha.1] — 2026-07-10

### Breaking

- Rename `generate_routes_with_context` to
  `generate_routes_with_discovery_context`, and
  `generate_routes_with_exclusions_and_context` to
  `generate_routes_with_exclusions_and_discovery_context`. Discovery context
  is deterministic and request-independent; `handle_with_context` remains the
  sole per-request context hook.

### Added

- Final `wasi:http@0.3.0` component integration fixtures that pin
  `wasi-http-middleware 0.2.0-alpha.1` and `wasi-authz 0.1.0-alpha.1` by exact
  source revision, checksums, SBOMs, WIT reports, provenance, OCI manifests,
  public keys, and detached signature bundles.
- Real Wasmtime browser coverage for public SSR, initially unhydrated islands,
  lazy `split_*.wasm` retrieval, hydration, anonymous rejection, authenticated
  mutation, and Cedar RBAC/ABAC plus SpiceDB ReBAC denials.
- Final-artifact WASIp3 lifecycle coverage for delayed first bytes, trailers,
  terminal stream errors, timeouts, disconnects, saturation, outage/recovery,
  exact downstream invocation, and sensitive-data log scans; plus a real-host
  WASIp2 `WaitPoll` authorization timeout/recovery fixture.
- Deployment-policy verification that rejects terminal exposure without its
  required middleware stack, artifact set, exact component order, or protected
  terminal identity.

### Changed

- Upgrade Preview 3 bindings to final `wasi:http@0.3.0` through exact
  `wasip3` 0.7.0 bindings, and validate the service component with Wasmtime
  46.0.1.
- Replace the protocol-only middleware probe with checksum-pinned artifacts
  from the independently versioned `wasi-http-middleware` workspace. Wasmtime
  46 is the blocking final-WASI middleware/browser runtime; stable Spin 4 and
  the pinned native middleware commit are explicit incompatibility canaries
  until a tagged Spin release implements final HTTP host resources and WIT.
- Harden browser and lifecycle runners with isolated dynamic listener ports and
  child-process readiness checks so a bind failure cannot be masked by an
  unrelated local HTTP service.

### Known alpha promotion blockers

- The final-WASI composed authorization path does not meet the local
  broker/PDP c100 25 ms p99 target and exhibits sustained controlled 503s under
  the current stress profile. The runner preserves this as a failing gate.
- The fused `secure-defaults` middleware profile still exceeds its fixed 10%
  p99/throughput budget on the representative Leptos workload.
- Stable Spin 4 and the pinned native middleware commit cannot host the final
  WASI HTTP resource world. Both remain expected-failure canaries.
- The sibling alpha repositories have no authorized remote or published
  artifacts, so hosted CI cannot reproduce the local cross-repository chain.

## [0.4.1] — 2026-07-10

### Added

- Framework-neutral WASIp3 HTTP component-middleware documentation, a pinned
  experimental Spin vNext manifest, Wasmtime precomposition runner,
  E2E/browser coverage, deterministic unauthenticated/authorized
  server-action checks, and an explicit public `/pkg` split-asset boundary.
  This adds no `leptos_wasi::Handler` API or Spin runtime dependency.

## [0.4.0] — 2026-07-10

### Added

- Additive `leptos_wasi::wasip2` and `leptos_wasi::wasip3` runtime namespaces,
  each with a runtime-specific prelude and handler.
- `HandlerConfig` and `build_with_config` with a configurable buffered request
  limit. The default remains 16 MiB.
- Non-exhaustive `RegistrationError` values for invalid static prefixes,
  repeated or colliding generated routes, invalid route patterns, and
  unsupported static SSR.
- Optional `tracing` instrumentation for request lifecycle spans and completion
  events without installing a subscriber.
- Preview 2 pollable registration IDs, cancellation cleanup, stalled-executor
  detection, and native cancellation unit tests.
- `init_wasip2_executor`, which installs and reuses one thread-local executor
  while persistently reporting task-spawner or mode conflicts.
- A migration guide, production support contract, explicit MSRV/current-stable
  CI, and independent WASIp2, WASIp3, and dual-feature verification lanes.
- A recorded 0.3.2 performance baseline and ten-minute CI soak matrix for
  Wasmtime/Spin and Preview 2/Preview 3.

### Changed

- The root prelude now exports only shared response, configuration, status, and
  redirect types. Import `Handler` and executor types from a runtime namespace.
- `static_files_handler` and all route-generation builders now return
  `Result<Self, RegistrationError>` instead of panicking on invalid input.
- Preview 2 `Executor::new` and `run_until` are fallible, and
  `init_wasip3_spawner` persistently returns the first initialization outcome.
- `Mode::Premptive` is corrected to `Mode::Preemptive`.
- `ResponseParts` is non-exhaustive with private fields and supported accessor
  and `ResponseOptions` mutation methods.
- The counter example is session-scoped and focuses on SSR, lazy islands,
  split browser WASM, typed server functions, Wasmtime, and Spin.
- WASIp2 and WASIp3 features are additive. Enabling both exposes both adapters
  rather than silently selecting Preview 3.

### Fixed

- Server-function middleware now executes in Leptos layer order, including
  authentication rejection, response mutation, and middleware error encoding.
- Static asset paths are decoded once and confined to normalized relative
  paths. Encoded separators, absolute paths, dot segments, NUL, malformed
  escapes, and double-encoded control sequences are rejected.
- Static routes now implement GET/HEAD semantics, return 405 for other methods,
  and add `X-Content-Type-Options: nosniff`.
- SSR `RequestUrl` preserves the query string and standard Leptos contexts are
  installed before application-provided context.
- Request and host failures that can be handled before response commitment no
  longer trap through request-reachable `expect`/`panic` paths.
- Preview 3 response frames no longer require `Vec::drain`, and Preview 2 no
  longer flushes after every 8 KiB write.

### Removed

- `with_server_fn_axum` and `with_server_fn_generic`; use the canonical
  `with_server_fn::<T>()` method.
- The ambiguous root `prelude::Handler`, public `WasiBuf`, and unused Preview 3
  request wrapper.
- The obsolete `examples/spin-counter` application.

### Known limitations

- Incoming request bodies remain buffered. WebSockets, request-body streaming,
  HTTP trailers, static SSR generation, byte ranges, and automatic
  precompressed asset negotiation are not supported. A native Axum-free
  server-function backend also remains post-0.4 experimental. See
  `PRODUCTION.md`.

## [0.3.2] — 2026-07-10

### Added

- A dual-runtime `examples/counter` implementation of Leptos islands with a
  lazy `#[island(lazy)]` browser chunk and `cargo leptos --split` build flow.
- Split-asset verification and runtime mounts that make the browser package and
  split manifest available under both Wasmtime and Spin.

### Fixed

- The `islands-router` integration now mirrors Leptos's request contract under
  WASIp2 and WASIp3: it detects the `Islands-Router` header, provides
  `IslandsRouterNavigation`, and disables out-of-order rendering for navigation
  responses.

---

## [0.3.1] — 2026-05-29

### Changed

- **Restored single type parameter API**: `with_server_fn::<T>()` now requires only the server function type `T`, eliminating the need for `.with_server_fn::<T, _>()` or explicit body type parameters introduced in 0.2.0. This is achieved via the `ServerWithBody` helper trait which projects body types from the server implementation at compile time with zero runtime overhead.
- Updated `examples/counter` and `examples/spin-counter` to use the simplified `.with_server_fn::<T>()` API.

### Added

- **Security Hardening**:
  - 16MB request payload limit (`MAX_REQUEST_BODY_SIZE`) to prevent heap exhaustion inside the WebAssembly guest.
  - `sanitize_referrer` — blocks protocol-relative redirects via backslashes (`\`) and URL-encoded backslashes (`%5c`, `%5C`).
  - Route hijacking prevention via segment-boundary matching in the static file handler.
  - Graceful `400 Bad Request` on invalid headers instead of guest panics.
  - Percent-encoded static file name support.
- **E2E Test Suite**: Host-driven integration tests (`tests/e2e.rs`) and a guest test app (`tests/test-app/`) validating server functions, SSR modes, static files, redirects, payload limits, and panic containment under both `wasip2` and `wasip3` runtimes via `wasmtime serve`.
- `run_tests.sh` — compiles guest targets and runs the full E2E suite.

---

## [0.3.0] — 2026-05-28

### Added

- **Native WASI Preview 3 support** via the `wasip3` feature flag. Task spawning is delegated directly to the host runtime using `wasip3::wit_bindgen::spawn`, eliminating guest-side cooperative polling overhead.
- `init_wasip3_spawner()` public API for initializing the WASIp3 executor at the server entrypoint.
- Async `Handler::build()` signature under WASIp3 (takes `http::Request` instead of WASI-specific request/response types).
- Spin SDK v6 / Spin v4 compatibility with native WASIp3 HTTP triggers.
- `http_body::Body` implementation for `crate::response::Body` under WASIp3.
- `examples/counter` — dual-runtime example supporting both raw Wasmtime and Spin via compile-time `build.rs` runtime detection.
- `examples/spin-counter` — Spin-only example using Spin's built-in key-value store.
- `rust-version = "1.85.0"` (MSRV) — required for edition 2024.

### Changed

- **Upgraded Leptos ecosystem:**
  - `leptos` → `0.8.9`
  - `server_fn` → `0.8.7`
  - `leptos_router` → `0.8.7`
  - `leptos_meta` → `0.8.5`
  - `leptos_macro` → `0.8.8`
- Stripped semver build metadata from `wasi` (`0.13.1+wasi-0.2.0` → `0.13.1`) and `wasip3` (`0.6.0+wasi-0.3.0-rc-2026-03-15` → `0.6.0`) version requirements to eliminate Cargo warnings.
- `std::io::Error::new(ErrorKind::Other, ...)` → `std::io::Error::other(...)` in `handler.rs` and `response.rs` (clippy `io_other_error`).
- Deprecated `try_next()` → `try_recv()` in `executor.rs` (clippy `while_let_loop`).
- Formatting fixes in `request.rs`.

### Removed

- Legacy WASIp2 examples (`examples/counter` and `examples/spin-counter` — the old cooperative polling versions).
- Vendored `./bin/` directory and all references to local binary tooling.
- Hardcoded relative binary paths (`../../bin/spin`, `../../bin/wasmtime`) from Makefiles.

### Dependencies Added

- `wasip3 = "0.6.0"` — WASIp3 core types, host spawner bindings, HTTP compatibility layers.
- `http-body = "1.0.0"` — standard streaming response frames for the WASIp3 pipeline.
- `http-body-util = "0.1.3"` — body utilities.
- `axum-core = "0.5.2"` — axum backend support for server functions.

## [0.2.0]

### Changed

- Server function registration API: `with_server_fn::<T>()` (single type param) → `with_server_fn::<T, B>()` (explicit body type) to support generic request/response body types for streaming.
- Added convenience methods: `with_server_fn_axum::<T>()` and `with_server_fn_generic::<T>()`.
- Static file handler signature updated to return `Option<leptos_wasi::response::Body>` directly.

## [0.1.3]

### Added

- Initial server function registration with single type parameter API: `.with_server_fn::<T>()`.
- WASIp2 cooperative polling executor.
- Basic static file serving and SSR support.
