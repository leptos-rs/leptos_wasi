pub fn main() {
    // A Netlify Edge Function has no server binary: the SSR entrypoint is
    // the library's fetch export, compiled by wasm-bindgen. cargo-leptos
    // only needs a bin target to exist.
}
