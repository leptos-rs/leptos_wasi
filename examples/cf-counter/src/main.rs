pub fn main() {
    // A Cloudflare worker has no server binary: the SSR entrypoint is the
    // library's fetch event, compiled by worker-build. cargo-leptos only
    // needs a bin target to exist.
}
