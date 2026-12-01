# aws-counter: Leptos SSR inside AWS Lambda

The [`leptos_wasi`](https://crates.io/crates/leptos-wasi-runtime) `aws`
adapter end to end: SSR and server functions in a native Rust binary on
`lambda_http`, a counter persisted in DynamoDB, and static assets embedded
in the binary itself. No axum, no API Gateway required - a Lambda function
URL is enough.

## How Lambda differs from the wasm targets

Lambda is the first native-binary target in this crate: plain tokio, no
wasm, no single-threaded executor constraint. Two platform facts shape the
adapter, and they are worth understanding before copying this example:

- **Request bodies arrive pre-buffered.** API Gateway, ALBs, and function
  URLs hand the runtime a complete event; there is no streaming ingest and
  no read deadline to enforce. The adapter applies the shared size policy
  to an immediately-ready body and moves on.
- **Responses are buffered whole.** Lambda serializes one response object
  per invocation, so the rendered stream is collected before returning.
  The markup and hydration data are identical to the streaming targets;
  what is lost is progressive flushing. That is inherent to the platform,
  not the adapter.

Leptos 0.8 server-side reactive primitives are `Send`, so rendering inside
`lambda_http`'s multi-threaded runtime is sound - the same property
`leptos_axum` relies on in production. One Lambda instance still processes
one invocation at a time.

## Prerequisites

- Rust stable
- `cargo-lambda` (`cargo binstall cargo-lambda` or `cargo install cargo-lambda`)
- `cargo-leptos` 0.3.x

## Run locally

Build order matters: the hydration bundle and assets must exist in
`target/site` before the lambda binary embeds them.

```sh
cargo leptos build
cargo lambda watch
```

Then in another terminal, with any AWS-shaped credentials present (even
dummy ones - the SDK otherwise stalls trying to reach the instance
metadata service):

```sh
AWS_REGION=ap-southeast-1 AWS_ACCESS_KEY_ID=local AWS_SECRET_ACCESS_KEY=local \
  curl http://localhost:9000/
```

The counter read will fail against real DynamoDB with dummy credentials;
the error renders into the page by design, proving the full SSR path. For
a working roundtrip without AWS access, point the SDK at any
DynamoDB-compatible endpoint with `AWS_ENDPOINT_URL` - the example only
uses `GetItem` and `UpdateItem` with `ADD`.

`LEPTOS_OUTPUT_NAME=aws_counter` must be set in the environment for the
hydration scripts to be emitted; `cargo lambda watch` does not read the
cargo-leptos metadata that normally supplies it.

## Deploy

```sh
cargo leptos build --release
cargo lambda build --release
cargo lambda deploy --iam-role <arn-of-a-lambda-execution-role>
```

Then create the table and set the function URL up:

```sh
aws dynamodb create-table --table-name leptos-counter \
  --attribute-definitions AttributeName=pk,AttributeType=S \
  --key-schema AttributeName=pk,KeyType=HASH \
  --billing-mode PAY_PER_REQUEST
```

The execution role needs `dynamodb:GetItem` and `dynamodb:UpdateItem` on
the table. Set `COUNTER_TABLE` on the function to override the default
table name. Enable a function URL (`aws lambda create-function-url-config`,
auth type `NONE` for a public demo) or put the function behind API
Gateway - the adapter handles either event shape, since both surface as
`lambda_http::Request`.

## Why the count lives in DynamoDB

The `+1` button issues an `UpdateItem` with an `ADD` expression: a
server-side atomic read-modify-write. Concurrent clicks cannot lose
updates, the response carries the post-update value so the UI never
re-reads, and `PAY_PER_REQUEST` billing means the demo costs nothing
idle. `GetItem` uses a strongly consistent read, so a refresh never shows
a count older than a click the user already saw confirmed.

## Why static assets are embedded

Lambda has no asset pipeline: every byte the app serves exits through the
function. `rust-embed` compiles `target/site` into the binary and the
handler serves it under `/pkg` through the adapter's static-file
mechanism, so deployment is one self-contained zip. The static handler is
deliberately scoped to `/pkg` rather than `/`: a catch-all would claim
every GET before the SSR router, which only sees requests no handler
selected.

One honest constraint: Lambda response payloads cap at 6 MiB. A release
hydration bundle compressed by wasm-opt lands far below that; an
unoptimized debug bundle can exceed it, which is one more reason deploys
use `--release`.
