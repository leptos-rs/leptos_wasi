#![allow(clippy::needless_lifetimes)]

use crate::{prelude::*, WasmSplitManifest};
use leptos_config::LeptosOptions;
use leptos_macro::{component, view};
use std::{path::PathBuf, sync::OnceLock};

/// Inserts auto-reloading code used in `cargo-leptos`.
///
/// This should be included in the `<head>` of your application shell during development.
#[component]
pub fn AutoReload(
    /// Whether the file-watching feature should be disabled.
    #[prop(optional)]
    disable_watch: bool,
    /// Configuration options for this project.
    options: LeptosOptions,
) -> impl IntoView {
    (!disable_watch && std::env::var("LEPTOS_WATCH").is_ok()).then(|| {
        let nonce = crate::nonce::use_nonce();

        let reload_port = match options.reload_external_port {
            Some(val) => val,
            None => options.reload_port,
        };
        let protocol = match options.reload_ws_protocol {
            leptos_config::ReloadWSProtocol::WS => "'ws://'",
            leptos_config::ReloadWSProtocol::WSS => "'wss://'",
        };

        let script = format!(
            "(function (reload_port, protocol) {{ {} {} }})({reload_port:?}, \
             {protocol})",
            leptos_hot_reload::HOT_RELOAD_JS,
            include_str!("reload_script.js")
        );
        view! { <script nonce=nonce>{script}</script> }
    })
}

/// Inserts hydration scripts that add interactivity to your server-rendered HTML.
///
/// This should be included in the `<head>` of your application shell.
#[component]
pub fn HydrationScripts(
    /// Configuration options for this project.
    options: LeptosOptions,
    /// Should be `true` to hydrate in `islands` mode.
    #[prop(optional)]
    islands: bool,
    /// Should be `true` to add the “islands router,” which enables limited client-side routing
    /// when running in islands mode.
    #[prop(optional)]
    islands_router: bool,
    /// A base url, not including a trailing slash
    #[prop(optional, into)]
    root: Option<String>,
) -> impl IntoView {
    static SPLIT_MANIFEST: OnceLock<Option<WasmSplitManifest>> =
        OnceLock::new();

    if let Some(splits) = SPLIT_MANIFEST.get_or_init(|| {
        let root = root.clone().unwrap_or_default();

        let (wasm_split_js, wasm_split_manifest) = if options.hash_files {
            let hash_path = std::env::current_exe()
                .map(|path| {
                    path.parent().map(|p| p.to_path_buf()).unwrap_or_default()
                })
                .unwrap_or_default()
                .join(options.hash_file.as_ref());
            let hashes = std::fs::read_to_string(&hash_path)
                .expect("failed to read hash file");

            let mut split =
                "__wasm_split.______________________.js".to_string();
            let mut manifest = "__wasm_split_manifest.json".to_string();
            for line in hashes.lines() {
                let line = line.trim();
                if !line.is_empty() {
                    if let Some((file, hash)) = line.split_once(':') {
                        if file == "manifest" {
                            manifest.clear();
                            manifest.push_str("__wasm_split_manifest.");
                            manifest.push_str(hash.trim());
                            manifest.push_str(".json");
                        }
                        if file == "split" {
                            split.clear();
                            split.push_str("__wasm_split.");
                            split.push_str(hash.trim());
                            split.push_str(".js");
                        }
                    }
                }
            }
            (split, manifest)
        } else {
            (
                "__wasm_split.______________________.js".to_string(),
                "__wasm_split_manifest.json".to_string(),
            )
        };

        let site_dir = &options.site_root;
        let pkg_dir = &options.site_pkg_dir;
        let path = PathBuf::from(site_dir.to_string());
        let path = path.join(pkg_dir.to_string()).join(wasm_split_manifest);
        let file = std::fs::read_to_string(path).ok()?;

        let manifest = WasmSplitManifest(ArcStoredValue::new((
            format!("{root}/{pkg_dir}"),
            serde_json::from_str(&file).expect("could not read manifest file"),
            wasm_split_js,
        )));

        Some(manifest)
    }) {
        provide_context(splits.clone());
    }

    if islands {
        if let Some(sc) = Owner::current_shared_context() {
            sc.set_is_hydrating(false);
        }
    }

    let root = root.unwrap_or_default();
    let nonce = crate::nonce::use_nonce();
    let modulepreload_crossorigin = nonce.as_ref().map(|_| "");
    // Only the registered configuration is served externally; any other
    // one keeps its script inline, so a page never loads another
    // configuration's bootstrap.
    let external = EXTERNAL_SCRIPT.get().filter(|external| {
        external.key.matches(&options, islands, islands_router, &root)
    });
    let (js_href, wasm_href, external_src, inline_body) = match external {
        Some(external) => (
            Oco::Borrowed(external.js_href.as_str()),
            Oco::Borrowed(external.wasm_href.as_str()),
            Some(external.request_path.as_str()),
            None,
        ),
        None => {
            let (js_href, wasm_href, script_body) = cached_hydration_scripts(
                &options,
                islands,
                islands_router,
                &root,
            );
            let inline_body =
                if use_context::<IslandsRouterNavigation>().is_some() {
                    Oco::Borrowed(" ")
                } else {
                    script_body
                };
            (js_href, wasm_href, None, Some(inline_body))
        }
    };
    view! {
        <link
            rel="modulepreload"
            href=js_href
            crossorigin=modulepreload_crossorigin
            nonce=nonce.clone()
        />
        <link
            rel="preload"
            href=wasm_href
            r#as="fetch"
            r#type="application/wasm"
            crossorigin=""
            nonce=nonce.clone()
        />
        <script type="module" src=external_src nonce=nonce>
            {inline_body}
        </script>
    }
}

static FIRST_SCRIPTS: OnceLock<CachedScripts> = OnceLock::new();
static EXTERNAL_SCRIPT: OnceLock<ExternalScript> = OnceLock::new();

const EXTERNAL_SCRIPT_NAME: &str = "__leptos_hydration";

/// The one `<HydrationScripts>` configuration served as an external file.
struct ExternalScript {
    key: ScriptKey,
    js_href: String,
    wasm_href: String,
    /// `{path of root}/__leptos_hydration.{hash of body}.js`, as a browser
    /// serializes it: both the emitted `<script src=...>` and the request
    /// path matched by [`external_hydration_script`].
    request_path: String,
    body: String,
}

/// Serves this `<HydrationScripts>` configuration as an external
/// `<script type="module" src=..>` instead of inlining ~13 KB of static JS
/// into every HTML `<head>`. Pass the same values as the component's props.
///
/// The URL is `{path}/__leptos_hydration.{hash}.js`, where `path` is the
/// path of `root` and the hash is of the script body, so the file can be
/// cached forever: a new build that changes the body changes the URL. Serve
/// it with [`external_hydration_script`].
///
/// The `src` never names a host, so the script is always requested from the
/// page's own origin, which is the app that serves it. A `root` on another
/// host (a CDN for the JS and wasm files) still applies to those files, but
/// that host need not know this script.
///
/// One configuration per process: the first call wins, and a
/// `<HydrationScripts>` with any other configuration — or with a `root`
/// whose request path cannot be matched reliably by the adapter — stays
/// inline.
pub fn register_external_hydration_script(
    options: &LeptosOptions,
    islands: bool,
    islands_router: bool,
    root: &str,
) {
    let Some(request_prefix) = external_hydration_request_prefix(root) else {
        return;
    };
    EXTERNAL_SCRIPT.get_or_init(|| {
        let (js_href, wasm_href, body) =
            build_scripts(options, islands, islands_router, root);
        // FNV-1a: stable across Rust versions, unlike `DefaultHasher`.
        let hash = body.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, b| {
            (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
        let filename = format!("{EXTERNAL_SCRIPT_NAME}.{hash:016x}.js");
        ExternalScript {
            key: ScriptKey::new(options, islands, islands_router, root),
            js_href,
            wasm_href,
            request_path: format!("{request_prefix}/{filename}"),
            body,
        }
    });
}

/// The body of the external hydration script, if `path` is its
/// browser-serialized request path.
pub fn external_hydration_script(path: &str) -> Option<&'static str> {
    EXTERNAL_SCRIPT
        .get()
        .filter(|external| external.request_path == path)
        .map(|external| external.body.as_str())
}

/// Computes the browser-serialized HTTP request path prefix for `root`
/// when `{root}/__leptos_hydration.<hash>.js` is requested from the
/// adapter, or `None` if `root` cannot be served reliably (so the script
/// should stay inline).
#[doc(hidden)]
pub fn external_hydration_request_prefix(root: &str) -> Option<String> {
    if root.is_empty() {
        return Some(String::new());
    }
    // `"{root}/{filename}"` with `root == "/"` would become `"//{filename}"`,
    // which browsers parse as a scheme-relative URL with `{filename}` as host.
    if root == "/" {
        return None;
    }

    let path_prefix = if let Some(rest) = strip_http_or_scheme_relative(root) {
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        if authority.is_empty()
            || authority.bytes().any(|b| {
                b <= 0x20 || b == 0x7F || matches!(b, b'?' | b'#' | b'\\')
            })
        {
            return None;
        }
        path
    } else if root.starts_with('/') {
        root
    } else {
        // Relative roots depend on the current page URL, and non-HTTP(S)
        // schemes are not served by the HTTP adapter.
        return None;
    };

    if path_prefix
        .bytes()
        .any(|b| b <= 0x1F || b == 0x7F || matches!(b, b'?' | b'#' | b'\\'))
    {
        return None;
    }
    if path_prefix.split('/').any(|seg| seg == "." || seg == "..") {
        return None;
    }
    // The prefix is emitted without a host, and a `src` that starts with
    // `//` names a host, not a path on the page's origin.
    if path_prefix == "/" || path_prefix.starts_with("//") {
        return None;
    }

    Some(percent_encode_path(path_prefix))
}

fn strip_http_or_scheme_relative(root: &str) -> Option<&str> {
    if let Some(rest) = root.strip_prefix("//") {
        return Some(rest);
    }
    let (scheme, rest) = root.split_once("://")?;
    if scheme.eq_ignore_ascii_case("http")
        || scheme.eq_ignore_ascii_case("https")
    {
        Some(rest)
    } else {
        None
    }
}

/// Percent-encodes a URL path according to the WHATWG URL path
/// percent-encode set while preserving existing `%XX` escapes.
fn percent_encode_path(path: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let bytes = path.as_bytes();
    let mut out = String::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
        {
            out.push('%');
            out.push(bytes[i + 1] as char);
            out.push(bytes[i + 2] as char);
            i += 3;
            continue;
        }
        let needs_encode = b <= 0x20
            || b >= 0x7F
            || matches!(b, b'"' | b'<' | b'>' | b'`' | b'{' | b'}');
        if needs_encode {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        } else {
            out.push(b as char);
        }
        i += 1;
    }
    out
}

#[derive(PartialEq, Eq)]
struct ScriptKey {
    output_name: String,
    site_pkg_dir: String,
    hash_file: String,
    hash_files: bool,
    islands: bool,
    islands_router: bool,
    root: String,
}

impl ScriptKey {
    fn new(
        options: &LeptosOptions,
        islands: bool,
        islands_router: bool,
        root: &str,
    ) -> Self {
        Self {
            output_name: options.output_name.to_string(),
            site_pkg_dir: options.site_pkg_dir.to_string(),
            hash_file: options.hash_file.to_string(),
            hash_files: options.hash_files,
            islands,
            islands_router,
            root: root.to_string(),
        }
    }

    fn matches(
        &self,
        options: &LeptosOptions,
        islands: bool,
        islands_router: bool,
        root: &str,
    ) -> bool {
        self.islands == islands
            && self.islands_router == islands_router
            && self.hash_files == options.hash_files
            && self.output_name == options.output_name.as_ref()
            && self.site_pkg_dir == options.site_pkg_dir.as_ref()
            && self.root == root
            && (!options.hash_files
                || self.hash_file == options.hash_file.as_ref())
    }
}

struct CachedScripts {
    key: ScriptKey,
    js_href: String,
    wasm_href: String,
    script_body: String,
}

struct CachedScriptsArc {
    key: ScriptKey,
    js_href: std::sync::Arc<str>,
    wasm_href: std::sync::Arc<str>,
    script_body: std::sync::Arc<str>,
}

fn build_scripts(
    options: &LeptosOptions,
    islands: bool,
    islands_router: bool,
    root: &str,
) -> (String, String, String) {
    let mut js_file_name = options.output_name.to_string();
    let mut wasm_file_name = options.output_name.to_string();
    if options.hash_files {
        let hash_path = std::env::current_exe()
            .map(|path| {
                path.parent().map(|p| p.to_path_buf()).unwrap_or_default()
            })
            .unwrap_or_default()
            .join(options.hash_file.as_ref());
        if hash_path.exists() {
            let hashes = std::fs::read_to_string(&hash_path)
                .expect("failed to read hash file");
            for line in hashes.lines() {
                let line = line.trim();
                if !line.is_empty() {
                    if let Some((file, hash)) = line.split_once(':') {
                        if file == "js" {
                            js_file_name.push_str(&format!(".{}", hash.trim()));
                        } else if file == "wasm" {
                            wasm_file_name
                                .push_str(&format!(".{}", hash.trim()));
                        }
                    }
                }
            }
        } else {
            leptos::logging::error!(
                "File hashing is active but no hash file was found"
            );
        }
    } else if std::option_env!("LEPTOS_OUTPUT_NAME").is_none() {
        wasm_file_name.push_str("_bg");
    }

    let pkg_path = &options.site_pkg_dir;
    let script = if islands {
        include_str!("./island_script.js")
    } else {
        include_str!("./hydration_script.js")
    };
    let islands_router = islands_router
        .then_some(include_str!("./islands_routing.js"))
        .unwrap_or_default();

    let js_href = format!("{root}/{pkg_path}/{js_file_name}.js");
    let wasm_href = format!("{root}/{pkg_path}/{wasm_file_name}.wasm");
    let script_body = format!(
        "{script}({root:?}, {pkg_path:?}, {js_file_name:?}, {wasm_file_name:?});{islands_router}"
    );
    (js_href, wasm_href, script_body)
}

fn cached_hydration_scripts(
    options: &LeptosOptions,
    islands: bool,
    islands_router: bool,
    root: &str,
) -> (Oco<'static, str>, Oco<'static, str>, Oco<'static, str>) {
    let first = FIRST_SCRIPTS.get_or_init(|| {
        let (js_href, wasm_href, script_body) =
            build_scripts(options, islands, islands_router, root);
        CachedScripts {
            key: ScriptKey::new(options, islands, islands_router, root),
            js_href,
            wasm_href,
            script_body,
        }
    });
    if first.key.matches(options, islands, islands_router, root) {
        return (
            Oco::Borrowed(first.js_href.as_str()),
            Oco::Borrowed(first.wasm_href.as_str()),
            Oco::Borrowed(first.script_body.as_str()),
        );
    }

    static OTHERS: std::sync::Mutex<Vec<CachedScriptsArc>> =
        std::sync::Mutex::new(Vec::new());
    let mut others = OTHERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = others.iter().find(|entry| {
        entry.key.matches(options, islands, islands_router, root)
    }) {
        return (
            Oco::Counted(std::sync::Arc::clone(&hit.js_href)),
            Oco::Counted(std::sync::Arc::clone(&hit.wasm_href)),
            Oco::Counted(std::sync::Arc::clone(&hit.script_body)),
        );
    }
    let (js_href, wasm_href, script_body) =
        build_scripts(options, islands, islands_router, root);
    let js_href: std::sync::Arc<str> = js_href.into();
    let wasm_href: std::sync::Arc<str> = wasm_href.into();
    let script_body: std::sync::Arc<str> = script_body.into();
    others.push(CachedScriptsArc {
        key: ScriptKey::new(options, islands, islands_router, root),
        js_href: std::sync::Arc::clone(&js_href),
        wasm_href: std::sync::Arc::clone(&wasm_href),
        script_body: std::sync::Arc::clone(&script_body),
    });
    (
        Oco::Counted(js_href),
        Oco::Counted(wasm_href),
        Oco::Counted(script_body),
    )
}

/// If this is provided via context, it means that you are using the islands router and
/// this is a subsequent navigation, made from the client.
///
/// This should be provided automatically by a server integration if it detects that the
/// header `Islands-Router` is present in the request.
///
/// This is used to determine how much of the hydration script to include in the page.
/// If it is present, then the contents of the `<HydrationScripts>` component will not be
/// included, as they only need to be sent to the client once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IslandsRouterNavigation;
