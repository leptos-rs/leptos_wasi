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
                <link rel="stylesheet" href="/pkg/azure_counter.css" />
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
        <Meta name="description" content="A Leptos app server-rendered on Azure Container Apps" />
        <Title text="Welcome to Leptos X Azure Container Apps!" />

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
                <p class="eyebrow">"Leptos × Azure Container Apps"</p>
                <h1>"Counter"</h1>
                <p class="tagline">"Server-rendered HTML from an Azure Container Apps service."</p>
                <Counter />
                <p class="hint">"The count lives in Table Storage; increments are ETag-guarded."</p>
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

/// The shared Table Storage endpoint, built once per container instance.
///
/// Azure Container Apps instances are reused across requests, so the
/// reqwest client - and its connection pool - initializes lazily on the
/// first use and then stays warm. The connection string comes from
/// `AZURE_STORAGE_CONNECTION_STRING`, which is azurite's well-known
/// development string locally and the real account's string in Azure.
#[cfg(feature = "ssr")]
async fn table_endpoint() -> &'static crate::table::TableEndpoint {
    static CLIENT: tokio::sync::OnceCell<crate::table::TableEndpoint> =
        tokio::sync::OnceCell::const_new();
    CLIENT
        .get_or_init(|| async {
            let connection = std::env::var("AZURE_STORAGE_CONNECTION_STRING")
                .expect("AZURE_STORAGE_CONNECTION_STRING must be set; the deploy instructions cover it");
            let endpoint = crate::table::TableEndpoint::from_connection_string(&connection)
                .expect("the connection string must parse");
            crate::table::create_table(&endpoint, COUNTER_TABLE)
                .await
                .expect("the counter table must exist or be creatable");
            endpoint
        })
        .await
}

#[cfg(feature = "ssr")]
const COUNTER_TABLE: &str = "leptoscounter";
#[cfg(feature = "ssr")]
const COUNTER_PARTITION: &str = "counter";
#[cfg(feature = "ssr")]
const COUNTER_ROW: &str = "counter";

/// Reads the counter entity; a missing entity is a zero count.
#[server]
pub async fn get_count() -> Result<i32, ServerFnError> {
    let endpoint = table_endpoint().await;
    let existing = crate::table::read(endpoint, COUNTER_TABLE, COUNTER_PARTITION, COUNTER_ROW)
        .await
        .map_err(ServerFnError::new)?;
    Ok(existing.map(|(count, _etag)| count).unwrap_or(0))
}

/// Increments the counter atomically against Table Storage.
///
/// Tables have no atomic increment verb, so the correct shape is
/// optimistic concurrency: read the entity with its ETag, write the
/// incremented value conditioned on that ETag, and retry the whole
/// read-modify-write when a concurrent increment moved the entity first
/// (412), or when two first increments race the insert (409). The action
/// answers with the authoritative post-increment total in one roundtrip -
/// the same contract the DynamoDB and Firestore versions of this counter
/// have.
#[server]
pub async fn increment_count() -> Result<i32, ServerFnError> {
    let endpoint = table_endpoint().await;
    for _attempt in 0..32 {
        let existing = crate::table::read(endpoint, COUNTER_TABLE, COUNTER_PARTITION, COUNTER_ROW)
            .await
            .map_err(ServerFnError::new)?;
        let incremented = match existing {
            Some((count, etag)) => {
                let next = count + 1;
                if crate::table::merge(endpoint, COUNTER_TABLE, COUNTER_PARTITION, COUNTER_ROW, next, &etag)
                    .await
                    .map_err(ServerFnError::new)?
                {
                    next
                } else {
                    continue;
                }
            }
            None => {
                if crate::table::insert(endpoint, COUNTER_TABLE, COUNTER_PARTITION, COUNTER_ROW, 1)
                    .await
                    .map_err(ServerFnError::new)?
                {
                    1
                } else {
                    continue;
                }
            }
        };
        return Ok(incremented);
    }
    Err(ServerFnError::new(
        "the counter stayed contended for 32 retries; the table is unusually hot",
    ))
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
