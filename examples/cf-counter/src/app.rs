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
                <h1>"Counter"</h1>
                <p class="tagline">"Server-rendered by Leptos inside a Cloudflare Worker."</p>
                <Counter />
                <p class="hint">"The count lives in Workers KV; increments are server functions."</p>
            </section>
        </div>
    }
}

#[component]
fn NotFound() -> impl IntoView {
    view! { <h1>"Not found"</h1> }
}

/// Reads the counter from Workers KV.
///
/// The `Env` binding reaches server functions through the context the
/// fetch handler installs with `handle_with_context`. `KvStore` futures
/// are not `Send` on their own; `SendFuture` marks the boundary, which is
/// sound because a worker isolate never moves work between threads.
#[server]
pub async fn get_count() -> Result<i32, ServerFnError> {
    let env = use_context::<worker::Env>()
        .ok_or_else(|| ServerFnError::new("worker env missing"))?;
    let kv = env
        .kv("COUNTER")
        .map_err(|error| ServerFnError::new(error.to_string()))?;
    let count = worker::send::SendFuture::new(async move {
        kv.get("count").text().await
    })
    .await
    .map_err(|error| ServerFnError::new(error.to_string()))?;
    Ok(count.and_then(|text| text.parse().ok()).unwrap_or(0))
}

/// Increments the counter in Workers KV.
#[server]
pub async fn increment_count() -> Result<i32, ServerFnError> {
    let env = use_context::<worker::Env>()
        .ok_or_else(|| ServerFnError::new("worker env missing"))?;
    let kv = env
        .kv("COUNTER")
        .map_err(|error| ServerFnError::new(error.to_string()))?;
    worker::send::SendFuture::new(async move {
        let current: i32 = kv
            .get("count")
            .text()
            .await
            .ok()
            .flatten()
            .and_then(|text| text.parse().ok())
            .unwrap_or(0);
        let next = current + 1;
        kv.put("count", next.to_string())
            .map_err(|error| ServerFnError::new(error.to_string()))?
            .execute()
            .await
            .map_err(|error| ServerFnError::new(error.to_string()))?;
        Ok(next)
    })
    .await
}

#[component]
fn Counter() -> impl IntoView {
    let increment = ServerAction::<IncrementCount>::new();
    let count = Resource::new(
        move || increment.version().get(),
        |_| async move { get_count().await },
    );

    view! {
        <div class="counter">
            <p class="value">
                {move || match count.get() {
                    None => "…".to_owned(),
                    Some(Ok(value)) => value.to_string(),
                    Some(Err(_)) => "error".to_owned(),
                }}
            </p>
            <ActionForm action=increment>
                <button type="submit">"+1"</button>
            </ActionForm>
        </div>
    }
}
