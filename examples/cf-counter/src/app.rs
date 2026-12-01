use leptos::prelude::*;
use leptos_meta::*;
use leptos_router::components::{Route, Router, Routes};
use leptos_router::path;

#[cfg(feature = "ssr")]
pub fn shell(options: LeptosOptions) -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <link rel="stylesheet" href="/style.css" />
                <AutoReload options=options.clone() />
                <HydrationScripts options=options.clone() root="" />
                <MetaTags />
            </head>
            <body>
                <App />
            </body>
        </html>
    }
}

#[component]
pub fn App() -> impl IntoView {
    provide_meta_context();

    let fallback = || view! { "Page not found." }.into_view();

    view! {
        <Meta name="description" content="A Leptos app server-rendered inside a Cloudflare Worker" />
        <Title text="Welcome to Leptos X Cloudflare Workers!" />

        <Router>
            <main>
                <Routes fallback>
                    <Route path=path!("") view=HomePage />
                    <Route path=path!("/*any") view=NotFound />
                </Routes>
            </main>
        </Router>
    }
}

#[component]
fn HomePage() -> impl IntoView {
    view! {
        <div class="page">
            <section class="card">
                <p class="eyebrow">"Leptos × Cloudflare Workers"</p>
                <h1>"Counter"</h1>
                <p class="tagline">"Server-rendered HTML, streaming from a worker near you."</p>
                <Counter />
                <p class="hint">"The count lives in a Durable Object; increments are server functions."</p>
            </section>
        </div>
    }
}

#[component]
fn NotFound() -> impl IntoView {
    #[cfg(feature = "ssr")]
    if let Some(response) = use_context::<leptos_wasi::response::ResponseOptions>() {
        response.set_status(leptos_wasi::prelude::StatusCode::NOT_FOUND);
    }
    view! { <h1>"Not found"</h1> }
}

/// Calls the counter Durable Object at `path` and parses its integer reply.
///
/// The `Env` binding reaches server functions through the context the
/// fetch handler installs with `handle_with_context`. Durable Object
/// futures are not `Send` on their own; `SendFuture` marks the boundary,
/// which is sound because a worker isolate never moves work between
/// threads.
#[cfg(feature = "ssr")]
async fn call_counter(env: worker::Env, path: &str) -> Result<i32, ServerFnError> {
    worker::send::SendFuture::new(async move {
        let namespace = env
            .durable_object("COUNTER")
            .map_err(|error| ServerFnError::new(error.to_string()))?;
        let id = namespace
            .id_from_name("counter")
            .map_err(|error| ServerFnError::new(error.to_string()))?;
        let stub = id
            .get_stub()
            .map_err(|error| ServerFnError::new(error.to_string()))?;
        let mut response = stub
            .fetch_with_str(&format!("https://counter{path}"))
            .await
            .map_err(|error| ServerFnError::new(error.to_string()))?;
        let text = response
            .text()
            .await
            .map_err(|error| ServerFnError::new(error.to_string()))?;
        text.parse::<i32>()
            .map_err(|error| ServerFnError::new(error.to_string()))
    })
    .await
}

/// Reads the counter from its Durable Object.
#[server]
pub async fn get_count() -> Result<i32, ServerFnError> {
    let env = use_context::<worker::Env>()
        .ok_or_else(|| ServerFnError::new("worker env missing"))?;
    call_counter(env, "").await
}

/// Increments the counter transactionally inside its Durable Object.
///
/// One roundtrip, one strongly consistent read-modify-write: no stale
/// reads, no lost increments, no per-key write rate limit.
#[server]
pub async fn increment_count() -> Result<i32, ServerFnError> {
    let env = use_context::<worker::Env>()
        .ok_or_else(|| ServerFnError::new("worker env missing"))?;
    call_counter(env, "/increment").await
}

#[component]
fn Counter() -> impl IntoView {
    let increment = ServerAction::<IncrementCount>::new();
    // Loaded once and never refetched: after the first click the action's
    // return value is the authoritative total, since increment_count
    // answers from inside the Durable Object transaction. The displayed
    // number therefore never regresses to a loading state - the pending
    // affordance lives on the button that caused it, not on the value.
    let count = Resource::new(|| (), |_| async move { get_count().await });

    let displayed = move || {
        if let Some(Ok(value)) = increment.value().get() {
            return Some(value.to_string());
        }
        count.get().map(|result| match result {
            Ok(value) => value.to_string(),
            Err(_) => "error".to_owned(),
        })
    };

    view! {
        <div class="counter">
            <Suspense fallback=move || view! { <p class="value is-pending">"–"</p> }>
                <p class="value">{displayed}</p>
            </Suspense>
            <ActionForm action=increment>
                <button
                    type="submit"
                    disabled=move || increment.pending().get()
                    class=move || {
                        if increment.pending().get() { "increment is-busy" } else { "increment" }
                    }
                >
                    <span class="increment-label">"+1"</span>
                    <span class="increment-spinner" aria-hidden="true"></span>
                </button>
            </ActionForm>
            {move || {
                increment
                    .value()
                    .get()
                    .and_then(|result| result.err())
                    .map(|error| {
                        view! { <p class="error" role="alert">{error.to_string()}</p> }
                    })
            }}
        </div>
    }
}
