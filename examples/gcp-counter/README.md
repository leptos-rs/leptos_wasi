# gcp-counter: Leptos SSR on Google Cloud Run

The [`leptos_wasi`](https://crates.io/crates/leptos-wasi-runtime) `serve`
adapter end to end: streaming SSR and server functions in a native Rust
binary, a counter persisted in Firestore, and static assets embedded in
the binary itself. No framework, no sidecar - one container, one process.

## What the serve adapter is

GCP has no first-party Rust functions runtime, so Rust on Google Cloud
means Cloud Run - and Cloud Run is the same shape as every other
container platform: the platform hands you a port and expects HTTP on it.
The `serve` feature exists for that whole family of targets, GCP first
among them. It is the inverse of Lambda in everything that shapes an
adapter:

- **Bodies genuinely stream in both directions.** Hyper hands the request
  body to the application as it arrives, so the ingest size policy
  applies while bytes flow and the read deadline defends against stalled
  clients. The response passes to hyper uncollected - progressive SSR
  flushing reaches the client, which Lambda structurally cannot do. Watch
  the page source arrive in chunks on a slow connection and you are
  seeing the difference.
- **The server harness is bundled.** `serve::run` installs the tokio
  spawner, binds the listener, serves each connection, and stops
  accepting on SIGTERM so in-flight requests own the termination grace
  period. Applications needing their own listener - TLS, multiple
  sockets - use `serve::Handler` directly and drive hyper themselves.

## Prerequisites

- Rust stable
- `cargo-leptos` 0.3.x
- For the local Firestore roundtrip: the Google Cloud CLI with the
  firestore emulator (`gcloud components install cloud-firestore-emulator`)
  and a Java runtime

## Run locally

```sh
gcloud emulators firestore start --host-port=127.0.0.1:8680
```

Then in another terminal:

```sh
cargo leptos build
GOOGLE_CLOUD_PROJECT=test-project \
FIRESTORE_EMULATOR_HOST=127.0.0.1:8680 \
LEPTOS_OUTPUT_NAME=gcp_counter \
./target/debug/gcp-counter
```

Open http://localhost:8080. Increments roundtrip through the emulator's
real Firestore gRPC implementation: the transaction retries under
contention, so rapid clicks never lose updates. Against a real project,
drop the emulator variable and use application default credentials
(`gcloud auth application-default login`).

## Deploy

Cloud Run deploys containers, and the Dockerfile is the whole artifact:
the builder stage runs `cargo leptos build` (hydration bundle into
`target/site`) before compiling the release binary that embeds it, and
the runtime stage is distroless - no shell, one binary, nothing else.

```sh
gcloud run deploy gcp-counter --source . \
  --region asia-southeast1 --allow-unauthenticated \
  --set-env-vars GOOGLE_CLOUD_PROJECT=<your-project-id>
```

The service account the revision runs as needs Firestore access -
`roles/datastore.user` on the project is the simplest correct grant.
Firestore in Native mode must exist once per project (`gcloud firestore
databases create --location=asia-southeast1`); the counter collection and
document create themselves on first increment.

## Why the count lives in Firestore

`increment_count` runs a Firestore transaction: read the document, write
the increment, return the new value. Under contention the transaction
aborts and retries the whole read-modify-write, so concurrent clicks
cannot lose updates - the strongest consistency primitive Firestore has,
and the direct analog of the atomic `ADD` the DynamoDB version uses.
Because the transaction callback returns the post-increment total, the
action answers with the authoritative value in one roundtrip and the UI
never re-reads.

## Serving and asset notes

Same constraints as the other native example: the static handler is
scoped to `/pkg` because a root catch-all would shadow the SSR router;
the stylesheet reaches `/pkg` through cargo-leptos' `style-file` pipeline
because `public/pkg` is reserved (`cargo leptos build` refuses it); and
`rust-embed` needs the `build.rs` skeleton so bare `cargo check` passes
on a fresh checkout. No response size limit worth mentioning here -
unlike Lambda's 6 MiB, Cloud Run streams whatever the app produces.
