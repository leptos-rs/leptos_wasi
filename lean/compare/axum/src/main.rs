//! Axum + leptos_axum serving the shared compare app.

#![recursion_limit = "256"]

use axum::Router;
use compare_app::{App, options, shell};
use leptos_axum::{LeptosRoutes, generate_route_list};
use tower_http::services::ServeDir;

#[tokio::main]
async fn main() {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:3001".into());
    let leptos_options = options();
    let pkg = format!("{}/pkg", leptos_options.site_root);
    let routes = generate_route_list(App);
    let app = Router::new()
        .nest_service("/pkg", ServeDir::new(pkg))
        .leptos_routes(&leptos_options, routes, {
            let leptos_options = leptos_options.clone();
            move || shell(leptos_options.clone())
        })
        .with_state(leptos_options);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .unwrap_or_else(|error| panic!("failed to bind {addr}: {error}"));
    let listener = axum::serve::ListenerExt::tap_io(listener, |stream| {
        let _ = stream.set_nodelay(true);
    });
    println!("compare-axum listening on http://{addr}");
    axum::serve(listener, app)
        .await
        .unwrap_or_else(|error| panic!("server error: {error}"));
}
