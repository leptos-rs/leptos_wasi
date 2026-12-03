//! Embeds the browser build (`cargo leptos build --split`) into the server
//! component, so `/pkg/*` needs no filesystem on the host.

use std::{env, fmt::Write, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=LEAN_ISLANDS_PKG");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("pkg.rs");
    let mut code = String::from("pub const PKG: &[(&str, &[u8])] = &[\n");
    if env::var_os("CARGO_FEATURE_SSR").is_some() {
        let dir = env::var("LEAN_ISLANDS_PKG")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap())
                    .join("target/site/pkg")
            });
        println!("cargo:rerun-if-changed={}", dir.display());
        let mut files: Vec<_> = fs::read_dir(&dir)
            .map(|entries| {
                entries.flatten().map(|entry| entry.path()).collect()
            })
            .unwrap_or_default();
        files.retain(|path| path.is_file());
        files.sort();
        if files.is_empty() {
            println!(
                "cargo:warning=no browser build in {}; run `cargo leptos build --release --split --frontend-only` first",
                dir.display()
            );
        }
        for path in files {
            println!("cargo:rerun-if-changed={}", path.display());
            let name = path.file_name().unwrap().to_string_lossy();
            writeln!(
                code,
                "    ({name:?}, include_bytes!({:?})),",
                path.display().to_string()
            )
            .unwrap();
        }
    }
    code.push_str("];\n");
    fs::write(out, code).unwrap();
}
