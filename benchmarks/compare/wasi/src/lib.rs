//! The original leptos_wasi adapter (Preview 2) serving the shared compare
//! app. Build with `COMPARE_SITE_ROOT=/site` and preopen the site there.

#![recursion_limit = "256"]

use compare_app::{App, GetCount, Hello, IncrementCount, options, shell};
use leptos_wasi::wasip2::prelude::{
    Handler, IncomingRequest, Mode, RegistrationError, ResponseOutparam,
    RouteTable, init_wasip2_executor,
};
use wasi::{
    exports::wasi::http::incoming_handler::Guest, http::types::ErrorCode,
};

thread_local! {
    static ROUTES: Result<RouteTable, RegistrationError> =
        RouteTable::discover(App, None, || {});
}

struct LeptosServer;

impl Guest for LeptosServer {
    fn handle(request: IncomingRequest, response_out: ResponseOutparam) {
        let executor = match init_wasip2_executor(Mode::Stalled) {
            Ok(executor) => executor,
            Err(error) => {
                eprintln!("executor: {error}");
                ResponseOutparam::set(
                    response_out,
                    Err(ErrorCode::InternalError(None)),
                );
                return;
            }
        };
        let leptos_options = options();
        let result = executor.run_until(async move {
            let result: Result<(), Box<dyn std::error::Error>> = async {
                let routes = ROUTES.with(Clone::clone)?;
                Handler::build(request, response_out)?
                    .static_files_handler("/pkg", serve_static_files)?
                    .with_server_fn::<GetCount>()
                    .with_server_fn::<IncrementCount>()
                    .with_server_fn::<Hello>()
                    .generate_routes_from(&routes)?
                    .handle_with_context(
                        move || shell(leptos_options.clone()),
                        || {},
                    )
                    .await?;
                Ok(())
            }
            .await;
            result
        });
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => eprintln!("request failed: {error}"),
            Err(error) => eprintln!("executor failed: {error}"),
        }
    }
}

fn serve_static_files(path: String) -> Option<leptos_wasi::response::Body> {
    std::fs::read(format!("/site/pkg/{path}"))
        .ok()
        .map(|bytes| leptos_wasi::response::Body::Sync(bytes.into()))
}

wasi::http::proxy::export!(LeptosServer with_types_in wasi);
