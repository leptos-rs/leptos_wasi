//! ntex + leptos-ntex-unofficial (a port of leptos_actix) serving the
//! shared compare app. The app's server functions use the ntex backend.

#![recursion_limit = "256"]

use compare_app::{App, options, shell};
use leptos_ntex_unofficial::{
    RequestRuntime, generate_route_list, register_leptos_routes,
    site_pkg_dir_service,
};
use ntex::web::{self, App as NtexApp, DefaultError};

fn main() -> std::io::Result<()> {
    ntex::rt::System::new(
        "compare-ntex",
        RequestRuntime::new(ntex::rt::DefaultRuntime),
    )
    .block_on(run())
}

async fn run() -> std::io::Result<()> {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:3002".into());
    let workers: usize = std::env::var("WORKERS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or_else(|| {
            std::thread::available_parallelism().map_or(1, |n| n.get())
        });
    let leptos_options = options();
    let routes = generate_route_list(App);
    println!("compare-ntex listening on http://{addr}");
    web::server(move || {
        let routes = routes.clone();
        let leptos_options = leptos_options.clone();
        async move {
            NtexApp::new()
                .state(leptos_options.clone())
                .service(site_pkg_dir_service::<DefaultError>(&leptos_options))
                .configure(move |cfg| {
                    register_leptos_routes(cfg, routes.clone(), move || {
                        shell(leptos_options.clone())
                    });
                })
        }
    })
    .workers(workers)
    .bind(addr)?
    .run()
    .await
}
