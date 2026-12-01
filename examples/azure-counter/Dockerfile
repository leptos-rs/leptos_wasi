# Azure Container Apps deploy shape: one self-contained binary.
#
# Stage order matters because of how the assets embed. `cargo leptos
# build` produces the hydration bundle and copies the public assets into
# target/site; the server binary then embeds that directory at compile
# time through rust-embed. Reordering them ships a binary with no assets.

FROM rust:slim AS builder
RUN cargo install cargo-leptos --locked && rustup target add wasm32-unknown-unknown
WORKDIR /app
COPY . .
RUN cargo leptos build --release && cargo build --release --bin azure-counter

FROM gcr.io/distroless/cc-debian12
COPY --from=builder /app/target/release/azure-counter /azure-counter
# Container Apps injects PORT; the binary reads it. distroless has no shell, so
# this is the whole runtime surface.
USER nonroot
ENTRYPOINT ["/azure-counter"]
