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
                <link rel="stylesheet" href="/pkg/netlify_counter.css" />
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
        <Meta name="description" content="A Leptos app server-rendered on Netlify Edge" />
        <Title text="Welcome to Leptos X Netlify Edge!" />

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
                <p class="eyebrow">"Leptos × Netlify Edge"</p>
                <h1>"Counter"</h1>
                <p class="tagline">"Server-rendered HTML from a Netlify Edge Function."</p>
                <Counter />
                <p class="hint">"The count lives in Upstash Redis; INCR is atomic on the server."</p>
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

/// Reads one variable from the isolate's environment.
///
/// `std::env` is empty on wasm32-unknown-unknown; in a Deno-based edge
/// runtime the variables live behind `Deno.env`, reached through plain
/// JavaScript reflection. The indirection is honest about its target:
/// this is the Netlify example, and Netlify Edge is Deno.
#[cfg(feature = "ssr")]
fn env_var(name: &str) -> Option<String> {
    use wasm_bindgen::JsCast;
    let global = js_sys::global();
    let deno = js_sys::Reflect::get(&global, &wasm_bindgen::JsValue::from_str("Deno")).ok()?;
    let env = js_sys::Reflect::get(&deno, &wasm_bindgen::JsValue::from_str("env")).ok()?;
    let get = js_sys::Reflect::get(&env, &wasm_bindgen::JsValue::from_str("get"))
        .ok()?
        .unchecked_into::<js_sys::Function>();
    get.call1(&env, &wasm_bindgen::JsValue::from_str(name))
        .ok()?
        .as_string()
}

/// Issues one Redis command through the Upstash REST endpoint.
///
/// Upstash is the canonical Netlify/Vercel pairing for exactly the reason
/// it appears here: Redis `INCR` is atomic on the server, so the increment
/// needs neither transactions nor optimistic-concurrency retries - one
/// REST roundtrip returns the authoritative total, the same contract
/// every other platform in this series has. reqwest compiles to web fetch
/// on this target, which is the only networking an isolate offers.
#[cfg(feature = "ssr")]
async fn redis(command: &str) -> Result<Option<i32>, ServerFnError> {
    let url = env_var("UPSTASH_REDIS_REST_URL")
        .ok_or_else(|| ServerFnError::new("UPSTASH_REDIS_REST_URL must be set; the deploy instructions cover it"))?;
    let token = env_var("UPSTASH_REDIS_REST_TOKEN")
        .ok_or_else(|| ServerFnError::new("UPSTASH_REDIS_REST_TOKEN must be set; the deploy instructions cover it"))?;
    // reqwest's wasm backend holds JavaScript values across its awaits,
    // which are not Send - yet server functions must produce Send futures.
    // Both facts are honest at once inside an edge isolate, which is
    // single-threaded by construction: SendWrapper witnesses that nothing
    // ever moves the future across threads because no second thread
    // exists. The wrapper covers the whole client operation, since the
    // non-Send state lives inside the futures themselves.
    let body: serde_json::Value = send_wrapper::SendWrapper::new(async move {
        let response = reqwest::Client::new()
            .post(format!("{}/{command}", url.trim_end_matches('/')))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|error| ServerFnError::new(format!("upstash fetch failed: {error}")))?;
        response
            .json()
            .await
            .map_err(|error| ServerFnError::new(format!("upstash answered non-json: {error}")))
    })
    .await?;
    if let Some(error) = body.get("error") {
        return Err(ServerFnError::new(format!("upstash error: {error}")));
    }
    Ok(body
        .get("result")
        .and_then(|result| {
            result
                .as_i64()
                .or_else(|| result.as_str().and_then(|s| s.parse().ok()))
        })
        .map(|result| result as i32))
}

/// The command's numeric result, distinguishing an honestly absent key
/// (`result: null`) from transport and protocol failures. Absence is not
/// an error; everything else is.
#[cfg(feature = "ssr")]
async fn redis_nullable(command: &str) -> Result<Option<i32>, ServerFnError> {
    redis(command).await
}

/// Reads the counter; a missing key is a zero count.
#[server]
pub async fn get_count() -> Result<i32, ServerFnError> {
    // Upstash's `GET` of a missing key answers `result: null` - the
    // honest zero of a never-incremented counter, distinct from the
    // transport failures that surface as errors.
    Ok(redis_nullable("get/counter").await?.unwrap_or(0))
}

/// Increments the counter atomically inside Redis.
///
/// `INCR` is atomic on the server by Redis's single-threaded command
/// execution, so concurrent increments cannot lose updates with no client
/// cooperation at all. The command answers with the post-increment total,
/// so the action returns the authoritative value in one roundtrip.
#[server]
pub async fn increment_count() -> Result<i32, ServerFnError> {
    redis_nullable("incr/counter")
        .await?
        .ok_or_else(|| ServerFnError::new("INCR answered null, which Redis never does"))
}

#[component]
fn Counter() -> impl IntoView {
    let increment = ServerAction::<IncrementCount>::new();
    // Loaded once and never refetched: after the first click the action's
    // return value is the authoritative total, since increment_count
    // answers with the post-increment value from the storage write. The
    // displayed number therefore never regresses to a loading state - the
    // pending affordance lives on the button that caused it, not on the
    // value.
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
