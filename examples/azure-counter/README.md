# azure-counter: Leptos SSR on Azure Container Apps

The [`leptos_wasi`](https://crates.io/crates/leptos-wasi-runtime) `serve`
adapter end to end on Azure: SSR and server functions in a native Rust
binary, a counter persisted in Azure Table Storage, and static assets
embedded in the binary itself. One container image is the whole deploy
artifact.

## How Azure differs

Azure's container story is the same shape as every other container
platform - a port and plain HTTP - so the compute side reuses the generic
`serve` adapter unchanged. The storage side is where Azure gets honest:

- **Table Storage has no atomic increment verb.** The correct shape is
  optimistic concurrency: read the entity with its ETag, write the
  incremented value conditioned on that ETag (`If-Match`), and retry the
  whole read-modify-write when a concurrent increment moved first (412),
  or when two first increments race the insert (409). Correctness comes
  from the ETag, not from the service.
- **There is no maintained first-party Tables crate.** The legacy
  `azure_data_tables` is deprecated upstream and carries a
  production-blocking response-parsing bug; the official Azure SDK for
  Rust ships no Tables client at all. The REST surface is small and
  stable, so `src/table.rs` implements exactly the five operations the
  counter needs - SharedKey signing included - against the documented
  service behavior. Nothing more.

The signing subtlety worth knowing before copying `table.rs`: the
canonicalized resource is `/{account}` plus the request's **full** URL
path, so path-style endpoints (azurite) sign the account segment twice,
and the table service signs the `x-ms-date` value in the Date element
where the blob service blanks it. Both rules are validated here against
azurite, Microsoft's own emulator of the service contract.

## Local validation with azurite

azurite emulates Table Storage - including strict SharedKey verification -
without docker:

```sh
npx azurite --silent --location /tmp/azurite-data --tablePort 10002 --tableHost 127.0.0.1 &
```

```sh
cargo leptos build
export AZURE_STORAGE_CONNECTION_STRING='DefaultEndpointsProtocol=http;AccountName=devstoreaccount1;AccountKey=Eby8vdM02xNOcqFlqUwJPLlmEtlCDXJ1OUzFT50uSRZ6IFsuFq2UVErCz4I6tq/K1SZFPTOtr/KBHBeksoGMGw==;TableEndpoint=http://127.0.0.1:10002/devstoreaccount1;'
export LEPTOS_OUTPUT_NAME=azure_counter
export PORT=8080
./target/debug/azure-counter
```

The account key above is azurite's documented, public development key -
it is not a secret. The server creates the counter table on startup if it
does not exist.

## Deploying to Azure Container Apps

The Dockerfile is the whole artifact: `cargo leptos build` produces the
hydration bundle into `target/site`, the server binary embeds that
directory at compile time through rust-embed, and the distroless runtime
image carries one static binary.

```sh
az containerapp up \
  --name azure-counter \
  --resource-group <group> \
  --environment <env> \
  --source . \
  --env-vars AZURE_STORAGE_CONNECTION_STRING='<real connection string>'
```

Container Apps injects `PORT`; the binary reads it. The real connection
string uses the cloud endpoints - no `TableEndpoint` override - and the
signing code handles the host-style canonicalization automatically.
