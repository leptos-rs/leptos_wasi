# cf-counter: Leptos SSR inside a Cloudflare Worker

The [`leptos_wasi`](https://crates.io/crates/leptos-wasi-runtime) `workers`
adapter end to end: streaming SSR, server functions backed by a Durable
Object, and static assets served by the platform. No axum, no JavaScript
server glue of the app's own - the worker entrypoint is
`#[worker::event(fetch)]` in `src/server.rs`.

## Prerequisites

- Rust with the `wasm32-unknown-unknown` target
- `cargo-leptos` 0.3.x, `worker-build`, and `wrangler` 4.x
  (`cargo install cargo-leptos worker-build; bun install -g wrangler`)

## Run locally

```sh
wrangler dev
```

wrangler runs the `[build]` command in `wrangler.toml` (cargo-leptos for the
browser bundle, worker-build for the worker module) and serves the result
with miniflare. `/` streams the server-rendered counter; the `+1` button
posts to a server function that increments the count inside a local Durable
Object.

## Deploy

Cloudflare's Deploy-button flow was evaluated and rejected here: it routes
through Workers Builds, whose environment has no Rust toolchain, so a Rust
worker cannot build there at all. The supported paths are manual deploy and
the GitHub Actions workflow below. SSR needs the Workers paid plan either
way - a free-plan deploy succeeds but rendering routinely blows the 10 ms
CPU budget.

Manual deploy:

```sh
wrangler deploy
```

GitHub Actions deploy: `.github/workflows/deploy-cf-counter.yml` builds and
deploys the worker. Durable Objects need no provisioning - the binding and
migration in `wrangler.toml` are the whole setup - so the workflow is just
toolchain, build, deploy. Add `CLOUDFLARE_API_TOKEN` and
`CLOUDFLARE_ACCOUNT_ID` secrets to your fork and run it with
workflow_dispatch.

Static assets (`/pkg/...`, `/style.css`) are free and unlimited in both
cases because Workers Static Assets answers them without invoking the
worker.

## Why the count lives in a Durable Object

The first version of this example used Workers KV, and it is kept as a
lesson rather than a pattern. KV is eventually consistent and centrally
stored: a read-modify-write increment costs two round trips to central
storage (~1.5 s warm), cross-region reads can serve stale values and lose
increments, and a key accepts roughly one write per second.

A Durable Object is single-threaded and strongly consistent: the increment
runs transactionally inside the object, one round trip total. Measured
against the production deployment, warm increments complete in ~120-140 ms,
and three clicks within one second return distinct sequential totals -
impossible under KV. KV remains the right store for read-heavy,
write-rarely data that tolerates eventual consistency (configuration,
feature flags); a counter is neither.

## How it fits together

- `src/app.rs` - the Leptos app, shared verbatim between the worker and the
  browser. Server functions recover the worker `Env` from context and use it
  to reach the object stub, so no platform types leak into components. The
  increment action returns the authoritative total from inside the object's
  transaction, and the component displays that value directly - the count
  never regresses to a loading state after a click.
- `src/counter_do.rs` - the `#[durable_object]` class. One named object
  ("counter") holds the total; `fetch` dispatches read and increment.
- `src/server.rs` - the worker entrypoint: installs the spawner, builds the
  `leptos_wasi::workers::Handler`, registers server functions, and provides
  `Env` as context.
- `.cargo/config.toml` - the `getrandom_backend="wasm_js"` rustflags required
  on `wasm32-unknown-unknown`. The crate features themselves are already
  unified by `leptos_wasi`'s `workers` feature.

### Free plans and SQLite-backed objects

`new_sqlite_classes` in the migration is required, not a preference:
accounts on the free plan cannot deploy `new_classes` (legacy KV-backed)
objects at all - wrangler fails with error 10097 - and SQLite-backed objects
are the modern default on every plan.

### cargo-leptos and a `--target-dir`-ignoring cargo

Some machines pin a cargo fork that ignores `--target-dir`, which breaks
cargo-leptos' `target/front` layout. If the front build cannot find its
artifacts, create a self-referential symlink once:

```sh
mkdir -p target && ln -sfn . target/front
```

With stock cargo this is unnecessary (and harmless either way, but do not
commit it - `target/` is gitignored).
