//! Full hydration on the lean adapter with the vendored `leptos_router`:
//! nested routes with params, a query string, relative links and client-side
//! navigation, checked in the browser against the server-rendered HTML.

use leptos::{config::LeptosOptions, prelude::*};
use leptos_router::{
    components::{A, Outlet, ParentRoute, Route, Router, Routes},
    hooks::{use_params_map, use_query_map},
    path,
};

#[server(prefix = "/api", endpoint = "add")]
pub async fn add(value: i32, by: i32) -> Result<i32, ServerFnError> {
    Ok(value + by)
}

pub fn options() -> LeptosOptions {
    LeptosOptions::builder().output_name("hydrate").build()
}

pub fn shell(options: LeptosOptions) -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <title>"Lean hydrate"</title>
                <HydrationScripts options />
            </head>
            <body>
                <App />
            </body>
        </html>
    }
}

#[component]
pub fn App() -> impl IntoView {
    view! {
        <Router>
            <nav>
                <A href="/">"Home"</A>
                " "
                <A href="/teams/red/members/7?tab=info">"Red 7"</A>
                " "
                <A href="/teams/blue/members/3?tab=stats">"Blue 3"</A>
            </nav>
            <main>
                <Routes fallback=|| view! { <p id="missing">"Not found"</p> }>
                    <Route path=path!("") view=Home />
                    <ParentRoute path=path!("teams/:team") view=Team>
                        <Route path=path!("members/:id") view=Member />
                        <Route path=path!("") view=|| view! { <p id="pick">"Pick a member"</p> } />
                    </ParentRoute>
                </Routes>
            </main>
        </Router>
    }
}

#[component]
fn Home() -> impl IntoView {
    let (count, set_count) = signal(1);
    let increment = move |_| {
        leptos::task::spawn_local(async move {
            if let Ok(value) = add(count.get_untracked(), 1).await {
                set_count.set(value);
            }
        });
    };
    view! {
        <h1>"Hydrated on the lean adapter"</h1>
        <button id="increment" on:click=increment>
            "Count: " <span id="count">{count}</span>
        </button>
    }
}

#[component]
fn Team() -> impl IntoView {
    let params = use_params_map();
    let team = move || params.read().get("team").unwrap_or_default();
    view! {
        <section>
            <h2 id="team">"Team " {team}</h2>
            // Relative to the matched `/teams/:team`.
            <A href="members/1">"First member"</A>
            <Outlet />
        </section>
    }
}

#[component]
fn Member() -> impl IntoView {
    let params = use_params_map();
    let query = use_query_map();
    let id = move || params.read().get("id").unwrap_or_default();
    let tab = move || query.read().get("tab").unwrap_or_default();
    let (clicks, set_clicks) = signal(0);
    view! {
        <p id="member">"Member " {id}</p>
        <p id="tab">"Tab " {tab}</p>
        <button id="local" on:click=move |_| set_clicks.update(|n| *n += 1)>
            "Clicks: " <span id="clicks">{clicks}</span>
        </button>
    }
}

#[cfg(feature = "hydrate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn hydrate() {
    console_error_panic_hook::set_once();
    leptos::mount::hydrate_body(App);
}

#[cfg(feature = "ssr")]
mod server {
    use super::*;
    use leptos_wasi_lean::{
        App as Lean, Assets, IncomingRequest, ResponseOutparam,
    };
    use wasi::exports::wasi::http::incoming_handler::Guest;

    include!(concat!(env!("OUT_DIR"), "/pkg.rs"));

    fn app() -> Lean {
        Lean::new()
            .server_fn::<Add>()
            .assets("/pkg", Assets::embedded(PKG).cache_control("no-cache"))
            .ssr(|| shell(options()))
    }

    thread_local! {
        static APP: Lean = app();
    }

    struct Hydrate;

    impl Guest for Hydrate {
        fn handle(request: IncomingRequest, response: ResponseOutparam) {
            APP.with(|app| app.handle(request, response));
        }
    }

    wasi::http::proxy::export!(Hydrate with_types_in wasi);
}
