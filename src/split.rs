//! Preload links for `#[lazy]` code split out of the browser WASM by
//! `cargo leptos build --split`.

use leptos::{PrefetchLazyFn, WasmSplitManifest, prelude::*};
use std::{collections::HashMap, fmt::Write as _};

/// A parsed `__wasm_split_manifest.json`, built once per instance.
#[derive(Clone)]
pub(crate) struct Split {
    manifest: WasmSplitManifest,
}

/// The manifest could not be parsed.
#[derive(Debug)]
pub(crate) struct SplitManifestError(pub(crate) String);

impl Split {
    pub(crate) fn new(
        pkg: &str,
        manifest: &str,
        loader: &str,
    ) -> Result<Self, SplitManifestError> {
        let modules: HashMap<String, Vec<String>> =
            leptos::serde_json::from_str(manifest)
                .map_err(|error| SplitManifestError(error.to_string()))?;
        Ok(Self {
            manifest: WasmSplitManifest(ArcStoredValue::new((
                pkg.trim_end_matches('/').to_owned(),
                modules,
                loader.to_owned(),
            ))),
        })
    }

    /// Provides the manifest and an empty prefetch set to the page owner.
    pub(crate) fn provide(&self) -> PrefetchLazyFn {
        let prefetch = PrefetchLazyFn::default();
        provide_context(self.manifest.clone());
        provide_context(prefetch.clone());
        prefetch
    }

    /// `<link>`s for every module the render asked for, or nothing.
    pub(crate) fn links(
        &self,
        prefetch: &PrefetchLazyFn,
        nonce: Option<&str>,
    ) -> String {
        let mut links = String::new();
        let Some(ids) = prefetch.0.try_read_value() else {
            return links;
        };
        if ids.is_empty() {
            return links;
        }
        let Some(manifest) = self.manifest.0.try_read_value() else {
            return links;
        };
        let (pkg, modules, loader) = &*manifest;
        let nonce = nonce
            .map(|nonce| format!(" nonce=\"{nonce}\""))
            .unwrap_or_default();
        let mut seen = Vec::new();
        for module in ids.iter().filter_map(|id| modules.get(*id)).flatten() {
            if seen.contains(&module) {
                continue;
            }
            seen.push(module);
            let _ = write!(
                links,
                "<link rel=\"preload\" href=\"{pkg}/{module}.wasm\" \
                 as=\"fetch\" type=\"application/wasm\" crossorigin=\"\"\
                 {nonce}>"
            );
        }
        if !links.is_empty() {
            let _ = write!(
                links,
                "<link rel=\"modulepreload\" href=\"{pkg}/{loader}\" \
                 crossorigin=\"\"{nonce}>"
            );
        }
        links
    }
}

/// Inserts `links` before the first `</head>`, if there is one.
pub(crate) fn insert_before_head_end(chunk: String, links: &str) -> String {
    if links.is_empty() {
        return chunk;
    }
    match chunk.find("</head>") {
        Some(at) => {
            let mut out = String::with_capacity(chunk.len() + links.len());
            out.push_str(&chunk[..at]);
            out.push_str(links);
            out.push_str(&chunk[at..]);
            out
        }
        None => chunk,
    }
}
