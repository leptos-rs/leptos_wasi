//! Islands on the lean adapter: server-rendered pages, a lazy island that
//! calls a server function, and the islands router for client navigation.

use leptos::{config::LeptosOptions, prelude::*};
use leptos_router::{
    components::{A, Route, Router, Routes},
    path,
};

#[server(prefix = "/api", endpoint = "add")]
pub async fn add(value: i32, by: i32) -> Result<i32, ServerFnError> {
    Ok(value + by)
}

/// Hydrated in the browser; its code is split into its own `.wasm` chunk
/// and fetched only when the page has this island.
#[island(lazy)]
pub fn Counter(start: i32) -> impl IntoView {
    let (count, set_count) = signal(start);
    let increment = move |_| {
        leptos::task::spawn_local(async move {
            if let Ok(value) = add(count.get_untracked(), 1).await {
                set_count.set(value);
            }
        });
    };
    view! {
        <button id="increment" on:click=increment>
            "Count: " <span id="count">{count}</span>
        </button>
    }
}

/// In the shared `<nav>`, so the islands router keeps its state across
/// client-side navigations.
#[island]
pub fn Toggle() -> impl IntoView {
    let (on, set_on) = signal(false);
    view! {
        <button id="toggle" on:click=move |_| set_on.update(|on| *on = !*on)>
            {move || if on.get() { "on" } else { "off" }}
        </button>
    }
}

pub fn options() -> LeptosOptions {
    LeptosOptions::builder().output_name("islands").build()
}

pub fn shell(options: LeptosOptions) -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <title>"Lean islands"</title>
                <HydrationScripts options islands=true islands_router=true />
            </head>
            <body>
                <Router>
                    // Not the last child: Leptos 0.8's page diff skips an
                    // island with `TreeWalker.nextSibling()`, which does not
                    // move when there is no sibling, and then overwrites
                    // the island's text.
                    <nav>
                        <Toggle />
                        " "
                        <A href="/">"Home"</A>
                        " "
                        <A href="/about">"About"</A>
                    </nav>
                    <main>
                        <Routes fallback=|| "Not found">
                            <Route path=path!("") view=Home />
                            <Route path=path!("about") view=About />
                        </Routes>
                    </main>
                </Router>
            </body>
        </html>
    }
}

#[component]
fn Home() -> impl IntoView {
    view! {
        <h1>"Islands on the lean adapter"</h1>
        <p id="static">"Rendered on the server; no JS needed."</p>
        <Counter start=1 />
    }
}

#[component]
fn About() -> impl IntoView {
    view! {
        <h1>"About"</h1>
        <p id="about">"No island on this page, so no island code is fetched."</p>
    }
}

#[cfg(feature = "hydrate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn hydrate() {
    console_error_panic_hook::set_once();
    leptos::mount::hydrate_islands();
}

#[cfg(feature = "ssr")]
mod server {
    use super::*;
    use leptos_wasi_lean::{App, Assets, IncomingRequest, ResponseOutparam};
    use wasi::exports::wasi::http::incoming_handler::Guest;

    include!(concat!(env!("OUT_DIR"), "/pkg.rs"));

    const POLICY: &str = "default-src 'self'; \
        script-src 'self' 'nonce-{nonce}' 'wasm-unsafe-eval'; \
        style-src 'self' 'unsafe-inline'";

    fn app() -> App {
        let app = App::new()
            .server_fn::<Add>()
            .assets("/pkg", Assets::embedded(PKG).cache_control("no-cache"))
            .csp(POLICY);
        let manifest = PKG
            .iter()
            .find(|(name, _)| *name == "__wasm_split_manifest.json")
            .and_then(|(_, bytes)| std::str::from_utf8(bytes).ok());
        let app = match manifest {
            Some(manifest) => app.split_manifest("/pkg", manifest),
            None => app,
        };
        app.ssr(|| shell(options()))
    }

    thread_local! {
        static APP: App = app();
    }

    struct Islands;

    impl Guest for Islands {
        fn handle(request: IncomingRequest, response: ResponseOutparam) {
            APP.with(|app| app.handle(request, response));
        }
    }

    wasi::http::proxy::export!(Islands with_types_in wasi);
}
