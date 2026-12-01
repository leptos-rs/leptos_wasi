//! rust-embed requires the embedded folder to exist at compile time even
//! though debug builds read it at runtime. The normal flow - `cargo leptos
//! build` before `cargo lambda build` - populates `target/site` first, but
//! a bare `cargo check` on a fresh checkout has no such directory. Create
//! the empty skeleton so compilation never depends on build ordering; in
//! release the real assets are embedded, and in debug they are read from
//! disk at request time.

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    std::fs::create_dir_all(std::path::Path::new(&manifest_dir).join("target/site/pkg"))
        .expect("the embed skeleton directory must be creatable");
}
