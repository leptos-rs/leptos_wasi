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
                <link rel="stylesheet" href="/pkg/gcp_counter.css" />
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
        <Meta name="description" content="A Leptos app server-rendered on Google Cloud Run" />
        <Title text="Welcome to Leptos X Google Cloud Run!" />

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
                <p class="eyebrow">"Leptos × Google Cloud Run"</p>
                <h1>"Counter"</h1>
                <p class="tagline">"Server-rendered HTML from a Cloud Run service."</p>
                <Counter />
                <p class="hint">"The count lives in Firestore; increments are atomic transactions."</p>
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

/// The shared Firestore client, built once per container instance.
///
/// Cloud Run instances are reused across requests, so the client - and its
/// connection pool - initializes lazily on the first use and then stays
/// warm. The project comes from `GOOGLE_CLOUD_PROJECT`, which the deploy
/// instructions set on the service; the collection and document are fixed
/// because a single-row counter is the honest shape for a demo.
#[cfg(feature = "ssr")]
async fn counter_db() -> &'static firestore::FirestoreDb {
    static CLIENT: tokio::sync::OnceCell<firestore::FirestoreDb> =
        tokio::sync::OnceCell::const_new();
    CLIENT
        .get_or_init(|| async {
            let project = std::env::var("GOOGLE_CLOUD_PROJECT")
                .expect("GOOGLE_CLOUD_PROJECT must be set; the deploy instructions cover it");
            firestore::FirestoreDb::new(&project)
                .await
                .expect("the Firestore client must initialize")
        })
        .await
}

/// The counter document, serialized with serde through the firestore
/// crate's own value conversion.
#[cfg(feature = "ssr")]
#[derive(Clone, serde::Deserialize, serde::Serialize)]
struct CounterDocument {
    cnt: i32,
}

#[cfg(feature = "ssr")]
const COUNTER_COLLECTION: &str = "leptos-counter";
#[cfg(feature = "ssr")]
const COUNTER_DOCUMENT: &str = "counter";

/// Reads the counter document; a missing document is a zero count.
#[server]
pub async fn get_count() -> Result<i32, ServerFnError> {
    let db = counter_db().await;
    let document: Option<CounterDocument> = db
        .fluent()
        .select()
        .by_id_in(COUNTER_COLLECTION)
        .obj()
        .one(COUNTER_DOCUMENT)
        .await
        .map_err(|error| ServerFnError::new(error.to_string()))?;
    Ok(document.map(|doc| doc.cnt).unwrap_or(0))
}

/// Increments the counter atomically inside Firestore.
///
/// `run_transaction` retries the whole read-modify-write under contention,
/// so concurrent increments cannot lose updates. The callback returns the
/// post-increment value, so the action answers with the authoritative
/// total in one roundtrip - the same contract the DynamoDB version of
/// this counter has. The closure is safe to rerun, as transactions
/// require: it reads nothing outside the transaction and writes only what
/// it read.
#[server]
pub async fn increment_count() -> Result<i32, ServerFnError> {
    let db = counter_db().await;
    db.run_transaction(|db, transaction| {
        Box::pin(async move {
            let existing: Option<CounterDocument> = db
                .fluent()
                .select()
                .by_id_in(COUNTER_COLLECTION)
                .obj()
                .one(COUNTER_DOCUMENT)
                .await?;
            let next = existing.map(|doc| doc.cnt).unwrap_or(0) + 1;
            let document = CounterDocument { cnt: next };
            db.fluent()
                .update()
                .fields(firestore::paths!(CounterDocument::{ cnt }))
                .in_col(COUNTER_COLLECTION)
                .document_id(COUNTER_DOCUMENT)
                .object(&document)
                .add_to_transaction(transaction)?;
            Ok(next)
        })
    })
    .await
    .map_err(|error| ServerFnError::new(error.to_string()))
}

#[component]
fn Counter() -> impl IntoView {
    let increment = ServerAction::<IncrementCount>::new();
    // Loaded once and never refetched: after the first click the action's
    // return value is the authoritative total, since increment_count
    // answers with the post-increment value from the Firestore transaction. The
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
