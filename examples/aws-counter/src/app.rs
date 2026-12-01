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
                <link rel="stylesheet" href="/pkg/aws_counter.css" />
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
        <Meta name="description" content="A Leptos app server-rendered inside AWS Lambda" />
        <Title text="Welcome to Leptos X AWS Lambda!" />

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
                <p class="eyebrow">"Leptos × AWS Lambda"</p>
                <h1>"Counter"</h1>
                <p class="tagline">"Server-rendered HTML from a Lambda function."</p>
                <Counter />
                <p class="hint">"The count lives in DynamoDB; increments are atomic updates."</p>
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

/// The shared DynamoDB client, built once per execution environment.
///
/// Lambda instances are reused across invocations, so the client - and its
/// connection pool - initializes lazily on the first use and then stays
/// warm. The table name comes from `COUNTER_TABLE`, which the deploy
/// instructions set on the function; `leptos-counter` is the fallback
/// matching those instructions.
#[cfg(feature = "ssr")]
async fn counter_table() -> (&'static aws_sdk_dynamodb::Client, String) {
    static CLIENT: tokio::sync::OnceCell<aws_sdk_dynamodb::Client> =
        tokio::sync::OnceCell::const_new();
    let client = CLIENT
        .get_or_init(|| async {
            let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
            aws_sdk_dynamodb::Client::new(&config)
        })
        .await;
    let table = std::env::var("COUNTER_TABLE")
        .unwrap_or_else(|_| "leptos-counter".to_owned());
    (client, table)
}

/// The item key every counter operation targets. A single-row table is the
/// honest shape for a demo counter; scaling out means keying by counter
/// name, not adding columns.
#[cfg(feature = "ssr")]
fn counter_key() -> std::collections::HashMap<String, aws_sdk_dynamodb::types::AttributeValue> {
    [(
        "pk".to_owned(),
        aws_sdk_dynamodb::types::AttributeValue::S("counter".to_owned()),
    )]
    .into_iter()
    .collect()
}

/// Reads the counter from DynamoDB with a strongly consistent read.
#[server]
pub async fn get_count() -> Result<i32, ServerFnError> {
    let (client, table) = counter_table().await;
    let response = client
        .get_item()
        .table_name(table)
        .set_key(Some(counter_key()))
        .consistent_read(true)
        .send()
        .await
        .map_err(|error| ServerFnError::new(error.to_string()))?;
    let count = response
        .item()
        .and_then(|item| item.get("cnt"))
        .and_then(|value| value.as_n().ok())
        .and_then(|n| n.parse::<i32>().ok())
        .unwrap_or(0);
    Ok(count)
}

/// Increments the counter atomically inside DynamoDB.
///
/// `ADD` is a server-side atomic read-modify-write: concurrent increments
/// cannot lose updates, and the response carries the post-update value, so
/// the action answers with the authoritative total in one roundtrip - the
/// same contract the Durable Object version of this counter has.
#[server]
pub async fn increment_count() -> Result<i32, ServerFnError> {
    let (client, table) = counter_table().await;
    let response = client
        .update_item()
        .table_name(table)
        .set_key(Some(counter_key()))
        .update_expression("ADD cnt :one")
        .expression_attribute_values(
            ":one",
            aws_sdk_dynamodb::types::AttributeValue::N("1".to_owned()),
        )
        .return_values(aws_sdk_dynamodb::types::ReturnValue::UpdatedNew)
        .send()
        .await
        .map_err(|error| ServerFnError::new(error.to_string()))?;
    let count = response
        .attributes()
        .and_then(|item| item.get("cnt"))
        .and_then(|value| value.as_n().ok())
        .and_then(|n| n.parse::<i32>().ok())
        .unwrap_or(0);
    Ok(count)
}

#[component]
fn Counter() -> impl IntoView {
    let increment = ServerAction::<IncrementCount>::new();
    // Loaded once and never refetched: after the first click the action's
    // return value is the authoritative total, since increment_count
    // answers with the post-update value from the atomic DynamoDB ADD. The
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
