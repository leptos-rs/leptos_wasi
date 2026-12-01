# cf-counter: Leptos SSR inside a Cloudflare Worker

The [`leptos_wasi`](https://crates.io/crates/leptos-wasi-runtime) `workers`
adapter end to end: streaming SSR, server functions backed by Workers KV, and
static assets served by the platform. No axum, no JavaScript server glue of
the app's own - the worker entrypoint is `#[worker::event(fetch)]` in
`src/server.rs`.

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
posts to a server function that increments the count in a local KV namespace.

## Deploy

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/codeitlikemiley/leptos_wasi)

The button forks the repository, installs the Cloudflare secrets on the fork,
and fires `.github/workflows/deploy-cf-counter.yml`, which builds the worker,
provisions the `COUNTER` KV namespace into the clicker's account (reusing it
on repeat runs), and deploys. Two honest limitations: the fork is of the whole
library repository because the example lives in a subdirectory, and the button
deploys the default branch, so it only exists once this branch merges. SSR
needs the paid plan regardless of how deployment happens - a free-plan deploy
succeeds but rendering routinely blows the 10 ms CPU budget.

Manual deploy works too:

```sh
wrangler kv namespace create COUNTER   # paste the id into wrangler.toml
wrangler deploy
```

SSR needs the Workers paid plan in practice: rendering routinely exceeds the
free plan's 10 ms CPU budget. Static assets (`/pkg/...`, `/style.css`) are
free and unlimited in both cases because Workers Static Assets answers them
without invoking the worker.

## How it fits together

- `src/app.rs` - the Leptos app, shared verbatim between the worker and the
  browser. Server functions recover the worker `Env` from context and use it
  for KV access, so no platform types leak into components.
- `src/server.rs` - the worker entrypoint: installs the spawner, builds the
  `leptos_wasi::workers::Handler`, registers server functions, and provides
  `Env` as context.
- `.cargo/config.toml` - the `getrandom_backend="wasm_js"` rustflags required
  on `wasm32-unknown-unknown`. The crate features themselves are already
  unified by `leptos_wasi`'s `workers` feature.

### cargo-leptos and a `--target-dir`-ignoring cargo

Some machines pin a cargo fork that ignores `--target-dir`, which breaks
cargo-leptos' `target/front` layout. If the front build cannot find its
artifacts, create a self-referential symlink once:

```sh
mkdir -p target && ln -sfn . target/front
```

With stock cargo this is unnecessary (and harmless either way, but do not
commit it - `target/` is gitignored).
